//! Engine-neutral synchronous SQLite backend shared by the V8 and QuickJS
//! `node:sqlite` implementations.
//!
//! The crate performs no JavaScript work. Engine crates convert their values
//! into [`SqlValue`] and their callbacks into the traits defined here. Every
//! connection keeps VaelJS's mandatory sandbox authorizer installed; a user
//! authorizer can only narrow that policy.

#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

use std::collections::HashMap;
use std::ffi::CString;
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::config::DbConfig;
use rusqlite::functions::{Aggregate, Context as FunctionContext, FunctionFlags, WindowAggregate};
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit as SqliteLimit;
use rusqlite::types::{ToSql, ToSqlOutput, Value, ValueRef};
use rusqlite::{Connection as SqliteConnection, OpenFlags, Statement, StatementStatus, ffi};

/// Maximum number of rows a single statement call may return.
pub const MAX_ROWS: usize = 100_000;
/// Maximum binding and row payload bytes charged per call.
pub const MAX_BYTES: usize = 32 * 1024 * 1024;
/// Maximum SQL text length in bytes.
pub const MAX_SQL_BYTES: usize = 1024 * 1024;
/// Maximum database file (or `:memory:` image) size in bytes.
pub const MAX_DB_FILE_BYTES: u64 = 128 * 1024 * 1024;
/// SQLite's default page size, used to translate [`MAX_DB_FILE_BYTES`] into
/// `PRAGMA max_page_count` pages.
const SQLITE_PAGE_SIZE: u64 = 4096;
/// Hard upper bound on the number of pages a database may allocate.
const MAX_DB_PAGES: u64 = MAX_DB_FILE_BYTES / SQLITE_PAGE_SIZE;
/// Maximum open databases per JavaScript runtime.
pub const MAX_OPEN_DBS: usize = 32;
/// Maximum live statements per database.
pub const MAX_STATEMENTS: usize = 256;
/// Maximum user-defined functions and aggregates per database.
pub const MAX_FUNCTIONS: usize = 64;
/// Maximum busy timeout accepted from JavaScript in milliseconds.
pub const MAX_BUSY_MS: u32 = 60_000;

const PROGRESS_INTERVAL: i32 = 1_000;
const PROGRESS_BUDGET: usize = 10_000;
const MAX_BACKUP_STEPS: usize = 1_000_000;

/// A SQLite scalar value with no engine-specific representation.
#[derive(Clone, Debug, PartialEq)]
pub enum SqlValue {
    /// SQL `NULL`.
    Null,
    /// Signed 64-bit integer.
    Integer(i64),
    /// IEEE-754 double.
    Real(f64),
    /// UTF-8 text.
    Text(String),
    /// Arbitrary bytes.
    Blob(Vec<u8>),
}

impl ToSql for SqlValue {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            Self::Null => ToSqlOutput::Owned(Value::Null),
            Self::Integer(value) => ToSqlOutput::Owned(Value::Integer(*value)),
            Self::Real(value) => ToSqlOutput::Owned(Value::Real(*value)),
            Self::Text(value) => ToSqlOutput::Borrowed(ValueRef::Text(value.as_bytes())),
            Self::Blob(value) => ToSqlOutput::Borrowed(ValueRef::Blob(value)),
        })
    }
}

/// Error category mapped to a JavaScript error class and code by an engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorKind {
    /// SQLite reported an error (`ERR_SQLITE_ERROR`).
    Sqlite,
    /// A JavaScript argument has the wrong type (`ERR_INVALID_ARG_TYPE`).
    InvalidArgType,
    /// A JavaScript argument has an invalid value (`ERR_INVALID_ARG_VALUE`).
    InvalidArgValue,
    /// A numeric value is out of range (`ERR_OUT_OF_RANGE`).
    OutOfRange,
    /// The database or statement is in the wrong state (`ERR_INVALID_STATE`).
    InvalidState,
    /// The operation is not permitted by the connection's security policy
    /// (`ERR_ACCESS_DENIED`).
    AccessDenied,
    /// A JavaScript callback raised or returned an invalid value.
    Callback,
}

/// Engine-neutral SQLite error.
#[derive(Clone, Debug)]
pub struct Error {
    kind: ErrorKind,
    message: String,
    errcode: Option<i32>,
    errstr: Option<String>,
}

impl Error {
    /// Creates an error with the supplied category and message.
    #[must_use]
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            errcode: None,
            errstr: None,
        }
    }

    /// Attaches the SQLite primary/extended result code and its description.
    #[must_use]
    pub fn with_sqlite_code(mut self, code: i32, description: impl Into<String>) -> Self {
        self.errcode = Some(code);
        self.errstr = Some(description.into());
        self
    }

    /// Returns the error category.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Returns the human-readable message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Returns the SQLite extended result code, when this is a SQLite failure.
    #[must_use]
    pub fn errcode(&self) -> Option<i32> {
        self.errcode
    }

    /// Returns the SQLite result-code description, when available.
    #[must_use]
    pub fn errstr(&self) -> Option<&str> {
        self.errstr.as_deref()
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        let mut sqlite_code = None;
        let message = match &error {
            rusqlite::Error::SqliteFailure(code, Some(message)) if !message.is_empty() => {
                sqlite_code = Some(code.extended_code);
                message.clone()
            }
            rusqlite::Error::SqliteFailure(code, _) if code.extended_code == ffi::SQLITE_AUTH => {
                sqlite_code = Some(code.extended_code);
                "not authorized".to_owned()
            }
            rusqlite::Error::SqliteFailure(code, _) => {
                sqlite_code = Some(code.extended_code);
                sqlite_errstr(code.extended_code)
            }
            rusqlite::Error::InvalidParameterName(name) => {
                format!("Unknown named parameter '{name}'")
            }
            rusqlite::Error::InvalidParameterCount(count, expected) => {
                format!("Wrong number of parameters ({count} for {expected})")
            }
            other => other.to_string(),
        };
        let mut converted = Self::new(ErrorKind::Sqlite, message);
        if let Some(code) = sqlite_code {
            converted.errcode = Some(code);
            converted.errstr = Some(sqlite_errstr(code));
        }
        converted
    }
}

/// Returns SQLite's English description for a result code.
fn sqlite_errstr(code: i32) -> String {
    // SAFETY: `sqlite3_errstr` returns a pointer to a static NUL-terminated
    // string for any result code.
    unsafe {
        let pointer = ffi::sqlite3_errstr(code);
        if pointer.is_null() {
            return String::new();
        }
        std::ffi::CStr::from_ptr(pointer)
            .to_string_lossy()
            .into_owned()
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::new(ErrorKind::Sqlite, error.to_string())
    }
}

/// Result alias used throughout the crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Security ceilings applied to a connection. A caller may lower a limit but
/// never raise it above these values.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Maximum string or BLOB length in bytes.
    pub length: u64,
    /// Maximum SQL text length in bytes.
    pub sql_length: u64,
    /// Maximum columns.
    pub column: u64,
    /// Maximum expression depth.
    pub expr_depth: u64,
    /// Maximum compound-select terms.
    pub compound_select: u64,
    /// Maximum bytecode instructions.
    pub vdbe_op: u64,
    /// Maximum function arguments.
    pub function_arg: u64,
    /// Maximum attached databases. One transient slot is required by VACUUM;
    /// explicit ATTACH remains denied by the authorizer.
    pub attach: u64,
    /// Maximum LIKE pattern length.
    pub like_pattern_length: u64,
    /// Maximum statement variables.
    pub variable_number: u64,
    /// Maximum trigger recursion depth.
    pub trigger_depth: u64,
}

impl Limits {
    /// Returns the VaelJS security ceilings, which also act as defaults.
    #[must_use]
    pub const fn secure_defaults() -> Self {
        Self {
            length: MAX_BYTES as u64,
            sql_length: MAX_SQL_BYTES as u64,
            column: 2000,
            expr_depth: 1000,
            compound_select: 500,
            vdbe_op: 250_000_000,
            function_arg: 1000,
            attach: 1,
            like_pattern_length: 50_000,
            variable_number: 4096,
            trigger_depth: 1000,
        }
    }

    /// Looks up a limit by its Node.js property name.
    #[must_use]
    pub fn ceiling(&self, name: &str) -> Option<u64> {
        Some(match name {
            "length" => self.length,
            "sqlLength" => self.sql_length,
            "column" => self.column,
            "exprDepth" => self.expr_depth,
            "compoundSelect" => self.compound_select,
            "vdbeOp" => self.vdbe_op,
            "functionArg" => self.function_arg,
            "attach" => self.attach,
            "likePatternLength" => self.like_pattern_length,
            "variableNumber" => self.variable_number,
            "triggerDepth" => self.trigger_depth,
            _ => return None,
        })
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::secure_defaults()
    }
}

