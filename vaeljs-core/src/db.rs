//! Async SQLite and multi-driver database ops for `vael:db` on V8.
//!
//! All strict JSON configuration parsing, portable `@name`/`?` placeholder
//! compilation, connection pooling (SQLite by default, with PostgreSQL,
//! MySQL/MariaDB, and Microsoft SQL Server behind opt-in Cargo features),
//! transaction management, query AST rendering, and error redaction live in the
//! engine-neutral [`vaeljs_dbapi`] crate. This module validates V8 values,
//! manages per-isolate database and transaction handles in
//! `OpState.resource_table`, converts [`vaeljs_dbapi::Params`], query ASTs,
//! [`neotales_dbapi::Row`] values, and builds null-prototype result objects for
//! [`crate::builtins`].

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use deno_core::FromV8;
use deno_core::OpState;
use deno_core::Resource;
use deno_core::ResourceId;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
use tokio::sync::{mpsc, oneshot};
use vaeljs_dbapi::ast::{
    AstError, CompiledJsQuery, ParsedJsAst, ParsedJsQuery, compile as compile_ast,
    provider_dialect_from_str,
};
use vaeljs_dbapi::query::{Ident, savepoint_statements};
use vaeljs_dbapi::{
    ConstraintKind, Db, DbType, Error as DbError, ErrorKind, InvalidArgumentReason, Param, Params,
    ProviderDialect, ProviderErrorKind, Row, RowLimit, Value, compile_segments, wire,
};
use zeroize::{Zeroize as _, Zeroizing};

#[path = "db_ast.rs"]
mod ast;

use ast::{decode_ast, decode_value_list};

/// Maximum JavaScript safe integer (`2^53 - 1`), used for `i64` <-> `number`/`bigint`.
const MAX_SAFE_INTEGER_I64: i64 = 9_007_199_254_740_991;
pub(crate) const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// Upper bound on positional or named parameters accepted for a single statement.
pub(crate) const MAX_DB_PARAMS: usize = 4_096;

/// Hard ceiling on aggregate bind payload bytes (strings, binary, and
/// typed-parameter payloads) for a single statement decode (R14
/// defense in depth): charged occurrence-inclusively BEFORE each
/// payload is copied from V8 into an owned `String`/`Vec<u8>`, so a
/// bind that somehow bypassed the JS-layer preflight still cannot
/// amplify one shared large payload into unbounded native copies.
pub(crate) const MAX_BIND_BYTES: usize = 16 * 1024 * 1024;

/// Hard ceiling on SQL text arguments (4 MiB).
pub(crate) const MAX_SQL_LEN: usize = 4 * 1024 * 1024;

/// Hard ceiling on serialized JSON configuration strings (64 KiB).
pub(crate) const MAX_CONFIG_JSON_LEN: usize = 64 * 1024;

const MAX_CONFIG_DEPTH: usize = 4;
/// Mirrors `MAX_DRIVER_OPTIONS_KEYS` in vaeljs-dbapi (64).
const MAX_CONFIG_KEYS: usize = 64;

/// Hard ceiling on per-query `maxRows`.
const MAX_QUERY_ROWS: usize = 100_000;

/// Hard ceiling on per-query `maxBytes` (32 MiB).
const MAX_QUERY_BYTES: usize = 32 * 1024 * 1024;

/// Hard ceiling on per-query `timeoutMs` (300 seconds).
const MAX_QUERY_TIMEOUT_MS: u64 = 300_000;

/// Maximum nested savepoint depth inside a single transaction.
const MAX_SAVEPOINT_DEPTH: usize = 64;

/// Stable screaming-snake-case error codes exposed on `DbError.code`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DbErrorCode {
    Config,
    DriverUnavailable,
    Sql,
    Parameter,
    Cardinality,
    Database,
    Closed,
    InvalidParam,
    PermissionDenied,
}

impl DbErrorCode {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Config => "CONFIG",
            Self::DriverUnavailable => "DRIVER_UNAVAILABLE",
            Self::Sql => "SQL",
            Self::Parameter => "PARAMETER",
            Self::Cardinality => "CARDINALITY",
            Self::Database => "DATABASE",
            Self::Closed => "CLOSED",
            Self::InvalidParam => "INVALID_PARAM",
            Self::PermissionDenied => "VAEL_PERMISSION_DENIED",
        }
    }
}

/// Redacted error payload carried back to JavaScript via null-prototype objects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DbOpError {
    pub(crate) code: DbErrorCode,
    pub(crate) message: &'static str,
    pub(crate) database_kind: Option<&'static str>,
    pub(crate) reason: Option<&'static str>,
    pub(crate) constraint_kind: Option<&'static str>,
}

impl DbOpError {
    pub(crate) const fn new(code: DbErrorCode, message: &'static str) -> Self {
        Self {
            code,
            message,
            database_kind: None,
            reason: None,
            constraint_kind: None,
        }
    }

    const fn closed() -> Self {
        Self::new(DbErrorCode::Closed, "database handle is closed")
    }

    const fn invalid_param(message: &'static str) -> Self {
        Self::new(DbErrorCode::InvalidParam, message)
    }
}

pub(crate) const fn provider_kind_str(kind: ProviderErrorKind) -> &'static str {
    match kind {
        ProviderErrorKind::InvalidArgument => "InvalidArgument",
        ProviderErrorKind::Constraint => "Constraint",
        ProviderErrorKind::Busy => "Busy",
        ProviderErrorKind::Timeout => "Timeout",
        ProviderErrorKind::Cancelled => "Cancelled",
        ProviderErrorKind::Unsupported => "Unsupported",
        ProviderErrorKind::Unavailable => "Unavailable",
        ProviderErrorKind::Authentication => "Authentication",
        ProviderErrorKind::Server => "Server",
        ProviderErrorKind::Reentrant => "Reentrant",
        ProviderErrorKind::Decode => "Decode",
        ProviderErrorKind::Connection => "Connection",
        ProviderErrorKind::WriteOutcomeUnknown => "WriteOutcomeUnknown",
        ProviderErrorKind::CommitOutcomeUnknown => "CommitOutcomeUnknown",
        ProviderErrorKind::Missing => "Missing",
        ProviderErrorKind::NoRows => "NoRows",
        ProviderErrorKind::TooManyRows => "TooManyRows",
        ProviderErrorKind::Ambiguous => "Ambiguous",
        ProviderErrorKind::Null => "Null",
        ProviderErrorKind::Overflow => "Overflow",
        ProviderErrorKind::WrongType => "WrongType",
        _ => "Unknown",
    }
}

pub(crate) const fn reason_str(reason: InvalidArgumentReason) -> &'static str {
    match reason {
        InvalidArgumentReason::ParameterTypeMismatch => "ParameterTypeMismatch",
        InvalidArgumentReason::NonFiniteFloat => "NonFiniteFloat",
        InvalidArgumentReason::ZeroFetchRowLimit => "ZeroFetchRowLimit",
        InvalidArgumentReason::ZeroByteLimit => "ZeroByteLimit",
        InvalidArgumentReason::ZeroSetLimit => "ZeroSetLimit",
        InvalidArgumentReason::InvalidIdentifier => "InvalidIdentifier",
        InvalidArgumentReason::InvalidFunctionName => "InvalidFunctionName",
        InvalidArgumentReason::InsertArityMismatch => "InsertArityMismatch",
        InvalidArgumentReason::MissingWhereClause => "MissingWhereClause",
        InvalidArgumentReason::TooManyParameters => "TooManyParameters",
        InvalidArgumentReason::RawPlaceholderMismatch => "RawPlaceholderMismatch",
        InvalidArgumentReason::ExpressionTooDeep => "ExpressionTooDeep",
        InvalidArgumentReason::EmptyProjection => "EmptyProjection",
        InvalidArgumentReason::EmptyListParameter => "EmptyListParameter",
        _ => "Unknown",
    }
}

pub(crate) const fn constraint_kind_str(kind: ConstraintKind) -> &'static str {
    match kind {
        ConstraintKind::Unique => "Unique",
        ConstraintKind::ForeignKey => "ForeignKey",
        ConstraintKind::NotNull => "NotNull",
        ConstraintKind::Check => "Check",
        _ => "Unknown",
    }
}

const fn provider_dialect_str(dialect: ProviderDialect) -> &'static str {
    match dialect {
        ProviderDialect::Sqlite | ProviderDialect::LibSql | ProviderDialect::D1 => "sqlite",
        ProviderDialect::Postgres => "postgres",
        ProviderDialect::MySql => "mysql",
        ProviderDialect::MariaDb => "mariadb",
        ProviderDialect::Mssql => "mssql",
        ProviderDialect::ClickHouse => "clickhouse",
        _ => "unknown",
    }
}

impl From<AstError> for DbOpError {
    fn from(error: AstError) -> Self {
        match error {
            AstError::InvalidParam { message, reason } => Self {
                code: DbErrorCode::InvalidParam,
                message,
                database_kind: reason.map(|_| "InvalidArgument"),
                reason: reason.map(reason_str),
                constraint_kind: None,
            },
            AstError::Db(err) => Self::from(err),
        }
    }
}

impl From<DbError> for DbOpError {
    fn from(error: DbError) -> Self {
        let code = match error.kind() {
            ErrorKind::Config => DbErrorCode::Config,
            ErrorKind::DriverUnavailable => DbErrorCode::DriverUnavailable,
            ErrorKind::Sql => DbErrorCode::Sql,
            ErrorKind::Parameter => DbErrorCode::Parameter,
            ErrorKind::Cardinality => DbErrorCode::Cardinality,
            ErrorKind::Database => DbErrorCode::Database,
        };
        Self {
            code,
            message: error.detail(),
            database_kind: error.database_kind().map(provider_kind_str),
            // DB-02: the provider reports row/byte-limit overflow only as
            // `Overflow`; attach the actionable reason so JS callers can
            // distinguish a paging/limit problem from a provider failure.
            reason: error
                .reason()
                .map(reason_str)
                .or(match error.database_kind() {
                    Some(ProviderErrorKind::Overflow) => Some("RowLimitExceeded"),
                    _ => None,
                }),
            constraint_kind: error.constraint_kind().map(constraint_kind_str),
        }
    }
}

/// Resource storing an open [`vaeljs_dbapi::Db`] pool handle.
#[derive(Clone)]
struct DbHandleResource {
    db: Arc<Db>,
    active_txs: Arc<AtomicUsize>,
    closed: Arc<AtomicBool>,
}

impl DbHandleResource {
    fn new(db: Db) -> Self {
        Self {
            db: Arc::new(db),
            active_txs: Arc::new(AtomicUsize::new(0)),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }
}

struct ActiveTxGuard {
    db: Arc<Db>,
    active_txs: Arc<AtomicUsize>,
    closed: Arc<AtomicBool>,
    armed: bool,
}

impl ActiveTxGuard {
    fn new(db: Arc<Db>, active_txs: Arc<AtomicUsize>, closed: Arc<AtomicBool>) -> Self {
        active_txs.fetch_add(1, Ordering::SeqCst);
        Self {
            db,
            active_txs,
            closed,
            armed: true,
        }
    }

    async fn finish(mut self) {
        self.armed = false;
        if self.active_txs.fetch_sub(1, Ordering::SeqCst) == 1 && self.closed.load(Ordering::SeqCst)
        {
            self.db.close_shared().await;
        }
    }
}

impl Drop for ActiveTxGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        if self.active_txs.fetch_sub(1, Ordering::SeqCst) == 1
            && self.closed.load(Ordering::SeqCst)
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            let db = Arc::clone(&self.db);
            handle.spawn(async move {
                db.close_shared().await;
            });
        }
    }
}

impl Resource for DbHandleResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::db::Database".into()
    }
}

/// Commands serialized to the single-connection transaction task.
enum TxCommand {
    Execute {
        sql: String,
        params: Params,
        timeout: Option<Duration>,
        allow_unused: bool,
        reply: oneshot::Sender<Result<u64, DbError>>,
    },
    Query {
        sql: String,
        params: Params,
        limit: RowLimit,
        timeout: Option<Duration>,
        allow_unused: bool,
        reply: oneshot::Sender<Result<Vec<Row>, DbError>>,
    },
    QueryOne {
        sql: String,
        params: Params,
        limit: RowLimit,
        timeout: Option<Duration>,
        allow_unused: bool,
        reply: oneshot::Sender<Result<Option<Row>, DbError>>,
    },
    AstExecute {
        query: ParsedJsQuery,
        timeout: Option<Duration>,
        reply: oneshot::Sender<Result<u64, DbOpError>>,
    },
    AstAll {
        query: ParsedJsQuery,
        limit: RowLimit,
        timeout: Option<Duration>,
        reply: oneshot::Sender<Result<Vec<Row>, DbOpError>>,
    },
    AstFirst {
        query: ParsedJsQuery,
        limit: RowLimit,
        timeout: Option<Duration>,
        reply: oneshot::Sender<Result<Option<Row>, DbOpError>>,
    },
    AstStrictOne {
        query: ParsedJsQuery,
        limit: RowLimit,
        timeout: Option<Duration>,
        reply: oneshot::Sender<Result<Row, DbOpError>>,
    },
    AstOneCardinality {
        query: ParsedJsQuery,
        limit: RowLimit,
        timeout: Option<Duration>,
        reply: oneshot::Sender<Result<Option<Row>, DbOpError>>,
    },
    AstExists {
        query: ParsedJsQuery,
        limit: RowLimit,
        timeout: Option<Duration>,
        reply: oneshot::Sender<Result<bool, DbOpError>>,
    },
    SavepointEnter {
        name: String,
        reply: oneshot::Sender<Result<(), DbOpError>>,
    },
    SavepointRelease {
        name: String,
        reply: oneshot::Sender<Result<(), DbOpError>>,
    },
    SavepointRollback {
        name: String,
        reply: oneshot::Sender<Result<(), DbOpError>>,
    },
    Commit {
        reply: oneshot::Sender<Result<(), DbOpError>>,
    },
    Rollback {
        reply: oneshot::Sender<Result<(), DbError>>,
    },
}

/// Resource storing a sender to an active single-connection transaction task.
struct TxHandleResource {
    sender: mpsc::Sender<TxCommand>,
}

impl Resource for TxHandleResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::db::Transaction".into()
    }
}

/// Strict UTF-8 string argument parsed synchronously from V8 before an async op awaits.
struct DbTextInput(Result<String, DbOpError>);

