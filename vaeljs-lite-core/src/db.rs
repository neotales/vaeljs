//! Async SQLite and multi-driver database ops for `vael:db` and
//! `vael:db/migrate` on QuickJS.
//!
//! All strict JSON configuration parsing, portable `@name`/`?` placeholder
//! compilation, connection pooling, transaction management, query AST
//! rendering, and error redaction live in the engine-neutral [`vaeljs_dbapi`]
//! crate, and the JS surface comes from [`vaeljs_builtins::db`]. This module
//! decodes QuickJS values, manages per-runtime database/transaction handles,
//! and dispatches async futures onto [`crate::reactor::HostReactor`]'s Tokio
//! handle (either embedder-provided via `with_tokio_handle` or lazily created).

use std::collections::HashMap;
use std::ffi::CString;
use std::mem::MaybeUninit;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use rquickjs::function::{Opt, This};
use rquickjs::{
    Array, Ctx, Function, Object, Persistent, Promise, Result as QjsResult, TypedArray, Value, qjs,
};
use tokio::sync::{mpsc, oneshot};
use vaeljs_dbapi::ast::{
    AstError, CompiledJsQuery, ParsedJsQuery, compile as compile_ast, provider_dialect_from_str,
};
use vaeljs_dbapi::query::{Ident, savepoint_statements};
use vaeljs_dbapi::{
    ConstraintKind, Db, DbType, Error as DbError, ErrorKind, InvalidArgumentReason, Param, Params,
    ProviderDialect, ProviderErrorKind, Row, RowLimit, Value as DbValue, compile_segments, wire,
};
use zeroize::{Zeroize as _, Zeroizing};

#[path = "db_ast.rs"]
mod ast;
#[path = "db_migrate.rs"]
mod migrate;

use ast::{decode_ast, decode_value_list};

/// Maximum JavaScript safe integer (`2^53 - 1`), used for `i64` <-> `number`/`bigint`.
const MAX_SAFE_INTEGER_I64: i64 = 9_007_199_254_740_991;
pub(crate) const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// Upper bound on positional or named parameters accepted for a single statement.
pub(crate) const MAX_DB_PARAMS: usize = 4_096;

/// Hard ceiling on aggregate bind payload bytes (strings, binary, and
/// typed-parameter payloads) for a single statement decode (R14
/// defense in depth): charged occurrence-inclusively BEFORE each
/// payload is copied from QuickJS into an owned `String`/`Vec<u8>`,
/// so a bind that somehow bypassed the JS-layer preflight still
/// cannot amplify one shared large payload into unbounded native
/// copies.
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
            // DB-02: attach the actionable overflow reason (see vaeljs-core).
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

struct TxHandleResource {
    // Unbounded (R8): every tx op enqueues its `TxCommand`
    // SYNCHRONOUSLY on the JS thread (inside the synchronous
    // `fut_fn` invocation in `spawn_db_op`, before the reply-await
    // task is spawned), so actor receipt order always equals JS
    // submission order. An unbounded queue makes that synchronous
    // send non-blocking and incapable of failing with `Full` while
    // the actor is busy executing an earlier command; the JS
    // scope pump serializes normal tx traffic, so the queue stays
    // short in practice.
    sender: mpsc::UnboundedSender<TxCommand>,
}

/// Per-context table of open database pools, active transactions, and
/// captured QuickJS intrinsics used by `vael:db` and `vael:db/migrate`.
pub(crate) struct DbState {
    next_id: u32,
    dbs: HashMap<u32, DbHandleResource>,
    txs: HashMap<u32, TxHandleResource>,
    object_class_id: qjs::JSClassID,
    object_proto: Option<Persistent<Value<'static>>>,
    date_get_time: Option<Persistent<Function<'static>>>,
}

impl DbState {
    pub(crate) fn new(ctx: &Ctx<'_>) -> QjsResult<Self> {
        let plain = Object::new(ctx.clone())?;
        let object_class_id = unsafe { qjs::JS_GetClassID(plain.as_raw()) };
        let proto_raw = unsafe { qjs::JS_GetPrototype(ctx.as_raw().as_ptr(), plain.as_raw()) };
        if unsafe { qjs::JS_IsException(proto_raw) } {
            return Err(if ctx.has_exception() {
                rquickjs::Error::Exception
            } else {
                rquickjs::Error::Unknown
            });
        }
        let proto_val = unsafe { Value::from_raw(ctx.clone(), proto_raw) };
        let date_ctor: Object<'_> = ctx.globals().get("Date")?;
        let date_proto: Object<'_> = date_ctor.get("prototype")?;
        let get_time: Function<'_> = date_proto.get("getTime")?;
        Ok(Self {
            next_id: 1,
            dbs: HashMap::new(),
            txs: HashMap::new(),
            object_class_id,
            object_proto: Some(Persistent::save(ctx, proto_val)),
            date_get_time: Some(Persistent::save(ctx, get_time)),
        })
    }

    fn alloc_id(&mut self) -> Result<u32, DbOpError> {
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| DbOpError::new(DbErrorCode::Database, "handle ID space exhausted"))?;
        Ok(id)
    }

    fn insert_db(&mut self, db: Db) -> Result<u32, DbOpError> {
        let id = self.alloc_id()?;
        self.dbs.insert(id, DbHandleResource::new(db));
        Ok(id)
    }

    fn insert_tx(&mut self, sender: mpsc::UnboundedSender<TxCommand>) -> Result<u32, DbOpError> {
        let id = self.alloc_id()?;
        self.txs.insert(id, TxHandleResource { sender });
        Ok(id)
    }

    /// Drops all open transactions (rolling them back via actor shutdown),
    /// database handles, and `Persistent` roots while the `Context` is alive.
    pub(crate) fn clear(&mut self) {
        self.txs.clear();
        for (_, res) in self.dbs.drain() {
            res.closed.store(true, Ordering::SeqCst);
            res.db.initiate_close();
        }
        self.object_proto = None;
        self.date_get_time = None;
    }
}

fn get_db(ctx: &Ctx<'_>, id: u32) -> Result<Arc<Db>, DbOpError> {
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or_else(DbOpError::closed)?;
    let db_state = state.db_state.borrow();
    db_state
        .dbs
        .get(&id)
        .map(|r| Arc::clone(&r.db))
        .ok_or_else(DbOpError::closed)
}

fn get_db_resource(ctx: &Ctx<'_>, id: u32) -> Result<DbHandleResource, DbOpError> {
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or_else(DbOpError::closed)?;
    let db_state = state.db_state.borrow();
    db_state.dbs.get(&id).cloned().ok_or_else(DbOpError::closed)
}

fn take_db_resource(ctx: &Ctx<'_>, id: u32) -> Option<DbHandleResource> {
    let state = ctx.userdata::<crate::vael::VaelState>()?;
    let mut db_state = state.db_state.borrow_mut();
    db_state.dbs.remove(&id)
}

fn get_tx(ctx: &Ctx<'_>, tx_id: u32) -> Result<mpsc::UnboundedSender<TxCommand>, DbOpError> {
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or_else(DbOpError::closed)?;
    let db_state = state.db_state.borrow();
    db_state
        .txs
        .get(&tx_id)
        .map(|r| r.sender.clone())
        .ok_or_else(DbOpError::closed)
}

fn take_tx_resource(ctx: &Ctx<'_>, tx_id: u32) -> Option<TxHandleResource> {
    let state = ctx.userdata::<crate::vael::VaelState>()?;
    let mut db_state = state.db_state.borrow_mut();
    db_state.txs.remove(&tx_id)
}

// ---------------------------------------------------------------------------
// QuickJS Value Inspection, Encoding & Outcome Serialization
// ---------------------------------------------------------------------------

struct PropertyEnumGuard {
    raw: *mut qjs::JSContext,
    tab: *mut qjs::JSPropertyEnum,
    len: u32,
}

impl Drop for PropertyEnumGuard {
    fn drop(&mut self) {
        if !self.tab.is_null() {
            unsafe { qjs::JS_FreePropertyEnum(self.raw, self.tab, self.len) };
        }
    }
}

pub(crate) fn null_proto_response<'js>(ctx: &Ctx<'js>) -> QjsResult<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    let rc = unsafe { qjs::JS_SetPrototype(ctx.as_raw().as_ptr(), obj.as_raw(), qjs::JS_NULL) };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(obj)
}

pub(crate) fn set<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    value: Value<'js>,
) -> QjsResult<()> {
    let c_key = CString::new(name).map_err(|_| rquickjs::Error::Unknown)?;
    let raw = ctx.as_raw().as_ptr();
    let rc = unsafe {
        qjs::JS_DefinePropertyValueStr(
            raw,
            object.as_raw(),
            c_key.as_ptr(),
            qjs::JS_DupValue(raw, value.as_raw()),
            qjs::JS_PROP_C_W_E as i32,
        )
    };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(())
}

pub(crate) fn set_string<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    value: &str,
) -> QjsResult<()> {
    let js_str = rquickjs::String::from_str(ctx.clone(), value)?.into_value();
    set(ctx, object, name, js_str)
}

pub(crate) fn resolved_promise<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> QjsResult<Value<'js>> {
    let (promise, resolve, _) = Promise::new(ctx)?;
    let _ = resolve.call::<_, Value<'js>>((value,))?;
    Ok(promise.into_value())
}

/// Charge `len` payload bytes against the aggregate bind budget
/// BEFORE the payload is copied out of QuickJS (R14).
pub(crate) fn charge_bind_bytes(bind_bytes: &mut usize, len: usize) -> Result<(), DbOpError> {
    *bind_bytes = bind_bytes
        .checked_add(len)
        .filter(|&n| n <= MAX_BIND_BYTES)
        .ok_or_else(|| {
            DbOpError::invalid_param("aggregate parameter bytes exceed aggregate bind byte limit")
        })?;
    Ok(())
}

pub(crate) fn read_js_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    err_code: DbErrorCode,
    err_message: &'static str,
) -> Result<String, DbOpError> {
    read_js_string_inner(ctx, value, err_code, err_message, None)
}

/// [`read_js_string`] with the aggregate bind budget charged on the
/// exact byte length BEFORE the owned Rust `String` copy is made.
pub(crate) fn read_js_string_counted<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    err_code: DbErrorCode,
    err_message: &'static str,
    bind_bytes: &mut usize,
) -> Result<String, DbOpError> {
    read_js_string_inner(ctx, value, err_code, err_message, Some(bind_bytes))
}

/// O(1) UTF-16 length of a genuine JS string via its virtual own
/// `length` property (R15): reading it cannot run user JS on a
/// primitive string and never copies or flattens the payload (rope
/// lengths are O(1) header fields in QuickJS) — the same precheck
/// `node_vm::bounded` uses. Returns `None` on exception (cleared);
/// lengths above `i32::MAX` saturate to `usize::MAX` so every
/// caller-visible cap still rejects.
pub(crate) fn js_string_utf16_len<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Option<usize> {
    let raw = ctx.as_raw().as_ptr();
    // SAFETY: `value` is a genuine string (callers check `is_string`
    // first); a primitive string's `length` read runs no user JS.
    let len_raw = unsafe { qjs::JS_GetPropertyStr(raw, value.as_raw(), c"length".as_ptr()) };
    let len_value = unsafe { Value::from_raw(ctx.clone(), len_raw) };
    if len_value.is_exception() {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return None;
    }
    if let Some(len) = len_value.as_int() {
        return usize::try_from(len).ok();
    }
    match len_value.as_float() {
        Some(f) if f.is_finite() && f >= 0.0 => Some(usize::MAX),
        _ => None,
    }
}