/// Options accepted when opening a database.
#[derive(Clone, Debug)]
pub struct OpenOptions {
    /// Open with read-only access.
    pub read_only: bool,
    /// Enforce foreign keys.
    pub foreign_keys: bool,
    /// Permit double-quoted string literals.
    pub double_quotes: bool,
    /// Busy timeout in milliseconds.
    pub timeout_ms: u32,
    /// Enable the defensive configuration.
    pub defensive: bool,
    /// Disallow filesystem paths other than `:memory:`.
    pub memory_only: bool,
    /// Initial limits, clamped to [`Limits::secure_defaults`].
    pub limits: Limits,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            read_only: false,
            foreign_keys: true,
            double_quotes: false,
            timeout_ms: 0,
            defensive: true,
            memory_only: false,
            limits: Limits::secure_defaults(),
        }
    }
}

/// One named or positional binding.
#[derive(Clone, Debug)]
pub struct Binding {
    /// Parameter name including its `:`, `@`, or `$` prefix.
    pub name: String,
    /// Bound value.
    pub value: SqlValue,
}

/// All bindings for one statement call.
#[derive(Clone, Debug, Default)]
pub struct Bindings {
    /// Named parameters.
    pub named: Vec<Binding>,
    /// Positional parameters.
    pub positional: Vec<SqlValue>,
    /// Accept bare names for prefixed parameters.
    pub bare: bool,
    /// Return integers as BigInt.
    pub big_ints: bool,
    /// Ignore named parameters that the statement does not use.
    pub allow_unknown: bool,
    /// Statement-owner identifier. Distinct `StatementSync` instances with
    /// identical SQL use distinct prepared-statement cache entries so their
    /// statistics never alias. Zero means "no owner".
    pub instance: u64,
}

/// Statement operation requested by JavaScript.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueryKind {
    /// Validate and prepare the first statement.
    Prepare,
    /// Return all rows.
    All,
    /// Return the first row.
    Get,
    /// Execute a change statement.
    Run,
    /// Return all rows for an iterator.
    Iterate,
    /// Return column metadata.
    Columns,
}

/// Column metadata returned by [`Connection::query`].
#[derive(Clone, Debug, Default)]
pub struct Column {
    /// SQLite column name.
    pub name: String,
    /// Source column name, if any.
    pub column: Option<String>,
    /// Source database name, if any.
    pub database: Option<String>,
    /// Source table name, if any.
    pub table: Option<String>,
    /// Declared type, if any.
    pub type_name: Option<String>,
}

/// Output of one statement operation.
#[derive(Clone, Debug, Default)]
pub struct Output {
    /// Whether the connection is inside a transaction.
    pub transaction: bool,
    /// Database file location.
    pub location: Option<String>,
    /// First-statement SQL text.
    pub source: Option<String>,
    /// SQL with bound values expanded.
    pub expanded: Option<String>,
    /// Column metadata.
    pub columns: Vec<Column>,
    /// Result column names.
    pub names: Vec<String>,
    /// Result rows.
    pub rows: Vec<Vec<SqlValue>>,
    /// Changed-row count for `run`.
    pub changes: Option<SqlValue>,
    /// Last inserted row id for `run`.
    pub last_insert_rowid: Option<SqlValue>,
}

/// Scalar function options.
#[derive(Clone, Copy, Debug, Default)]
pub struct FunctionOptions {
    /// Deterministic function.
    pub deterministic: bool,
    /// Direct-only function.
    pub direct_only: bool,
    /// Variadic function.
    pub varargs: bool,
    /// Declared argument count when not variadic.
    pub n_arg: i32,
}

/// A JavaScript scalar callback.
pub trait ScalarCallback: Send + Sync {
    /// Invokes the callback with SQLite arguments.
    fn call(&self, args: &[SqlValue]) -> std::result::Result<SqlValue, String>;
}

/// A JavaScript aggregate callback.
pub trait AggregateCallback: Send + Sync {
    /// Produces the initial accumulator.
    fn start(&self) -> std::result::Result<SqlValue, String>;
    /// Folds one row into the accumulator.
    fn step(&self, acc: SqlValue, args: &[SqlValue]) -> std::result::Result<SqlValue, String>;
    /// Removes one row from the accumulator.
    fn inverse(&self, acc: SqlValue, args: &[SqlValue]) -> std::result::Result<SqlValue, String>;
    /// Produces the final result.
    fn result(&self, acc: SqlValue) -> std::result::Result<SqlValue, String>;
}

/// Authorizer request passed to a JavaScript callback.
#[derive(Clone, Debug)]
pub struct AuthEvent {
    /// Raw SQLite action code.
    pub action: i32,
    /// First action argument.
    pub arg1: Option<String>,
    /// Second action argument.
    pub arg2: Option<String>,
    /// Database name.
    pub database: Option<String>,
    /// Trigger or view name.
    pub accessor: Option<String>,
}

type UserAuthorizer = Arc<dyn Fn(AuthEvent) -> std::result::Result<i32, String> + Send + Sync>;

struct AuthorizerSlot {
    user: Option<UserAuthorizer>,
    /// Internal schema-restore operations (deserialize) are not guest SQL and
    /// bypass both the baseline and user policy for their duration.
    bypass: bool,
}

type CallbackError = Arc<Mutex<Option<Error>>>;

fn callback_error_slot() -> CallbackError {
    Arc::new(Mutex::new(None))
}

fn set_callback_error(slot: &CallbackError, message: String) {
    if let Ok(mut error) = slot.lock()
        && error.is_none()
    {
        *error = Some(Error::new(ErrorKind::Callback, message));
    }
}

/// A live SQLite connection.
pub struct Connection {
    conn: SqliteConnection,
    path: String,
    read_only: bool,
    memory_only: bool,
    ceilings: Limits,
    progress: Arc<AtomicUsize>,
    authorizer: Arc<Mutex<AuthorizerSlot>>,
    callback_error: CallbackError,
    functions: usize,
    /// Per-`StatementSync` execution counters. SQLite's own `stmt_status`
    /// values are per prepared statement, and the prepared-statement cache may
    /// share one statement between several JavaScript owners (or evict it), so
    /// counters are harvested per execution and accumulated here by owner.
    statement_stats: HashMap<u64, StatementCounters>,
}

/// Cumulative execution counters for one `StatementSync` owner.
#[derive(Clone, Copy, Debug, Default)]
struct StatementCounters {
    fullscan_steps: i64,
    sort: i64,
    autoindex: i64,
    vm_steps: i64,
    reprepare: i64,
    run: i64,
    filter_hit: i64,
    filter_miss: i64,
    memused: i64,
}

impl StatementCounters {
    fn slot(&mut self, counter: &str) -> Option<&mut i64> {
        Some(match counter {
            "fullscanStep" => &mut self.fullscan_steps,
            "sort" => &mut self.sort,
            "autoindex" => &mut self.autoindex,
            "vmStep" => &mut self.vm_steps,
            "reprepare" => &mut self.reprepare,
            "run" => &mut self.run,
            "filterHit" => &mut self.filter_hit,
            "filterMiss" => &mut self.filter_miss,
            "memused" => &mut self.memused,
            _ => return None,
        })
    }

    fn get(&self, counter: &str) -> Option<i64> {
        Some(match counter {
            "fullscanStep" => self.fullscan_steps,
            "sort" => self.sort,
            "autoindex" => self.autoindex,
            "vmStep" => self.vm_steps,
            "reprepare" => self.reprepare,
            "run" => self.run,
            "filterHit" => self.filter_hit,
            "filterMiss" => self.filter_miss,
            "memused" => self.memused,
            _ => return None,
        })
    }

    fn accumulate(&mut self, deltas: &Self) {
        self.fullscan_steps += deltas.fullscan_steps;
        self.sort += deltas.sort;
        self.autoindex += deltas.autoindex;
        self.vm_steps += deltas.vm_steps;
        self.reprepare += deltas.reprepare;
        self.run += deltas.run;
        self.filter_hit += deltas.filter_hit;
        self.filter_miss += deltas.filter_miss;
        // `memused` is a gauge, not a counter: keep the latest observation.
        self.memused = deltas.memused;
    }

    fn zero(&mut self) {
        *self = Self::default();
    }
}

/// SQLite statement status counters tracked per owner, in `stat()` order.
const STATEMENT_COUNTERS: [(&str, StatementStatus); 9] = [
    ("fullscanStep", StatementStatus::FullscanStep),
    ("sort", StatementStatus::Sort),
    ("autoindex", StatementStatus::AutoIndex),
    ("vmStep", StatementStatus::VmStep),
    ("reprepare", StatementStatus::RePrepare),
    ("run", StatementStatus::Run),
    ("filterMiss", StatementStatus::FilterMiss),
    ("filterHit", StatementStatus::FilterHit),
    ("memused", StatementStatus::MemUsed),
];

struct ScalarAdapter {
    callback: Arc<dyn ScalarCallback>,
    error: CallbackError,
}