impl<'a> FromV8<'a> for DbTextInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
            return Ok(Self(Err(DbOpError::new(
                DbErrorCode::Sql,
                "expected a string argument",
            ))));
        };
        if string.utf8_length(scope) > MAX_SQL_LEN {
            return Ok(Self(Err(DbOpError::new(
                DbErrorCode::Sql,
                "SQL string argument exceeds 4 MiB limit",
            ))));
        }
        Ok(Self(copy_v8_string(
            scope,
            string,
            DbErrorCode::Sql,
            "string argument is not valid UTF-8",
        )))
    }
}

/// Strict `open()` configuration string or plain object parsed synchronously from V8.
struct DbConfigInput(Result<Zeroizing<String>, DbOpError>);

impl<'a> FromV8<'a> for DbConfigInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        let res = (|| {
            if value.is_string() {
                let string = v8::Local::<v8::String>::try_from(value).map_err(|_| {
                    DbOpError::new(DbErrorCode::Config, "configuration must be a string")
                })?;
                if string.utf8_length(scope) > MAX_CONFIG_JSON_LEN {
                    return Err(DbOpError::new(
                        DbErrorCode::Config,
                        "configuration JSON exceeds 64 KiB limit",
                    ));
                }
                let raw = Zeroizing::new(copy_v8_string(
                    scope,
                    string,
                    DbErrorCode::Config,
                    "configuration must be valid UTF-8",
                )?);
                if looks_like_dsn(&raw) {
                    // DB-13: `string` means JSON here but a DSN in
                    // vael:db/migrate; say so instead of "not valid JSON".
                    return Err(DbOpError::new(
                        DbErrorCode::Config,
                        "DSN strings are not accepted by open(); pass a JSON configuration string or an openSqlite() path, and use vael:db/migrate for DSN targets",
                    ));
                }
                return normalize_config_json(&raw);
            }
            if value.is_object() && !value.is_proxy() && !value.is_array() {
                let mut json = ZeroizeJson(v8_config_to_json(scope, value, 0)?);
                let raw = Zeroizing::new(serde_json::to_string(&json.0).map_err(|_| {
                    DbOpError::new(DbErrorCode::Config, "configuration could not be serialized")
                })?);
                zeroize_json_value(&mut json.0);
                if raw.len() > MAX_CONFIG_JSON_LEN {
                    return Err(DbOpError::new(
                        DbErrorCode::Config,
                        "configuration JSON exceeds 64 KiB limit",
                    ));
                }
                return normalize_config_json(&raw);
            }
            Err(DbOpError::new(
                DbErrorCode::Config,
                "configuration must be a JSON object or string",
            ))
        })();
        Ok(Self(res))
    }
}

/// Parameters parsed synchronously from V8 before an async op awaits.
struct DbParamsInput(Result<Params, DbOpError>);

impl<'a> FromV8<'a> for DbParamsInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_params(scope, value)))
    }
}

/// AST decoded synchronously from V8 before an async op awaits.
struct DbAstInput(Result<ParsedJsAst, DbOpError>);

impl<'a> FromV8<'a> for DbAstInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(decode_ast(scope, value)))
    }
}

/// Flat parameter array decoded synchronously from V8 before an async op awaits.
struct DbValueListInput(Result<Vec<Value>, DbOpError>);

impl<'a> FromV8<'a> for DbValueListInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(decode_value_list(scope, value)))
    }
}

/// Per-query execution options parsed synchronously from V8 before an async op awaits.
/// The boolean is `allow_unused_params` (`unusedParams: "ignore"`, DB-15).
struct DbQueryOptionsInput(Result<(RowLimit, Option<Duration>, bool), DbOpError>);

impl<'a> FromV8<'a> for DbQueryOptionsInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_query_options(scope, value)))
    }
}

/// One compiled-SQL request for [`op_vael_db_compile`]: either a query
/// builder AST plus its flat parameter list, or a raw SQL string plus
/// portable parameters. Custom JS database providers consume the
/// rendered `{ sql, params }` so they inherit the exact native compiler
/// (placeholder numbering, identifier quoting, unused-parameter and
/// arity guards) with zero duplicated SQL compilation in JS.
enum DbCompileRequest {
    Ast {
        provider_dialect: ProviderDialect,
        query: Box<ParsedJsQuery>,
        mode: vaeljs_dbapi::AstFetchMode,
    },
    Raw {
        bind_dialect: vaeljs_dbapi::Dialect,
        sql: String,
        params: Params,
        allow_unused: bool,
    },
}

/// `op_vael_db_compile` argument decoded synchronously from V8.
struct DbCompileInput(Result<DbCompileRequest, DbOpError>);

impl<'a> FromV8<'a> for DbCompileInput {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self((|| {
            let entries = own_plain_entries(
                scope,
                value,
                DbErrorCode::InvalidParam,
                "compile request must be a plain object",
                &mut None,
            )?;
            let mut dialect_name: Option<String> = None;
            let mut kind: Option<String> = None;
            let mut mode_name: Option<String> = None;
            let mut ast_value: Option<v8::Local<'_, v8::Value>> = None;
            let mut params_value: Option<v8::Local<'_, v8::Value>> = None;
            let mut sql_value: Option<v8::Local<'_, v8::Value>> = None;
            let mut allow_unused = false;
            for (key, entry_value) in entries {
                match key.as_str() {
                    "dialect" => {
                        let Ok(text) = v8::Local::<v8::String>::try_from(entry_value) else {
                            return Err(DbOpError::invalid_param(
                                "compile dialect must be a string",
                            ));
                        };
                        dialect_name = Some(copy_v8_string(
                            scope,
                            text,
                            DbErrorCode::InvalidParam,
                            "compile dialect must be valid UTF-8",
                        )?);
                    }
                    "kind" => {
                        let Ok(text) = v8::Local::<v8::String>::try_from(entry_value) else {
                            return Err(DbOpError::invalid_param("compile kind must be a string"));
                        };
                        kind = Some(copy_v8_string(
                            scope,
                            text,
                            DbErrorCode::InvalidParam,
                            "compile kind must be valid UTF-8",
                        )?);
                    }
                    "mode" => {
                        let Ok(text) = v8::Local::<v8::String>::try_from(entry_value) else {
                            return Err(DbOpError::invalid_param("compile mode must be a string"));
                        };
                        mode_name = Some(copy_v8_string(
                            scope,
                            text,
                            DbErrorCode::InvalidParam,
                            "compile mode must be valid UTF-8",
                        )?);
                    }
                    "ast" => ast_value = Some(entry_value),
                    "params" => params_value = Some(entry_value),
                    "sql" => sql_value = Some(entry_value),
                    "allowUnusedParams" => {
                        if !entry_value.is_boolean() {
                            return Err(DbOpError::invalid_param(
                                "compile allowUnusedParams must be a boolean",
                            ));
                        }
                        allow_unused = entry_value.boolean_value(scope);
                    }
                    _ => {
                        return Err(DbOpError::invalid_param(
                            "compile request contains an unknown field",
                        ));
                    }
                }
            }
            let dialect_name = dialect_name
                .ok_or_else(|| DbOpError::invalid_param("compile request requires a dialect"))?;
            let provider_dialect =
                provider_dialect_from_str(&dialect_name).map_err(DbOpError::from)?;
            let mode =
                vaeljs_dbapi::AstFetchMode::from_wire_name(mode_name.as_deref().unwrap_or("query"))
                    .ok_or_else(|| {
                        DbOpError::invalid_param(
                            "compile mode must be query, first, one, or exists",
                        )
                    })?;
            match kind.as_deref() {
                Some("ast") => {
                    let ast_value = ast_value
                        .ok_or_else(|| DbOpError::invalid_param("compile request requires ast"))?;
                    let params_value = params_value.ok_or_else(|| {
                        DbOpError::invalid_param("compile request requires params")
                    })?;
                    Ok(DbCompileRequest::Ast {
                        provider_dialect,
                        query: Box::new(ParsedJsQuery {
                            ast: decode_ast(scope, ast_value)?,
                            params: decode_value_list(scope, params_value)?,
                        }),
                        mode,
                    })
                }
                Some("raw") => {
                    let sql_value = sql_value
                        .ok_or_else(|| DbOpError::invalid_param("compile request requires sql"))?;
                    let Ok(sql_text) = v8::Local::<v8::String>::try_from(sql_value) else {
                        return Err(DbOpError::invalid_param("compile sql must be a string"));
                    };
                    if sql_text.utf8_length(scope) > MAX_SQL_LEN {
                        return Err(DbOpError::new(
                            DbErrorCode::Sql,
                            "SQL string argument exceeds 4 MiB limit",
                        ));
                    }
                    let sql = copy_v8_string(
                        scope,
                        sql_text,
                        DbErrorCode::Sql,
                        "string argument is not valid UTF-8",
                    )?;
                    let params = match params_value {
                        Some(params_value) => parse_params(scope, params_value)?,
                        None => Params::none(),
                    };
                    let bind_dialect = match provider_dialect {
                        ProviderDialect::Sqlite | ProviderDialect::LibSql | ProviderDialect::D1 => {
                            vaeljs_dbapi::Dialect::Sqlite
                        }
                        ProviderDialect::Postgres => vaeljs_dbapi::Dialect::Postgres,
                        ProviderDialect::MySql | ProviderDialect::MariaDb => {
                            vaeljs_dbapi::Dialect::MySql
                        }
                        ProviderDialect::Mssql => vaeljs_dbapi::Dialect::Mssql,
                        _ => {
                            return Err(DbOpError::invalid_param(
                                "compile dialect is not supported",
                            ));
                        }
                    };
                    Ok(DbCompileRequest::Raw {
                        bind_dialect,
                        sql,
                        params,
                        allow_unused,
                    })
                }
                _ => Err(DbOpError::invalid_param("compile kind must be ast or raw")),
            }
        })()))
    }
}

/// Op result converted back to a null-prototype V8 object via [`ToV8`].
enum DbOpOutcome {
    Handle {
        id: ResourceId,
        dialect: &'static str,
        max_connections: u32,
    },
    Unit,
    Bool(bool),
    Execute {
        rows_affected: u64,
    },
    Rows(Vec<Row>),
    Row(Option<Row>),
    RequiredRow(Row),
    Rendered {
        sql: String,
        params: Vec<Value>,
    },
    Err(DbOpError),
}

impl<'a> ToV8<'a> for DbOpOutcome {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let object = response(scope);
        match self {
            Self::Handle {
                id,
                dialect,
                max_connections,
            } => {
                set(scope, object, "ok", v8::Boolean::new(scope, true).into())?;
                set(
                    scope,
                    object,
                    "id",
                    v8::Number::new(scope, f64::from(id)).into(),
                )?;
                set_string(scope, object, "dialect", dialect)?;
                #[allow(clippy::cast_precision_loss)]
                set(
                    scope,
                    object,
                    "maxConnections",
                    v8::Number::new(scope, f64::from(max_connections)).into(),
                )?;
            }
            Self::Unit => {
                set(scope, object, "ok", v8::Boolean::new(scope, true).into())?;
            }
            Self::Bool(b) => {
                set(scope, object, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, object, "value", v8::Boolean::new(scope, b).into())?;
            }
            Self::Execute { rows_affected } => {
                let value = u64_to_v8(scope, rows_affected);
                let result_obj = v8::Object::new(scope);
                set(scope, result_obj, "rowsAffected", value)?;
                set(scope, object, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, object, "value", result_obj.into())?;
            }
            Self::Rows(rows) => {
                let mut js_rows = Vec::with_capacity(rows.len());
                // DB-04: allocate each column-name key once per result set and
                // reuse the V8 string for every row (rows normally share one
                // `Arc<[Arc<str>]>` name set). A row whose names differ falls
                // back to per-row allocation so results are never mis-keyed.
                let mut cached_names: Vec<String> = Vec::new();
                let mut cached_keys: Vec<v8::Local<'a, v8::String>> = Vec::new();
                let mut cache_ready = false;
                for row in &rows {
                    let js_row_opt = if !cache_ready {
                        let mut keys = Vec::with_capacity(row.columns().count());
                        let mut names = Vec::with_capacity(keys.capacity());
                        let mut failed = false;
                        for (name, _) in row.columns() {
                            match v8::String::new(scope, name) {
                                Some(key) => {
                                    keys.push(key);
                                    names.push(String::from(name));
                                }
                                None => {
                                    failed = true;
                                    break;
                                }
                            }
                        }
                        if failed {
                            None
                        } else {
                            cached_names = names;
                            cached_keys = keys;
                            cache_ready = true;
                            row_to_v8_with_keys(scope, row, &cached_keys)
                        }
                    } else if row.columns().count() == cached_names.len()
                        && row
                            .columns()
                            .zip(cached_names.iter())
                            .all(|((name, _), cached)| name == cached.as_str())
                    {
                        row_to_v8_with_keys(scope, row, &cached_keys)
                    } else {
                        row_to_v8(scope, row)
                    };
                    let Some(js_row) = js_row_opt else {
                        set_failure(
                            scope,
                            object,
                            DbOpError::new(
                                DbErrorCode::Database,
                                "database row value could not be converted to JS",
                            ),
                        )?;
                        return Ok(object.into());
                    };
                    js_rows.push(js_row.into());
                }
                let array = v8::Array::new_with_elements(scope, &js_rows);
                set(scope, object, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, object, "value", array.into())?;
            }
            Self::Row(Some(row)) | Self::RequiredRow(row) => {
                let Some(js_row) = row_to_v8(scope, &row) else {
                    set_failure(
                        scope,
                        object,
                        DbOpError::new(
                            DbErrorCode::Database,
                            "database row value could not be converted to JS",
                        ),
                    )?;
                    return Ok(object.into());
                };
                set(scope, object, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, object, "value", js_row.into())?;
            }
            Self::Row(None) => {
                set(scope, object, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, object, "value", v8::null(scope).into())?;
            }
            Self::Rendered { sql, params } => {
                let Some(sql_v8) = v8::String::new(scope, &sql) else {
                    set_failure(
                        scope,
                        object,
                        DbOpError::new(DbErrorCode::Sql, "rendered SQL could not be allocated"),
                    )?;
                    return Ok(object.into());
                };
                let mut js_params = Vec::with_capacity(params.len());
                for param in params {
                    let Some(v) = owned_value_to_v8(scope, param) else {
                        set_failure(
                            scope,
                            object,
                            DbOpError::new(
                                DbErrorCode::Database,
                                "rendered parameter value could not be converted to JS",
                            ),
                        )?;
                        return Ok(object.into());
                    };
                    js_params.push(v);
                }
                let params_arr = v8::Array::new_with_elements(scope, &js_params);
                let rendered_obj = v8::Object::new(scope);
                set(scope, rendered_obj, "sql", sql_v8.into())?;
                set(scope, rendered_obj, "params", params_arr.into())?;
                set(scope, object, "ok", v8::Boolean::new(scope, true).into())?;
                set(scope, object, "value", rendered_obj.into())?;
            }
            Self::Err(error) => {
                set_failure(scope, object, error)?;
            }
        }
        Ok(object.into())
    }
}