fn read_js_string_inner<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    err_code: DbErrorCode,
    err_message: &'static str,
    bind_bytes: Option<&mut usize>,
) -> Result<String, DbOpError> {
    if !value.is_string() {
        return Err(DbOpError::new(err_code, err_message));
    }
    let raw = ctx.as_raw().as_ptr();
    if let Some(bind_bytes) = bind_bytes {
        // R15 counted path: reject oversized strings in O(1) BEFORE
        // `JS_ToCStringLen2` allocates a full UTF-8 C buffer (or any
        // other transcoding). Every UTF-16 code unit yields at
        // least 1 UTF-8 byte, so `utf16_len > remaining` proves the
        // byte length exceeds the remaining aggregate budget.
        let remaining = MAX_BIND_BYTES.saturating_sub(*bind_bytes);
        let over_limit = || {
            DbOpError::invalid_param("aggregate parameter bytes exceed aggregate bind byte limit")
        };
        let Some(utf16_len) = js_string_utf16_len(ctx, value) else {
            return Err(DbOpError::new(err_code, err_message));
        };
        if utf16_len > remaining {
            return Err(over_limit());
        }
        // Measure exact UTF-8 bytes from the UTF-16 units WITHOUT
        // allocating a UTF-8 C string (the transient wide copy is
        // bounded by the O(1) precheck above), charge the budget,
        // and ONLY THEN allocate the owned Rust `String`. Lone
        // surrogates count 3 bytes (replacement encoding), matching
        // `String::from_utf16_lossy` below.
        let mut len16: qjs::size_t = 0;
        let ptr16 = unsafe { qjs::JS_ToCStringLenUTF16(raw, &mut len16, value.as_raw()) };
        if ptr16.is_null() {
            if ctx.has_exception() {
                let _ = ctx.catch();
            }
            return Err(DbOpError::new(err_code, err_message));
        }
        let units = unsafe { std::slice::from_raw_parts(ptr16, len16 as usize) };
        let mut utf8_len = 0usize;
        let mut pending_high = false;
        let mut over = false;
        for &unit in units {
            if pending_high {
                pending_high = false;
                if (0xDC00..=0xDFFF).contains(&unit) {
                    utf8_len += 4;
                    over = utf8_len > remaining;
                    if over {
                        break;
                    }
                    continue;
                }
                utf8_len += 3;
                if utf8_len > remaining {
                    over = true;
                    break;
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
                over = true;
                break;
            }
        }
        if !over && pending_high {
            utf8_len += 3;
            over = utf8_len > remaining;
        }
        if over {
            unsafe { qjs::JS_FreeCStringUTF16(raw, ptr16) };
            return Err(over_limit());
        }
        if let Err(err) = charge_bind_bytes(bind_bytes, utf8_len) {
            unsafe { qjs::JS_FreeCStringUTF16(raw, ptr16) };
            return Err(err);
        }
        let owned = String::from_utf16_lossy(units);
        unsafe { qjs::JS_FreeCStringUTF16(raw, ptr16) };
        return Ok(owned);
    }
    let mut len: qjs::size_t = 0;
    let ptr = unsafe { qjs::JS_ToCStringLen2(raw, &mut len, value.as_raw(), false) };
    if ptr.is_null() {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(DbOpError::new(err_code, err_message));
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let owned = std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| DbOpError::new(err_code, err_message));
    unsafe { qjs::JS_FreeCString(raw, ptr) };
    owned
}

pub(crate) fn js_bigint_to_i64<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<i64, DbOpError> {
    let raw = ctx.as_raw().as_ptr();
    let str_raw = unsafe { qjs::JS_ToString(raw, value.as_raw()) };
    if unsafe { qjs::JS_IsException(str_raw) } {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(DbOpError::invalid_param(
            "bigint parameter could not be read",
        ));
    }
    let str_val = unsafe { Value::from_raw(ctx.clone(), str_raw) };
    let decimal = read_js_string(
        ctx,
        &str_val,
        DbErrorCode::InvalidParam,
        "bigint parameter could not be read",
    )?;
    decimal.parse::<i64>().map_err(|_| {
        DbOpError::invalid_param("bigint parameter is outside the signed 64-bit integer range")
    })
}

pub(crate) fn is_plain_object<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> bool {
    if !value.is_object()
        || value.is_proxy()
        || value.is_array()
        || value.is_function()
        || value.is_error()
        || value.is_promise()
        || unsafe { qjs::JS_IsDate(value.as_raw()) }
    {
        return false;
    }
    let Some(state) = ctx.userdata::<crate::vael::VaelState>() else {
        return false;
    };
    let (expected_class_id, expected_proto) = {
        let db_state = state.db_state.borrow();
        let Some(proto) = db_state
            .object_proto
            .as_ref()
            .and_then(|p| p.clone().restore(ctx).ok())
        else {
            return false;
        };
        (db_state.object_class_id, proto)
    };
    drop(state);

    if unsafe { qjs::JS_GetClassID(value.as_raw()) } != expected_class_id {
        return false;
    }
    let proto_raw = unsafe { qjs::JS_GetPrototype(ctx.as_raw().as_ptr(), value.as_raw()) };
    if unsafe { qjs::JS_IsException(proto_raw) } {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return false;
    }
    let proto = unsafe { Value::from_raw(ctx.clone(), proto_raw) };
    proto.is_null() || proto == expected_proto
}

pub(crate) fn own_data_property_opt<'js>(
    ctx: &Ctx<'js>,
    object: qjs::JSValue,
    name: &str,
) -> Result<Option<Value<'js>>, DbOpError> {
    let raw = ctx.as_raw().as_ptr();
    let Ok(c_name) = CString::new(name) else {
        return Err(DbOpError::invalid_param("invalid AST property name"));
    };
    let atom = unsafe { qjs::JS_NewAtom(raw, c_name.as_ptr()) };
    if atom == qjs::JS_ATOM_NULL {
        return Err(DbOpError::invalid_param(
            "AST property name allocation failed",
        ));
    }
    let res = own_data_property_by_atom(ctx, object, atom, false);
    unsafe { qjs::JS_FreeAtom(raw, atom) };
    match res? {
        Some(v) if !v.is_undefined() => Ok(Some(v)),
        _ => Ok(None),
    }
}

fn own_data_property_by_atom<'js>(
    ctx: &Ctx<'js>,
    object: qjs::JSValue,
    atom: qjs::JSAtom,
    require_present: bool,
) -> Result<Option<Value<'js>>, DbOpError> {
    let raw = ctx.as_raw().as_ptr();
    let mut desc = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
    let found = unsafe { qjs::JS_GetOwnProperty(raw, desc.as_mut_ptr(), object, atom) };
    if found < 0 {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(DbOpError::invalid_param(
            "parameter property must be an own data property",
        ));
    }
    if found == 0 {
        if require_present {
            return Err(DbOpError::invalid_param(
                "parameter property must be an own data property",
            ));
        }
        return Ok(None);
    }
    let desc = unsafe { desc.assume_init() };
    let value = unsafe { Value::from_raw(ctx.clone(), desc.value) };
    let _getter = unsafe { Value::from_raw(ctx.clone(), desc.getter) };
    let _setter = unsafe { Value::from_raw(ctx.clone(), desc.setter) };
    if (desc.flags as u32 & qjs::JS_PROP_GETSET) != 0 {
        return Err(DbOpError::invalid_param(
            "accessor properties are not allowed in parameters",
        ));
    }
    Ok(Some(value))
}

pub(crate) fn own_array_element<'js>(
    ctx: &Ctx<'js>,
    array: &Array<'js>,
    index: u32,
) -> Result<Value<'js>, DbOpError> {
    let raw = ctx.as_raw().as_ptr();
    let atom = unsafe { qjs::JS_NewAtomUInt32(raw, index) };
    if atom == qjs::JS_ATOM_NULL {
        return Err(DbOpError::invalid_param(
            "failed to format positional parameter index",
        ));
    }
    let res = own_data_property_by_atom(ctx, array.as_raw(), atom, true);
    unsafe { qjs::JS_FreeAtom(raw, atom) };
    res.map(|opt| opt.expect("require_present=true guarantees Some"))
}

pub(crate) fn own_enumerable_string_entries<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    err_code: DbErrorCode,
    err_msg: &'static str,
) -> Result<Vec<(String, Value<'js>)>, DbOpError> {
    if !is_plain_object(ctx, value) {
        return Err(DbOpError::new(err_code, err_msg));
    }
    let raw = ctx.as_raw().as_ptr();
    let mut tab: *mut qjs::JSPropertyEnum = std::ptr::null_mut();
    let mut len: u32 = 0;
    let flags = (qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_ENUM_ONLY) as std::ffi::c_int;
    let rc = unsafe { qjs::JS_GetOwnPropertyNames(raw, &mut tab, &mut len, value.as_raw(), flags) };
    let _guard = PropertyEnumGuard { raw, tab, len };
    if rc < 0 {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(DbOpError::new(err_code, err_msg));
    }
    if len as usize > 1_024 {
        return Err(DbOpError::new(
            err_code,
            "object property count exceeds limit",
        ));
    }
    let mut pairs = Vec::with_capacity(len as usize);
    for idx in 0..len {
        let atom = unsafe { (*tab.add(idx as usize)).atom };
        let prop_val = own_data_property_by_atom(ctx, value.as_raw(), atom, true)?
            .expect("enumerated property exists");
        let key_val = unsafe { Value::from_raw(ctx.clone(), qjs::JS_AtomToValue(raw, atom)) };
        let key_name = read_js_string(ctx, &key_val, err_code, err_msg)?;
        pairs.push((key_name, prop_val));
    }
    Ok(pairs)
}

fn read_uint8_array(value: &Value<'_>, bind_bytes: &mut usize) -> Result<Vec<u8>, DbOpError> {
    let Ok(ta) = TypedArray::<u8>::from_value(value.clone()) else {
        return Err(DbOpError::invalid_param("parameter must be a Uint8Array"));
    };
    let slice = unsafe { ta.as_bytes() }
        .ok_or_else(|| DbOpError::invalid_param("Uint8Array parameter buffer is detached"))?;
    // R14: charge the aggregate bind budget on the measured byte
    // length BEFORE copying the payload into `Vec<u8>`.
    charge_bind_bytes(bind_bytes, slice.len())?;
    Ok(slice.to_vec())
}

fn read_date_millis<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<f64, DbOpError> {
    let get_time = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or_else(|| DbOpError::invalid_param("invalid Date parameter"))?;
        let db_state = state.db_state.borrow();
        db_state
            .date_get_time
            .as_ref()
            .ok_or_else(|| DbOpError::invalid_param("invalid Date parameter"))?
            .clone()
            .restore(ctx)
            .map_err(|_| DbOpError::invalid_param("invalid Date parameter"))?
    };
    let ms_val: Value<'_> = get_time
        .call((This(value.clone()),))
        .map_err(|_| DbOpError::invalid_param("invalid Date parameter"))?;
    ms_val
        .as_number()
        .ok_or_else(|| DbOpError::invalid_param("invalid Date value"))
}

pub(crate) fn js_config_to_json<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    depth: usize,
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
    if let Some(b) = value.as_bool() {
        return Ok(serde_json::Value::Bool(b));
    }
    if let Some(i) = value.as_int() {
        return Ok(serde_json::Value::Number(serde_json::Number::from(i)));
    }
    if let Some(n) = value.as_float() {
        if !n.is_finite() {
            return Err(DbOpError::new(
                DbErrorCode::Config,
                "DbConfig number must be finite",
            ));
        }
        if n.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER_F64).contains(&n) {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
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
        let s = read_js_string(
            ctx,
            value,
            DbErrorCode::Config,
            "DbConfig string must be valid UTF-8",
        )?;
        if s.len() > MAX_CONFIG_JSON_LEN {
            return Err(DbOpError::new(
                DbErrorCode::Config,
                "DbConfig string exceeds maximum length",
            ));
        }
        return Ok(serde_json::Value::String(s));
    }
    if value.is_object() {
        let entries = own_enumerable_string_entries(
            ctx,
            value,
            DbErrorCode::Config,
            "DbConfig must be a plain object",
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
            map.insert(k, js_config_to_json(ctx, &v, depth + 1)?);
        }
        return Ok(serde_json::Value::Object(map));
    }
    Err(DbOpError::new(
        DbErrorCode::Config,
        "DbConfig contains an unsupported value type",
    ))
}