fn read_function_args(context: &FunctionContext<'_>) -> rusqlite::Result<Vec<SqlValue>> {
    let mut args = Vec::with_capacity(context.len());
    let mut budget = MAX_BYTES;
    for index in 0..context.len() {
        let value = match context.get_raw(index) {
            ValueRef::Null => SqlValue::Null,
            ValueRef::Integer(value) => SqlValue::Integer(value),
            ValueRef::Real(value) => SqlValue::Real(value),
            ValueRef::Text(bytes) => SqlValue::Text(String::from_utf8_lossy(bytes).into_owned()),
            ValueRef::Blob(bytes) => SqlValue::Blob(bytes.to_vec()),
        };
        let size = match &value {
            SqlValue::Text(text) => text.len(),
            SqlValue::Blob(bytes) => bytes.len(),
            _ => 0,
        };
        budget = budget.checked_sub(24 + size).ok_or_else(|| {
            rusqlite::Error::SqliteFailure(
                ffi::Error::new(ffi::SQLITE_TOOBIG),
                Some("SQLite function arguments exceed 32 MiB".to_owned()),
            )
        })?;
        args.push(value);
    }
    Ok(args)
}

fn user_function_error(error: CallbackError, message: String) -> rusqlite::Error {
    set_callback_error(&error, message);
    rusqlite::Error::SqliteFailure(
        ffi::Error::new(ffi::SQLITE_ERROR),
        Some("JavaScript function failed".to_owned()),
    )
}

impl ScalarAdapter {
    fn invoke(&self, context: &FunctionContext<'_>) -> rusqlite::Result<SqlValue> {
        let args = read_function_args(context)?;
        self.callback
            .call(&args)
            .map_err(|message| user_function_error(Arc::clone(&self.error), message))
    }
}

impl AggregateAdapter {
    fn args(&self, context: &FunctionContext<'_>) -> rusqlite::Result<Vec<SqlValue>> {
        read_function_args(context)
    }
}

struct AggregateAdapter {
    callback: Arc<dyn AggregateCallback>,
    error: CallbackError,
    window: bool,
}

impl Aggregate<SqlValue, SqlValue> for AggregateAdapter {
    fn init(&self, _: &mut FunctionContext<'_>) -> rusqlite::Result<SqlValue> {
        self.callback
            .start()
            .map_err(|message| user_function_error(Arc::clone(&self.error), message))
    }

    fn step(
        &self,
        context: &mut FunctionContext<'_>,
        accumulator: &mut SqlValue,
    ) -> rusqlite::Result<()> {
        let args = self.args(context)?;
        *accumulator = self
            .callback
            .step(accumulator.clone(), &args)
            .map_err(|message| user_function_error(Arc::clone(&self.error), message))?;
        Ok(())
    }

    fn finalize(
        &self,
        _: &mut FunctionContext<'_>,
        accumulator: Option<SqlValue>,
    ) -> rusqlite::Result<SqlValue> {
        let accumulator = match accumulator {
            Some(value) => value,
            None => self
                .callback
                .start()
                .map_err(|message| user_function_error(Arc::clone(&self.error), message))?,
        };
        self.callback
            .result(accumulator)
            .map_err(|message| user_function_error(Arc::clone(&self.error), message))
    }
}

impl WindowAggregate<SqlValue, SqlValue> for AggregateAdapter {
    fn value(&self, accumulator: Option<&mut SqlValue>) -> rusqlite::Result<SqlValue> {
        let value = match accumulator {
            Some(value) => value.clone(),
            None => self
                .callback
                .start()
                .map_err(|message| user_function_error(Arc::clone(&self.error), message))?,
        };
        self.callback
            .result(value)
            .map_err(|message| user_function_error(Arc::clone(&self.error), message))
    }

    fn inverse(
        &self,
        context: &mut FunctionContext<'_>,
        accumulator: &mut SqlValue,
    ) -> rusqlite::Result<()> {
        let args = self.args(context)?;
        if self.window {
            *accumulator = self
                .callback
                .inverse(accumulator.clone(), &args)
                .map_err(|message| user_function_error(Arc::clone(&self.error), message))?;
        }
        Ok(())
    }
}