pub(crate) fn response<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let prototype = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[])
}

pub(crate) fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) -> Result<(), JsErrorBox> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(JsErrorBox::generic("V8 property key allocation failed"));
    };
    object.create_data_property(scope, key.into(), value);
    Ok(())
}

pub(crate) fn set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: &str,
) -> Result<(), JsErrorBox> {
    let Some(value) = v8::String::new(scope, value) else {
        return Err(JsErrorBox::generic("V8 string allocation failed"));
    };
    set(scope, object, name, value.into())
}

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    error: DbOpError,
) -> Result<(), JsErrorBox> {
    set(scope, object, "ok", v8::Boolean::new(scope, false).into())?;
    set_string(scope, object, "name", "DbError")?;
    set_string(scope, object, "code", error.code.as_str())?;
    set_string(scope, object, "message", error.message)?;
    if let Some(kind) = error.database_kind {
        set_string(scope, object, "databaseKind", kind)?;
    }
    if let Some(reason) = error.reason {
        set_string(scope, object, "reason", reason)?;
    }
    if let Some(constraint_kind) = error.constraint_kind {
        set_string(scope, object, "constraintKind", constraint_kind)?;
    }
    Ok(())
}

pub(crate) fn copy_v8_string(
    scope: &v8::PinScope<'_, '_>,
    string: v8::Local<'_, v8::String>,
    err_code: DbErrorCode,
    err_message: &'static str,
) -> Result<String, DbOpError> {
    let length = string.utf8_length(scope);
    let Some(capacity) = length.checked_add(4) else {
        return Err(DbOpError::new(err_code, err_message));
    };
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| DbOpError::new(err_code, err_message))?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    buffer.truncate(written);
    String::from_utf8(buffer).map_err(|_| DbOpError::new(err_code, err_message))
}

/// Charge `len` payload bytes against the aggregate bind budget
/// BEFORE the payload is copied out of V8 (R14).
pub(crate) fn charge_bind_bytes(bind_bytes: &mut usize, len: usize) -> Result<(), DbOpError> {
    *bind_bytes = bind_bytes
        .checked_add(len)
        .filter(|&n| n <= MAX_BIND_BYTES)
        .ok_or_else(|| {
            DbOpError::invalid_param("aggregate parameter bytes exceed aggregate bind byte limit")
        })?;
    Ok(())
}

/// [`copy_v8_string`] with the aggregate bind budget charged on the
/// exact UTF-8 length BEFORE any Rust `String` copy is allocated.
///
/// R15: oversized strings reject in O(1) BEFORE any flattening,
/// transcoding, or allocation. `string.length()` is an O(1) header
/// read that never flattens, and every UTF-16 code unit yields at
/// least 1 UTF-8 byte (surrogate pair: 2 units -> 4 bytes; lone
/// surrogate: 3 bytes/unit), so `utf16_len > remaining` proves the
/// UTF-8 byte length exceeds the remaining budget. The exact byte
/// length is then measured by walking bounded `[u16; 4096]` stack
/// chunks via `write_v2` — never `utf8_length`, whose C++ entry
/// flattens cons strings (`String::Flatten`/`SlowFlatten`) —
/// aborting as soon as the count exceeds `remaining`; only then is
/// the budget charged and the output `String` allocated.
fn copy_v8_string_counted<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    string: v8::Local<'s, v8::String>,
    err_code: DbErrorCode,
    err_message: &'static str,
    bind_bytes: &mut usize,
) -> Result<String, DbOpError> {
    let over_limit =
        || DbOpError::invalid_param("aggregate parameter bytes exceed aggregate bind byte limit");
    let remaining = MAX_BIND_BYTES.saturating_sub(*bind_bytes);
    let utf16_len = string.length();
    if utf16_len > remaining {
        return Err(over_limit());
    }
    let mut utf8_len = 0usize;
    let mut pending_high = false;
    let mut buffer = [0u16; 4096];
    let mut offset = 0usize;
    while offset < utf16_len {
        let chunk_len = (utf16_len - offset).min(buffer.len());
        string.write_v2(
            &*scope,
            offset as u32,
            &mut buffer[..chunk_len],
            v8::WriteFlags::default(),
        );
        for &unit in &buffer[..chunk_len] {
            if pending_high {
                pending_high = false;
                if (0xDC00..=0xDFFF).contains(&unit) {
                    utf8_len += 4;
                    if utf8_len > remaining {
                        return Err(over_limit());
                    }
                    continue;
                }
                // Lone high surrogate: replacement character (3 bytes).
                utf8_len += 3;
                if utf8_len > remaining {
                    return Err(over_limit());
                }
            }
            if (0xD800..=0xDBFF).contains(&unit) {
                pending_high = true;
            } else if unit < 0x80 {
                utf8_len += 1;
            } else if unit < 0x800 {
                utf8_len += 2;
            } else {
                utf8_len += 3;
            }
            if utf8_len > remaining {
                return Err(over_limit());
            }
        }
        offset += chunk_len;
    }
    if pending_high {
        utf8_len += 3;
        if utf8_len > remaining {
            return Err(over_limit());
        }
    }
    charge_bind_bytes(bind_bytes, utf8_len)?;
    copy_v8_string(scope, string, err_code, err_message)
}

fn read_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    bind_bytes: &mut usize,
) -> Result<Vec<u8>, DbOpError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(DbOpError::invalid_param("parameter must be a Uint8Array"));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(DbOpError::invalid_param(
            "Uint8Array parameter buffer is detached",
        ));
    };
    if buffer.was_detached() {
        return Err(DbOpError::invalid_param(
            "Uint8Array parameter buffer is detached",
        ));
    }
    let length = view.byte_length();
    // R14: charge the aggregate bind budget on the measured byte
    // length BEFORE reserving/copying the payload into `Vec<u8>`.
    charge_bind_bytes(bind_bytes, length)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| DbOpError::invalid_param("Uint8Array parameter allocation failed"))?;
    bytes.resize(length, 0);
    if length <= i32::MAX as usize {
        if view.copy_contents(&mut bytes) != length {
            return Err(DbOpError::invalid_param(
                "Uint8Array parameter buffer is detached or out of bounds",
            ));
        }
    } else {
        // `v8::ArrayBufferView::copy_contents` panics when `dest.len() > i32::MAX`.
        let store = buffer.get_backing_store();
        let offset = view.byte_offset();
        let end = offset.checked_add(length).ok_or_else(|| {
            DbOpError::invalid_param("Uint8Array parameter buffer is detached or out of bounds")
        })?;
        let slice = store.get(offset..end).ok_or_else(|| {
            DbOpError::invalid_param("Uint8Array parameter buffer is detached or out of bounds")
        })?;
        for (dst, src) in bytes.iter_mut().zip(slice.iter()) {
            *dst = src.get();
        }
    }
    Ok(bytes)
}

fn parse_typed_param<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    bind_bytes: &mut usize,
) -> Result<Value, DbOpError> {
    let Some(keys) = object.get_own_property_names(
        scope,
        v8::GetPropertyNamesArgs {
            mode: v8::KeyCollectionMode::OwnOnly,
            property_filter: v8::PropertyFilter::ONLY_ENUMERABLE | v8::PropertyFilter::SKIP_SYMBOLS,
            index_filter: v8::IndexFilter::IncludeIndices,
            key_conversion: v8::KeyConversionMode::ConvertToString,
        },
    ) else {
        return Err(DbOpError::invalid_param(
            "failed to inspect typed parameter keys",
        ));
    };
    let len = keys.length();
    if len > 4 {
        return Err(DbOpError::invalid_param(
            "typed parameter contains unexpected properties",
        ));
    }
    let mut kind_ok = false;
    let mut type_str: Option<String> = None;
    let mut inner_val: Option<v8::Local<'s, v8::Value>> = None;

    for idx in 0..len {
        let Some(k_val) = keys.get_index(scope, idx) else {
            return Err(DbOpError::invalid_param("failed to read typed param key"));
        };
        let Ok(k_str) = v8::Local::<v8::String>::try_from(k_val) else {
            return Err(DbOpError::invalid_param("typed param key must be a string"));
        };
        let name = copy_v8_string(
            scope,
            k_str,
            DbErrorCode::InvalidParam,
            "typed param key must be valid UTF-8",
        )?;
        let prop = descriptor_data_value(scope, object, k_str.into())?;
        match name.as_str() {
            "__vaelDbKind" => {
                let Ok(s) = v8::Local::<v8::String>::try_from(prop) else {
                    return Err(DbOpError::invalid_param("invalid typed parameter marker"));
                };
                let marker = copy_v8_string(
                    scope,
                    s,
                    DbErrorCode::InvalidParam,
                    "invalid typed parameter marker",
                )?;
                if marker != "typed_param" {
                    return Err(DbOpError::invalid_param("invalid typed parameter marker"));
                }
                kind_ok = true;
            }
            "type" => {
                let Ok(s) = v8::Local::<v8::String>::try_from(prop) else {
                    return Err(DbOpError::invalid_param(
                        "typed parameter type must be string",
                    ));
                };
                type_str = Some(copy_v8_string(
                    scope,
                    s,
                    DbErrorCode::InvalidParam,
                    "typed parameter type must be valid UTF-8",
                )?);
            }
            "value" => {
                inner_val = Some(prop);
            }
            _ => {
                return Err(DbOpError::invalid_param(
                    "typed parameter contains an unknown property",
                ));
            }
        }
    }

    if !kind_ok {
        return Err(DbOpError::invalid_param(
            "parameter values must be null, boolean, finite number, i64 bigint, string, Uint8Array, or typed parameter",
        ));
    }
    let ty = type_str.ok_or_else(|| DbOpError::invalid_param("typed parameter requires type"))?;
    let val =
        inner_val.ok_or_else(|| DbOpError::invalid_param("typed parameter requires value"))?;

    match ty.as_str() {
        "uuid" => {
            if val.is_null() {
                return Ok(Value::Null(DbType::Uuid));
            }
            if val.is_string() {
                let s = v8::Local::<v8::String>::try_from(val)
                    .map_err(|_| DbOpError::invalid_param("invalid uuid parameter"))?;
                let text = copy_v8_string_counted(
                    scope,
                    s,
                    DbErrorCode::InvalidParam,
                    "uuid parameter must be valid UTF-8",
                    bind_bytes,
                )?;
                let bytes = wire::parse_uuid_str(&text)
                    .ok_or_else(|| DbOpError::invalid_param("invalid UUID format"))?;
                return Ok(Value::Uuid(bytes));
            }
            if val.is_uint8_array() {
                let bytes = read_uint8_array(scope, val, bind_bytes)?;
                let arr: [u8; 16] = bytes
                    .try_into()
                    .map_err(|_| DbOpError::invalid_param("UUID Uint8Array must be 16 bytes"))?;
                return Ok(Value::Uuid(arr));
            }
            Err(DbOpError::invalid_param(
                "uuid parameter must be null, string, or 16-byte Uint8Array",
            ))
        }
        "date" => {
            if val.is_null() {
                return Ok(Value::Null(DbType::Date));
            }
            if val.is_string() {
                let s = v8::Local::<v8::String>::try_from(val)
                    .map_err(|_| DbOpError::invalid_param("invalid date parameter"))?;
                let text = copy_v8_string_counted(
                    scope,
                    s,
                    DbErrorCode::InvalidParam,
                    "date parameter must be valid UTF-8",
                    bind_bytes,
                )?;
                let days = wire::parse_iso_date(&text)
                    .ok_or_else(|| DbOpError::invalid_param("invalid ISO-8601 date"))?;
                return Ok(Value::Date(days));
            }
            if val.is_date() {
                let date = v8::Local::<v8::Date>::try_from(val)
                    .map_err(|_| DbOpError::invalid_param("invalid Date parameter"))?;
                let ms = date.value_of();
                if !ms.is_finite() || !(-8.64e15..=8.64e15).contains(&ms) {
                    return Err(DbOpError::invalid_param("invalid Date value"));
                }
                let days_i64 = (ms.floor() as i64).div_euclid(86_400_000);
                let days = i32::try_from(days_i64)
                    .ok()
                    .filter(|d| wire::is_valid_unix_days(*d))
                    .ok_or_else(|| DbOpError::invalid_param("date is outside valid range"))?;
                return Ok(Value::Date(days));
            }
            Err(DbOpError::invalid_param(
                "date parameter must be null, YYYY-MM-DD string, or Date",
            ))
        }
        "timestamp" | "timestampTz" => {
            let is_tz = ty == "timestampTz";
            if val.is_null() {
                return Ok(Value::Null(if is_tz {
                    DbType::TimestampTz
                } else {
                    DbType::Timestamp
                }));
            }
            let micros = if val.is_string() {
                let s = v8::Local::<v8::String>::try_from(val)
                    .map_err(|_| DbOpError::invalid_param("invalid timestamp parameter"))?;
                let text = copy_v8_string_counted(
                    scope,
                    s,
                    DbErrorCode::InvalidParam,
                    "timestamp parameter must be valid UTF-8",
                    bind_bytes,
                )?;
                if is_tz {
                    wire::parse_iso_timestamptz(&text)
                } else {
                    wire::parse_iso_timestamp(&text)
                }
                .ok_or_else(|| DbOpError::invalid_param("invalid ISO-8601 timestamp"))?
            } else if val.is_big_int() {
                let bigint = v8::Local::<v8::BigInt>::try_from(val)
                    .map_err(|_| DbOpError::invalid_param("invalid bigint timestamp"))?;
                let (m, lossless) = bigint.i64_value();
                if !lossless || !wire::is_valid_unix_micros(m) {
                    return Err(DbOpError::invalid_param(
                        "timestamp microseconds outside valid range",
                    ));
                }
                m
            } else if val.is_date() {
                let date = v8::Local::<v8::Date>::try_from(val)
                    .map_err(|_| DbOpError::invalid_param("invalid Date timestamp"))?;
                let ms = date.value_of();
                if !ms.is_finite() || !(-8.64e15..=8.64e15).contains(&ms) {
                    return Err(DbOpError::invalid_param("invalid Date timestamp"));
                }
                (ms.trunc() as i64)
                    .checked_mul(1_000)
                    .filter(|m| wire::is_valid_unix_micros(*m))
                    .ok_or_else(|| DbOpError::invalid_param("timestamp outside valid range"))?
            } else {
                return Err(DbOpError::invalid_param(
                    "timestamp parameter must be null, ISO-8601 string, Date, or bigint microseconds",
                ));
            };
            Ok(if is_tz {
                Value::TimestampTz(micros)
            } else {
                Value::Timestamp(micros)
            })
        }
        "decimal" => {
            if val.is_null() {
                return Ok(Value::Null(DbType::Decimal));
            }
            let text = if val.is_string() {
                let s = v8::Local::<v8::String>::try_from(val)
                    .map_err(|_| DbOpError::invalid_param("invalid decimal parameter"))?;
                copy_v8_string_counted(
                    scope,
                    s,
                    DbErrorCode::InvalidParam,
                    "decimal parameter must be valid UTF-8",
                    bind_bytes,
                )?
            } else if val.is_number() {
                let n = val
                    .number_value(scope)
                    .ok_or_else(|| DbOpError::invalid_param("invalid decimal number"))?;
                if !n.is_finite() {
                    return Err(DbOpError::invalid_param("decimal number must be finite"));
                }
                if n == 0.0 {
                    "0".to_owned()
                } else if n.fract() == 0.0
                    && (-MAX_SAFE_INTEGER_F64..=MAX_SAFE_INTEGER_F64).contains(&n)
                {
                    (n as i64).to_string()
                } else {
                    n.to_string()
                }
            } else if val.is_big_int() {
                let bigint = v8::Local::<v8::BigInt>::try_from(val)
                    .map_err(|_| DbOpError::invalid_param("invalid bigint decimal"))?;
                let Some(s) = bigint.to_string(scope) else {
                    return Err(DbOpError::invalid_param(
                        "decimal bigint could not be formatted",
                    ));
                };
                copy_v8_string_counted(
                    scope,
                    s,
                    DbErrorCode::InvalidParam,
                    "decimal bigint must be valid UTF-8",
                    bind_bytes,
                )?
            } else {
                return Err(DbOpError::invalid_param(
                    "decimal parameter must be null, string, finite number, or bigint",
                ));
            };
            if !wire::validate_decimal_str(&text) {
                return Err(DbOpError::invalid_param("invalid base-10 decimal syntax"));
            }
            Ok(Value::Decimal(text))
        }
        "json" => {
            if val.is_null() {
                return Ok(Value::Null(DbType::Json));
            }
            if val.is_string() {
                let s = v8::Local::<v8::String>::try_from(val)
                    .map_err(|_| DbOpError::invalid_param("invalid json parameter"))?;
                let text = copy_v8_string_counted(
                    scope,
                    s,
                    DbErrorCode::InvalidParam,
                    "json parameter must be valid UTF-8",
                    bind_bytes,
                )?;
                if !wire::validate_json_str(&text) {
                    return Err(DbOpError::invalid_param("invalid RFC 8259 JSON payload"));
                }
                return Ok(Value::Json(text));
            }
            Err(DbOpError::invalid_param(
                "json parameter payload must be valid JSON string or null",
            ))
        }
        _ => Err(DbOpError::invalid_param("unknown typed parameter kind")),
    }
}