fn parse_typed_param<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    bind_bytes: &mut usize,
) -> Result<DbValue, DbOpError> {
    let entries = own_enumerable_string_entries(
        ctx,
        value,
        DbErrorCode::InvalidParam,
        "invalid typed parameter",
    )?;
    if entries.len() > 4 {
        return Err(DbOpError::invalid_param(
            "typed parameter contains unexpected properties",
        ));
    }
    let mut kind_ok = false;
    let mut type_str: Option<String> = None;
    let mut inner_val: Option<Value<'_>> = None;

    for (name, prop) in entries {
        match name.as_str() {
            "__vaelDbKind" => {
                let marker = read_js_string(
                    ctx,
                    &prop,
                    DbErrorCode::InvalidParam,
                    "invalid typed parameter marker",
                )?;
                if marker != "typed_param" {
                    return Err(DbOpError::invalid_param("invalid typed parameter marker"));
                }
                kind_ok = true;
            }
            "type" => {
                type_str = Some(read_js_string(
                    ctx,
                    &prop,
                    DbErrorCode::InvalidParam,
                    "typed parameter type must be string",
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
                return Ok(DbValue::Null(DbType::Uuid));
            }
            if val.is_string() {
                let text = read_js_string_counted(
                    ctx,
                    &val,
                    DbErrorCode::InvalidParam,
                    "uuid parameter must be valid UTF-8",
                    bind_bytes,
                )?;
                let bytes = wire::parse_uuid_str(&text)
                    .ok_or_else(|| DbOpError::invalid_param("invalid UUID format"))?;
                return Ok(DbValue::Uuid(bytes));
            }
            if TypedArray::<u8>::from_value(val.clone()).is_ok() {
                let bytes = read_uint8_array(&val, bind_bytes)?;
                let arr: [u8; 16] = bytes
                    .try_into()
                    .map_err(|_| DbOpError::invalid_param("UUID Uint8Array must be 16 bytes"))?;
                return Ok(DbValue::Uuid(arr));
            }
            Err(DbOpError::invalid_param(
                "uuid parameter must be null, string, or 16-byte Uint8Array",
            ))
        }
        "date" => {
            if val.is_null() {
                return Ok(DbValue::Null(DbType::Date));
            }
            if val.is_string() {
                let text = read_js_string_counted(
                    ctx,
                    &val,
                    DbErrorCode::InvalidParam,
                    "date parameter must be valid UTF-8",
                    bind_bytes,
                )?;
                let days = wire::parse_iso_date(&text)
                    .ok_or_else(|| DbOpError::invalid_param("invalid ISO-8601 date"))?;
                return Ok(DbValue::Date(days));
            }
            if unsafe { qjs::JS_IsDate(val.as_raw()) } {
                let ms = read_date_millis(ctx, &val)?;
                if !ms.is_finite() || !(-8.64e15..=8.64e15).contains(&ms) {
                    return Err(DbOpError::invalid_param("invalid Date value"));
                }
                #[allow(clippy::cast_possible_truncation)]
                let days_i64 = (ms.floor() as i64).div_euclid(86_400_000);
                let days = i32::try_from(days_i64)
                    .ok()
                    .filter(|d| wire::is_valid_unix_days(*d))
                    .ok_or_else(|| DbOpError::invalid_param("date is outside valid range"))?;
                return Ok(DbValue::Date(days));
            }
            Err(DbOpError::invalid_param(
                "date parameter must be null, YYYY-MM-DD string, or Date",
            ))
        }
        "timestamp" | "timestampTz" => {
            let is_tz = ty == "timestampTz";
            if val.is_null() {
                return Ok(DbValue::Null(if is_tz {
                    DbType::TimestampTz
                } else {
                    DbType::Timestamp
                }));
            }
            let micros = if val.is_string() {
                let text = read_js_string_counted(
                    ctx,
                    &val,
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
                let m = js_bigint_to_i64(ctx, &val)?;
                if !wire::is_valid_unix_micros(m) {
                    return Err(DbOpError::invalid_param(
                        "timestamp microseconds outside valid range",
                    ));
                }
                m
            } else if unsafe { qjs::JS_IsDate(val.as_raw()) } {
                let ms = read_date_millis(ctx, &val)?;
                if !ms.is_finite() || !(-8.64e15..=8.64e15).contains(&ms) {
                    return Err(DbOpError::invalid_param("invalid Date timestamp"));
                }
                #[allow(clippy::cast_possible_truncation)]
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
                DbValue::TimestampTz(micros)
            } else {
                DbValue::Timestamp(micros)
            })
        }
        "decimal" => {
            if val.is_null() {
                return Ok(DbValue::Null(DbType::Decimal));
            }
            let text = if val.is_string() {
                read_js_string_counted(
                    ctx,
                    &val,
                    DbErrorCode::InvalidParam,
                    "decimal parameter must be valid UTF-8",
                    bind_bytes,
                )?
            } else if let Some(i) = val.as_int() {
                i.to_string()
            } else if let Some(n) = val.as_float() {
                if !n.is_finite() {
                    return Err(DbOpError::invalid_param("decimal number must be finite"));
                }
                if n == 0.0 {
                    "0".to_owned()
                } else if n.fract() == 0.0
                    && (-MAX_SAFE_INTEGER_F64..=MAX_SAFE_INTEGER_F64).contains(&n)
                {
                    #[allow(clippy::cast_possible_truncation)]
                    (n as i64).to_string()
                } else {
                    n.to_string()
                }
            } else if val.is_big_int() {
                let raw = ctx.as_raw().as_ptr();
                let str_raw = unsafe { qjs::JS_ToString(raw, val.as_raw()) };
                if unsafe { qjs::JS_IsException(str_raw) } {
                    if ctx.has_exception() {
                        let _ = ctx.catch();
                    }
                    return Err(DbOpError::invalid_param(
                        "decimal bigint could not be formatted",
                    ));
                }
                let str_val = unsafe { Value::from_raw(ctx.clone(), str_raw) };
                read_js_string_counted(
                    ctx,
                    &str_val,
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
            Ok(DbValue::Decimal(text))
        }
        "json" => {
            if val.is_null() {
                return Ok(DbValue::Null(DbType::Json));
            }
            if val.is_string() {
                let text = read_js_string_counted(
                    ctx,
                    &val,
                    DbErrorCode::InvalidParam,
                    "json parameter must be valid UTF-8",
                    bind_bytes,
                )?;
                if !wire::validate_json_str(&text) {
                    return Err(DbOpError::invalid_param("invalid RFC 8259 JSON payload"));
                }
                return Ok(DbValue::Json(text));
            }
            Err(DbOpError::invalid_param(
                "json parameter payload must be valid JSON string or null",
            ))
        }
        _ => Err(DbOpError::invalid_param("unknown typed parameter kind")),
    }
}

pub(crate) fn js_value_to_value<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    bind_bytes: &mut usize,
) -> Result<DbValue, DbOpError> {
    if value.is_null() {
        return Ok(DbValue::Null(DbType::Untyped));
    }
    if let Some(b) = value.as_bool() {
        return Ok(DbValue::Bool(b));
    }
    if let Some(i) = value.as_int() {
        return Ok(DbValue::I64(i64::from(i)));
    }
    if let Some(number) = value.as_float() {
        if !number.is_finite() {
            return Err(DbOpError::invalid_param(
                "float parameter must be finite (NaN and Infinity are not supported)",
            ));
        }
        if number.fract() == 0.0 && (-MAX_SAFE_INTEGER_F64..=MAX_SAFE_INTEGER_F64).contains(&number)
        {
            #[allow(clippy::cast_possible_truncation)]
            return Ok(DbValue::I64(number as i64));
        }
        return Ok(DbValue::F64(number));
    }
    if value.is_big_int() {
        return Ok(DbValue::I64(js_bigint_to_i64(ctx, value)?));
    }
    if value.is_string() {
        let text = read_js_string_counted(
            ctx,
            value,
            DbErrorCode::InvalidParam,
            "string parameter must be valid UTF-8",
            bind_bytes,
        )?;
        return Ok(DbValue::Text(text));
    }
    if TypedArray::<u8>::from_value(value.clone()).is_ok() {
        return Ok(DbValue::Bytes(read_uint8_array(value, bind_bytes)?));
    }
    if is_plain_object(ctx, value) {
        return parse_typed_param(ctx, value, bind_bytes);
    }
    Err(DbOpError::invalid_param(
        "parameter values must be null, boolean, finite number, i64 bigint, string, or Uint8Array",
    ))
}

fn parse_params<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Params, DbOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok(Params::none());
    }
    if value.is_proxy() {
        return Err(DbOpError::invalid_param(
            "proxy objects are not allowed as parameters",
        ));
    }
    if value.is_array() {
        let array = value
            .clone()
            .into_array()
            .ok_or_else(|| DbOpError::invalid_param("positional parameters must be an array"))?;
        let len = array.len();
        if len > MAX_DB_PARAMS {
            return Err(DbOpError::invalid_param(
                "positional parameter count exceeds limit",
            ));
        }
        let len_u32 = u32::try_from(len)
            .map_err(|_| DbOpError::invalid_param("positional parameter count exceeds limit"))?;
        let mut out = Vec::new();
        out.try_reserve_exact(len)
            .map_err(|_| DbOpError::invalid_param("positional parameter allocation failed"))?;
        // R14: one aggregate bind-byte budget for the whole bind,
        // charged per payload BEFORE its native copy in the loop below.
        let mut bind_bytes: usize = 0;
        for index in 0..len_u32 {
            let item = own_array_element(ctx, &array, index)?;
            out.push(Param::from_value(js_value_to_value(
                ctx,
                &item,
                &mut bind_bytes,
            )?));
        }
        return Ok(Params::positional(out));
    }
    if is_plain_object(ctx, value) {
        let entries = own_enumerable_string_entries(
            ctx,
            value,
            DbErrorCode::InvalidParam,
            "named parameters must be a plain object",
        )?;
        if entries.len() > MAX_DB_PARAMS {
            return Err(DbOpError::invalid_param(
                "named parameter count exceeds limit",
            ));
        }
        let mut pairs = Vec::with_capacity(entries.len());
        // R14: aggregate bind-byte budget for the whole named bind
        // (see the positional branch above).
        let mut bind_bytes: usize = 0;
        for (name, prop_val) in entries {
            let param = Param::from_value(js_value_to_value(ctx, &prop_val, &mut bind_bytes)?);
            pairs.push((name, param));
        }
        return Ok(Params::named(pairs));
    }
    Err(DbOpError::invalid_param(
        "parameters must be undefined, null, an array, or a plain object",
    ))
}

fn read_bounded_option_u64(
    value: &Value<'_>,
    min: u64,
    max: u64,
    err_msg: &'static str,
) -> Result<u64, DbOpError> {
    let int_val = if let Some(i) = value.as_int() {
        u64::try_from(i).map_err(|_| DbOpError::invalid_param(err_msg))?
    } else if let Some(num) = value.as_float() {
        if !num.is_finite() || num.fract() != 0.0 || !(0.0..=MAX_SAFE_INTEGER_F64).contains(&num) {
            return Err(DbOpError::invalid_param(err_msg));
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            num as u64
        }
    } else {
        return Err(DbOpError::invalid_param(err_msg));
    };
    if int_val < min || int_val > max {
        return Err(DbOpError::invalid_param(err_msg));
    }
    Ok(int_val)
}

fn parse_query_options<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<(RowLimit, Option<Duration>, bool), DbOpError> {
    if value.is_undefined() || value.is_null() {
        return Ok((RowLimit::default(), None, false));
    }
    let entries = own_enumerable_string_entries(
        ctx,
        value,
        DbErrorCode::InvalidParam,
        "query options must be a plain object",
    )?;
    let mut limit = RowLimit::default();
    let mut timeout: Option<Duration> = None;
    let mut allow_unused_params = false;

    for (name, prop) in entries {
        if prop.is_undefined() {
            continue;
        }
        match name.as_str() {
            "maxRows" => {
                let rows = read_bounded_option_u64(
                    &prop,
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
                    &prop,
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
                    &prop,
                    1,
                    MAX_QUERY_TIMEOUT_MS,
                    "options.timeoutMs must be an integer between 1 and 300000",
                )?;
                timeout = Some(Duration::from_millis(ms));
            }
            "unusedParams" => {
                let text = read_js_string(
                    ctx,
                    &prop,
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

pub(crate) fn u64_to_js<'js>(ctx: &Ctx<'js>, value: u64) -> QjsResult<Value<'js>> {
    if value <= MAX_SAFE_INTEGER_I64 as u64 {
        #[allow(clippy::cast_precision_loss)]
        Ok(Value::new_float(ctx.clone(), value as f64))
    } else {
        let raw = unsafe { qjs::JS_NewBigUint64(ctx.as_raw().as_ptr(), value) };
        if unsafe { qjs::JS_IsException(raw) } {
            return Err(rquickjs::Error::Exception);
        }
        Ok(unsafe { Value::from_raw(ctx.clone(), raw) })
    }
}

fn value_to_js<'js>(ctx: &Ctx<'js>, value: &DbValue) -> Option<Value<'js>> {
    match value {
        DbValue::Null(_) => Some(Value::new_null(ctx.clone())),
        DbValue::Bool(b) => Some(Value::new_bool(ctx.clone(), *b)),
        DbValue::I64(n) => {
            if (-MAX_SAFE_INTEGER_I64..=MAX_SAFE_INTEGER_I64).contains(n) {
                #[allow(clippy::cast_precision_loss)]
                Some(Value::new_float(ctx.clone(), *n as f64))
            } else {
                let raw = unsafe { qjs::JS_NewBigInt64(ctx.as_raw().as_ptr(), *n) };
                if unsafe { qjs::JS_IsException(raw) } {
                    if ctx.has_exception() {
                        let _ = ctx.catch();
                    }
                    None
                } else {
                    Some(unsafe { Value::from_raw(ctx.clone(), raw) })
                }
            }
        }
        DbValue::F64(n) => Some(Value::new_float(ctx.clone(), *n)),
        DbValue::Text(text) => rquickjs::String::from_str(ctx.clone(), text)
            .ok()
            .map(|s| s.into_value()),
        DbValue::Bytes(bytes) => TypedArray::<u8>::new_copy(ctx.clone(), bytes.as_slice())
            .ok()
            .map(|ta| ta.into_value()),
        DbValue::Uuid(bytes) => {
            let formatted = wire::format_uuid_bytes(bytes);
            rquickjs::String::from_str(ctx.clone(), &formatted)
                .ok()
                .map(|s| s.into_value())
        }
        DbValue::Date(days) => {
            let formatted = wire::format_unix_date(*days)?;
            rquickjs::String::from_str(ctx.clone(), &formatted)
                .ok()
                .map(|s| s.into_value())
        }
        DbValue::Timestamp(micros) => {
            let formatted = wire::format_unix_timestamp(*micros)?;
            rquickjs::String::from_str(ctx.clone(), &formatted)
                .ok()
                .map(|s| s.into_value())
        }
        DbValue::TimestampTz(micros) => {
            let formatted = wire::format_unix_timestamptz(*micros)?;
            rquickjs::String::from_str(ctx.clone(), &formatted)
                .ok()
                .map(|s| s.into_value())
        }
        DbValue::Decimal(text) => rquickjs::String::from_str(ctx.clone(), text)
            .ok()
            .map(|s| s.into_value()),
        DbValue::Json(json) => ctx.json_parse(json.as_str()).ok(),
        // `Value` is `#[non_exhaustive]` in neotales-dbapi 0.1.
        _ => None,
    }
}

fn row_to_js<'js>(ctx: &Ctx<'js>, row: &Row) -> Option<Object<'js>> {
    let obj = Object::new(ctx.clone()).ok()?;
    for (name, value) in row.columns() {
        let js_value = value_to_js(ctx, value)?;
        set(ctx, &obj, name, js_value).ok()?;
    }
    Some(obj)
}