impl Connection {
    /// Opens a database with the supplied options.
    #[must_use = "the connection should be stored or dropped explicitly"]
    pub fn open(path: &str, options: &OpenOptions) -> Result<Self> {
        if path.is_empty() || path.contains('\0') || path.starts_with("file:") {
            return Err(Error::new(
                ErrorKind::InvalidArgType,
                "Expected a SQLite filesystem path or :memory:",
            ));
        }
        if options.memory_only && path != ":memory:" {
            return Err(Error::new(
                ErrorKind::InvalidState,
                "SQLite filesystem access is disabled",
            ));
        }
        if options.timeout_ms > MAX_BUSY_MS {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                "SQLite resource limit exceeded",
            ));
        }
        if options.memory_only && !options.defensive {
            return Err(Error::new(
                ErrorKind::AccessDenied,
                "defensive mode cannot be disabled while SQLite filesystem access is disabled",
            ));
        }
        let access = if options.read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
        };
        let mut conn = SqliteConnection::open_with_flags(path, access)?;
        conn.busy_timeout(Duration::from_millis(u64::from(options.timeout_ms)))?;
        // Extension loading is never permitted, regardless of the SQLite
        // compile-time `SQLITE_ENABLE_LOAD_EXTENSION` default.
        // SAFETY: the handle is live; `sqlite3_enable_load_extension` only
        // flips the connection's load-extension flags.
        unsafe {
            ffi::sqlite3_enable_load_extension(conn.handle(), 0);
        }
        for (flag, enabled) in [
            (DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, options.foreign_keys),
            (DbConfig::SQLITE_DBCONFIG_DQS_DDL, options.double_quotes),
            (DbConfig::SQLITE_DBCONFIG_DQS_DML, options.double_quotes),
            (DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false),
            (DbConfig::SQLITE_DBCONFIG_DEFENSIVE, options.defensive),
            (DbConfig::SQLITE_DBCONFIG_ENABLE_FTS3_TOKENIZER, false),
        ] {
            conn.set_db_config(flag, enabled)?;
        }
        // ATTACH cannot create or write database files. SQLite temporarily
        // restores these flags inside `VACUUM`, whose transient attach of the
        // empty filename remains allowed by the baseline authorizer.
        for (flag, enabled) in [
            (DbConfig::SQLITE_DBCONFIG_ENABLE_ATTACH_CREATE, false),
            (DbConfig::SQLITE_DBCONFIG_ENABLE_ATTACH_WRITE, false),
        ] {
            conn.set_db_config(flag, enabled)?;
        }
        let ceilings = Limits::secure_defaults();
        let authorizer = Arc::new(Mutex::new(AuthorizerSlot {
            user: None,
            bypass: false,
        }));
        let callback_error = callback_error_slot();
        install_limits(&conn, &options.limits, &ceilings)?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        // Detect malformed database pages early. This is connection-local
        // hardening against corrupt images passed to `deserialize()`.
        conn.pragma_update(None, "cell_size_check", "ON")?;
        apply_size_limits(&conn)?;
        conn.set_prepared_statement_cache_capacity(MAX_STATEMENTS);

        let deny_attach = options.memory_only || options.read_only;
        let hook_slot = Arc::clone(&authorizer);
        let hook_error = Arc::clone(&callback_error);
        conn.authorizer(Some(move |context: AuthContext<'_>| {
            authorize(&context, &hook_slot, &hook_error, deny_attach)
        }))?;

        let progress = Arc::new(AtomicUsize::new(PROGRESS_BUDGET));
        let remaining = Arc::clone(&progress);
        conn.progress_handler(
            PROGRESS_INTERVAL,
            Some(move || {
                let left = remaining.load(Ordering::Relaxed).saturating_sub(1);
                remaining.store(left, Ordering::Relaxed);
                left == 0
            }),
        )?;

        Ok(Self {
            conn,
            path: path.to_owned(),
            read_only: options.read_only,
            memory_only: options.memory_only,
            ceilings,
            progress,
            authorizer,
            callback_error,
            functions: 0,
            statement_stats: HashMap::new(),
        })
    }

    /// Closes the connection, finalizing every cached statement.
    pub fn close(self) {
        drop(self);
    }

    /// Returns whether this connection is in autocommit mode.
    #[must_use]
    pub fn is_transaction(&self) -> bool {
        !self.conn.is_autocommit()
    }

    /// Returns the file path of a schema, or `None` for in-memory schemas.
    #[must_use]
    pub fn location(&self, database: &str) -> Option<String> {
        if database == "main" {
            return self
                .conn
                .path()
                .filter(|path| !path.is_empty())
                .map(str::to_owned);
        }
        let name = CString::new(database).ok()?;
        // SAFETY: the handle is live and `name` is NUL-terminated. SQLite
        // returns a pointer owned by the connection, valid until it closes.
        let pointer = unsafe { ffi::sqlite3_db_filename(self.conn.handle(), name.as_ptr()) };
        if pointer.is_null() {
            return None;
        }
        // SAFETY: SQLite returns a NUL-terminated UTF-8 filename or NULL.
        let value = unsafe { std::ffi::CStr::from_ptr(pointer) }.to_str().ok()?;
        (!value.is_empty()).then(|| value.to_owned())
    }

    /// Executes one or more SQL statements.
    pub fn exec(&mut self, sql: &str) -> Result<()> {
        self.prepare_reset(sql)?;
        let result = self.conn.execute_batch(sql).map_err(Error::from);
        self.finish_operation()?;
        result
    }

    /// Prepares, binds, and runs one statement operation.
    pub fn query(
        &mut self,
        kind: QueryKind,
        sql: &str,
        bindings: &Bindings,
        persistent: bool,
    ) -> Result<Output> {
        let result = self.query_inner(kind, sql, bindings, persistent);
        if let Some(error) = self.take_callback_error() {
            return Err(error);
        }
        result
    }

    fn query_inner(
        &mut self,
        kind: QueryKind,
        sql: &str,
        bindings: &Bindings,
        _persistent: bool,
    ) -> Result<Output> {
        self.prepare_reset(sql)?;
        if sql.contains('\0') {
            return Err(Error::new(
                ErrorKind::InvalidArgType,
                "SQL text cannot contain NUL",
            ));
        }
        if sql.len() > MAX_SQL_BYTES {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                "SQLite resource limit exceeded",
            ));
        }
        let mut output = Output::default();
        let source = if kind == QueryKind::Prepare {
            statement_source(&self.conn, sql)?
        } else {
            sql
        };
        if kind == QueryKind::Prepare {
            output.source = Some(source.to_owned());
        }

        let mut cached;
        let mut uncached;
        let instance = bindings.instance;
        let statement = if kind == QueryKind::Prepare {
            uncached = self.conn.prepare(source)?;
            &mut uncached
        } else {
            cached = self.conn.prepare_cached(source)?;
            &mut cached
        };
        bind(statement, bindings)?;
        output.expanded = statement.expanded_sql();
        if kind == QueryKind::Prepare {
            return self.finish_output(output);
        }
        if kind == QueryKind::Columns {
            output.columns = statement
                .columns_with_metadata()
                .zip(statement.columns())
                .map(|(meta, decl)| Column {
                    name: meta.name().to_owned(),
                    column: meta.origin_name().map(str::to_owned),
                    database: meta.database_name().map(str::to_owned),
                    table: meta.table_name().map(str::to_owned),
                    type_name: decl.decl_type().map(str::to_owned),
                })
                .collect();
            return self.finish_output(output);
        }

        // SQLite's `stmt_status` values live on the prepared statement, which
        // the cache may share between JavaScript owners or evict. Reset before
        // the execution and harvest the deltas afterwards so each owner's
        // counters are accurate without rewriting the SQL.
        if instance != 0 {
            for (_, status) in STATEMENT_COUNTERS {
                statement.reset_status(status);
            }
        }

        let mut budget = MAX_BYTES;
        {
            let mut rows = statement.raw_query();
            let mut stepped = 0usize;
            while let Some(row) = rows.next()? {
                stepped += 1;
                if stepped > MAX_ROWS {
                    return Err(Error::new(
                        ErrorKind::OutOfRange,
                        "SQLite row limit exceeded",
                    ));
                }
                if kind == QueryKind::Run {
                    continue;
                }
                let current = row.as_ref();
                if stepped == 1 {
                    output.names = current.column_names().map(str::to_owned).collect();
                }
                let mut values = Vec::with_capacity(current.column_count());
                for index in 0..current.column_count() {
                    values.push(read_value(
                        row.get_ref(index)?,
                        &mut budget,
                        bindings.big_ints,
                    )?);
                }
                output.rows.push(values);
                if kind == QueryKind::Get {
                    break;
                }
            }
        }
        if instance != 0 {
            let mut deltas = StatementCounters::default();
            for (name, status) in STATEMENT_COUNTERS {
                let value = i64::from(statement.get_status(status));
                if let Some(slot) = deltas.slot(name) {
                    *slot = value;
                }
            }
            self.statement_stats
                .entry(instance)
                .or_default()
                .accumulate(&deltas);
        }
        if kind == QueryKind::Run {
            output.changes = Some(read_value(
                ValueRef::Integer(self.conn.changes() as i64),
                &mut budget,
                bindings.big_ints,
            )?);
            output.last_insert_rowid = Some(read_value(
                ValueRef::Integer(self.conn.last_insert_rowid()),
                &mut budget,
                bindings.big_ints,
            )?);
        }
        self.finish_output(output)
    }

    /// Returns a statement status counter, optionally resetting it.
    pub fn stat(&mut self, sql: &str, counter: &str, reset: bool, instance: u64) -> Result<i64> {
        self.prepare_reset(sql)?;
        let status = match counter {
            "fullscanStep" => StatementStatus::FullscanStep,
            "sort" => StatementStatus::Sort,
            "autoindex" => StatementStatus::AutoIndex,
            "vmStep" => StatementStatus::VmStep,
            "reprepare" => StatementStatus::RePrepare,
            "run" => StatementStatus::Run,
            "filterMiss" => StatementStatus::FilterMiss,
            "filterHit" => StatementStatus::FilterHit,
            "memused" => StatementStatus::MemUsed,
            _ => {
                self.finish_operation()?;
                return Err(Error::new(
                    ErrorKind::InvalidArgValue,
                    "The \"counter\" argument is not a valid statistic name.",
                ));
            }
        };
        if instance != 0 {
            let value = {
                let counters = self.statement_stats.entry(instance).or_default();
                let value = counters.get(counter).unwrap_or_default();
                if reset
                    && counter != "memused"
                    && let Some(slot) = counters.slot(counter)
                {
                    *slot = 0;
                }
                value
            };
            self.finish_operation()?;
            return Ok(value);
        }
        let result = (|| {
            let statement = self.conn.prepare_cached(sql)?;
            Ok::<_, Error>(i64::from(if reset {
                statement.reset_status(status)
            } else {
                statement.get_status(status)
            }))
        })();
        self.finish_operation()?;
        result
    }

    /// Resets all resettable statement counters.
    pub fn reset_stats(&mut self, sql: &str, instance: u64) -> Result<()> {
        self.prepare_reset(sql)?;
        if instance != 0 {
            if let Some(counters) = self.statement_stats.get_mut(&instance) {
                counters.zero();
            }
            self.finish_operation()?;
            return Ok(());
        }
        let result = (|| {
            let statement = self.conn.prepare_cached(sql)?;
            for status in [
                StatementStatus::FullscanStep,
                StatementStatus::Sort,
                StatementStatus::AutoIndex,
                StatementStatus::VmStep,
                StatementStatus::RePrepare,
                StatementStatus::Run,
                StatementStatus::FilterMiss,
                StatementStatus::FilterHit,
            ] {
                statement.reset_status(status);
            }
            Ok::<_, Error>(())
        })();
        self.finish_operation()?;
        result
    }

    /// Drops the statistics accumulated for a finalized `StatementSync`.
    pub fn close_statement(&mut self, instance: u64) {
        if instance != 0 {
            self.statement_stats.remove(&instance);
        }
    }

    /// Reads one connection limit.
    pub fn limit(&self, name: &str) -> Result<u64> {
        let limit = limit_by_name(name).ok_or_else(|| {
            Error::new(ErrorKind::InvalidArgValue, "The limit name is not valid.")
        })?;
        Ok(u64::try_from(self.conn.limit(limit)?).unwrap_or_default())
    }

    /// Sets one connection limit, clamped to the VaelJS ceiling.
    pub fn set_limit(&mut self, name: &str, value: Option<u64>) -> Result<u64> {
        let limit = limit_by_name(name).ok_or_else(|| {
            Error::new(ErrorKind::InvalidArgValue, "The limit name is not valid.")
        })?;
        let ceiling = self.ceilings.ceiling(name).unwrap_or(0);
        let requested = value.unwrap_or(ceiling);
        if requested > i32::MAX as u64 {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                "Limit value must be a non-negative integer or Infinity.",
            ));
        }
        let requested = requested.min(ceiling);
        self.conn.set_limit(limit, requested as i32)?;
        Ok(requested)
    }

    /// Enables or disables the defensive configuration.
    ///
    /// Disabling defensive mode is rejected while the connection is limited to
    /// memory-only access: without a filesystem sandbox the defensive
    /// protections against schema and shadow-table corruption are mandatory.
    pub fn set_defensive(&mut self, active: bool) -> Result<()> {
        if !active && self.memory_only {
            return Err(Error::new(
                ErrorKind::AccessDenied,
                "defensive mode cannot be disabled while SQLite filesystem access is disabled",
            ));
        }
        self.conn
            .set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, active)?;
        Ok(())
    }

    /// Serializes a schema to a byte image.
    pub fn serialize(&mut self, database: &str) -> Result<Vec<u8>> {
        if let Ok(mut slot) = self.authorizer.lock() {
            slot.bypass = true;
        }
        let size_check = self.ensure_serialized_size(database);
        if let Ok(mut slot) = self.authorizer.lock() {
            slot.bypass = false;
        }
        size_check?;
        let data = self.conn.serialize(database)?;
        let bytes: &[u8] = &data;
        if bytes.len() > MAX_BYTES {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                "SQLite serialized image exceeds 32 MiB",
            ));
        }
        Ok(bytes.to_vec())
    }

    /// Returns the serialized byte size of a schema without allocating a copy.
    fn ensure_serialized_size(&self, database: &str) -> Result<()> {
        let pragma = format!(
            "SELECT page_count * page_size FROM pragma_page_count({}), pragma_page_size({})",
            sql_string_literal(database),
            sql_string_literal(database)
        );
        let size: i64 = self
            .conn
            .query_row(&pragma, [], |row| row.get(0))
            .unwrap_or(0);
        if size > MAX_BYTES as i64 {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                "SQLite serialized image exceeds 32 MiB",
            ));
        }
        Ok(())
    }

    /// Replaces a schema with a serialized byte image.
    pub fn deserialize(&mut self, bytes: &[u8], database: &str) -> Result<()> {
        if bytes.len() > MAX_BYTES {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                "SQLite serialized image exceeds 32 MiB",
            ));
        }
        if !bytes.starts_with(b"SQLite format 3\0") {
            return Err(Error::new(ErrorKind::Sqlite, "file is not a database"));
        }
        if let Ok(mut slot) = self.authorizer.lock() {
            slot.bypass = true;
        }
        let result = self.conn.deserialize_read_exact(
            database,
            Cursor::new(bytes),
            bytes.len(),
            self.read_only,
        );
        if let Ok(mut slot) = self.authorizer.lock() {
            slot.bypass = false;
        }
        result?;
        enforce_size_limit(&self.conn)?;
        Ok(())
    }

    /// Installs or clears the user authorizer. VaelJS's baseline policy always
    /// runs first and cannot be relaxed.
    pub fn set_user_authorizer(&self, callback: Option<UserAuthorizer>) {
        if let Ok(mut slot) = self.authorizer.lock() {
            slot.user = callback;
        }
    }

    /// Registers a scalar function.
    pub fn create_function(
        &mut self,
        name: &str,
        options: FunctionOptions,
        callback: Arc<dyn ScalarCallback>,
    ) -> Result<()> {
        self.check_function_budget(name)?;
        let n_arg = if options.varargs {
            -1
        } else {
            options.n_arg.max(0)
        };
        let mut flags = FunctionFlags::default();
        if options.deterministic {
            flags |= FunctionFlags::SQLITE_DETERMINISTIC;
        }
        if options.direct_only {
            flags |= FunctionFlags::SQLITE_DIRECTONLY;
        }
        let adapter = ScalarAdapter {
            callback,
            error: Arc::clone(&self.callback_error),
        };
        self.conn
            .create_scalar_function(name, n_arg, flags, move |context| adapter.invoke(context))?;
        self.functions += 1;
        Ok(())
    }

    /// Registers an aggregate or window aggregate function.
    pub fn create_aggregate(
        &mut self,
        name: &str,
        options: FunctionOptions,
        window: bool,
        callback: Arc<dyn AggregateCallback>,
    ) -> Result<()> {
        self.check_function_budget(name)?;
        let n_arg = if options.varargs {
            -1
        } else {
            options.n_arg.max(0)
        };
        let mut flags = FunctionFlags::default();
        if options.deterministic {
            flags |= FunctionFlags::SQLITE_DETERMINISTIC;
        }
        if options.direct_only {
            flags |= FunctionFlags::SQLITE_DIRECTONLY;
        }
        let adapter = AggregateAdapter {
            callback,
            error: Arc::clone(&self.callback_error),
            window,
        };
        if window {
            self.conn
                .create_window_function(name, n_arg, flags, adapter)?;
        } else {
            self.conn
                .create_aggregate_function(name, n_arg, flags, adapter)?;
        }
        self.functions += 1;
        Ok(())
    }

    /// Runs an online backup into a destination path.
    pub fn backup(
        &self,
        destination: &str,
        source_name: &str,
        target_name: &str,
        rate: i32,
        mut progress: impl FnMut(u32, u32) -> Result<()>,
    ) -> Result<u32> {
        if destination.is_empty() || destination.contains('\0') || destination.starts_with("file:")
        {
            return Err(Error::new(
                ErrorKind::InvalidArgType,
                "Expected a SQLite filesystem path or :memory:",
            ));
        }
        if rate <= 0 {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                "The \"options.rate\" argument must be a positive integer.",
            ));
        }
        if self.memory_only && destination != ":memory:" {
            return Err(Error::new(
                ErrorKind::InvalidState,
                "SQLite filesystem access is disabled",
            ));
        }
        let mut target = SqliteConnection::open_with_flags(
            destination,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )?;
        target.pragma_update(None, "max_page_count", MAX_DB_PAGES as i64)?;
        target.set_prepared_statement_cache_capacity(0);
        let backup = Backup::new_with_names(&self.conn, source_name, &mut target, target_name)?;
        let mut steps = 0usize;
        let mut busy = 0usize;
        let mut backoff = 0u32;
        loop {
            steps += 1;
            if steps > MAX_BACKUP_STEPS {
                return Err(Error::new(
                    ErrorKind::OutOfRange,
                    "SQLite backup step limit exceeded",
                ));
            }
            let result = backup.step(rate)?;
            let progress_state = backup.progress();
            progress(
                u32::try_from(progress_state.pagecount).unwrap_or_default(),
                u32::try_from(progress_state.remaining).unwrap_or_default(),
            )?;
            match result {
                StepResult::Done => break,
                StepResult::More => {
                    busy = 0;
                    backoff = 0;
                }
                StepResult::Busy | StepResult::Locked => {
                    busy += 1;
                    if busy > 2_000 {
                        return Err(Error::new(ErrorKind::Sqlite, "SQLite backup is busy"));
                    }
                    // Yield instead of spinning. Capped exponential backoff
                    // keeps the total wait bounded while another connection
                    // finishes its write.
                    backoff = backoff.saturating_add(1).min(64);
                    std::thread::sleep(Duration::from_micros(u64::from(500 + backoff * 250)));
                }
                _ => {}
            }
        }
        Ok(u32::try_from(backup.progress().pagecount).unwrap_or_default())
    }

    /// Returns and clears any callback error raised during the last operation.
    #[must_use]
    pub fn take_callback_error(&self) -> Option<Error> {
        self.callback_error
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
    }

    /// Returns whether the connection was opened in memory-only mode.
    #[must_use]
    pub fn memory_only(&self) -> bool {
        self.memory_only
    }

    /// Returns the path used to open the connection.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    fn check_function_budget(&mut self, name: &str) -> Result<()> {
        if self.functions >= MAX_FUNCTIONS {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                format!("SQLite function limit ({MAX_FUNCTIONS}) exceeded"),
            ));
        }
        if name.is_empty() || name.contains('\0') {
            return Err(Error::new(
                ErrorKind::InvalidArgValue,
                "Function name must be a non-empty string without NUL",
            ));
        }
        Ok(())
    }

    fn prepare_reset(&self, sql: &str) -> Result<()> {
        if sql.contains('\0') {
            return Err(Error::new(
                ErrorKind::InvalidArgType,
                "SQL text cannot contain NUL",
            ));
        }
        if sql.len() > MAX_SQL_BYTES {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                "SQLite resource limit exceeded",
            ));
        }
        self.progress.store(PROGRESS_BUDGET, Ordering::Relaxed);
        if let Ok(mut slot) = self.callback_error.lock() {
            *slot = None;
        }
        Ok(())
    }

    fn finish_output(&self, output: Output) -> Result<Output> {
        self.finish_operation()?;
        Ok(output)
    }

    fn finish_operation(&self) -> Result<()> {
        if let Some(error) = self.take_callback_error() {
            return Err(error);
        }
        Ok(())
    }
}