pub(crate) fn js_value_to_value_cached<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    cached_proto: &mut Option<v8::Local<'s, v8::Value>>,
    bind_bytes: &mut usize,
) -> Result<Value, DbOpError> {
    if value.is_null() {
        return Ok(Value::Null(DbType::Untyped));
    }
    if value.is_boolean() {
        return Ok(Value::Bool(value.boolean_value(scope)));
    }
    if value.is_number() {
        let number = value
            .number_value(scope)
            .ok_or_else(|| DbOpError::invalid_param("numeric parameter could not be read"))?;
        if !number.is_finite() {
            return Err(DbOpError::invalid_param(
                "float parameter must be finite (NaN and Infinity are not supported)",
            ));
        }
        if number.fract() == 0.0 && (-MAX_SAFE_INTEGER_F64..=MAX_SAFE_INTEGER_F64).contains(&number)
        {
            return Ok(Value::I64(number as i64));
        }
        return Ok(Value::F64(number));
    }
    if value.is_big_int() {
        let bigint = v8::Local::<v8::BigInt>::try_from(value)
            .map_err(|_| DbOpError::invalid_param("bigint parameter could not be read"))?;
        let (n, lossless) = bigint.i64_value();
        if !lossless {
            return Err(DbOpError::invalid_param(
                "bigint parameter is outside the signed 64-bit integer range",
            ));
        }
        return Ok(Value::I64(n));
    }
    if value.is_string() {
        let string = v8::Local::<v8::String>::try_from(value)
            .map_err(|_| DbOpError::invalid_param("string parameter could not be read"))?;
        let text = copy_v8_string_counted(
            scope,
            string,
            DbErrorCode::InvalidParam,
            "string parameter must be valid UTF-8",
            bind_bytes,
        )?;
        return Ok(Value::Text(text));
    }
    if value.is_uint8_array() {
        return Ok(Value::Bytes(read_uint8_array(scope, value, bind_bytes)?));
    }
    if value.is_object() && !value.is_proxy() {
        let object = v8::Local::<v8::Object>::try_from(value)
            .map_err(|_| DbOpError::invalid_param("invalid parameter object"))?;
        if is_plain_object_cached(scope, object, value, cached_proto) {
            return parse_typed_param(scope, object, bind_bytes);
        }
    }
    Err(DbOpError::invalid_param(
        "parameter values must be null, boolean, finite number, i64 bigint, string, or Uint8Array",
    ))
}

fn js_value_to_param_cached<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    cached_proto: &mut Option<v8::Local<'s, v8::Value>>,
    bind_bytes: &mut usize,
) -> Result<Param, DbOpError> {
    Ok(Param::from_value(js_value_to_value_cached(
        scope,
        value,
        cached_proto,
        bind_bytes,
    )?))
}

pub(crate) fn is_plain_object_cached<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    value: v8::Local<'s, v8::Value>,
    cached_object_proto: &mut Option<v8::Local<'s, v8::Value>>,
) -> bool {
    if value.is_array()
        || value.is_typed_array()
        || value.is_array_buffer()
        || value.is_array_buffer_view()
        || value.is_date()
        || value.is_map()
        || value.is_set()
        || value.is_reg_exp()
        || value.is_promise()
        || value.is_function()
        || value.is_proxy()
    {
        return false;
    }
    let Some(proto) = object.get_prototype(scope) else {
        return false;
    };
    if proto.is_null() {
        return true;
    }
    let object_proto = match *cached_object_proto {
        Some(cached) => cached,
        None => {
            let plain = v8::Object::new(scope);
            let Some(p) = plain.get_prototype(scope) else {
                return false;
            };
            *cached_object_proto = Some(p);
            p
        }
    };
    proto.strict_equals(object_proto)
}

pub(crate) fn is_plain_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    value: v8::Local<'s, v8::Value>,
) -> bool {
    let mut cached = None;
    is_plain_object_cached(scope, object, value, &mut cached)
}

pub(crate) fn own_plain_entries<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    err_code: DbErrorCode,
    err_msg: &'static str,
    cached_object_proto: &mut Option<v8::Local<'s, v8::Value>>,
) -> Result<Vec<(String, v8::Local<'s, v8::Value>)>, DbOpError> {
    if value.is_proxy() || !value.is_object() {
        return Err(DbOpError::new(err_code, err_msg));
    }
    let obj =
        v8::Local::<v8::Object>::try_from(value).map_err(|_| DbOpError::new(err_code, err_msg))?;
    if !is_plain_object_cached(scope, obj, value, cached_object_proto) {
        return Err(DbOpError::new(err_code, err_msg));
    }
    let Some(keys) = obj.get_own_property_names(
        scope,
        v8::GetPropertyNamesArgs {
            mode: v8::KeyCollectionMode::OwnOnly,
            property_filter: v8::PropertyFilter::ONLY_ENUMERABLE | v8::PropertyFilter::SKIP_SYMBOLS,
            index_filter: v8::IndexFilter::IncludeIndices,
            key_conversion: v8::KeyConversionMode::ConvertToString,
        },
    ) else {
        return Err(DbOpError::new(err_code, err_msg));
    };
    let len = keys.length();
    if len as usize > 1_024 {
        return Err(DbOpError::new(
            err_code,
            "object property count exceeds limit",
        ));
    }
    let mut pairs = Vec::with_capacity(len as usize);
    for idx in 0..len {
        let Some(k_val) = keys.get_index(scope, idx) else {
            return Err(DbOpError::new(err_code, err_msg));
        };
        let Ok(k_str) = v8::Local::<v8::String>::try_from(k_val) else {
            return Err(DbOpError::new(err_code, err_msg));
        };
        let key_name = copy_v8_string(scope, k_str, err_code, err_msg)?;
        let prop_val = descriptor_data_value(scope, obj, k_str.into())?;
        pairs.push((key_name, prop_val));
    }
    Ok(pairs)
}

pub(crate) fn v8_config_to_json<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    value: v8::Local<'a, v8::Value>,
    depth: usize,
) -> Result<serde_json::Value, DbOpError> {
    let mut cached_proto = None;
    v8_config_to_json_inner(scope, value, depth, &mut cached_proto)
}

fn v8_config_to_json_inner<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    value: v8::Local<'a, v8::Value>,
    depth: usize,
    cached_proto: &mut Option<v8::Local<'a, v8::Value>>,
) -> Result<serde_json::Value, DbOpError> {
    if depth > MAX_CONFIG_DEPTH {
        return Err(DbOpError::new(
            DbErrorCode::Config,
            "DbConfig nesting depth exceeded",
        ));
    }
    if value.is_proxy() {
        return Err(DbOpError::new(
            DbErrorCode::Config,
            "DbConfig must not contain proxies",
        ));
    }
    if value.is_null() {
        return Ok(serde_json::Value::Null);
    }
    if value.is_boolean() {
        return Ok(serde_json::Value::Bool(value.boolean_value(scope)));
    }
    if value.is_number() {
        let n = value.number_value(scope).ok_or_else(|| {
            DbOpError::new(DbErrorCode::Config, "DbConfig number could not be read")
        })?;
        if !n.is_finite() {
            return Err(DbOpError::new(
                DbErrorCode::Config,
                "DbConfig number must be finite",
            ));
        }
        if n.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER_F64).contains(&n) {
            return Ok(serde_json::Value::Number(serde_json::Number::from(
                n as u64,
            )));
        }
        let num = serde_json::Number::from_f64(n).ok_or_else(|| {
            DbOpError::new(
                DbErrorCode::Config,
                "DbConfig number is not JSON-representable",
            )
        })?;
        return Ok(serde_json::Value::Number(num));
    }
    if value.is_string() {
        let string = v8::Local::<v8::String>::try_from(value).map_err(|_| {
            DbOpError::new(DbErrorCode::Config, "DbConfig string must be valid UTF-8")
        })?;
        if string.utf8_length(scope) > MAX_CONFIG_JSON_LEN {
            return Err(DbOpError::new(
                DbErrorCode::Config,
                "DbConfig string exceeds maximum length",
            ));
        }
        let s = copy_v8_string(
            scope,
            string,
            DbErrorCode::Config,
            "DbConfig string must be valid UTF-8",
        )?;
        return Ok(serde_json::Value::String(s));
    }
    if value.is_object() {
        let entries = own_plain_entries(
            scope,
            value,
            DbErrorCode::Config,
            "DbConfig must be a plain object",
            cached_proto,
        )?;
        if entries.len() > MAX_CONFIG_KEYS {
            return Err(DbOpError::new(
                DbErrorCode::Config,
                "DbConfig has too many fields",
            ));
        }
        let mut map = serde_json::Map::new();
        for (k, v) in entries {
            if v.is_undefined() {
                continue;
            }
            map.insert(
                k,
                v8_config_to_json_inner(scope, v, depth + 1, cached_proto)?,
            );
        }
        return Ok(serde_json::Value::Object(map));
    }
    Err(DbOpError::new(
        DbErrorCode::Config,
        "DbConfig contains an unsupported value type",
    ))
}

pub(crate) fn descriptor_data_value<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: v8::Local<'s, v8::Name>,
) -> Result<v8::Local<'s, v8::Value>, DbOpError> {
    let Some(descriptor_value) = object.get_own_property_descriptor(scope, key) else {
        return Err(DbOpError::invalid_param(
            "parameter property must be an own data property",
        ));
    };
    let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
        return Err(DbOpError::invalid_param(
            "parameter property must be an own data property",
        ));
    };
    let Some(get_key) = v8::String::new(scope, "get") else {
        return Err(DbOpError::invalid_param(
            "parameter property could not be inspected",
        ));
    };
    let get_key: v8::Local<'s, v8::Name> = get_key.into();
    if descriptor.has_own_property(scope, get_key) != Some(false) {
        return Err(DbOpError::invalid_param(
            "accessor properties are not allowed in parameters",
        ));
    }
    let Some(value_key) = v8::String::new(scope, "value") else {
        return Err(DbOpError::invalid_param(
            "parameter property could not be inspected",
        ));
    };
    let value_key: v8::Local<'s, v8::Name> = value_key.into();
    if descriptor.has_own_property(scope, value_key) != Some(true) {
        return Err(DbOpError::invalid_param(
            "parameter property must be an own data property",
        ));
    }
    descriptor
        .get(scope, value_key.into())
        .ok_or_else(|| DbOpError::invalid_param("failed to read parameter property value"))
}

pub(crate) fn own_array_element<'s>(
    scope: &v8::PinScope<'s, '_>,
    array: v8::Local<'s, v8::Array>,
    index: u32,
) -> Result<v8::Local<'s, v8::Value>, DbOpError> {
    let number = v8::Integer::new_from_unsigned(scope, index);
    let Some(key) = number.to_string(scope) else {
        return Err(DbOpError::invalid_param(
            "failed to format positional parameter index",
        ));
    };
    descriptor_data_value(scope, array.cast::<v8::Object>(), key.into())
}