/// Per-result-set cache of QuickJS column-name atoms (DB-04): each atom is
/// created once from the first row, reused for every following row, and
/// freed exactly once when the cache drops.
struct AtomCache<'js> {
    ctx: Ctx<'js>,
    atoms: Vec<qjs::JSAtom>,
    names: Vec<String>,
}

impl<'js> AtomCache<'js> {
    fn new(ctx: &Ctx<'js>, row: &Row) -> Option<Self> {
        let raw = ctx.as_raw().as_ptr();
        let mut atoms = Vec::new();
        let mut names = Vec::new();
        for (name, _) in row.columns() {
            let name_str: &str = name;
            let atom =
                unsafe { qjs::JS_NewAtomLen(raw, name_str.as_ptr().cast(), name_str.len() as _) };
            if atom == qjs::JS_ATOM_NULL {
                for created in &atoms {
                    unsafe { qjs::JS_FreeAtom(raw, *created) };
                }
                return None;
            }
            atoms.push(atom);
            names.push(name_str.to_owned());
        }
        Some(Self {
            ctx: ctx.clone(),
            atoms,
            names,
        })
    }

    fn matches(&self, row: &Row) -> bool {
        row.columns().count() == self.names.len()
            && row
                .columns()
                .zip(self.names.iter())
                .all(|((name, _), cached)| name == cached.as_str())
    }
}

impl Drop for AtomCache<'_> {
    fn drop(&mut self) {
        let raw = self.ctx.as_raw().as_ptr();
        for atom in &self.atoms {
            unsafe { qjs::JS_FreeAtom(raw, *atom) };
        }
    }
}

/// Defines an own indexed element on `array` via
/// `JS_DefinePropertyValueUint32` (mirrors the `set_with_atom` idiom
/// below and `crate::native::define_own_index`): indexed
/// `Array.prototype` setters are never invoked, and QuickJS updates
/// the array `length` for an index at/past the current length.
///
/// Ownership: `JS_DupValue` creates the extra reference that
/// `JS_DefinePropertyValueUint32` takes ownership of; the caller's
/// `value` is dropped normally afterwards, so there is no leak and no
/// double-free.
fn set_array_index<'js>(
    ctx: &Ctx<'js>,
    array: &Array<'js>,
    idx: usize,
    value: Value<'js>,
) -> QjsResult<()> {
    let index = u32::try_from(idx).map_err(|_| rquickjs::Error::Unknown)?;
    let raw = ctx.as_raw().as_ptr();
    let rc = unsafe {
        qjs::JS_DefinePropertyValueUint32(
            raw,
            array.as_raw(),
            index,
            qjs::JS_DupValue(raw, value.as_raw()),
            qjs::JS_PROP_C_W_E as i32,
        )
    };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(())
}

fn set_with_atom<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    atom: qjs::JSAtom,
    value: Value<'js>,
) -> QjsResult<()> {
    let raw = ctx.as_raw().as_ptr();
    let rc = unsafe {
        qjs::JS_DefinePropertyValue(
            raw,
            object.as_raw(),
            atom,
            qjs::JS_DupValue(raw, value.as_raw()),
            qjs::JS_PROP_C_W_E as i32,
        )
    };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(())
}

fn row_to_js_with_atoms<'js>(
    ctx: &Ctx<'js>,
    row: &Row,
    atoms: &[qjs::JSAtom],
) -> Option<Object<'js>> {
    let obj = Object::new(ctx.clone()).ok()?;
    for ((_, value), atom) in row.columns().zip(atoms.iter()) {
        let js_value = value_to_js(ctx, value)?;
        set_with_atom(ctx, &obj, *atom, js_value).ok()?;
    }
    Some(obj)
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

enum DbOpOutcome {
    Handle {
        id: u32,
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
        params: Vec<DbValue>,
    },
    Err(DbOpError),
}

fn set_failure<'js>(ctx: &Ctx<'js>, object: &Object<'js>, error: DbOpError) -> QjsResult<()> {
    set(ctx, object, "ok", Value::new_bool(ctx.clone(), false))?;
    set_string(ctx, object, "name", "DbError")?;
    set_string(ctx, object, "code", error.code.as_str())?;
    set_string(ctx, object, "message", error.message)?;
    if let Some(kind) = error.database_kind {
        set_string(ctx, object, "databaseKind", kind)?;
    }
    if let Some(reason) = error.reason {
        set_string(ctx, object, "reason", reason)?;
    }
    if let Some(constraint_kind) = error.constraint_kind {
        set_string(ctx, object, "constraintKind", constraint_kind)?;
    }
    Ok(())
}

impl DbOpOutcome {
    fn into_js_value<'js>(self, ctx: &Ctx<'js>) -> QjsResult<Value<'js>> {
        let object = null_proto_response(ctx)?;
        match self {
            Self::Handle {
                id,
                dialect,
                max_connections,
            } => {
                set(ctx, &object, "ok", Value::new_bool(ctx.clone(), true))?;
                set(
                    ctx,
                    &object,
                    "id",
                    Value::new_float(ctx.clone(), f64::from(id)),
                )?;
                set_string(ctx, &object, "dialect", dialect)?;
                #[allow(clippy::cast_precision_loss)]
                set(
                    ctx,
                    &object,
                    "maxConnections",
                    Value::new_float(ctx.clone(), f64::from(max_connections)),
                )?;
            }
            Self::Unit => {
                set(ctx, &object, "ok", Value::new_bool(ctx.clone(), true))?;
            }
            Self::Bool(b) => {
                set(ctx, &object, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &object, "value", Value::new_bool(ctx.clone(), b))?;
            }
            Self::Execute { rows_affected } => {
                let value = u64_to_js(ctx, rows_affected)?;
                let result_obj = Object::new(ctx.clone())?;
                set(ctx, &result_obj, "rowsAffected", value)?;
                set(ctx, &object, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &object, "value", result_obj.into_value())?;
            }
            Self::Rows(rows) => {
                let array = Array::new(ctx.clone())?;
                // DB-04: reuse one atom per column name for the whole result
                // set; a row with different names falls back to row_to_js.
                let mut atom_cache: Option<AtomCache<'js>> = None;
                for (idx, row) in rows.iter().enumerate() {
                    if atom_cache.is_none() {
                        atom_cache = AtomCache::new(ctx, row);
                    }
                    let js_row_opt = match &atom_cache {
                        Some(cache) if cache.matches(row) => {
                            row_to_js_with_atoms(ctx, row, &cache.atoms)
                        }
                        _ => row_to_js(ctx, row),
                    };
                    let Some(js_row) = js_row_opt else {
                        set_failure(
                            ctx,
                            &object,
                            DbOpError::new(
                                DbErrorCode::Database,
                                "database row value could not be converted to JS",
                            ),
                        )?;
                        return Ok(object.into_value());
                    };
                    set_array_index(ctx, &array, idx, js_row.into_value())?;
                }
                set(ctx, &object, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &object, "value", array.into_value())?;
            }
            Self::Row(Some(row)) | Self::RequiredRow(row) => {
                let Some(js_row) = row_to_js(ctx, &row) else {
                    set_failure(
                        ctx,
                        &object,
                        DbOpError::new(
                            DbErrorCode::Database,
                            "database row value could not be converted to JS",
                        ),
                    )?;
                    return Ok(object.into_value());
                };
                set(ctx, &object, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &object, "value", js_row.into_value())?;
            }
            Self::Row(None) => {
                set(ctx, &object, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &object, "value", Value::new_null(ctx.clone()))?;
            }
            Self::Rendered { sql, params } => {
                let params_arr = Array::new(ctx.clone())?;
                for (idx, param) in params.iter().enumerate() {
                    let Some(v) = value_to_js(ctx, param) else {
                        set_failure(
                            ctx,
                            &object,
                            DbOpError::new(
                                DbErrorCode::Database,
                                "rendered parameter value could not be converted to JS",
                            ),
                        )?;
                        return Ok(object.into_value());
                    };
                    set_array_index(ctx, &params_arr, idx, v)?;
                }
                let rendered_obj = Object::new(ctx.clone())?;
                set_string(ctx, &rendered_obj, "sql", &sql)?;
                set(ctx, &rendered_obj, "params", params_arr.into_value())?;
                set(ctx, &object, "ok", Value::new_bool(ctx.clone(), true))?;
                set(ctx, &object, "value", rendered_obj.into_value())?;
            }
            Self::Err(error) => {
                set_failure(ctx, &object, error)?;
            }
        }
        Ok(object.into_value())
    }
}

fn immediate_db_err<'js>(ctx: &Ctx<'js>, err: DbOpError) -> QjsResult<Value<'js>> {
    let val = DbOpOutcome::Err(err).into_js_value(ctx)?;
    resolved_promise(ctx, val)
}

pub(crate) fn spawn_db_op<'js, T, F, C>(
    ctx: &Ctx<'js>,
    fut_fn: impl FnOnce(tokio::runtime::Handle) -> F,
    convert: C,
) -> QjsResult<Value<'js>>
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
    C: for<'a> FnOnce(&Ctx<'a>, T) -> QjsResult<Value<'a>> + Send + 'static,
{
    let reactor = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        Rc::clone(&state.reactor)
    };
    let (op_id, promise) = reactor.borrow_mut().create_promise(ctx, false, None)?;
    let handle = match reactor.borrow_mut().tokio_handle() {
        Ok(h) => h,
        Err(_) => {
            let _ = reactor.borrow_mut().take_pending_promise(op_id);
            return immediate_db_err(
                ctx,
                DbOpError::new(
                    DbErrorCode::Database,
                    "async database operation requires an active Tokio runtime",
                ),
            );
        }
    };
    let completions = reactor.borrow().completions_handle();
    let fut = fut_fn(handle.clone());
    let join = handle.spawn(async move {
        let res = fut.await;
        completions.push_resolve(
            op_id,
            Box::new(move |ctx| Ok(crate::reactor::JsOutcome::Resolve(convert(ctx, res)?))),
        );
    });
    let abort = join.abort_handle();
    reactor.borrow_mut().attach_cancel(
        op_id,
        crate::reactor::CancelHandle::Custom(Box::new(move || abort.abort())),
    );
    Ok(promise.into_value())
}