fn install_limits(conn: &SqliteConnection, requested: &Limits, ceilings: &Limits) -> Result<()> {
    for (name, limit) in [
        ("length", SqliteLimit::SQLITE_LIMIT_LENGTH),
        ("sqlLength", SqliteLimit::SQLITE_LIMIT_SQL_LENGTH),
        ("column", SqliteLimit::SQLITE_LIMIT_COLUMN),
        ("exprDepth", SqliteLimit::SQLITE_LIMIT_EXPR_DEPTH),
        ("compoundSelect", SqliteLimit::SQLITE_LIMIT_COMPOUND_SELECT),
        ("vdbeOp", SqliteLimit::SQLITE_LIMIT_VDBE_OP),
        ("functionArg", SqliteLimit::SQLITE_LIMIT_FUNCTION_ARG),
        ("attach", SqliteLimit::SQLITE_LIMIT_ATTACHED),
        (
            "likePatternLength",
            SqliteLimit::SQLITE_LIMIT_LIKE_PATTERN_LENGTH,
        ),
        ("variableNumber", SqliteLimit::SQLITE_LIMIT_VARIABLE_NUMBER),
        ("triggerDepth", SqliteLimit::SQLITE_LIMIT_TRIGGER_DEPTH),
    ] {
        let ceiling = ceilings.ceiling(name).unwrap_or(0);
        let raw = requested.ceiling(name).unwrap_or(ceiling);
        // Validate the caller's request before clamping, otherwise an
        // out-of-range value silently becomes the ceiling.
        if raw > i32::MAX as u64 {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                "Limit value must be a non-negative integer or Infinity.",
            ));
        }
        let value = raw.min(ceiling);
        conn.set_limit(limit, value as i32)?;
    }
    Ok(())
}