fn parse_params<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Params, DbOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(Params::none());
    }
    if value.is_proxy() {
        return Err(DbOpError::invalid_param(
            "proxy objects are not allowed as parameters",
        ));
    }
    if value.is_array() {
        let array = v8::Local::<v8::Array>::try_from(value)
            .map_err(|_| DbOpError::invalid_param("positional parameters must be an array"))?;
        let len_u32 = array.length();
        let len = len_u32 as usize;
        if len > MAX_DB_PARAMS {
            return Err(DbOpError::invalid_param(
                "positional parameter count exceeds limit",
            ));
        }
        let mut out = Vec::new();
        out.try_reserve_exact(len)
            .map_err(|_| DbOpError::invalid_param("positional parameter allocation failed"))?;
        let mut cached_proto = None;
        // R14: one aggregate bind-byte budget for the whole bind,
        // charged per payload BEFORE its native copy in the loop below.
        let mut bind_bytes: usize = 0;
        for index in 0..len_u32 {
            let item = own_array_element(scope, array, index)?;
            out.push(js_value_to_param_cached(
                scope,
                item,
                &mut cached_proto,
                &mut bind_bytes,
            )?);
        }
        return Ok(Params::positional(out));
    }
    if value.is_object() {
        let object = v8::Local::<v8::Object>::try_from(value)
            .map_err(|_| DbOpError::invalid_param("named parameters must be a plain object"))?;
        let mut cached_proto = None;
        if !is_plain_object_cached(scope, object, value, &mut cached_proto) {
            return Err(DbOpError::invalid_param(
                "parameters must be undefined, null, an array, or a plain object",
            ));
        }
        let Some(keys) = object.get_own_property_names(
            scope,
            v8::GetPropertyNamesArgs {
                mode: v8::KeyCollectionMode::OwnOnly,
                property_filter: v8::PropertyFilter::ONLY_ENUMERABLE
                    | v8::PropertyFilter::SKIP_SYMBOLS,
                index_filter: v8::IndexFilter::IncludeIndices,
                key_conversion: v8::KeyConversionMode::ConvertToString,
            },
        ) else {
            return Err(DbOpError::invalid_param(
                "failed to enumerate named parameter keys",
            ));
        };
        let len_u32 = keys.length();
        let len = len_u32 as usize;
        if len > MAX_DB_PARAMS {
            return Err(DbOpError::invalid_param(
                "named parameter count exceeds limit",
            ));
        }
        let mut pairs = Vec::new();
        pairs
            .try_reserve_exact(len)
            .map_err(|_| DbOpError::invalid_param("named parameter allocation failed"))?;
        // R14: aggregate bind-byte budget for the whole named bind
        // (see the positional branch above).
        let mut bind_bytes: usize = 0;
        for index in 0..len_u32 {
            let Some(key_val) = keys.get_index(scope, index) else {
                return Err(DbOpError::invalid_param(
                    "failed to read named parameter key",
                ));
            };
            let Ok(key_str) = v8::Local::<v8::String>::try_from(key_val) else {
                return Err(DbOpError::invalid_param(
                    "named parameter key must be a string",
                ));
            };
            let name = copy_v8_string(
                scope,
                key_str,
                DbErrorCode::InvalidParam,
                "named parameter key must be valid UTF-8",
            )?;
            let prop_val = descriptor_data_value(scope, object, key_str.into())?;
            let param =
                js_value_to_param_cached(scope, prop_val, &mut cached_proto, &mut bind_bytes)?;
            pairs.push((name, param));
        }
        return Ok(Params::named(pairs));
    }
    Err(DbOpError::invalid_param(
        "parameters must be undefined, null, an array, or a plain object",
    ))
}

fn read_bounded_option_u64(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    min: u64,
    max: u64,
    err_msg: &'static str,
) -> Result<u64, DbOpError> {
    if !value.is_number() {
        return Err(DbOpError::invalid_param(err_msg));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(DbOpError::invalid_param(err_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || !(0.0..=MAX_SAFE_INTEGER_F64).contains(&num) {
        return Err(DbOpError::invalid_param(err_msg));
    }
    let int_val = num as u64;
    if int_val < min || int_val > max {
        return Err(DbOpError::invalid_param(err_msg));
    }
    Ok(int_val)
}

fn parse_query_options<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<(RowLimit, Option<Duration>, bool), DbOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok((RowLimit::default(), None, false));
    }
    if value.is_proxy() || !value.is_object() {
        return Err(DbOpError::invalid_param(
            "query options must be a plain object",
        ));
    }
    let object = v8::Local::<v8::Object>::try_from(value)
        .map_err(|_| DbOpError::invalid_param("query options must be a plain object"))?;
    if !is_plain_object(scope, object, value) {
        return Err(DbOpError::invalid_param(
            "query options must be a plain object",
        ));
    }
    let Some(keys) = object.get_own_property_names(
        scope,
        v8::GetPropertyNamesArgs {
            mode: v8::KeyCollectionMode::OwnOnly,
            property_filter: v8::PropertyFilter::ONLY_ENUMERABLE | v8::PropertyFilter::SKIP_SYMBOLS,
            index_filter: v8::IndexFilter::IncludeIndices,
            key_conversion: v8::KeyConversionMode::ConvertToString,
        },
    ) else {
        return Err(DbOpError::invalid_param(
            "failed to enumerate query option keys",
        ));
    };

    let mut limit = RowLimit::default();
    let mut timeout: Option<Duration> = None;
    let mut allow_unused_params = false;

    for idx in 0..keys.length() {
        let Some(k_val) = keys.get_index(scope, idx) else {
            return Err(DbOpError::invalid_param("failed to read query option key"));
        };
        let Ok(k_str) = v8::Local::<v8::String>::try_from(k_val) else {
            return Err(DbOpError::invalid_param("query option key must be string"));
        };
        let name = copy_v8_string(
            scope,
            k_str,
            DbErrorCode::InvalidParam,
            "query option key must be valid UTF-8",
        )?;
        let prop = descriptor_data_value(scope, object, k_str.into())?;
        if prop.is_undefined() {
            continue;
        }
        match name.as_str() {
            "maxRows" => {
                let rows = read_bounded_option_u64(
                    scope,
                    prop,
                    1,
                    MAX_QUERY_ROWS as u64,
                    "options.maxRows must be an integer between 1 and 100000",
                )?;
                limit = limit
                    .with_rows(rows as usize)
                    .map_err(|e| DbOpError::from(DbError::from(e)))?;
            }
            "maxBytes" => {
                let bytes = read_bounded_option_u64(
                    scope,
                    prop,
                    1,
                    MAX_QUERY_BYTES as u64,
                    "options.maxBytes must be an integer between 1 and 33554432",
                )?;
                limit = limit
                    .with_bytes(bytes as usize)
                    .map_err(|e| DbOpError::from(DbError::from(e)))?;
            }
            "timeoutMs" => {
                let ms = read_bounded_option_u64(
                    scope,
                    prop,
                    1,
                    MAX_QUERY_TIMEOUT_MS,
                    "options.timeoutMs must be an integer between 1 and 300000",
                )?;
                timeout = Some(Duration::from_millis(ms));
            }
            "unusedParams" => {
                if !prop.is_string() {
                    return Err(DbOpError::invalid_param(
                        "options.unusedParams must be \"error\" or \"ignore\"",
                    ));
                }
                let text = copy_v8_string(
                    scope,
                    v8::Local::<v8::String>::try_from(prop).map_err(|_| {
                        DbOpError::invalid_param(
                            "options.unusedParams must be \"error\" or \"ignore\"",
                        )
                    })?,
                    DbErrorCode::InvalidParam,
                    "options.unusedParams must be \"error\" or \"ignore\"",
                )?;
                allow_unused_params = match text.as_str() {
                    "ignore" => true,
                    "error" => false,
                    _ => {
                        return Err(DbOpError::invalid_param(
                            "options.unusedParams must be \"error\" or \"ignore\"",
                        ));
                    }
                };
            }
            _ => {
                return Err(DbOpError::invalid_param(
                    "query options contain an unknown field",
                ));
            }
        }
    }

    Ok((limit, timeout, allow_unused_params))
}

pub(crate) fn u64_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: u64,
) -> v8::Local<'s, v8::Value> {
    if value <= MAX_SAFE_INTEGER_I64 as u64 {
        v8::Number::new(scope, value as f64).into()
    } else {
        v8::BigInt::new_from_u64(scope, value).into()
    }
}

fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: &[u8],
) -> Option<v8::Local<'s, v8::Uint8Array>> {
    let length = bytes.len();
    if length == 0 {
        let buffer = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buffer, 0, 0);
    }
    let buffer = v8::ArrayBuffer::new(scope, length);
    let store = buffer.get_backing_store();
    for (dst, &src) in store.iter().zip(bytes.iter()) {
        dst.set(src);
    }
    v8::Uint8Array::new(scope, buffer, 0, length)
}

fn owned_bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Option<v8::Local<'s, v8::Uint8Array>> {
    let length = bytes.len();
    if length == 0 {
        let buffer = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buffer, 0, 0);
    }
    let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
    let store = store.make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, length)
}

fn owned_value_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: Value,
) -> Option<v8::Local<'s, v8::Value>> {
    match value {
        Value::Bytes(bytes) => owned_bytes_to_v8(scope, bytes).map(Into::into),
        other => value_to_v8(scope, &other),
    }
}

fn value_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: &Value,
) -> Option<v8::Local<'s, v8::Value>> {
    match value {
        Value::Null(_) => Some(v8::null(scope).into()),
        Value::Bool(b) => Some(v8::Boolean::new(scope, *b).into()),
        Value::I64(n) => {
            if (-MAX_SAFE_INTEGER_I64..=MAX_SAFE_INTEGER_I64).contains(n) {
                Some(v8::Number::new(scope, *n as f64).into())
            } else {
                Some(v8::BigInt::new_from_i64(scope, *n).into())
            }
        }
        Value::F64(n) => Some(v8::Number::new(scope, *n).into()),
        Value::Text(text) => v8::String::new(scope, text).map(Into::into),
        Value::Bytes(bytes) => bytes_to_v8(scope, bytes).map(Into::into),
        Value::Uuid(bytes) => {
            let formatted = vaeljs_dbapi::wire::format_uuid_bytes(bytes);
            v8::String::new(scope, &formatted).map(Into::into)
        }
        Value::Date(days) => {
            let formatted = vaeljs_dbapi::wire::format_unix_date(*days)?;
            v8::String::new(scope, &formatted).map(Into::into)
        }
        Value::Timestamp(micros) => {
            let formatted = vaeljs_dbapi::wire::format_unix_timestamp(*micros)?;
            v8::String::new(scope, &formatted).map(Into::into)
        }
        Value::TimestampTz(micros) => {
            let formatted = vaeljs_dbapi::wire::format_unix_timestamptz(*micros)?;
            v8::String::new(scope, &formatted).map(Into::into)
        }
        Value::Decimal(text) => v8::String::new(scope, text).map(Into::into),
        Value::Json(json) => {
            let json_str = v8::String::new(scope, json)?;
            v8::tc_scope!(let tc, scope);
            let parsed = v8::json::parse(tc, json_str);
            if tc.has_caught() {
                return None;
            }
            parsed
        }
        // `Value` is `#[non_exhaustive]` in neotales-dbapi 0.1; future
        // variants have no JS representation yet.
        _ => None,
    }
}

fn row_to_v8<'s>(scope: &mut v8::PinScope<'s, '_>, row: &Row) -> Option<v8::Local<'s, v8::Object>> {
    let object = v8::Object::new(scope);
    for (name, value) in row.columns() {
        let key = v8::String::new(scope, name)?;
        let js_value = value_to_v8(scope, value)?;
        object.create_data_property(scope, key.into(), js_value);
    }
    Some(object)
}

/// Like [`row_to_v8`] with pre-allocated column-name keys (DB-04). The caller
/// must guarantee `keys` match this row's column names in order and count.
fn row_to_v8_with_keys<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    row: &Row,
    keys: &[v8::Local<'s, v8::String>],
) -> Option<v8::Local<'s, v8::Object>> {
    let object = v8::Object::new(scope);
    for ((_, value), key) in row.columns().zip(keys.iter()) {
        let js_value = value_to_v8(scope, value)?;
        object.create_data_property(scope, (*key).into(), js_value);
    }
    Some(object)
}

/// Guard that recursively zeroizes all JSON string values (including transient
/// passwords or DSNs) when dropped.
pub(crate) struct ZeroizeJson(pub(crate) serde_json::Value);

impl Drop for ZeroizeJson {
    fn drop(&mut self) {
        zeroize_json_value(&mut self.0);
    }
}

/// Recursively zeroizes all string values stored inside a `serde_json::Value`.
pub(crate) fn zeroize_json_value(val: &mut serde_json::Value) {
    match val {
        serde_json::Value::String(s) => s.zeroize(),
        serde_json::Value::Array(arr) => {
            for item in arr {
                zeroize_json_value(item);
            }
        }
        serde_json::Value::Object(map) => {
            for v in map.values_mut() {
                zeroize_json_value(v);
            }
        }
        _ => {}
    }
}

/// Whether a configuration string looks like a DSN (`sqlite:` prefix or any
/// `scheme://` authority) rather than a JSON configuration document.
///
/// Zero-allocation probe: it only inspects the trimmed leading scheme
/// prefix and NEVER deserializes credential-bearing JSON into an
/// unzeroized `serde_json::Value` just to classify the input. A valid
/// JSON configuration always starts with `{` (or another JSON token),
/// never with a DSN scheme prefix, so a JSON document containing `://`
/// inside a field value is still not mistaken for a DSN.
fn looks_like_dsn(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    if trimmed
        .as_bytes()
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"sqlite:"))
    {
        return true;
    }
    for scheme in [
        "postgres://",
        "postgresql://",
        "mysql://",
        "mariadb://",
        "mssql://",
        "sqlserver://",
    ] {
        if trimmed
            .get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
        {
            return true;
        }
    }
    // Generic fallback: a scheme at the very start followed by `://`.
    let Some(sep) = trimmed.find("://") else {
        return false;
    };
    let scheme = &trimmed[..sep];
    !scheme.is_empty()
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// Normalizes SQLite `:memory:` config (`max_connections: 1`) and translates
/// JS camelCase `tlsMode` / `caFile` fields into `vaeljs-dbapi` snake_case.
pub(crate) fn normalize_config_json(raw: &str) -> Result<Zeroizing<String>, DbOpError> {
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw) else {
        return Ok(Zeroizing::new(raw.to_owned()));
    };
    let mut guarded = ZeroizeJson(parsed);
    let serde_json::Value::Object(ref mut map) = guarded.0 else {
        return Ok(Zeroizing::new(raw.to_owned()));
    };
    let driver = map
        .get("driver")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);

    if driver.as_deref() == Some("sqlite")
        && map.get("database").and_then(serde_json::Value::as_str) == Some(":memory:")
        && !map.contains_key("max_connections")
    {
        map.insert("max_connections".to_owned(), serde_json::json!(1));
    }

    if matches!(
        driver.as_deref(),
        Some("postgres" | "mysql" | "mariadb" | "mssql")
    ) {
        if let Some(mut tls_mode_val) = map.remove("tlsMode") {
            if map.contains_key("tls_mode") {
                zeroize_json_value(&mut tls_mode_val);
                return Err(DbOpError::new(
                    DbErrorCode::Config,
                    "tlsMode and tls_mode conflict",
                ));
            }
            let Some(mode_str) = tls_mode_val.as_str() else {
                zeroize_json_value(&mut tls_mode_val);
                return Err(DbOpError::new(
                    DbErrorCode::Config,
                    "tlsMode must be a string",
                ));
            };
            let normalized = match mode_str {
                "verifyFull" => "verify_full",
                "insecure" => "insecure",
                "plaintext" => "plaintext",
                _ => {
                    zeroize_json_value(&mut tls_mode_val);
                    return Err(DbOpError::new(
                        DbErrorCode::Config,
                        "tlsMode must be verifyFull, insecure, or plaintext",
                    ));
                }
            };
            zeroize_json_value(&mut tls_mode_val);
            map.insert(
                "tls_mode".to_owned(),
                serde_json::Value::String(normalized.to_owned()),
            );
        }
        if let Some(mut ca_file_val) = map.remove("caFile") {
            if map.contains_key("ca_file") {
                zeroize_json_value(&mut ca_file_val);
                return Err(DbOpError::new(
                    DbErrorCode::Config,
                    "caFile and ca_file conflict",
                ));
            }
            map.insert("ca_file".to_owned(), ca_file_val);
        }
    }

    Ok(Zeroizing::new(guarded.0.to_string()))
}