// ---------------------------------------------------------------------------
// Input Decoders
// ---------------------------------------------------------------------------

fn read_handle_id(value: &Value<'_>) -> Result<u32, DbOpError> {
    read_bounded_option_u64(
        value,
        0,
        u64::from(u32::MAX),
        "database handle id is invalid",
    )
    .map(|n| n as u32)
}

fn read_sql_text<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<String, DbOpError> {
    let s = read_js_string(ctx, value, DbErrorCode::Sql, "expected a string argument")?;
    if s.len() > MAX_SQL_LEN {
        return Err(DbOpError::new(
            DbErrorCode::Sql,
            "SQL string argument exceeds 4 MiB limit",
        ));
    }
    Ok(s)
}

fn read_config_json<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<Zeroizing<String>, DbOpError> {
    if value.is_string() {
        let raw = Zeroizing::new(read_js_string(
            ctx,
            value,
            DbErrorCode::Config,
            "configuration must be valid UTF-8",
        )?);
        if raw.len() > MAX_CONFIG_JSON_LEN {
            return Err(DbOpError::new(
                DbErrorCode::Config,
                "configuration JSON exceeds 64 KiB limit",
            ));
        }
        if looks_like_dsn(&raw) {
            // DB-13: `string` means JSON here but a DSN in vael:db/migrate.
            return Err(DbOpError::new(
                DbErrorCode::Config,
                "DSN strings are not accepted by open(); pass a JSON configuration string or an openSqlite() path, and use vael:db/migrate for DSN targets",
            ));
        }
        return normalize_config_json(&raw);
    }
    if value.is_object() && !value.is_proxy() && !value.is_array() {
        let mut json = ZeroizeJson(js_config_to_json(ctx, value, 0)?);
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
}

// ---------------------------------------------------------------------------
// Transaction Actor & Request Helpers
// ---------------------------------------------------------------------------

async fn run_tx_task(
    mut tx: vaeljs_dbapi::Transaction<'_>,
    mut receiver: mpsc::UnboundedReceiver<TxCommand>,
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

// Synchronous tx-command enqueue (R8). The tx actor consumes
// commands in channel order, so receipt order must equal JS
// submission order. Lite op entry points call these helpers from
// inside the `fut_fn` closure passed to `spawn_db_op`: that closure
// is invoked SYNCHRONOUSLY on the JS thread (after the Tokio handle
// check, before `handle.spawn`), in JS submission order, whereas
// sending from inside the spawned reply-await future would let
// independent tasks race to enqueue. The unbounded sender makes
// the synchronous send infallible except when the actor is gone.
fn enqueue_tx_request<T>(
    sender: &mpsc::UnboundedSender<TxCommand>,
    make_command: impl FnOnce(oneshot::Sender<Result<T, DbError>>) -> TxCommand,
) -> Result<oneshot::Receiver<Result<T, DbError>>, DbOpError> {
    let (reply_tx, reply_rx) = oneshot::channel();
    if sender.send(make_command(reply_tx)).is_err() {
        return Err(DbOpError::closed());
    }
    Ok(reply_rx)
}

fn enqueue_tx_op_request<T>(
    sender: &mpsc::UnboundedSender<TxCommand>,
    make_command: impl FnOnce(oneshot::Sender<Result<T, DbOpError>>) -> TxCommand,
) -> Result<oneshot::Receiver<Result<T, DbOpError>>, DbOpError> {
    let (reply_tx, reply_rx) = oneshot::channel();
    if sender.send(make_command(reply_tx)).is_err() {
        return Err(DbOpError::closed());
    }
    Ok(reply_rx)
}

async fn await_tx_request<T>(
    reply_rx: oneshot::Receiver<Result<T, DbError>>,
) -> Result<T, DbOpError> {
    match reply_rx.await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Err(DbOpError::closed()),
    }
}

async fn await_tx_op_request<T>(
    reply_rx: oneshot::Receiver<Result<T, DbOpError>>,
) -> Result<T, DbOpError> {
    match reply_rx.await {
        Ok(res) => res,
        Err(_) => Err(DbOpError::closed()),
    }
}

async fn send_tx_request<T>(
    sender: mpsc::UnboundedSender<TxCommand>,
    make_command: impl FnOnce(oneshot::Sender<Result<T, DbError>>) -> TxCommand,
) -> Result<T, DbOpError> {
    let reply_rx = enqueue_tx_request(&sender, make_command)?;
    await_tx_request(reply_rx).await
}

// ---------------------------------------------------------------------------
// QuickJS Host Ops
// ---------------------------------------------------------------------------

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

fn op_vael_db_open<'js>(ctx: Ctx<'js>, config_val: Opt<Value<'js>>) -> QjsResult<Value<'js>> {
    let config_val = config_val
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let json = match read_config_json(&ctx, &config_val) {
        Ok(j) => j,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    if !crate::perm_state::snapshot(&ctx).fast_path && db_json_is_local_file_database(&json) {
        return immediate_db_err(
            &ctx,
            DbOpError::new(DbErrorCode::PermissionDenied, DB_PERMISSION_DENIED_MESSAGE),
        );
    }
    spawn_db_op(
        &ctx,
        |_handle| async move { Db::open_json(&json).await },
        |ctx, res| match res {
            Ok(db) => {
                let dialect = provider_dialect_str(db.provider_dialect());
                let max_connections = db.max_connections();
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let id_res = state.db_state.borrow_mut().insert_db(db);
                drop(state);
                match id_res {
                    Ok(id) => DbOpOutcome::Handle {
                        id,
                        dialect,
                        max_connections,
                    }
                    .into_js_value(ctx),
                    Err(e) => DbOpOutcome::Err(e).into_js_value(ctx),
                }
            }
            Err(error) => DbOpOutcome::Err(error.into()).into_js_value(ctx),
        },
    )
}

fn op_vael_db_open_sqlite<'js>(ctx: Ctx<'js>, db_val: Opt<Value<'js>>) -> QjsResult<Value<'js>> {
    let db_val = db_val
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let database = match read_js_string(
        &ctx,
        &db_val,
        DbErrorCode::Config,
        "database must be valid UTF-8",
    ) {
        Ok(db) => {
            let db = Zeroizing::new(db);
            if db.len() > MAX_CONFIG_JSON_LEN {
                return immediate_db_err(
                    &ctx,
                    DbOpError::new(DbErrorCode::Config, "database path exceeds maximum length"),
                );
            }
            db
        }
        Err(e) => return immediate_db_err(&ctx, e),
    };
    if database.as_str() != ":memory:" && !crate::perm_state::snapshot(&ctx).fast_path {
        return immediate_db_err(
            &ctx,
            DbOpError::new(DbErrorCode::PermissionDenied, DB_PERMISSION_DENIED_MESSAGE),
        );
    }
    let mut json = ZeroizeJson(if database.as_str() == ":memory:" {
        serde_json::json!({
            "driver": "sqlite",
            "database": database.as_str(),
            "max_connections": 1,
        })
    } else {
        serde_json::json!({
            "driver": "sqlite",
            "database": database.as_str(),
        })
    });
    let json_str = Zeroizing::new(json.0.to_string());
    zeroize_json_value(&mut json.0);
    spawn_db_op(
        &ctx,
        |_handle| async move { Db::open_json(&json_str).await },
        |ctx, res| match res {
            Ok(db) => {
                let dialect = provider_dialect_str(db.provider_dialect());
                let max_connections = db.max_connections();
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let id_res = state.db_state.borrow_mut().insert_db(db);
                drop(state);
                match id_res {
                    Ok(id) => DbOpOutcome::Handle {
                        id,
                        dialect,
                        max_connections,
                    }
                    .into_js_value(ctx),
                    Err(e) => DbOpOutcome::Err(e).into_js_value(ctx),
                }
            }
            Err(error) => DbOpOutcome::Err(error.into()).into_js_value(ctx),
        },
    )
}

fn op_vael_db_execute<'js>(
    ctx: Ctx<'js>,
    rid_val: Opt<Value<'js>>,
    sql_val: Opt<Value<'js>>,
    params_val: Opt<Value<'js>>,
    options_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let rid = match rid_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    {
        Ok(id) => id,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let sql = match read_sql_text(
        &ctx,
        &sql_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(s) => s,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let params = match parse_params(
        &ctx,
        &params_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(p) => p,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let (_limit, timeout, allow_unused_params) = match parse_query_options(
        &ctx,
        &options_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(o) => o,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let db = match get_db(&ctx, rid) {
        Ok(db) => db,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    spawn_db_op(
        &ctx,
        |_handle| async move {
            db.execute_with_unused_params(&sql, &params, timeout, allow_unused_params)
                .await
        },
        |ctx, res| match res {
            Ok(rows_affected) => DbOpOutcome::Execute { rows_affected }.into_js_value(ctx),
            Err(e) => DbOpOutcome::Err(e.into()).into_js_value(ctx),
        },
    )
}

fn op_vael_db_query<'js>(
    ctx: Ctx<'js>,
    rid_val: Opt<Value<'js>>,
    sql_val: Opt<Value<'js>>,
    params_val: Opt<Value<'js>>,
    options_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let rid = match rid_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    {
        Ok(id) => id,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let sql = match read_sql_text(
        &ctx,
        &sql_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(s) => s,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let params = match parse_params(
        &ctx,
        &params_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(p) => p,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let (limit, timeout, allow_unused_params) = match parse_query_options(
        &ctx,
        &options_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(o) => o,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let db = match get_db(&ctx, rid) {
        Ok(db) => db,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    spawn_db_op(
        &ctx,
        |_handle| async move {
            db.query_with_unused_params(&sql, &params, limit, timeout, allow_unused_params)
                .await
        },
        |ctx, res| match res {
            Ok(rows) => DbOpOutcome::Rows(rows).into_js_value(ctx),
            Err(e) => DbOpOutcome::Err(e.into()).into_js_value(ctx),
        },
    )
}

fn op_vael_db_query_one<'js>(
    ctx: Ctx<'js>,
    rid_val: Opt<Value<'js>>,
    sql_val: Opt<Value<'js>>,
    params_val: Opt<Value<'js>>,
    options_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let rid = match rid_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    {
        Ok(id) => id,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let sql = match read_sql_text(
        &ctx,
        &sql_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(s) => s,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let params = match parse_params(
        &ctx,
        &params_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(p) => p,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let (limit, timeout, allow_unused_params) = match parse_query_options(
        &ctx,
        &options_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(o) => o,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let db = match get_db(&ctx, rid) {
        Ok(db) => db,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    spawn_db_op(
        &ctx,
        |_handle| async move {
            db.query_one_with_unused_params(&sql, &params, limit, timeout, allow_unused_params)
                .await
        },
        |ctx, res| match res {
            Ok(row) => DbOpOutcome::Row(row).into_js_value(ctx),
            Err(e) => DbOpOutcome::Err(e.into()).into_js_value(ctx),
        },
    )
}

fn op_vael_db_close<'js>(ctx: Ctx<'js>, rid_val: Opt<Value<'js>>) -> QjsResult<Value<'js>> {
    let Ok(rid) = rid_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    else {
        return resolved_promise(&ctx, DbOpOutcome::Unit.into_js_value(&ctx)?);
    };
    let Some(resource) = take_db_resource(&ctx, rid) else {
        return resolved_promise(&ctx, DbOpOutcome::Unit.into_js_value(&ctx)?);
    };
    resource.closed.store(true, Ordering::SeqCst);
    if resource.active_txs.load(Ordering::SeqCst) > 0 {
        resource.db.initiate_close();
        return resolved_promise(&ctx, DbOpOutcome::Unit.into_js_value(&ctx)?);
    }
    spawn_db_op(
        &ctx,
        |_handle| async move {
            match Arc::try_unwrap(resource.db) {
                Ok(db) => db.close().await,
                Err(db) => db.close_shared().await,
            }
            DbOpOutcome::Unit
        },
        |ctx, outcome| outcome.into_js_value(ctx),
    )
}

/// R13: synchronous (non-Promise) db close fallback. Takes the DB
/// resource from the table, marks it closed, initiates pool shutdown
/// immediately (`initiate_close`), and drops it — with ZERO JS
/// Promises created. Used by `db.js` `close()` when the guarded
/// async close cannot be submitted, and by GC finalizers. Returns
/// whether a handle was present and removed.
fn op_vael_db_close_sync<'js>(ctx: Ctx<'js>, rid_val: Opt<Value<'js>>) -> bool {
    let Ok(rid) = rid_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    else {
        return false;
    };
    let Some(resource) = take_db_resource(&ctx, rid) else {
        return false;
    };
    resource.closed.store(true, Ordering::SeqCst);
    resource.db.initiate_close();
    drop(resource);
    true
}

fn op_vael_db_tx_begin<'js>(ctx: Ctx<'js>, rid_val: Opt<Value<'js>>) -> QjsResult<Value<'js>> {
    let rid = match rid_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    {
        Ok(id) => id,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let DbHandleResource {
        db,
        active_txs,
        closed,
    } = match get_db_resource(&ctx, rid) {
        Ok(r) => r,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let dialect = provider_dialect_str(db.provider_dialect());
    spawn_db_op(
        &ctx,
        move |handle| async move {
            let tx_guard = ActiveTxGuard::new(Arc::clone(&db), active_txs, Arc::clone(&closed));
            let mut conn = match db.connection().await {
                Ok(conn) => conn,
                Err(error) => {
                    tx_guard.finish().await;
                    return Err(DbOpError::from(error));
                }
            };
            if closed.load(Ordering::SeqCst) {
                drop(conn);
                tx_guard.finish().await;
                return Err(DbOpError::closed());
            }
            let (sender, receiver) = mpsc::unbounded_channel::<TxCommand>();
            let (ready_tx, ready_rx) = oneshot::channel::<Result<(), DbError>>();
            handle.spawn(async move {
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
                Ok(Ok(())) => Ok((sender, closed)),
                Ok(Err(error)) => Err(DbOpError::from(error)),
                Err(_) => Err(DbOpError::new(
                    DbErrorCode::Database,
                    "database transaction task terminated unexpectedly",
                )),
            }
        },
        move |ctx, res| match res {
            Ok((sender, closed)) => {
                if closed.load(Ordering::SeqCst) || get_db(ctx, rid).is_err() {
                    let reactor = {
                        let state = ctx
                            .userdata::<crate::vael::VaelState>()
                            .ok_or(rquickjs::Error::Unknown)?;
                        Rc::clone(&state.reactor)
                    };
                    if let Ok(handle) = reactor.borrow_mut().tokio_handle() {
                        handle.spawn(async move {
                            let _ = send_tx_request(sender, |reply| TxCommand::Rollback { reply })
                                .await;
                        });
                    }
                    return DbOpOutcome::Err(DbOpError::closed()).into_js_value(ctx);
                }
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let tx_res = state.db_state.borrow_mut().insert_tx(sender);
                drop(state);
                match tx_res {
                    Ok(tx_id) => DbOpOutcome::Handle {
                        id: tx_id,
                        dialect,
                        max_connections: 1,
                    }
                    .into_js_value(ctx),
                    Err(e) => DbOpOutcome::Err(e).into_js_value(ctx),
                }
            }
            Err(e) => DbOpOutcome::Err(e).into_js_value(ctx),
        },
    )
}

fn op_vael_db_tx_execute<'js>(
    ctx: Ctx<'js>,
    tx_val: Opt<Value<'js>>,
    sql_val: Opt<Value<'js>>,
    params_val: Opt<Value<'js>>,
    options_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let tx_id = match tx_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    {
        Ok(id) => id,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let sql = match read_sql_text(
        &ctx,
        &sql_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(s) => s,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let params = match parse_params(
        &ctx,
        &params_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(p) => p,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let (_limit, timeout, allow_unused_params) = match parse_query_options(
        &ctx,
        &options_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(o) => o,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let sender = match get_tx(&ctx, tx_id) {
        Ok(s) => s,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    spawn_db_op(
        &ctx,
        move |_handle| {
            // R8: synchronous enqueue on the JS thread (see
            // `enqueue_tx_request`); only the reply await is spawned.
            let reply_rx = enqueue_tx_request(&sender, |reply| TxCommand::Execute {
                sql,
                params,
                timeout,
                allow_unused: allow_unused_params,
                reply,
            });
            async move {
                match reply_rx {
                    Ok(reply_rx) => await_tx_request(reply_rx).await,
                    Err(err) => Err(err),
                }
            }
        },
        |ctx, res| match res {
            Ok(rows_affected) => DbOpOutcome::Execute { rows_affected }.into_js_value(ctx),
            Err(e) => DbOpOutcome::Err(e).into_js_value(ctx),
        },
    )
}

fn op_vael_db_tx_query<'js>(
    ctx: Ctx<'js>,
    tx_val: Opt<Value<'js>>,
    sql_val: Opt<Value<'js>>,
    params_val: Opt<Value<'js>>,
    options_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let tx_id = match tx_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    {
        Ok(id) => id,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let sql = match read_sql_text(
        &ctx,
        &sql_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(s) => s,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let params = match parse_params(
        &ctx,
        &params_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(p) => p,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let (limit, timeout, allow_unused_params) = match parse_query_options(
        &ctx,
        &options_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(o) => o,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let sender = match get_tx(&ctx, tx_id) {
        Ok(s) => s,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    spawn_db_op(
        &ctx,
        move |_handle| {
            let reply_rx = enqueue_tx_request(&sender, |reply| TxCommand::Query {
                sql,
                params,
                limit,
                timeout,
                allow_unused: allow_unused_params,
                reply,
            });
            async move {
                match reply_rx {
                    Ok(reply_rx) => await_tx_request(reply_rx).await,
                    Err(err) => Err(err),
                }
            }
        },
        |ctx, res| match res {
            Ok(rows) => DbOpOutcome::Rows(rows).into_js_value(ctx),
            Err(e) => DbOpOutcome::Err(e).into_js_value(ctx),
        },
    )
}

fn op_vael_db_tx_query_one<'js>(
    ctx: Ctx<'js>,
    tx_val: Opt<Value<'js>>,
    sql_val: Opt<Value<'js>>,
    params_val: Opt<Value<'js>>,
    options_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let tx_id = match tx_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    {
        Ok(id) => id,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let sql = match read_sql_text(
        &ctx,
        &sql_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(s) => s,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let params = match parse_params(
        &ctx,
        &params_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(p) => p,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let (limit, timeout, allow_unused_params) = match parse_query_options(
        &ctx,
        &options_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(o) => o,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let sender = match get_tx(&ctx, tx_id) {
        Ok(s) => s,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    spawn_db_op(
        &ctx,
        move |_handle| {
            let reply_rx = enqueue_tx_request(&sender, |reply| TxCommand::QueryOne {
                sql,
                params,
                limit,
                timeout,
                allow_unused: allow_unused_params,
                reply,
            });
            async move {
                match reply_rx {
                    Ok(reply_rx) => await_tx_request(reply_rx).await,
                    Err(err) => Err(err),
                }
            }
        },
        |ctx, res| match res {
            Ok(row) => DbOpOutcome::Row(row).into_js_value(ctx),
            Err(e) => DbOpOutcome::Err(e).into_js_value(ctx),
        },
    )
}

fn op_vael_db_tx_commit<'js>(ctx: Ctx<'js>, tx_val: Opt<Value<'js>>) -> QjsResult<Value<'js>> {
    let Ok(tx_id) = tx_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    else {
        return immediate_db_err(&ctx, DbOpError::closed());
    };
    // Look up (do not take) the handle first: it is removed only when the
    // commit succeeds, or when the actor has exited/closed. A
    // SavepointsPending rejection leaves the actor alive, so the caller
    // still owns a valid handle and can release savepoints or roll back.
    let sender = match get_tx(&ctx, tx_id) {
        Ok(sender) => sender,
        Err(err) => return immediate_db_err(&ctx, err),
    };
    spawn_db_op(
        &ctx,
        move |_handle| {
            let reply_rx = enqueue_tx_op_request(&sender, |reply| TxCommand::Commit { reply });
            async move {
                let res = match reply_rx {
                    Ok(reply_rx) => await_tx_op_request(reply_rx).await,
                    Err(err) => Err(err),
                };
                match res {
                    Ok(()) => DbOpOutcome::Unit,
                    Err(e) => DbOpOutcome::Err(e),
                }
            }
        },
        move |ctx, outcome| {
            let remove = match &outcome {
                DbOpOutcome::Unit => true,
                DbOpOutcome::Err(err) => err.reason != Some("SavepointsPending"),
                _ => false,
            };
            if remove {
                let _ = take_tx_resource(ctx, tx_id);
            }
            outcome.into_js_value(ctx)
        },
    )
}

fn op_vael_db_tx_rollback<'js>(ctx: Ctx<'js>, tx_val: Opt<Value<'js>>) -> QjsResult<Value<'js>> {
    let Ok(tx_id) = tx_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    else {
        return resolved_promise(&ctx, DbOpOutcome::Unit.into_js_value(&ctx)?);
    };
    let Some(resource) = take_tx_resource(&ctx, tx_id) else {
        return resolved_promise(&ctx, DbOpOutcome::Unit.into_js_value(&ctx)?);
    };
    spawn_db_op(
        &ctx,
        move |_handle| {
            let reply_rx =
                enqueue_tx_request(&resource.sender, |reply| TxCommand::Rollback { reply });
            async move {
                if let Ok(reply_rx) = reply_rx {
                    let _ = await_tx_request(reply_rx).await;
                }
                DbOpOutcome::Unit
            }
        },
        |ctx, outcome| outcome.into_js_value(ctx),
    )
}

/// R12: synchronous (non-Promise) tx abort cleanup fallback.
/// Removes the `TxHandleResource` from the tx table, dropping
/// the handle so the native actor's receiver closes and the
/// actor rolls back + releases its connection immediately —
/// with ZERO JS Promise created. Used by `db.js` rollback
/// cleanup paths when the guarded async rollback cannot even
/// be submitted (a locked non-configurable Promise descriptor
/// makes `callNativeOp` fail closed first). Returns whether a
/// handle was present and removed.
fn op_vael_db_tx_abort_sync<'js>(ctx: Ctx<'js>, tx_val: Opt<Value<'js>>) -> bool {
    let Ok(tx_id) = tx_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    else {
        return false;
    };
    match take_tx_resource(&ctx, tx_id) {
        Some(resource) => {
            drop(resource);
            true
        }
        None => false,
    }
}

fn op_vael_db_tx_savepoint<'js>(
    ctx: Ctx<'js>,
    tx_val: Opt<Value<'js>>,
    action_val: Opt<Value<'js>>,
    name_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let tx_id = match tx_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    {
        Ok(id) => id,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let action = match read_sql_text(
        &ctx,
        &action_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(a) => a,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let name = match read_js_string(
        &ctx,
        &name_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
        DbErrorCode::InvalidParam,
        "savepoint name must be valid UTF-8",
    ) {
        Ok(n) => n,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    if !matches!(action.as_str(), "enter" | "release" | "rollback") {
        return immediate_db_err(
            &ctx,
            DbOpError::invalid_param("savepoint action must be enter, release, or rollback"),
        );
    }
    let sender = match get_tx(&ctx, tx_id) {
        Ok(s) => s,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    spawn_db_op(
        &ctx,
        move |_handle| {
            // R8: enqueue synchronously on the JS thread in
            // submission order (see `enqueue_tx_op_request`); only
            // the reply await runs in the spawned task. Previously
            // savepoint enter/release/rollback raced the preceding
            // leaf write's spawned task to reach the actor.
            let reply_rx = enqueue_tx_op_request(&sender, |reply| match action.as_str() {
                "enter" => TxCommand::SavepointEnter { name, reply },
                "release" => TxCommand::SavepointRelease { name, reply },
                "rollback" => TxCommand::SavepointRollback { name, reply },
                _ => unreachable!(),
            });
            async move {
                let res = match reply_rx {
                    Ok(reply_rx) => await_tx_op_request(reply_rx).await,
                    Err(err) => Err(err),
                };
                match res {
                    Ok(()) => DbOpOutcome::Unit,
                    Err(e) => DbOpOutcome::Err(e),
                }
            }
        },
        |ctx, outcome| outcome.into_js_value(ctx),
    )
}

fn op_vael_db_query_to_sql<'js>(
    ctx: Ctx<'js>,
    dialect_val: Opt<Value<'js>>,
    ast_val: Opt<Value<'js>>,
    params_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let outcome = (|| -> Result<DbOpOutcome, DbOpError> {
        let dialect_name = read_sql_text(
            &ctx,
            &dialect_val
                .0
                .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
        )?;
        let provider_dialect = provider_dialect_from_str(&dialect_name)?;
        let ast = decode_ast(
            &ctx,
            &ast_val
                .0
                .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
        )?;
        let params = decode_value_list(
            &ctx,
            &params_val
                .0
                .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
        )?;
        let query = ParsedJsQuery { ast, params };
        let compiled = compile_ast(query, provider_dialect)?;
        let (sql, parameters) = match compiled {
            CompiledJsQuery::SqlSegments(segs) => {
                compile_segments(&segs, provider_dialect)?.into_parts()
            }
            other => match other.as_query() {
                Some(q) => q
                    .render(provider_dialect)
                    .map_err(DbError::from)?
                    .into_parts(),
                None => return Err(DbOpError::invalid_param("unsupported AST query")),
            },
        };
        let values: Vec<vaeljs_dbapi::Value> =
            parameters.into_iter().map(|p| p.value().clone()).collect();
        Ok(DbOpOutcome::Rendered {
            sql,
            params: values,
        })
    })();
    match outcome {
        Ok(o) => o.into_js_value(&ctx),
        Err(e) => DbOpOutcome::Err(e).into_js_value(&ctx),
    }
}

/// Shared synchronous SQL compiler for custom JS database providers.
/// Mirrors V8 `op_vael_db_compile` exactly: compiles a query-builder
/// AST / `sql` fragment (kind `"ast"`) or a raw portable SQL string
/// (kind `"raw"`, honoring `allowUnusedParams`) for any dialect into
/// dialect SQL plus ordered positional parameters.
fn op_vael_db_compile<'js>(ctx: Ctx<'js>, input_val: Opt<Value<'js>>) -> QjsResult<Value<'js>> {
    let outcome = (|| -> Result<DbOpOutcome, DbOpError> {
        let input = input_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
        let entries = own_enumerable_string_entries(
            &ctx,
            &input,
            DbErrorCode::InvalidParam,
            "compile request must be a plain object",
        )?;
        let mut dialect_name: Option<String> = None;
        let mut kind: Option<String> = None;
        let mut mode_name: Option<String> = None;
        let mut ast_value: Option<Value<'js>> = None;
        let mut params_value: Option<Value<'js>> = None;
        let mut sql_value: Option<Value<'js>> = None;
        let mut allow_unused = false;
        for (key, entry_value) in entries {
            match key.as_str() {
                "dialect" => dialect_name = Some(read_sql_text(&ctx, &entry_value)?),
                "kind" => kind = Some(read_sql_text(&ctx, &entry_value)?),
                "mode" => mode_name = Some(read_sql_text(&ctx, &entry_value)?),
                "ast" => ast_value = Some(entry_value),
                "params" => params_value = Some(entry_value),
                "sql" => sql_value = Some(entry_value),
                "allowUnusedParams" => {
                    allow_unused = entry_value.as_bool().ok_or_else(|| {
                        DbOpError::invalid_param("compile allowUnusedParams must be a boolean")
                    })?;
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
        let provider_dialect = provider_dialect_from_str(&dialect_name)?;
        let mode =
            vaeljs_dbapi::AstFetchMode::from_wire_name(mode_name.as_deref().unwrap_or("query"))
                .ok_or_else(|| {
                    DbOpError::invalid_param("compile mode must be query, first, one, or exists")
                })?;
        match kind.as_deref() {
            Some("ast") => {
                let ast_value = ast_value
                    .ok_or_else(|| DbOpError::invalid_param("compile request requires ast"))?;
                let params_value = params_value
                    .ok_or_else(|| DbOpError::invalid_param("compile request requires params"))?;
                let query = ParsedJsQuery {
                    ast: decode_ast(&ctx, &ast_value)?,
                    params: decode_value_list(&ctx, &params_value)?,
                };
                let compiled = compile_ast(query, provider_dialect)?;
                let (sql, values) = match compiled {
                    CompiledJsQuery::SqlSegments(segs) => {
                        // Fragment segments have no AST to clamp/exists-wrap;
                        // the JS custom runner enforces first/one/exists by
                        // row clamping on the rendered SQL.
                        let (sql, parameters) =
                            compile_segments(&segs, provider_dialect)?.into_parts();
                        let values: Vec<vaeljs_dbapi::Value> =
                            parameters.into_iter().map(|p| p.value().clone()).collect();
                        (sql, values)
                    }
                    other => match other.as_query() {
                        Some(q) => {
                            vaeljs_dbapi::render_ast_query_for_mode(provider_dialect, q, mode)?
                        }
                        None => {
                            return Err(DbOpError::invalid_param("unsupported AST query"));
                        }
                    },
                };
                vaeljs_dbapi::assert_expanded_params_within_caps(&values)?;
                Ok(DbOpOutcome::Rendered {
                    sql,
                    params: values,
                })
            }
            Some("raw") => {
                let sql_value = sql_value
                    .ok_or_else(|| DbOpError::invalid_param("compile request requires sql"))?;
                let sql = read_sql_text(&ctx, &sql_value)?;
                let params = match &params_value {
                    Some(params_value) => parse_params(&ctx, params_value)?,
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
                        return Err(DbOpError::invalid_param("compile dialect is not supported"));
                    }
                };
                let compiled = vaeljs_dbapi::compile_with_unused_params(
                    &sql,
                    &params,
                    bind_dialect,
                    allow_unused,
                )?;
                let (sql, parameters) = compiled.into_parts();
                let values: Vec<vaeljs_dbapi::Value> =
                    parameters.into_iter().map(|p| p.value().clone()).collect();
                vaeljs_dbapi::assert_expanded_params_within_caps(&values)?;
                Ok(DbOpOutcome::Rendered {
                    sql,
                    params: values,
                })
            }
            _ => Err(DbOpError::invalid_param("compile kind must be ast or raw")),
        }
    })();
    match outcome {
        Ok(o) => o.into_js_value(&ctx),
        Err(e) => DbOpOutcome::Err(e).into_js_value(&ctx),
    }
}

enum AstOpKind {
    Execute,
    All,
    First,
    StrictOne,
    OneCardinality,
    Exists,
}

fn dispatch_ast_query<'js>(
    ctx: Ctx<'js>,
    kind: AstOpKind,
    rid_val: Opt<Value<'js>>,
    is_tx: Opt<Value<'js>>,
    ast_val: Opt<Value<'js>>,
    params_val: Opt<Value<'js>>,
    options_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let rid = match rid_val
        .0
        .as_ref()
        .ok_or_else(DbOpError::closed)
        .and_then(read_handle_id)
    {
        Ok(id) => id,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let is_tx = is_tx.0.and_then(|v| v.as_bool()).unwrap_or(false);
    let ast = match decode_ast(
        &ctx,
        &ast_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(a) => a,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let params = match decode_value_list(
        &ctx,
        &params_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(p) => p,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let (limit, timeout, _allow_unused_params) = match parse_query_options(
        &ctx,
        &options_val
            .0
            .unwrap_or_else(|| Value::new_undefined(ctx.clone())),
    ) {
        Ok(o) => o,
        Err(e) => return immediate_db_err(&ctx, e),
    };
    let query = ParsedJsQuery { ast, params };

    if is_tx {
        let sender = match get_tx(&ctx, rid) {
            Ok(s) => s,
            Err(e) => return immediate_db_err(&ctx, e),
        };
        spawn_db_op(
            &ctx,
            move |_handle| {
                // R8: enqueue synchronously on the JS thread in
                // submission order (see `enqueue_tx_op_request`);
                // each arm boxes its reply-await future so the
                // per-variant reply types unify behind one future.
                type TxFuture =
                    std::pin::Pin<Box<dyn std::future::Future<Output = DbOpOutcome> + Send>>;
                match kind {
                    AstOpKind::Execute => {
                        let reply_rx =
                            enqueue_tx_op_request(&sender, |reply| TxCommand::AstExecute {
                                query,
                                timeout,
                                reply,
                            });
                        Box::pin(async move {
                            let res = match reply_rx {
                                Ok(reply_rx) => await_tx_op_request(reply_rx).await,
                                Err(err) => Err(err),
                            };
                            match res {
                                Ok(rows_affected) => DbOpOutcome::Execute { rows_affected },
                                Err(e) => DbOpOutcome::Err(e),
                            }
                        }) as TxFuture
                    }
                    AstOpKind::All => {
                        let reply_rx = enqueue_tx_op_request(&sender, |reply| TxCommand::AstAll {
                            query,
                            limit,
                            timeout,
                            reply,
                        });
                        Box::pin(async move {
                            let res = match reply_rx {
                                Ok(reply_rx) => await_tx_op_request(reply_rx).await,
                                Err(err) => Err(err),
                            };
                            match res {
                                Ok(rows) => DbOpOutcome::Rows(rows),
                                Err(e) => DbOpOutcome::Err(e),
                            }
                        }) as TxFuture
                    }
                    AstOpKind::First => {
                        let reply_rx =
                            enqueue_tx_op_request(&sender, |reply| TxCommand::AstFirst {
                                query,
                                limit,
                                timeout,
                                reply,
                            });
                        Box::pin(async move {
                            let res = match reply_rx {
                                Ok(reply_rx) => await_tx_op_request(reply_rx).await,
                                Err(err) => Err(err),
                            };
                            match res {
                                Ok(row) => DbOpOutcome::Row(row),
                                Err(e) => DbOpOutcome::Err(e),
                            }
                        }) as TxFuture
                    }
                    AstOpKind::StrictOne => {
                        let reply_rx =
                            enqueue_tx_op_request(&sender, |reply| TxCommand::AstStrictOne {
                                query,
                                limit,
                                timeout,
                                reply,
                            });
                        Box::pin(async move {
                            let res = match reply_rx {
                                Ok(reply_rx) => await_tx_op_request(reply_rx).await,
                                Err(err) => Err(err),
                            };
                            match res {
                                Ok(row) => DbOpOutcome::RequiredRow(row),
                                Err(e) => DbOpOutcome::Err(e),
                            }
                        }) as TxFuture
                    }
                    AstOpKind::OneCardinality => {
                        let reply_rx =
                            enqueue_tx_op_request(&sender, |reply| TxCommand::AstOneCardinality {
                                query,
                                limit,
                                timeout,
                                reply,
                            });
                        Box::pin(async move {
                            let res = match reply_rx {
                                Ok(reply_rx) => await_tx_op_request(reply_rx).await,
                                Err(err) => Err(err),
                            };
                            match res {
                                Ok(row) => DbOpOutcome::Row(row),
                                Err(e) => DbOpOutcome::Err(e),
                            }
                        }) as TxFuture
                    }
                    AstOpKind::Exists => {
                        let reply_rx =
                            enqueue_tx_op_request(&sender, |reply| TxCommand::AstExists {
                                query,
                                limit,
                                timeout,
                                reply,
                            });
                        Box::pin(async move {
                            let res = match reply_rx {
                                Ok(reply_rx) => await_tx_op_request(reply_rx).await,
                                Err(err) => Err(err),
                            };
                            match res {
                                Ok(found) => DbOpOutcome::Bool(found),
                                Err(e) => DbOpOutcome::Err(e),
                            }
                        }) as TxFuture
                    }
                }
            },
            |ctx, outcome| outcome.into_js_value(ctx),
        )
    } else {
        let db = match get_db(&ctx, rid) {
            Ok(db) => db,
            Err(e) => return immediate_db_err(&ctx, e),
        };
        let compiled = match compile_ast(query, db.provider_dialect()) {
            Ok(c) => c,
            Err(e) => return immediate_db_err(&ctx, e.into()),
        };
        spawn_db_op(
            &ctx,
            |_handle| async move {
                match kind {
                    AstOpKind::Execute => {
                        let res = match compiled {
                            CompiledJsQuery::SqlSegments(segs) => db
                                .execute_segments(&segs, timeout)
                                .await
                                .map_err(DbOpError::from),
                            other => match other.as_query() {
                                Some(q) => {
                                    db.execute_query(q, timeout).await.map_err(DbOpError::from)
                                }
                                None => Err(DbOpError::invalid_param("unsupported AST query")),
                            },
                        };
                        match res {
                            Ok(rows_affected) => DbOpOutcome::Execute { rows_affected },
                            Err(e) => DbOpOutcome::Err(e),
                        }
                    }
                    AstOpKind::All => {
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
                            Err(e) => DbOpOutcome::Err(e),
                        }
                    }
                    AstOpKind::First => {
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
                            Err(e) => DbOpOutcome::Err(e),
                        }
                    }
                    AstOpKind::StrictOne => {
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
                            Err(e) => DbOpOutcome::Err(e),
                        }
                    }
                    AstOpKind::OneCardinality => {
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
                            Err(e) => DbOpOutcome::Err(e),
                        }
                    }
                    AstOpKind::Exists => {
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
                            Err(e) => DbOpOutcome::Err(e),
                        }
                    }
                }
            },
            |ctx, outcome| outcome.into_js_value(ctx),
        )
    }
}

use crate::native::{define_own_prop, freeze_native, new_null_proto_object};

/// Builds the frozen `vael:db` and `vael:db/migrate` module objects from
/// [`vaeljs_builtins::db`] using QuickJS host ops.
pub(crate) fn install_modules<'js>(ctx: &Ctx<'js>) -> QjsResult<(Object<'js>, Object<'js>)> {
    let ops = new_null_proto_object(ctx)?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_open",
        Function::new(ctx.clone(), op_vael_db_open)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_open_sqlite",
        Function::new(ctx.clone(), op_vael_db_open_sqlite)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_execute",
        Function::new(ctx.clone(), op_vael_db_execute)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_query",
        Function::new(ctx.clone(), op_vael_db_query)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_query_one",
        Function::new(ctx.clone(), op_vael_db_query_one)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_close",
        Function::new(ctx.clone(), op_vael_db_close)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_close_sync",
        Function::new(ctx.clone(), op_vael_db_close_sync)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_tx_begin",
        Function::new(ctx.clone(), op_vael_db_tx_begin)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_tx_execute",
        Function::new(ctx.clone(), op_vael_db_tx_execute)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_tx_query",
        Function::new(ctx.clone(), op_vael_db_tx_query)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_tx_query_one",
        Function::new(ctx.clone(), op_vael_db_tx_query_one)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_tx_commit",
        Function::new(ctx.clone(), op_vael_db_tx_commit)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_tx_rollback",
        Function::new(ctx.clone(), op_vael_db_tx_rollback)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_tx_abort_sync",
        Function::new(ctx.clone(), op_vael_db_tx_abort_sync)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_tx_savepoint",
        Function::new(ctx.clone(), op_vael_db_tx_savepoint)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_query_to_sql",
        Function::new(ctx.clone(), op_vael_db_query_to_sql)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_compile",
        Function::new(ctx.clone(), op_vael_db_compile)?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_query_execute",
        Function::new(ctx.clone(), |ctx, rid, is_tx, ast, params, opts| {
            dispatch_ast_query(ctx, AstOpKind::Execute, rid, is_tx, ast, params, opts)
        })?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_query_all",
        Function::new(ctx.clone(), |ctx, rid, is_tx, ast, params, opts| {
            dispatch_ast_query(ctx, AstOpKind::All, rid, is_tx, ast, params, opts)
        })?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_query_first",
        Function::new(ctx.clone(), |ctx, rid, is_tx, ast, params, opts| {
            dispatch_ast_query(ctx, AstOpKind::First, rid, is_tx, ast, params, opts)
        })?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_query_strict_one",
        Function::new(ctx.clone(), |ctx, rid, is_tx, ast, params, opts| {
            dispatch_ast_query(ctx, AstOpKind::StrictOne, rid, is_tx, ast, params, opts)
        })?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_query_one_cardinality",
        Function::new(ctx.clone(), |ctx, rid, is_tx, ast, params, opts| {
            dispatch_ast_query(
                ctx,
                AstOpKind::OneCardinality,
                rid,
                is_tx,
                ast,
                params,
                opts,
            )
        })?,
    )?;
    define_own_prop(
        ctx,
        &ops,
        "op_vael_db_query_exists",
        Function::new(ctx.clone(), |ctx, rid, is_tx, ast, params, opts| {
            dispatch_ast_query(ctx, AstOpKind::Exists, rid, is_tx, ast, params, opts)
        })?,
    )?;

    migrate::register_ops(ctx, &ops)?;
    freeze_native(ctx, &ops)?;

    let boot = super::vael::captured_boot_intrinsics(ctx)?;
    let setup: Function<'js> = ctx.eval(
        r#"
        (function(ops, isProxy, installDb, installMigrate, boot) {
            "use strict";
            const dbHandles = new boot.makeWeakMap();
            const weakSet = boot.weakMapSet;
            const weakGet = boot.weakMapGet;
            const dbHost = boot.objectCreate(null);
            dbHost.ops = ops;
            dbHost.isProxy = isProxy;
            dbHost.WeakMap = boot.makeWeakMap;
            dbHost.weakMapGet = weakGet;
            dbHost.weakMapSet = weakSet;
            dbHost.WeakSet = boot.WeakSet;
            dbHost.weakSetAdd = boot.weakSetAdd;
            dbHost.weakSetHas = boot.weakSetHas;
            dbHost.objectFreeze = boot.objectFreeze;
            dbHost.bootPromise = boot.Promise;
            dbHost.bootUint8Array = boot.Uint8Array;
            dbHost.bootDate = boot.Date;
            dbHost.bootDateGetTime = boot.dateGetTime;
            dbHost.bootTypedArrayToStringTagGet = boot.typedArrayToStringTagGet;
            dbHost.bootTypedArrayBufferGet = boot.typedArrayBufferGet;
            dbHost.bootTypedArrayByteOffsetGet = boot.typedArrayByteOffsetGet;
            dbHost.bootTypedArrayByteLengthGet = boot.typedArrayByteLengthGet;
            dbHost.bootUint8Set = boot.uint8SetRaw;
            dbHost.bootReflectApply = boot.reflectApply;
            dbHost.bootObjectDefineProperty = boot.objectDefineProperty;
            dbHost.bootObjectGetOwnPropertyDescriptor = boot.objectGetOwnPropertyDescriptor;
            dbHost.bootObjectGetPrototypeOf = boot.bootObjectGetPrototypeOf ?? boot.objectGetPrototypeOf;
            dbHost.bootStringCharCodeAt = boot.bootStringCharCodeAt;
            dbHost.bootPromisePrototypeConstructorDesc = boot.bootPromisePrototypeConstructorDesc;
            dbHost.bootPromiseSpeciesDesc = boot.bootPromiseSpeciesDesc;
            dbHost.bootSymbolSpecies = boot.bootSymbolSpecies;
            dbHost.bootReflectOwnKeys = boot.bootReflectOwnKeys ?? boot.ownKeys;
            dbHost.bootObjectKeys = boot.bootObjectKeys ?? boot.objectKeys;
            dbHost.bootObjectHasOwn = boot.bootObjectHasOwn ?? boot.hasOwn;
            dbHost.bootArrayIsArray = boot.bootArrayIsArray ?? boot.isArray ?? boot.arrayIsArray;
            dbHost.bootNumber = boot.toNativeNumber;
            dbHost.bootString = boot.String ?? boot.toNativeString;
            dbHost.bootBigInt = boot.NativeBigInt;
            dbHost.bootObjectCreate = boot.objectCreate ?? boot.create;
            dbHost.bootWeakMap = boot.makeWeakMap;
            dbHost.bootDateNow = boot.dateNow;
            dbHost.bootSetTimeout = boot.setTimeout;
            dbHost.bootClearTimeout = boot.clearTimeout;
            dbHost.bootNumberIsSafeInteger = boot.bootNumberIsSafeInteger ?? boot.isSafeInteger;
            dbHost.bootMathRandom = boot.mathRandom;
            const dbInternalBridge = boot.objectCreate(null);
            dbHost.dbInternalBridge = dbInternalBridge;
            dbHost.registerHandle = (handle, meta) => weakSet(dbHandles, handle, meta);
            const dbFinalizers = typeof boot.FinalizationRegistry === "function"
                ? new boot.FinalizationRegistry((id) => {
                    try {
                        ops.op_vael_db_close_sync(id);
                    } catch {}
                })
                : null;
            dbHost.registerFinalizer = (handle, id) => {
                if (dbFinalizers === null || !boot.registryRegister) return null;
                const token = { __proto__: null };
                boot.registryRegister(dbFinalizers, handle, id, token);
                return token;
            };
            dbHost.unregisterFinalizer = (token) => {
                if (dbFinalizers !== null && token !== null && token !== undefined && boot.registryUnregister) boot.registryUnregister(dbFinalizers, token);
            };
            const dbCustomFinalizers = typeof boot.FinalizationRegistry === "function"
                ? new boot.FinalizationRegistry((cleanup) => {
                    try {
                        cleanup();
                    } catch {}
                })
                : null;
            dbHost.registerCustomFinalizer = (handle, cleanup) => {
                if (dbCustomFinalizers === null || !boot.registryRegister) return null;
                const token = { __proto__: null };
                boot.registryRegister(dbCustomFinalizers, handle, cleanup, token);
                return token;
            };
            dbHost.unregisterCustomFinalizer = (token) => {
                if (dbCustomFinalizers !== null && token !== null && token !== undefined && boot.registryUnregister) boot.registryUnregister(dbCustomFinalizers, token);
            };
            const db = installDb(boot.objectFreeze(dbHost));
            const migrateHost = boot.objectCreate(null);
            migrateHost.ops = ops;
            migrateHost.isProxy = isProxy;
            migrateHost.DbError = db.DbError;
            migrateHost.objectFreeze = boot.objectFreeze;
            migrateHost.objectHasOwn = boot.bootObjectHasOwn ?? boot.hasOwn;
            migrateHost.bootObjectHasOwn = boot.bootObjectHasOwn ?? boot.hasOwn;
            migrateHost.bootArrayIsArray = boot.bootArrayIsArray ?? boot.isArray ?? boot.arrayIsArray;
            migrateHost.callNativeOp = dbInternalBridge.callNativeOp;
            migrateHost.pinPromise = dbInternalBridge.pinPromise;
            migrateHost.dbInternalBridge = dbInternalBridge;
            migrateHost.bootObjectGetPrototypeOf = boot.bootObjectGetPrototypeOf ?? boot.objectGetPrototypeOf;
            migrateHost.bootObjectKeys = boot.bootObjectKeys ?? boot.objectKeys;
            migrateHost.bootObjectGetOwnPropertyDescriptor = boot.objectGetOwnPropertyDescriptor;
            migrateHost.bootStringCharCodeAt = boot.bootStringCharCodeAt;
            migrateHost.bootReflectApply = boot.reflectApply;
            migrateHost.bootObjectDefineProperty = boot.objectDefineProperty;
            migrateHost.bootNumber = boot.toNativeNumber;
            migrateHost.bootString = boot.String ?? boot.toNativeString;
            migrateHost.bootBigInt = boot.NativeBigInt;
            migrateHost.bootObjectCreate = boot.objectCreate ?? boot.create;
            migrateHost.bootWeakMap = boot.makeWeakMap;
            migrateHost.bootDateNow = boot.dateNow;
            migrateHost.weakMapGet = boot.weakMapGet;
            migrateHost.weakMapSet = boot.weakMapSet;
            migrateHost.bootSetTimeout = boot.setTimeout;
            migrateHost.bootClearTimeout = boot.clearTimeout;
            migrateHost.bootNumberIsSafeInteger = boot.bootNumberIsSafeInteger ?? boot.isSafeInteger;
            migrateHost.bootMathRandom = boot.mathRandom;
            migrateHost.bootPromise = boot.Promise;
            migrateHost.getHandle = (handle) => weakGet(dbHandles, handle);
            const migrate = installMigrate(boot.objectFreeze(migrateHost));
            return { __proto__: null, db, migrate };
        })
        "#,
    )?;
    let install_db: Function<'js> = ctx.eval(vaeljs_builtins::db::INSTALLER_SOURCE)?;
    let install_migrate: Function<'js> = ctx.eval(vaeljs_builtins::db::MIGRATE_INSTALLER_SOURCE)?;
    let is_proxy_fn = Function::new(ctx.clone(), |v: Value<'_>| v.is_proxy())?;
    let bundle: Object<'js> = setup.call((ops, is_proxy_fn, install_db, install_migrate, boot))?;
    let db_obj: Object<'js> = bundle.get("db")?;
    let migrate_obj: Object<'js> = bundle.get("migrate")?;
    Ok((db_obj, migrate_obj))
}