/// Applies the per-connection maximum database size. In-memory and virtual
/// databases may not support `SQLITE_FCNTL_SIZE_LIMIT`; that is not an error.
fn enforce_size_limit(conn: &SqliteConnection) -> Result<()> {
    let main = CString::new("main").expect("fixed schema name");
    let mut limit: ffi::sqlite3_int64 = MAX_BYTES as ffi::sqlite3_int64;
    // SAFETY: the handle is live and `main` is NUL-terminated. SQLite reads the
    // 64-bit size limit from `limit` for the duration of the call.
    let code = unsafe {
        ffi::sqlite3_file_control(
            conn.handle(),
            main.as_ptr(),
            ffi::SQLITE_FCNTL_SIZE_LIMIT,
            (&raw mut limit).cast(),
        )
    };
    if code == ffi::SQLITE_OK || code == ffi::SQLITE_NOTFOUND {
        Ok(())
    } else {
        Err(Error::from(rusqlite::Error::SqliteFailure(
            ffi::Error::new(code),
            Some("SQLite size limit is unavailable".to_owned()),
        )))
    }
}

/// Applies every available SQLite database-size bound to `conn`.
///
/// `SQLITE_FCNTL_SIZE_LIMIT` only bounds memdb `:memory:` databases, so
/// `PRAGMA max_page_count` is also set as a connection-level hard cap that
/// covers file-backed databases and btree-layered in-memory databases.
fn apply_size_limits(conn: &SqliteConnection) -> Result<()> {
    enforce_size_limit(conn)?;
    conn.pragma_update(None, "max_page_count", MAX_DB_PAGES as i64)?;
    Ok(())
}

/// Escapes a string as a single-quoted SQL string literal.
fn sql_string_literal(value: &str) -> String {
    let mut literal = String::with_capacity(value.len() + 2);
    literal.push('\'');
    for character in value.chars() {
        if character == '\'' {
            literal.push('\'');
        }
        literal.push(character);
    }
    literal.push('\'');
    literal
}

fn limit_by_name(name: &str) -> Option<SqliteLimit> {
    Some(match name {
        "length" => SqliteLimit::SQLITE_LIMIT_LENGTH,
        "sqlLength" => SqliteLimit::SQLITE_LIMIT_SQL_LENGTH,
        "column" => SqliteLimit::SQLITE_LIMIT_COLUMN,
        "exprDepth" => SqliteLimit::SQLITE_LIMIT_EXPR_DEPTH,
        "compoundSelect" => SqliteLimit::SQLITE_LIMIT_COMPOUND_SELECT,
        "vdbeOp" => SqliteLimit::SQLITE_LIMIT_VDBE_OP,
        "functionArg" => SqliteLimit::SQLITE_LIMIT_FUNCTION_ARG,
        "attach" => SqliteLimit::SQLITE_LIMIT_ATTACHED,
        "likePatternLength" => SqliteLimit::SQLITE_LIMIT_LIKE_PATTERN_LENGTH,
        "variableNumber" => SqliteLimit::SQLITE_LIMIT_VARIABLE_NUMBER,
        "triggerDepth" => SqliteLimit::SQLITE_LIMIT_TRIGGER_DEPTH,
        _ => return None,
    })
}

fn statement_source<'a>(conn: &SqliteConnection, sql: &'a str) -> Result<&'a str> {
    let input = CString::new(sql)
        .map_err(|_| Error::new(ErrorKind::InvalidArgType, "SQL text cannot contain NUL"))?;
    let mut statement = std::ptr::null_mut();
    let mut tail = std::ptr::null();
    // SAFETY: the connection is borrowed for this call, `input` is
    // NUL-terminated, and SQLite owns any returned statement until finalized.
    let (code, consumed) = unsafe {
        let code = ffi::sqlite3_prepare_v3(
            conn.handle(),
            input.as_ptr(),
            input.as_bytes_with_nul().len() as i32,
            0,
            &raw mut statement,
            &raw mut tail,
        );
        let consumed = if statement.is_null() || tail.is_null() {
            None
        } else {
            Some(tail.offset_from(input.as_ptr()) as usize)
        };
        ffi::sqlite3_finalize(statement);
        (code, consumed)
    };
    if code != ffi::SQLITE_OK {
        // SAFETY: the handle is live and the returned message is owned by the
        // connection and valid until the next SQLite call.
        let message = unsafe {
            let pointer = ffi::sqlite3_errmsg(conn.handle());
            if pointer.is_null() {
                None
            } else {
                std::ffi::CStr::from_ptr(pointer)
                    .to_str()
                    .ok()
                    .map(str::to_owned)
            }
        };
        return Err(Error::from(rusqlite::Error::SqliteFailure(
            ffi::Error::new(code),
            message,
        )));
    }
    consumed
        .and_then(|end| sql.get(..end))
        .ok_or_else(|| Error::new(ErrorKind::InvalidArgValue, "SQL text contains no statement"))
}

fn read_value(value: ValueRef<'_>, budget: &mut usize, big_ints: bool) -> Result<SqlValue> {
    let size = match value {
        ValueRef::Blob(bytes) | ValueRef::Text(bytes) => bytes.len(),
        _ => 0,
    };
    *budget = budget
        .checked_sub(24 + size)
        .ok_or_else(|| Error::new(ErrorKind::OutOfRange, "SQLite payload exceeds 32 MiB"))?;
    Ok(match value {
        ValueRef::Null => SqlValue::Null,
        ValueRef::Integer(value) if big_ints => SqlValue::Integer(value),
        ValueRef::Integer(value) if value.unsigned_abs() > (1u64 << 53) - 1 => {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                format!("Value is too large to be represented as a JavaScript number: {value}"),
            ));
        }
        ValueRef::Integer(value) => SqlValue::Real(value as f64),
        ValueRef::Real(value) => SqlValue::Real(value),
        ValueRef::Text(bytes) => SqlValue::Text(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => SqlValue::Blob(bytes.to_vec()),
    })
}

fn bind(statement: &mut Statement<'_>, bindings: &Bindings) -> Result<()> {
    statement.clear_bindings();
    let count = statement.parameter_count();
    let mut used = vec![false; count + 1];
    let mut budget = MAX_BYTES;
    for binding in &bindings.named {
        budget = budget.checked_sub(binding.name.len()).ok_or_else(|| {
            Error::new(ErrorKind::OutOfRange, "SQLite binding data exceeds 32 MiB")
        })?;
        let exact = statement.parameter_index(binding.name.as_str())?;
        let index = if exact.is_none()
            && bindings.bare
            && !binding.name.starts_with([':', '$', '@', '?'])
        {
            let mut matches = (1..=count).filter(|&index| {
                statement.parameter_name(index).is_some_and(|parameter| {
                    parameter.starts_with([':', '$', '@'])
                        && parameter.get(1..) == Some(binding.name.as_str())
                })
            });
            let first = matches.next();
            if matches.next().is_some() {
                return Err(Error::new(
                    ErrorKind::InvalidState,
                    "Ambiguous bare named SQLite parameter",
                ));
            }
            first
        } else {
            exact
        };
        let index = match index {
            Some(index) => index,
            None if bindings.allow_unknown => continue,
            None => {
                return Err(Error::new(
                    ErrorKind::InvalidState,
                    format!("Unknown named parameter '{}'", binding.name),
                ));
            }
        };
        used[index] = true;
        statement.raw_bind_parameter(index, charge(&binding.value, &mut budget)?)?;
    }
    let mut positions = (1..=count)
        .filter(|&index| {
            !used[index]
                && statement
                    .parameter_name(index)
                    .is_none_or(|name| name.starts_with('?'))
        })
        .collect::<Vec<_>>()
        .into_iter();
    for value in &bindings.positional {
        let index = positions.next().ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidState,
                "Too many positional SQLite parameters",
            )
        })?;
        statement.raw_bind_parameter(index, charge(value, &mut budget)?)?;
    }
    Ok(())
}

fn charge(value: &SqlValue, budget: &mut usize) -> Result<Value> {
    let size = match value {
        SqlValue::Text(text) => text.len(),
        SqlValue::Blob(bytes) => bytes.len(),
        _ => 0,
    };
    *budget = budget
        .checked_sub(24 + size)
        .ok_or_else(|| Error::new(ErrorKind::OutOfRange, "SQLite binding data exceeds 32 MiB"))?;
    Ok(match value {
        SqlValue::Null => Value::Null,
        SqlValue::Integer(value) => Value::Integer(*value),
        SqlValue::Real(value) => Value::Real(*value),
        SqlValue::Text(value) => Value::Text(value.clone()),
        SqlValue::Blob(value) => Value::Blob(value.clone()),
    })
}