pub(crate) fn get_db(state: &Rc<RefCell<OpState>>, rid: ResourceId) -> Result<Arc<Db>, DbOpError> {
    let state = state.borrow();
    let Ok(resource) = state.resource_table.get::<DbHandleResource>(rid) else {
        return Err(DbOpError::closed());
    };
    Ok(Arc::clone(&resource.db))
}

fn get_db_resource(
    state: &Rc<RefCell<OpState>>,
    rid: ResourceId,
) -> Result<DbHandleResource, DbOpError> {
    let state = state.borrow();
    let Ok(resource) = state.resource_table.get::<DbHandleResource>(rid) else {
        return Err(DbOpError::closed());
    };
    Ok((*resource).clone())
}

fn get_tx(
    state: &Rc<RefCell<OpState>>,
    tx_rid: ResourceId,
) -> Result<mpsc::Sender<TxCommand>, DbOpError> {
    let state = state.borrow();
    let Ok(resource) = state.resource_table.get::<TxHandleResource>(tx_rid) else {
        return Err(DbOpError::closed());
    };
    Ok(resource.sender.clone())
}

fn unpack_sql_and_params(
    sql: DbTextInput,
    params: DbParamsInput,
) -> Result<(String, Params), DbOpError> {
    let sql = sql.0?;
    let params = params.0?;
    Ok((sql, params))
}

fn unpack_query_input(
    ast: DbAstInput,
    params: DbValueListInput,
) -> Result<ParsedJsQuery, DbOpError> {
    Ok(ParsedJsQuery {
        ast: ast.0?,
        params: params.0?,
    })
}

async fn send_tx_request<T>(
    sender: mpsc::Sender<TxCommand>,
    make_command: impl FnOnce(oneshot::Sender<Result<T, DbError>>) -> TxCommand,
) -> Result<T, DbOpError> {
    let (reply_tx, reply_rx) = oneshot::channel();
    if sender.send(make_command(reply_tx)).await.is_err() {
        return Err(DbOpError::closed());
    }
    match reply_rx.await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Err(DbOpError::closed()),
    }
}

async fn send_tx_op_request<T>(
    sender: mpsc::Sender<TxCommand>,
    make_command: impl FnOnce(oneshot::Sender<Result<T, DbOpError>>) -> TxCommand,
) -> Result<T, DbOpError> {
    let (reply_tx, reply_rx) = oneshot::channel();
    if sender.send(make_command(reply_tx)).await.is_err() {
        return Err(DbOpError::closed());
    }
    match reply_rx.await {
        Ok(res) => res,
        Err(_) => Err(DbOpError::closed()),
    }
}

pub(crate) fn ensure_tokio_runtime() -> Result<(), DbOpError> {
    if tokio::runtime::Handle::try_current().is_err() {
        return Err(DbOpError::new(
            DbErrorCode::Database,
            "async database operation requires an active Tokio runtime",
        ));
    }
    Ok(())
}

/// Whether a normalized DB config JSON opens a local file database
/// (anything other than `:memory:` or a remote URL database).
fn db_json_is_local_file_database(json: &str) -> bool {
    // Fail closed: anything malformed or ambiguous is treated as a
    // local file database (and therefore denied in checked mode).
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return true;
    };
    let Some(db) = value.get("database").and_then(|v| v.as_str()) else {
        return true;
    };
    if db == ":memory:" {
        return false;
    }
    let driver = value.get("driver").and_then(|v| v.as_str()).unwrap_or("");
    if driver.eq_ignore_ascii_case("sqlite") {
        // `sqlite::memory:` (and the bare `:memory:` handled above) is
        // the only in-memory SQLite spelling.
        return !db.eq_ignore_ascii_case("sqlite::memory:");
    }
    let lower = db.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("sqlite:") {
        return rest != ":memory:" && !rest.starts_with("http");
    }
    if lower.starts_with("file:") {
        return true;
    }
    if db.contains("://") {
        return false;
    }
    !(driver.eq_ignore_ascii_case("postgres")
        || driver.eq_ignore_ascii_case("mysql")
        || driver.eq_ignore_ascii_case("mariadb"))
}

const DB_PERMISSION_DENIED_MESSAGE: &str =
    "Permission denied: vael:db file-backed opens are not mediated in checked mode";

#[op2]
async fn op_vael_db_open(
    state: Rc<RefCell<OpState>>,
    #[scoped] config_json: DbConfigInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let json = match config_json.0 {
        Ok(normalized) => normalized,
        Err(err) => return DbOpOutcome::Err(err),
    };
    {
        let borrowed = state.borrow();
        let fast = borrowed
            .try_borrow::<crate::perm_state::PermissionRuntimeState>()
            .is_some_and(|perm| perm.is_unrestricted_fast_path());
        if !fast && db_json_is_local_file_database(&json) {
            return DbOpOutcome::Err(DbOpError::new(
                DbErrorCode::PermissionDenied,
                DB_PERMISSION_DENIED_MESSAGE,
            ));
        }
    }
    match Db::open_json(&json).await {
        Ok(db) => {
            let dialect = provider_dialect_str(db.provider_dialect());
            let max_connections = db.max_connections();
            let rid = state
                .borrow_mut()
                .resource_table
                .add(DbHandleResource::new(db));
            DbOpOutcome::Handle {
                id: rid,
                dialect,
                max_connections,
            }
        }
        Err(error) => DbOpOutcome::Err(error.into()),
    }
}

#[op2]
async fn op_vael_db_open_sqlite(
    state: Rc<RefCell<OpState>>,
    #[scoped] database: DbTextInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let database = match database.0 {
        Ok(db) => {
            if db.len() > MAX_CONFIG_JSON_LEN {
                return DbOpOutcome::Err(DbOpError::new(
                    DbErrorCode::Config,
                    "database path exceeds maximum length",
                ));
            }
            Zeroizing::new(db)
        }
        Err(mut err) => {
            err.code = DbErrorCode::Config;
            err.message = "database must be valid UTF-8";
            return DbOpOutcome::Err(err);
        }
    };
    {
        let borrowed = state.borrow();
        let fast = borrowed
            .try_borrow::<crate::perm_state::PermissionRuntimeState>()
            .is_some_and(|perm| perm.is_unrestricted_fast_path());
        if !fast && *database != ":memory:" {
            return DbOpOutcome::Err(DbOpError::new(
                DbErrorCode::PermissionDenied,
                DB_PERMISSION_DENIED_MESSAGE,
            ));
        }
    }
    let json = Zeroizing::new(
        if *database == ":memory:" {
            serde_json::json!({
                "driver": "sqlite",
                "database": &*database,
                "max_connections": 1,
            })
        } else {
            serde_json::json!({
                "driver": "sqlite",
                "database": &*database,
            })
        }
        .to_string(),
    );
    match Db::open_json(&json).await {
        Ok(db) => {
            let dialect = provider_dialect_str(db.provider_dialect());
            let max_connections = db.max_connections();
            let rid = state
                .borrow_mut()
                .resource_table
                .add(DbHandleResource::new(db));
            DbOpOutcome::Handle {
                id: rid,
                dialect,
                max_connections,
            }
        }
        Err(error) => DbOpOutcome::Err(error.into()),
    }
}

#[op2]
async fn op_vael_db_execute(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] sql: DbTextInput,
    #[scoped] params: DbParamsInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let (sql, params) = match unpack_sql_and_params(sql, params) {
        Ok(parts) => parts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (_limit, timeout, allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let db = match get_db(&state, rid) {
        Ok(db) => db,
        Err(err) => return DbOpOutcome::Err(err),
    };
    match db
        .execute_with_unused_params(&sql, &params, timeout, allow_unused_params)
        .await
    {
        Ok(rows_affected) => DbOpOutcome::Execute { rows_affected },
        Err(error) => DbOpOutcome::Err(error.into()),
    }
}

#[op2]
async fn op_vael_db_query(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] sql: DbTextInput,
    #[scoped] params: DbParamsInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let (sql, params) = match unpack_sql_and_params(sql, params) {
        Ok(parts) => parts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (limit, timeout, allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let db = match get_db(&state, rid) {
        Ok(db) => db,
        Err(err) => return DbOpOutcome::Err(err),
    };
    match db
        .query_with_unused_params(&sql, &params, limit, timeout, allow_unused_params)
        .await
    {
        Ok(rows) => DbOpOutcome::Rows(rows),
        Err(error) => DbOpOutcome::Err(error.into()),
    }
}

#[op2]
async fn op_vael_db_query_one(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] sql: DbTextInput,
    #[scoped] params: DbParamsInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let (sql, params) = match unpack_sql_and_params(sql, params) {
        Ok(parts) => parts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (limit, timeout, allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let db = match get_db(&state, rid) {
        Ok(db) => db,
        Err(err) => return DbOpOutcome::Err(err),
    };
    match db
        .query_one_with_unused_params(&sql, &params, limit, timeout, allow_unused_params)
        .await
    {
        Ok(row) => DbOpOutcome::Row(row),
        Err(error) => DbOpOutcome::Err(error.into()),
    }
}

#[op2(fast)]
fn op_vael_db_is_proxy(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_proxy()
}

#[op2]
async fn op_vael_db_close(state: Rc<RefCell<OpState>>, #[smi] rid: ResourceId) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let Ok(resource) = state
        .borrow_mut()
        .resource_table
        .take::<DbHandleResource>(rid)
    else {
        return DbOpOutcome::Unit;
    };
    resource.closed.store(true, Ordering::SeqCst);
    if resource.active_txs.load(Ordering::SeqCst) > 0 {
        resource.db.initiate_close();
        return DbOpOutcome::Unit;
    }
    match Rc::try_unwrap(resource) {
        Ok(res) => match Arc::try_unwrap(res.db) {
            Ok(db) => db.close().await,
            Err(db) => db.close_shared().await,
        },
        Err(res) => res.db.close_shared().await,
    }
    DbOpOutcome::Unit
}

/// R13: synchronous (non-Promise) db close fallback. Removes the
/// `DbHandleResource`, marks it closed, and initiates pool shutdown
/// immediately (`initiate_close`), dropping the handle — with ZERO
/// JS Promises created. Used by `db.js` `close()` when the guarded
/// async close cannot be submitted, and by GC finalizers. An active
/// transaction's guard still runs `close_shared` cleanup when it
/// finishes, exactly like the async close path. Returns whether a
/// handle was present and removed.
#[op2(fast)]
fn op_vael_db_close_sync(state: Rc<RefCell<OpState>>, #[smi] rid: ResourceId) -> bool {
    let Ok(resource) = state
        .borrow_mut()
        .resource_table
        .take::<DbHandleResource>(rid)
    else {
        return false;
    };
    resource.closed.store(true, Ordering::SeqCst);
    resource.db.initiate_close();
    true
}