fn authorize(
    context: &AuthContext<'_>,
    slot: &Arc<Mutex<AuthorizerSlot>>,
    error: &CallbackError,
    deny_attach: bool,
) -> Authorization {
    let event = auth_event(context);
    let (bypass, user) = match slot.lock() {
        Ok(slot) => (slot.bypass, slot.user.as_ref().map(Arc::clone)),
        Err(_) => (false, None),
    };
    if bypass {
        return Authorization::Allow;
    }
    if baseline_denies(&event, deny_attach) {
        return Authorization::Deny;
    }
    let Some(user) = user else {
        return Authorization::Allow;
    };
    match user(event) {
        Ok(0) => Authorization::Allow,
        Ok(1) => Authorization::Deny,
        Ok(2) => Authorization::Ignore,
        Ok(code) => {
            set_callback_error(
                error,
                format!("Authorizer callback returned a invalid authorization code {code}"),
            );
            Authorization::Deny
        }
        Err(message) => {
            set_callback_error(error, message);
            Authorization::Deny
        }
    }
}

fn baseline_denies(event: &AuthEvent, deny_attach: bool) -> bool {
    match event.action {
        // SQLite passes no filename for non-literal `ATTACH` targets (expressions,
        // bound parameters, function calls), so any `ATTACH` that is not the
        // empty-filename transient attach used internally by `VACUUM` is
        // rejected. Memory-only and read-only connections reject every
        // `ATTACH`, including `VACUUM`'s transient attach.
        ffi::SQLITE_ATTACH => deny_attach || event.arg1.as_deref() != Some(""),
        ffi::SQLITE_DETACH => true,
        ffi::SQLITE_PRAGMA => {
            let name = event.arg1.as_deref().unwrap_or_default();
            !allowed_pragma(name, event.arg2.is_some())
        }
        ffi::SQLITE_FUNCTION => event
            .arg2
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("load_extension")),
        _ => false,
    }
}

fn allowed_pragma(name: &str, has_argument: bool) -> bool {
    let in_list = |names: &[&str]| names.iter().any(|item| name.eq_ignore_ascii_case(item));
    in_list(&[
        "application_id",
        "defer_foreign_keys",
        "foreign_keys",
        "foreign_key_check",
        "foreign_key_list",
        "index_info",
        "index_list",
        "index_xinfo",
        "integrity_check",
        "quick_check",
        "table_info",
        "table_list",
        "table_xinfo",
        "user_version",
    ]) || (!has_argument
        && in_list(&[
            "busy_timeout",
            "cell_size_check",
            "collation_list",
            "compile_options",
            "database_list",
            "encoding",
            "freelist_count",
            "function_list",
            "journal_mode",
            "module_list",
            "page_count",
            "page_size",
            "pragma_list",
            "schema_version",
            "temp_store",
            "trusted_schema",
        ]))
}

fn transaction_operation_name(operation: rusqlite::hooks::TransactionOperation) -> &'static str {
    match operation {
        rusqlite::hooks::TransactionOperation::Begin => "BEGIN",
        rusqlite::hooks::TransactionOperation::Release => "RELEASE",
        rusqlite::hooks::TransactionOperation::Rollback => "ROLLBACK",
        _ => "UNKNOWN",
    }
}

fn auth_event(context: &AuthContext<'_>) -> AuthEvent {
    use AuthAction::{
        AlterTable, Analyze, Attach, CreateIndex, CreateTable, CreateTempIndex, CreateTempTable,
        CreateTempTrigger, CreateTempView, CreateTrigger, CreateView, CreateVtable, Delete, Detach,
        DropIndex, DropTable, DropTempIndex, DropTempTable, DropTempTrigger, DropTempView,
        DropTrigger, DropView, DropVtable, Function, Insert, Pragma, Read, Recursive, Reindex,
        Savepoint, Select, Transaction, Unknown, Update,
    };
    let action = match context.action {
        Unknown { code, .. } => code,
        CreateIndex { .. } => ffi::SQLITE_CREATE_INDEX,
        CreateTable { .. } => ffi::SQLITE_CREATE_TABLE,
        CreateTempIndex { .. } => ffi::SQLITE_CREATE_TEMP_INDEX,
        CreateTempTable { .. } => ffi::SQLITE_CREATE_TEMP_TABLE,
        CreateTempTrigger { .. } => ffi::SQLITE_CREATE_TEMP_TRIGGER,
        CreateTempView { .. } => ffi::SQLITE_CREATE_TEMP_VIEW,
        CreateTrigger { .. } => ffi::SQLITE_CREATE_TRIGGER,
        CreateView { .. } => ffi::SQLITE_CREATE_VIEW,
        Delete { .. } => ffi::SQLITE_DELETE,
        DropIndex { .. } => ffi::SQLITE_DROP_INDEX,
        DropTable { .. } => ffi::SQLITE_DROP_TABLE,
        DropTempIndex { .. } => ffi::SQLITE_DROP_TEMP_INDEX,
        DropTempTable { .. } => ffi::SQLITE_DROP_TEMP_TABLE,
        DropTempTrigger { .. } => ffi::SQLITE_DROP_TEMP_TRIGGER,
        DropTempView { .. } => ffi::SQLITE_DROP_TEMP_VIEW,
        DropTrigger { .. } => ffi::SQLITE_DROP_TRIGGER,
        DropView { .. } => ffi::SQLITE_DROP_VIEW,
        Insert { .. } => ffi::SQLITE_INSERT,
        Pragma { .. } => ffi::SQLITE_PRAGMA,
        Read { .. } => ffi::SQLITE_READ,
        Select => ffi::SQLITE_SELECT,
        Transaction { .. } => ffi::SQLITE_TRANSACTION,
        Savepoint { .. } => ffi::SQLITE_SAVEPOINT,
        Update { .. } => ffi::SQLITE_UPDATE,
        Attach { .. } => ffi::SQLITE_ATTACH,
        Detach { .. } => ffi::SQLITE_DETACH,
        AlterTable { .. } => ffi::SQLITE_ALTER_TABLE,
        Reindex { .. } => ffi::SQLITE_REINDEX,
        Analyze { .. } => ffi::SQLITE_ANALYZE,
        CreateVtable { .. } => ffi::SQLITE_CREATE_VTABLE,
        DropVtable { .. } => ffi::SQLITE_DROP_VTABLE,
        Function { .. } => ffi::SQLITE_FUNCTION,
        Recursive => ffi::SQLITE_RECURSIVE,
        _ => 0,
    };
    let (arg1, arg2) = match context.action {
        Unknown { arg1, arg2, .. } => (arg1, arg2),
        CreateIndex {
            index_name,
            table_name,
        }
        | CreateTempIndex {
            index_name,
            table_name,
        }
        | DropIndex {
            index_name,
            table_name,
        }
        | DropTempIndex {
            index_name,
            table_name,
        } => (Some(index_name), Some(table_name)),
        CreateTable { table_name }
        | CreateTempTable { table_name }
        | DropTable { table_name }
        | DropTempTable { table_name }
        | Insert { table_name }
        | Delete { table_name }
        | Analyze { table_name } => (Some(table_name), None),
        CreateTempTrigger {
            trigger_name,
            table_name,
        }
        | CreateTrigger {
            trigger_name,
            table_name,
        }
        | DropTempTrigger {
            trigger_name,
            table_name,
        }
        | DropTrigger {
            trigger_name,
            table_name,
        } => (Some(trigger_name), Some(table_name)),
        CreateTempView { view_name }
        | CreateView { view_name }
        | DropTempView { view_name }
        | DropView { view_name } => (Some(view_name), None),
        Pragma {
            pragma_name,
            pragma_value,
        } => (Some(pragma_name), pragma_value),
        Read {
            table_name,
            column_name,
        }
        | Update {
            table_name,
            column_name,
        } => (Some(table_name), Some(column_name)),
        Attach { filename } => (Some(filename), None),
        Detach { database_name } => (Some(database_name), None),
        Reindex { index_name } => (Some(index_name), None),
        CreateVtable {
            table_name,
            module_name,
        }
        | DropVtable {
            table_name,
            module_name,
        } => (Some(table_name), Some(module_name)),
        Function { function_name } => (None, Some(function_name)),
        Savepoint {
            operation,
            savepoint_name,
        } => (
            Some(savepoint_name),
            Some(transaction_operation_name(operation)),
        ),
        Transaction { operation } => (Some(transaction_operation_name(operation)), None),
        AlterTable {
            database_name,
            table_name,
        } => (Some(database_name), Some(table_name)),
        Select | Recursive => (None, None),
        _ => (None, None),
    };
    AuthEvent {
        action,
        arg1: arg1.map(str::to_owned),
        arg2: arg2.map(str::to_owned),
        database: context.database_name.map(str::to_owned),
        accessor: context.accessor.map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> Connection {
        Connection::open(":memory:", &OpenOptions::default()).expect("open in-memory database")
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let unique = format!(
            "vaeljs-sqlite-{}-{}-{name}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        );
        std::env::temp_dir().join(unique)
    }

    #[test]
    fn attach_is_denied_for_expressions_empty_names_and_parameters() {
        let mut conn = Connection::open(
            ":memory:",
            &OpenOptions {
                memory_only: true,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        for sql in [
            "ATTACH '' AS attached",
            "ATTACH ('/tmp/vaeljs-attach.db' || '') AS attached",
        ] {
            assert!(conn.exec(sql).is_err(), "{sql} must be denied");
        }
        let bindings = Bindings {
            positional: vec![SqlValue::Text("/tmp/vaeljs-attach.db".to_owned())],
            ..Bindings::default()
        };
        assert!(
            conn.query(QueryKind::Run, "ATTACH ? AS attached", &bindings, false)
                .is_err()
        );

        let mut read_only = Connection::open(
            ":memory:",
            &OpenOptions {
                read_only: true,
                ..OpenOptions::default()
            },
        )
        .expect("open read-only in-memory database");
        assert!(read_only.exec("ATTACH '' AS attached").is_err());
    }

    #[test]
    fn vacuum_transient_attach_still_works_on_writable_connections() {
        let mut conn = memory();
        conn.exec("CREATE TABLE items (id INTEGER)").unwrap();
        conn.exec("INSERT INTO items VALUES (1)").unwrap();
        conn.exec("VACUUM")
            .expect("VACUUM uses the empty-name transient attach");
    }

    #[test]
    fn c_layer_hardening_is_applied() {
        let conn = memory();
        let mut out = 0i32;
        // SAFETY: the handle is live and the out-pointer is valid for the call.
        let load = unsafe {
            ffi::sqlite3_db_config(conn.conn.handle(), 1005, -1, (&raw mut out).cast::<i32>())
        };
        assert_eq!(load & 0xff, ffi::SQLITE_OK);
        assert_eq!(out, 0, "load extension must be disabled");

        let mut attach_create = 1i32;
        let mut attach_write = 1i32;
        // SAFETY: the handle is live and each out-pointer is valid.
        unsafe {
            ffi::sqlite3_db_config(
                conn.conn.handle(),
                ffi::SQLITE_DBCONFIG_ENABLE_ATTACH_CREATE,
                -1,
                (&raw mut attach_create).cast::<i32>(),
            );
            ffi::sqlite3_db_config(
                conn.conn.handle(),
                ffi::SQLITE_DBCONFIG_ENABLE_ATTACH_WRITE,
                -1,
                (&raw mut attach_write).cast::<i32>(),
            );
        }
        assert_eq!(attach_create, 0);
        assert_eq!(attach_write, 0);

        let check: i64 = conn
            .conn
            .query_row("PRAGMA cell_size_check", [], |row| row.get(0))
            .expect("cell_size_check is readable");
        assert_eq!(check, 1);
        assert!(
            conn.conn
                .query_row("SELECT load_extension('x')", [], |row| row.get::<_, i64>(0))
                .is_err()
        );
    }

    #[test]
    fn empty_table_aggregates_start_before_result() {
        struct Sum;
        impl AggregateCallback for Sum {
            fn start(&self) -> std::result::Result<SqlValue, String> {
                Ok(SqlValue::Integer(0))
            }
            fn step(
                &self,
                acc: SqlValue,
                args: &[SqlValue],
            ) -> std::result::Result<SqlValue, String> {
                let SqlValue::Integer(total) = acc else {
                    return Err("bad accumulator".to_owned());
                };
                let SqlValue::Integer(value) = args[0] else {
                    return Err("bad value".to_owned());
                };
                Ok(SqlValue::Integer(total + value))
            }
            fn inverse(
                &self,
                acc: SqlValue,
                args: &[SqlValue],
            ) -> std::result::Result<SqlValue, String> {
                self.step(acc, args)
            }
            fn result(&self, acc: SqlValue) -> std::result::Result<SqlValue, String> {
                Ok(acc)
            }
        }

        let mut conn = memory();
        conn.create_aggregate(
            "vael_sum",
            FunctionOptions {
                n_arg: 1,
                ..FunctionOptions::default()
            },
            false,
            Arc::new(Sum),
        )
        .unwrap();
        conn.exec("CREATE TABLE items (id INTEGER)").unwrap();
        let output = conn
            .query(
                QueryKind::Get,
                "SELECT vael_sum(id) AS total FROM items",
                &Bindings::default(),
                false,
            )
            .unwrap();
        assert_eq!(output.rows[0][0], SqlValue::Real(0.0));
    }

    #[test]
    fn authorizer_distinguishes_transactions_and_alter_table_arguments() {
        let mut conn = memory();
        let events = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&events);
        conn.set_user_authorizer(Some(Arc::new(move |event| {
            captured.lock().unwrap().push(event);
            Ok(0)
        })));
        conn.exec("CREATE TABLE items (id INTEGER)").unwrap();
        conn.exec("BEGIN").unwrap();
        conn.exec("COMMIT").unwrap();
        conn.exec("SAVEPOINT sp").unwrap();
        conn.exec("RELEASE sp").unwrap();
        conn.exec("ALTER TABLE items RENAME TO entries").unwrap();

        let events = events.lock().unwrap();
        let transaction = events
            .iter()
            .find(|event| event.action == ffi::SQLITE_TRANSACTION)
            .expect("transaction authorizer event");
        assert_eq!(transaction.arg1.as_deref(), Some("BEGIN"));
        let savepoint = events
            .iter()
            .find(|event| event.action == ffi::SQLITE_SAVEPOINT)
            .expect("savepoint authorizer event");
        assert_eq!(savepoint.arg1.as_deref(), Some("sp"));
        let alter = events
            .iter()
            .find(|event| event.action == ffi::SQLITE_ALTER_TABLE)
            .expect("alter-table authorizer event");
        assert_eq!(alter.arg1.as_deref(), Some("main"));
        assert_eq!(alter.arg2.as_deref(), Some("items"));
    }

    #[test]
    fn deserialize_honors_read_only_connections() {
        let mut source = memory();
        source
            .exec("CREATE TABLE items (id INTEGER); INSERT INTO items VALUES (1)")
            .unwrap();
        let image = source.serialize("main").unwrap();

        let path = temp_path("readonly");
        {
            let mut writer =
                Connection::open(path.to_str().expect("utf-8 path"), &OpenOptions::default())
                    .unwrap();
            writer.exec("CREATE TABLE seeded (id INTEGER)").unwrap();
        }
        let mut reader = Connection::open(
            path.to_str().expect("utf-8 path"),
            &OpenOptions {
                read_only: true,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        reader.deserialize(&image, "main").unwrap();
        assert!(
            reader.exec("INSERT INTO items VALUES (2)").is_err(),
            "read-only deserialized image must reject writes"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn limit_above_i32_max_is_rejected() {
        let mut conn = memory();
        let error = conn
            .set_limit("length", Some(i32::MAX as u64 + 1))
            .expect_err("limit above i32::MAX");
        assert_eq!(error.kind(), ErrorKind::OutOfRange);
    }

    #[test]
    fn open_rejects_out_of_range_limit_before_clamping() {
        let options = OpenOptions {
            limits: Limits {
                length: i32::MAX as u64 + 1,
                ..Limits::secure_defaults()
            },
            ..OpenOptions::default()
        };
        let error = Connection::open(":memory:", &options)
            .err()
            .expect("out-of-range initial limit must be rejected");
        assert_eq!(error.kind(), ErrorKind::OutOfRange);
    }

    #[test]
    fn max_page_count_caps_database_growth() {
        let mut conn = memory();
        // The sandbox authorizer deliberately hides `max_page_count` from
        // guest SQL, so the test reads it the way the connection itself does.
        if let Ok(mut slot) = conn.authorizer.lock() {
            slot.bypass = true;
        }
        let pages: i64 = conn
            .conn
            .query_row("PRAGMA max_page_count", [], |row| row.get(0))
            .expect("max_page_count is readable");
        assert_eq!(pages, MAX_DB_PAGES as i64);
        // Tighten the connection cap; an insert beyond it must fail rather
        // than grow the database without bound.
        conn.conn
            .pragma_update(None, "max_page_count", 8)
            .expect("lower max_page_count");
        if let Ok(mut slot) = conn.authorizer.lock() {
            slot.bypass = false;
        }
        conn.exec("CREATE TABLE payload (data BLOB)").unwrap();
        let error = conn
            .exec("INSERT INTO payload VALUES (zeroblob(65536))")
            .expect_err("growth past max_page_count must fail");
        let message = error.message().to_ascii_lowercase();
        assert!(
            message.contains("full") || message.contains("too big"),
            "{message}"
        );
    }

    #[test]
    fn defensive_cannot_be_disabled_in_memory_only_mode() {
        let mut conn = Connection::open(
            ":memory:",
            &OpenOptions {
                memory_only: true,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        let error = conn
            .set_defensive(false)
            .expect_err("defensive disable is refused");
        assert_eq!(error.kind(), ErrorKind::AccessDenied);
    }
}