async fn run_tx_task(
    mut tx: vaeljs_dbapi::Transaction<'_>,
    mut receiver: mpsc::Receiver<TxCommand>,
) {
    let mut savepoint_stack: Vec<String> = Vec::new();
    while let Some(command) = receiver.recv().await {
        match command {
            TxCommand::Execute {
                sql,
                params,
                timeout,
                allow_unused,
                reply,
            } => {
                let _ = reply.send(
                    tx.execute_with_unused_params(&sql, &params, timeout, allow_unused)
                        .await,
                );
            }
            TxCommand::Query {
                sql,
                params,
                limit,
                timeout,
                allow_unused,
                reply,
            } => {
                let _ = reply.send(
                    tx.query_with_unused_params(&sql, &params, limit, timeout, allow_unused)
                        .await,
                );
            }
            TxCommand::QueryOne {
                sql,
                params,
                limit,
                timeout,
                allow_unused,
                reply,
            } => {
                let _ = reply.send(
                    tx.query_one_with_unused_params(&sql, &params, limit, timeout, allow_unused)
                        .await,
                );
            }
            TxCommand::AstExecute {
                query,
                timeout,
                reply,
            } => {
                let outcome =
                    match compile_ast(query, tx.provider_dialect()).map_err(DbOpError::from) {
                        Ok(CompiledJsQuery::SqlSegments(segs)) => tx
                            .execute_segments(&segs, timeout)
                            .await
                            .map_err(DbOpError::from),
                        Ok(compiled) => match compiled.as_query() {
                            Some(q) => tx.execute_query(q, timeout).await.map_err(DbOpError::from),
                            None => Err(DbOpError::invalid_param("unsupported AST query")),
                        },
                        Err(err) => Err(err),
                    };
                let _ = reply.send(outcome);
            }
            TxCommand::AstAll {
                query,
                limit,
                timeout,
                reply,
            } => {
                let outcome =
                    match compile_ast(query, tx.provider_dialect()).map_err(DbOpError::from) {
                        Ok(CompiledJsQuery::SqlSegments(segs)) => tx
                            .query_segments(&segs, limit, timeout)
                            .await
                            .map_err(DbOpError::from),
                        Ok(compiled) => match compiled.as_query() {
                            Some(q) => tx
                                .query_ast(q, limit, timeout)
                                .await
                                .map_err(DbOpError::from),
                            None => Err(DbOpError::invalid_param("unsupported AST query")),
                        },
                        Err(err) => Err(err),
                    };
                let _ = reply.send(outcome);
            }
            TxCommand::AstFirst {
                query,
                limit,
                timeout,
                reply,
            } => {
                let outcome =
                    match compile_ast(query, tx.provider_dialect()).map_err(DbOpError::from) {
                        Ok(CompiledJsQuery::SqlSegments(segs)) => tx
                            .query_first_segments(&segs, limit, timeout)
                            .await
                            .map_err(DbOpError::from),
                        Ok(compiled) => match compiled.as_query() {
                            Some(q) => tx
                                .query_first_ast(q, limit, timeout)
                                .await
                                .map_err(DbOpError::from),
                            None => Err(DbOpError::invalid_param("unsupported AST query")),
                        },
                        Err(err) => Err(err),
                    };
                let _ = reply.send(outcome);
            }
            TxCommand::AstStrictOne {
                query,
                limit,
                timeout,
                reply,
            } => {
                let outcome =
                    match compile_ast(query, tx.provider_dialect()).map_err(DbOpError::from) {
                        Ok(CompiledJsQuery::SqlSegments(segs)) => tx
                            .query_strict_one_segments(&segs, limit, timeout)
                            .await
                            .map_err(DbOpError::from),
                        Ok(compiled) => match compiled.as_query() {
                            Some(q) => tx
                                .query_strict_one_ast(q, limit, timeout)
                                .await
                                .map_err(DbOpError::from),
                            None => Err(DbOpError::invalid_param("unsupported AST query")),
                        },
                        Err(err) => Err(err),
                    };
                let _ = reply.send(outcome);
            }
            TxCommand::AstOneCardinality {
                query,
                limit,
                timeout,
                reply,
            } => {
                let outcome =
                    match compile_ast(query, tx.provider_dialect()).map_err(DbOpError::from) {
                        Ok(CompiledJsQuery::SqlSegments(segs)) => tx
                            .query_one_segments(&segs, limit, timeout)
                            .await
                            .map_err(DbOpError::from),
                        Ok(compiled) => match compiled.as_query() {
                            Some(q) => tx
                                .query_one_ast(q, limit, timeout)
                                .await
                                .map_err(DbOpError::from),
                            None => Err(DbOpError::invalid_param("unsupported AST query")),
                        },
                        Err(err) => Err(err),
                    };
                let _ = reply.send(outcome);
            }
            TxCommand::AstExists {
                query,
                limit,
                timeout,
                reply,
            } => {
                let outcome =
                    match compile_ast(query, tx.provider_dialect()).map_err(DbOpError::from) {
                        Ok(CompiledJsQuery::Select(sel)) => tx
                            .exists_ast(&sel, limit, timeout)
                            .await
                            .map_err(DbOpError::from),
                        Ok(_) => Err(DbOpError::invalid_param(
                            "exists() is only supported on SELECT queries",
                        )),
                        Err(err) => Err(err),
                    };
                let _ = reply.send(outcome);
            }
            TxCommand::SavepointEnter { name, reply } => {
                let outcome = if savepoint_stack.len() >= MAX_SAVEPOINT_DEPTH {
                    Err(DbOpError::new(
                        DbErrorCode::Sql,
                        "maximum savepoint nesting depth exceeded",
                    ))
                } else {
                    match Ident::new(&name)
                        .and_then(|ident| savepoint_statements(tx.provider_dialect(), &ident))
                    {
                        Ok(_) => match tx.savepoint(&name).await {
                            Ok(()) => {
                                savepoint_stack.push(name);
                                Ok(())
                            }
                            Err(err) => Err(DbOpError::from(err)),
                        },
                        Err(err) => Err(DbOpError::from(DbError::from(err))),
                    }
                };
                let _ = reply.send(outcome);
            }
            TxCommand::SavepointRelease { name, reply } => {
                // R7: mirror SQLite/DBAPI nested LIFO semantics. A
                // RELEASE of an outer savepoint while inner
                // savepoints are still on the stack (an ancestor
                // abort owns the cleanup) is legal: locate the
                // TOPMOST matching name (case-insensitive, like
                // SQLite) and truncate AT its index, removing it
                // and every inner nested savepoint.
                let idx = savepoint_stack
                    .iter()
                    .rposition(|active| active.eq_ignore_ascii_case(&name));
                let outcome = match idx {
                    None => Err(DbOpError::new(
                        DbErrorCode::Sql,
                        "savepoint release does not match active savepoint",
                    )),
                    Some(idx) => match tx.release_savepoint(&name).await {
                        Ok(()) => {
                            savepoint_stack.truncate(idx);
                            Ok(())
                        }
                        Err(err) if err.database_kind() == Some(ProviderErrorKind::Unsupported) => {
                            savepoint_stack.truncate(idx);
                            Ok(())
                        }
                        Err(err) => {
                            tx.poison();
                            Err(DbOpError::from(err))
                        }
                    },
                };
                let _ = reply.send(outcome);
            }
            TxCommand::SavepointRollback { name, reply } => {
                // R7: ROLLBACK TO <name> locates the topmost
                // matching name (case-insensitive) and truncates at
                // `idx + 1`: <name> itself stays active, every inner
                // nested savepoint is discarded.
                let idx = savepoint_stack
                    .iter()
                    .rposition(|active| active.eq_ignore_ascii_case(&name));
                let outcome = match idx {
                    None => Err(DbOpError::new(
                        DbErrorCode::Sql,
                        "savepoint rollback does not match active savepoint",
                    )),
                    Some(idx) => match tx.rollback_to_savepoint(&name).await {
                        Ok(()) => {
                            savepoint_stack.truncate(idx + 1);
                            Ok(())
                        }
                        Err(err) => {
                            tx.poison();
                            Err(DbOpError::from(err))
                        }
                    },
                };
                let _ = reply.send(outcome);
            }
            TxCommand::Commit { reply } => {
                if !savepoint_stack.is_empty() {
                    // Fail closed: committing with pending savepoints would
                    // race savepoint cleanup/release. The transaction stays
                    // alive so the caller can release the savepoints or
                    // roll back explicitly.
                    let mut err = DbOpError::new(
                        DbErrorCode::Sql,
                        "cannot commit transaction while savepoints are still active",
                    );
                    err.reason = Some("SavepointsPending");
                    let _ = reply.send(Err(err));
                    continue;
                }
                let _ = reply.send(tx.commit().await.map_err(DbOpError::from));
                return;
            }
            TxCommand::Rollback { reply } => {
                let _ = reply.send(tx.rollback().await);
                return;
            }
        }
    }
}

#[op2]
async fn op_vael_db_tx_begin(state: Rc<RefCell<OpState>>, #[smi] rid: ResourceId) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let DbHandleResource {
        db,
        active_txs,
        closed,
    } = match get_db_resource(&state, rid) {
        Ok(res) => res,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let dialect = provider_dialect_str(db.provider_dialect());
    let tx_guard = ActiveTxGuard::new(Arc::clone(&db), active_txs, Arc::clone(&closed));
    let mut conn = match db.connection().await {
        Ok(conn) => conn,
        Err(error) => {
            tx_guard.finish().await;
            return DbOpOutcome::Err(error.into());
        }
    };
    if closed.load(Ordering::SeqCst) || get_db(&state, rid).is_err() {
        drop(conn);
        tx_guard.finish().await;
        return DbOpOutcome::Err(DbOpError::closed());
    }
    let (sender, receiver) = mpsc::channel::<TxCommand>(8);
    let (ready_tx, ready_rx) = oneshot::channel::<Result<(), DbError>>();
    tokio::spawn(async move {
        let guard = tx_guard;
        {
            match conn.begin().await {
                Ok(tx) => {
                    let _ = ready_tx.send(Ok(()));
                    run_tx_task(tx, receiver).await;
                }
                Err(error) => {
                    let _ = ready_tx.send(Err(error));
                }
            }
        }
        drop(conn);
        guard.finish().await;
    });
    match ready_rx.await {
        Ok(Ok(())) => {
            if get_db(&state, rid).is_err() {
                let _ = send_tx_request(sender, |reply| TxCommand::Rollback { reply }).await;
                return DbOpOutcome::Err(DbOpError::closed());
            }
            let tx_rid = state
                .borrow_mut()
                .resource_table
                .add(TxHandleResource { sender });
            DbOpOutcome::Handle {
                id: tx_rid,
                dialect,
                max_connections: 1,
            }
        }
        Ok(Err(error)) => DbOpOutcome::Err(error.into()),
        Err(_) => DbOpOutcome::Err(DbOpError::new(
            DbErrorCode::Database,
            "database transaction task terminated unexpectedly",
        )),
    }
}

#[op2]
async fn op_vael_db_tx_execute(
    state: Rc<RefCell<OpState>>,
    #[smi] tx_rid: ResourceId,
    #[scoped] sql: DbTextInput,
    #[scoped] params: DbParamsInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let (sql, params) = match unpack_sql_and_params(sql, params) {
        Ok(parts) => parts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (_limit, timeout, allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let sender = match get_tx(&state, tx_rid) {
        Ok(sender) => sender,
        Err(err) => return DbOpOutcome::Err(err),
    };
    match send_tx_request(sender, |reply| TxCommand::Execute {
        sql,
        params,
        timeout,
        allow_unused: allow_unused_params,
        reply,
    })
    .await
    {
        Ok(rows_affected) => DbOpOutcome::Execute { rows_affected },
        Err(err) => DbOpOutcome::Err(err),
    }
}

#[op2]
async fn op_vael_db_tx_query(
    state: Rc<RefCell<OpState>>,
    #[smi] tx_rid: ResourceId,
    #[scoped] sql: DbTextInput,
    #[scoped] params: DbParamsInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let (sql, params) = match unpack_sql_and_params(sql, params) {
        Ok(parts) => parts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (limit, timeout, allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let sender = match get_tx(&state, tx_rid) {
        Ok(sender) => sender,
        Err(err) => return DbOpOutcome::Err(err),
    };
    match send_tx_request(sender, |reply| TxCommand::Query {
        sql,
        params,
        limit,
        timeout,
        allow_unused: allow_unused_params,
        reply,
    })
    .await
    {
        Ok(rows) => DbOpOutcome::Rows(rows),
        Err(err) => DbOpOutcome::Err(err),
    }
}

#[op2]
async fn op_vael_db_tx_query_one(
    state: Rc<RefCell<OpState>>,
    #[smi] tx_rid: ResourceId,
    #[scoped] sql: DbTextInput,
    #[scoped] params: DbParamsInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let (sql, params) = match unpack_sql_and_params(sql, params) {
        Ok(parts) => parts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (limit, timeout, allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let sender = match get_tx(&state, tx_rid) {
        Ok(sender) => sender,
        Err(err) => return DbOpOutcome::Err(err),
    };
    match send_tx_request(sender, |reply| TxCommand::QueryOne {
        sql,
        params,
        limit,
        timeout,
        allow_unused: allow_unused_params,
        reply,
    })
    .await
    {
        Ok(row) => DbOpOutcome::Row(row),
        Err(err) => DbOpOutcome::Err(err),
    }
}

#[op2]
async fn op_vael_db_tx_commit(
    state: Rc<RefCell<OpState>>,
    #[smi] tx_rid: ResourceId,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    // Look up (do not take) the handle first: it is removed only when the
    // commit succeeds, or when the actor has exited/closed. A
    // SavepointsPending rejection leaves the actor alive, so the caller
    // still owns a valid handle and can release savepoints or roll back.
    let sender = match get_tx(&state, tx_rid) {
        Ok(sender) => sender,
        Err(err) => return DbOpOutcome::Err(err),
    };
    match send_tx_op_request(sender, |reply| TxCommand::Commit { reply }).await {
        Ok(()) => {
            let _ = state
                .borrow_mut()
                .resource_table
                .take::<TxHandleResource>(tx_rid);
            DbOpOutcome::Unit
        }
        Err(err) => {
            if err.reason != Some("SavepointsPending") {
                let _ = state
                    .borrow_mut()
                    .resource_table
                    .take::<TxHandleResource>(tx_rid);
            }
            DbOpOutcome::Err(err)
        }
    }
}

#[op2]
async fn op_vael_db_tx_rollback(
    state: Rc<RefCell<OpState>>,
    #[smi] tx_rid: ResourceId,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let Ok(resource) = state
        .borrow_mut()
        .resource_table
        .take::<TxHandleResource>(tx_rid)
    else {
        return DbOpOutcome::Unit;
    };
    let _ = send_tx_request(resource.sender.clone(), |reply| TxCommand::Rollback {
        reply,
    })
    .await;
    DbOpOutcome::Unit
}

/// R12: synchronous (non-Promise) tx abort cleanup fallback.
/// Removes the `TxHandleResource` from the resource table,
/// dropping the handle so the native actor's receiver closes and
/// the actor rolls back + releases its connection immediately —
/// with ZERO JS Promise created. Used by `db.js` rollback cleanup
/// paths when the guarded async rollback cannot even be submitted
/// (a locked non-configurable Promise descriptor makes
/// `callNativeOp` fail closed first). Returns whether a handle
/// was present and removed.
#[op2(fast)]
fn op_vael_db_tx_abort_sync(state: Rc<RefCell<OpState>>, #[smi] tx_rid: ResourceId) -> bool {
    state
        .borrow_mut()
        .resource_table
        .take::<TxHandleResource>(tx_rid)
        .is_ok()
}

#[op2]
async fn op_vael_db_tx_savepoint(
    state: Rc<RefCell<OpState>>,
    #[smi] tx_rid: ResourceId,
    #[scoped] action: DbTextInput,
    #[scoped] name: DbTextInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let action = match action.0 {
        Ok(a) => a,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let name = match name.0 {
        Ok(n) => n,
        Err(mut err) => {
            err.code = DbErrorCode::InvalidParam;
            err.message = "savepoint name must be valid UTF-8";
            return DbOpOutcome::Err(err);
        }
    };
    let sender = match get_tx(&state, tx_rid) {
        Ok(sender) => sender,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let res = match action.as_str() {
        "enter" => {
            send_tx_op_request(sender, |reply| TxCommand::SavepointEnter { name, reply }).await
        }
        "release" => {
            send_tx_op_request(sender, |reply| TxCommand::SavepointRelease { name, reply }).await
        }
        "rollback" => {
            send_tx_op_request(sender, |reply| TxCommand::SavepointRollback { name, reply }).await
        }
        _ => Err(DbOpError::invalid_param(
            "savepoint action must be enter, release, or rollback",
        )),
    };
    match res {
        Ok(()) => DbOpOutcome::Unit,
        Err(err) => DbOpOutcome::Err(err),
    }
}

#[op2]
fn op_vael_db_query_to_sql(
    #[scoped] dialect: DbTextInput,
    #[scoped] ast: DbAstInput,
    #[scoped] params: DbValueListInput,
) -> DbOpOutcome {
    let dialect_name = match dialect.0 {
        Ok(d) => d,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let provider_dialect = match provider_dialect_from_str(&dialect_name) {
        Ok(d) => d,
        Err(err) => return DbOpOutcome::Err(err.into()),
    };
    let query = match unpack_query_input(ast, params) {
        Ok(q) => q,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let compiled = match compile_ast(query, provider_dialect) {
        Ok(c) => c,
        Err(err) => return DbOpOutcome::Err(err.into()),
    };
    let (sql, parameters) = match compiled {
        CompiledJsQuery::SqlSegments(segs) => match compile_segments(&segs, provider_dialect) {
            Ok(built) => built.into_parts(),
            Err(err) => return DbOpOutcome::Err(err.into()),
        },
        other => match other.as_query() {
            Some(q) => match q.render(provider_dialect) {
                Ok(built) => built.into_parts(),
                Err(err) => return DbOpOutcome::Err(DbError::from(err).into()),
            },
            None => return DbOpOutcome::Err(DbOpError::invalid_param("unsupported AST query")),
        },
    };
    let values: Vec<vaeljs_dbapi::Value> =
        parameters.into_iter().map(|p| p.value().clone()).collect();
    DbOpOutcome::Rendered {
        sql,
        params: values,
    }
}

/// Shared synchronous SQL compiler for custom JS database providers.
/// Compiles a query-builder AST / `sql` fragment (kind `"ast"`) or a raw
/// portable SQL string (kind `"raw"`, honoring `allowUnusedParams`) for
/// any dialect into dialect SQL plus ordered positional parameters,
/// using exactly the native compiler and safety rules.
#[op2]
fn op_vael_db_compile(#[scoped] input: DbCompileInput) -> DbOpOutcome {
    let request = match input.0 {
        Ok(request) => request,
        Err(err) => return DbOpOutcome::Err(err),
    };
    match request {
        DbCompileRequest::Ast {
            provider_dialect,
            query,
            mode,
        } => {
            let compiled = match compile_ast(*query, provider_dialect) {
                Ok(c) => c,
                Err(err) => return DbOpOutcome::Err(err.into()),
            };
            let (sql, values) = match compiled {
                CompiledJsQuery::SqlSegments(segs) => {
                    // Fragment segments have no AST to clamp/exists-wrap;
                    // the JS custom runner enforces first/one/exists by
                    // row clamping on the rendered SQL.
                    match compile_segments(&segs, provider_dialect) {
                        Ok(built) => {
                            let (sql, parameters) = built.into_parts();
                            let values =
                                parameters.into_iter().map(|p| p.value().clone()).collect();
                            (sql, values)
                        }
                        Err(err) => return DbOpOutcome::Err(err.into()),
                    }
                }
                other => match other.as_query() {
                    Some(q) => {
                        match vaeljs_dbapi::render_ast_query_for_mode(provider_dialect, q, mode) {
                            Ok(pair) => pair,
                            Err(err) => return DbOpOutcome::Err(err.into()),
                        }
                    }
                    None => {
                        return DbOpOutcome::Err(DbOpError::invalid_param("unsupported AST query"));
                    }
                },
            };
            // Re-check the expanded-parameter caps before handing the
            // compiled pair to JS (defense in depth beside the bind-time
            // guard in vaeljs-dbapi).
            if let Err(err) = vaeljs_dbapi::assert_expanded_params_within_caps(&values) {
                return DbOpOutcome::Err(err.into());
            }
            DbOpOutcome::Rendered {
                sql,
                params: values,
            }
        }
        DbCompileRequest::Raw {
            bind_dialect,
            sql,
            params,
            allow_unused,
        } => {
            match vaeljs_dbapi::compile_with_unused_params(
                &sql,
                &params,
                bind_dialect,
                allow_unused,
            ) {
                Ok(compiled) => {
                    let (sql, parameters) = compiled.into_parts();
                    let values: Vec<vaeljs_dbapi::Value> =
                        parameters.into_iter().map(|p| p.value().clone()).collect();
                    if let Err(err) = vaeljs_dbapi::assert_expanded_params_within_caps(&values) {
                        return DbOpOutcome::Err(err.into());
                    }
                    DbOpOutcome::Rendered {
                        sql,
                        params: values,
                    }
                }
                Err(err) => DbOpOutcome::Err(err.into()),
            }
        }
    }
}

#[op2]
async fn op_vael_db_query_execute(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    is_tx: bool,
    #[scoped] ast: DbAstInput,
    #[scoped] params: DbValueListInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let query = match unpack_query_input(ast, params) {
        Ok(q) => q,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (_limit, timeout, _allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    if is_tx {
        let sender = match get_tx(&state, rid) {
            Ok(s) => s,
            Err(err) => return DbOpOutcome::Err(err),
        };
        match send_tx_op_request(sender, |reply| TxCommand::AstExecute {
            query,
            timeout,
            reply,
        })
        .await
        {
            Ok(rows_affected) => DbOpOutcome::Execute { rows_affected },
            Err(err) => DbOpOutcome::Err(err),
        }
    } else {
        let db = match get_db(&state, rid) {
            Ok(db) => db,
            Err(err) => return DbOpOutcome::Err(err),
        };
        let compiled = match compile_ast(query, db.provider_dialect()) {
            Ok(c) => c,
            Err(err) => return DbOpOutcome::Err(err.into()),
        };
        let res = match compiled {
            CompiledJsQuery::SqlSegments(segs) => db
                .execute_segments(&segs, timeout)
                .await
                .map_err(DbOpError::from),
            other => match other.as_query() {
                Some(q) => db.execute_query(q, timeout).await.map_err(DbOpError::from),
                None => Err(DbOpError::invalid_param("unsupported AST query")),
            },
        };
        match res {
            Ok(rows_affected) => DbOpOutcome::Execute { rows_affected },
            Err(err) => DbOpOutcome::Err(err),
        }
    }
}

#[op2]
async fn op_vael_db_query_all(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    is_tx: bool,
    #[scoped] ast: DbAstInput,
    #[scoped] params: DbValueListInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let query = match unpack_query_input(ast, params) {
        Ok(q) => q,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (limit, timeout, _allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    if is_tx {
        let sender = match get_tx(&state, rid) {
            Ok(s) => s,
            Err(err) => return DbOpOutcome::Err(err),
        };
        match send_tx_op_request(sender, |reply| TxCommand::AstAll {
            query,
            limit,
            timeout,
            reply,
        })
        .await
        {
            Ok(rows) => DbOpOutcome::Rows(rows),
            Err(err) => DbOpOutcome::Err(err),
        }
    } else {
        let db = match get_db(&state, rid) {
            Ok(db) => db,
            Err(err) => return DbOpOutcome::Err(err),
        };
        let compiled = match compile_ast(query, db.provider_dialect()) {
            Ok(c) => c,
            Err(err) => return DbOpOutcome::Err(err.into()),
        };
        let res = match compiled {
            CompiledJsQuery::SqlSegments(segs) => db
                .query_segments(&segs, limit, timeout)
                .await
                .map_err(DbOpError::from),
            other => match other.as_query() {
                Some(q) => db
                    .query_ast(q, limit, timeout)
                    .await
                    .map_err(DbOpError::from),
                None => Err(DbOpError::invalid_param("unsupported AST query")),
            },
        };
        match res {
            Ok(rows) => DbOpOutcome::Rows(rows),
            Err(err) => DbOpOutcome::Err(err),
        }
    }
}

#[op2]
async fn op_vael_db_query_first(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    is_tx: bool,
    #[scoped] ast: DbAstInput,
    #[scoped] params: DbValueListInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let query = match unpack_query_input(ast, params) {
        Ok(q) => q,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (limit, timeout, _allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    if is_tx {
        let sender = match get_tx(&state, rid) {
            Ok(s) => s,
            Err(err) => return DbOpOutcome::Err(err),
        };
        match send_tx_op_request(sender, |reply| TxCommand::AstFirst {
            query,
            limit,
            timeout,
            reply,
        })
        .await
        {
            Ok(row) => DbOpOutcome::Row(row),
            Err(err) => DbOpOutcome::Err(err),
        }
    } else {
        let db = match get_db(&state, rid) {
            Ok(db) => db,
            Err(err) => return DbOpOutcome::Err(err),
        };
        let compiled = match compile_ast(query, db.provider_dialect()) {
            Ok(c) => c,
            Err(err) => return DbOpOutcome::Err(err.into()),
        };
        let res = match compiled {
            CompiledJsQuery::SqlSegments(segs) => db
                .query_first_segments(&segs, limit, timeout)
                .await
                .map_err(DbOpError::from),
            other => match other.as_query() {
                Some(q) => db
                    .query_first_ast(q, limit, timeout)
                    .await
                    .map_err(DbOpError::from),
                None => Err(DbOpError::invalid_param("unsupported AST query")),
            },
        };
        match res {
            Ok(row) => DbOpOutcome::Row(row),
            Err(err) => DbOpOutcome::Err(err),
        }
    }
}

#[op2]
async fn op_vael_db_query_strict_one(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    is_tx: bool,
    #[scoped] ast: DbAstInput,
    #[scoped] params: DbValueListInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let query = match unpack_query_input(ast, params) {
        Ok(q) => q,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (limit, timeout, _allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    if is_tx {
        let sender = match get_tx(&state, rid) {
            Ok(s) => s,
            Err(err) => return DbOpOutcome::Err(err),
        };
        match send_tx_op_request(sender, |reply| TxCommand::AstStrictOne {
            query,
            limit,
            timeout,
            reply,
        })
        .await
        {
            Ok(row) => DbOpOutcome::RequiredRow(row),
            Err(err) => DbOpOutcome::Err(err),
        }
    } else {
        let db = match get_db(&state, rid) {
            Ok(db) => db,
            Err(err) => return DbOpOutcome::Err(err),
        };
        let compiled = match compile_ast(query, db.provider_dialect()) {
            Ok(c) => c,
            Err(err) => return DbOpOutcome::Err(err.into()),
        };
        let res = match compiled {
            CompiledJsQuery::SqlSegments(segs) => db
                .query_strict_one_segments(&segs, limit, timeout)
                .await
                .map_err(DbOpError::from),
            other => match other.as_query() {
                Some(q) => db
                    .query_strict_one_ast(q, limit, timeout)
                    .await
                    .map_err(DbOpError::from),
                None => Err(DbOpError::invalid_param("unsupported AST query")),
            },
        };
        match res {
            Ok(row) => DbOpOutcome::RequiredRow(row),
            Err(err) => DbOpOutcome::Err(err),
        }
    }
}

#[op2]
async fn op_vael_db_query_one_cardinality(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    is_tx: bool,
    #[scoped] ast: DbAstInput,
    #[scoped] params: DbValueListInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let query = match unpack_query_input(ast, params) {
        Ok(q) => q,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (limit, timeout, _allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    if is_tx {
        let sender = match get_tx(&state, rid) {
            Ok(s) => s,
            Err(err) => return DbOpOutcome::Err(err),
        };
        match send_tx_op_request(sender, |reply| TxCommand::AstOneCardinality {
            query,
            limit,
            timeout,
            reply,
        })
        .await
        {
            Ok(row) => DbOpOutcome::Row(row),
            Err(err) => DbOpOutcome::Err(err),
        }
    } else {
        let db = match get_db(&state, rid) {
            Ok(db) => db,
            Err(err) => return DbOpOutcome::Err(err),
        };
        let compiled = match compile_ast(query, db.provider_dialect()) {
            Ok(c) => c,
            Err(err) => return DbOpOutcome::Err(err.into()),
        };
        let res = match compiled {
            CompiledJsQuery::SqlSegments(segs) => db
                .query_one_segments(&segs, limit, timeout)
                .await
                .map_err(DbOpError::from),
            other => match other.as_query() {
                Some(q) => db
                    .query_one_ast(q, limit, timeout)
                    .await
                    .map_err(DbOpError::from),
                None => Err(DbOpError::invalid_param("unsupported AST query")),
            },
        };
        match res {
            Ok(row) => DbOpOutcome::Row(row),
            Err(err) => DbOpOutcome::Err(err),
        }
    }
}

#[op2]
async fn op_vael_db_query_exists(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    is_tx: bool,
    #[scoped] ast: DbAstInput,
    #[scoped] params: DbValueListInput,
    #[scoped] options: DbQueryOptionsInput,
) -> DbOpOutcome {
    if let Err(err) = ensure_tokio_runtime() {
        return DbOpOutcome::Err(err);
    }
    let query = match unpack_query_input(ast, params) {
        Ok(q) => q,
        Err(err) => return DbOpOutcome::Err(err),
    };
    let (limit, timeout, _allow_unused_params) = match options.0 {
        Ok(opts) => opts,
        Err(err) => return DbOpOutcome::Err(err),
    };
    if is_tx {
        let sender = match get_tx(&state, rid) {
            Ok(s) => s,
            Err(err) => return DbOpOutcome::Err(err),
        };
        match send_tx_op_request(sender, |reply| TxCommand::AstExists {
            query,
            limit,
            timeout,
            reply,
        })
        .await
        {
            Ok(found) => DbOpOutcome::Bool(found),
            Err(err) => DbOpOutcome::Err(err),
        }
    } else {
        let db = match get_db(&state, rid) {
            Ok(db) => db,
            Err(err) => return DbOpOutcome::Err(err),
        };
        let compiled = match compile_ast(query, db.provider_dialect()) {
            Ok(c) => c,
            Err(err) => return DbOpOutcome::Err(err.into()),
        };
        let res = match compiled {
            CompiledJsQuery::Select(sel) => db
                .exists_ast(&sel, limit, timeout)
                .await
                .map_err(DbOpError::from),
            _ => Err(DbOpError::invalid_param(
                "exists() is only supported on SELECT queries",
            )),
        };
        match res {
            Ok(found) => DbOpOutcome::Bool(found),
            Err(err) => DbOpOutcome::Err(err),
        }
    }
}

deno_core::extension!(
    vaeljs_db,
    ops = [
        op_vael_db_open,
        op_vael_db_open_sqlite,
        op_vael_db_execute,
        op_vael_db_query,
        op_vael_db_query_one,
        op_vael_db_close,
        op_vael_db_close_sync,
        op_vael_db_is_proxy,
        op_vael_db_tx_abort_sync,
        op_vael_db_tx_begin,
        op_vael_db_tx_execute,
        op_vael_db_tx_query,
        op_vael_db_tx_query_one,
        op_vael_db_tx_commit,
        op_vael_db_tx_rollback,
        op_vael_db_tx_savepoint,
        op_vael_db_query_to_sql,
        op_vael_db_compile,
        op_vael_db_query_execute,
        op_vael_db_query_all,
        op_vael_db_query_first,
        op_vael_db_query_strict_one,
        op_vael_db_query_one_cardinality,
        op_vael_db_query_exists,
    ],
    docs =
        "Async SQLite and driver-neutral database ops behind `Vael.getBuiltInModule(\"vael:db\")`."
);
