//! Engine-neutral synchronous SQLite backend shared by the V8 and QuickJS
//! `node:sqlite` implementations.
//!
//! The crate performs no JavaScript work. Engine crates convert their values
//! into [`SqlValue`] and their callbacks into the traits defined here. Every
//! connection keeps VaelJS's mandatory sandbox authorizer installed; a user
//! authorizer can only narrow that policy.

#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
/// Maximum JSON response bytes accepted from a JavaScript callback before
/// parsing. A 32 MiB blob expands to roughly 43 MiB of base64 plus JSON
/// framing, so 48 MiB admits every in-budget callback value while rejecting
/// oversized responses before `serde_json` or base64 decoding allocates.
pub const MAX_CALLBACK_JSON_BYTES: usize = 48 * 1024 * 1024;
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
    /// Unique monotonic streaming-cursor identifier for `iterate()`.
    /// Distinct from `instance` (the statement owner): starting a new
    /// cursor for the same statement invalidates the previous cursor id,
    /// while statistics are still charged to `instance`. Zero means
    /// "no cursor".
    pub cursor_id: u64,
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

/// A JavaScript callback failure, carrying the `ErrorKind` the engine should
/// surface (NSQL-04: oversized callback values are `OutOfRange`, not a
/// generic callback error).
#[derive(Clone, Debug)]
pub struct CallbackFailure {
    kind: ErrorKind,
    message: String,
}

impl CallbackFailure {
    /// Creates an ordinary callback failure (`ErrorKind::Callback`).
    #[must_use]
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Callback,
            message: message.into(),
        }
    }

    /// Creates a callback failure with an explicit error kind.
    #[must_use]
    pub fn with_kind(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// Returns the error kind to surface.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Returns the failure message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for CallbackFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for CallbackFailure {}

/// A JavaScript scalar callback.
pub trait ScalarCallback: Send + Sync {
    /// Invokes the callback with SQLite arguments.
    fn call(&self, args: &[SqlValue]) -> std::result::Result<SqlValue, CallbackFailure>;
}

/// A JavaScript aggregate callback. Accumulators are passed by reference so
/// the backend never clones a (potentially large) accumulator per row; the
/// engine adapters serialize it into the callback wire format as needed.
pub trait AggregateCallback: Send + Sync {
    /// Produces the initial accumulator.
    fn start(&self) -> std::result::Result<SqlValue, CallbackFailure>;
    /// Folds one row into the accumulator.
    fn step(
        &self,
        acc: &SqlValue,
        args: &[SqlValue],
    ) -> std::result::Result<SqlValue, CallbackFailure>;
    /// Removes one row from the accumulator.
    fn inverse(
        &self,
        acc: &SqlValue,
        args: &[SqlValue],
    ) -> std::result::Result<SqlValue, CallbackFailure>;
    /// Produces the final result.
    fn result(&self, acc: &SqlValue) -> std::result::Result<SqlValue, CallbackFailure>;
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
    /// A single plain `VACUUM` statement is executing: its transient
    /// empty-filename attach is allowed even on memory-only/read-only
    /// connections (NSQL-08). Scoped by [`VacuumGuard`] to that one
    /// statement; guest `ATTACH` stays denied everywhere else.
    vacuum: bool,
}

/// Restores the previous `vacuum` flag on drop, including early returns.
struct VacuumGuard {
    slot: Arc<Mutex<AuthorizerSlot>>,
    previous: bool,
}

impl VacuumGuard {
    fn enter(slot: &Arc<Mutex<AuthorizerSlot>>) -> Self {
        let previous = slot
            .lock()
            .map(|mut guard| {
                let previous = guard.vacuum;
                guard.vacuum = true;
                previous
            })
            .unwrap_or(false);
        Self {
            slot: Arc::clone(slot),
            previous,
        }
    }
}

impl Drop for VacuumGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.slot.lock() {
            guard.vacuum = self.previous;
        }
    }
}

/// Whether `statement` (a single statement, trailing `;` already removed by
/// the caller where applicable) is a plain `VACUUM` or `VACUUM <schema>`.
/// `VACUUM INTO ...` is deliberately not plain: its target attach must stay
/// denied.
fn is_plain_vacuum(statement: &str) -> bool {
    let Some(prefix) = statement.get(..6) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case("vacuum") {
        return false;
    }
    let rest = statement[6..].trim();
    if rest.is_empty() {
        return true;
    }
    if rest.eq_ignore_ascii_case("into") {
        return false;
    }
    rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_single_plain_vacuum(sql: &str) -> bool {
    let trimmed = sql.trim();
    let trimmed = trimmed.strip_suffix(';').unwrap_or(trimmed).trim();
    !trimmed.contains(';') && is_plain_vacuum(trimmed)
}

fn first_statement_is_plain_vacuum(sql: &str) -> bool {
    let first = sql.split(';').next().unwrap_or("");
    is_plain_vacuum(first.trim())
}

type CallbackError = Arc<Mutex<Option<Error>>>;

fn callback_error_slot() -> CallbackError {
    Arc::new(Mutex::new(None))
}

fn set_callback_error(slot: &CallbackError, message: String) {
    set_callback_error_with_kind(slot, ErrorKind::Callback, message);
}

fn set_callback_error_with_kind(slot: &CallbackError, kind: ErrorKind, message: String) {
    if let Ok(mut error) = slot.lock()
        && error.is_none()
    {
        *error = Some(Error::new(kind, message));
    }
}

/// Distinct registered user functions, keyed by
/// `(lower-cased name, effective arity, kind)` where kind is 0 = scalar,
/// 1 = aggregate, 2 = window. Re-registering an existing key replaces the
/// SQLite function without consuming another budget slot (NSQL-10).
type FunctionKey = (String, i32, u8);

/// A live streaming cursor for `StatementSync.iterate()` (NSQL-03). The
/// prepared statement is held through a raw `sqlite3_stmt` pointer because
/// rusqlite's `Statement` borrows the connection, which makes it impossible
/// to park a half-stepped statement inside the `Connection` that owns it.
/// The pointer is only dereferenced on the runtime thread while the owning
/// `Connection` is alive; the cursor is finalized on cursor close, on
/// statement close, and from `Connection::drop` at the latest.
struct RawCursor {
    stmt: std::ptr::NonNull<ffi::sqlite3_stmt>,
    names: Vec<String>,
    big_ints: bool,
    /// Statement-owner instance id statistics are charged to.
    owner: u64,
}

// SAFETY: same discipline as `JsCallbacks` in the engine crates — the raw
// statement pointer is only touched synchronously on the thread that owns
// the connection, never shared across threads.
unsafe impl Send for RawCursor {}
unsafe impl Sync for RawCursor {}

impl RawCursor {
    fn ptr(&self) -> *mut ffi::sqlite3_stmt {
        self.stmt.as_ptr()
    }
}

impl Drop for RawCursor {
    fn drop(&mut self) {
        // SAFETY: the statement is still owned by this cursor and its
        // connection is alive (cursors are cleared in `Connection::drop`
        // before the connection handle itself is dropped).
        unsafe {
            ffi::sqlite3_finalize(self.ptr());
        }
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
    functions: HashSet<FunctionKey>,
    /// Busy timeout configured at open; `backup()` re-reads the live
    /// `PRAGMA busy_timeout` and only uses this as a fallback.
    busy_timeout: Duration,
    /// Live `iterate()` cursors keyed by unique monotonic cursor id
    /// (NSQL-03, R2): at most one cursor per statement owner is active,
    /// and the total is capped at `MAX_STATEMENTS`.
    cursors: HashMap<u64, RawCursor>,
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

fn user_function_error(error: CallbackError, failure: CallbackFailure) -> rusqlite::Error {
    set_callback_error_with_kind(&error, failure.kind, failure.message);
    rusqlite::Error::SqliteFailure(
        ffi::Error::new(ffi::SQLITE_ERROR),
        Some("JavaScript function failed".to_owned()),
    )
}

/// Charges a value returned *from* JavaScript against the same `MAX_BYTES`
/// budget that bounds arguments flowing into JavaScript (NSQL-04). An
/// oversized scalar return or aggregate accumulator is rejected with
/// `ERR_OUT_OF_RANGE` instead of being handed to SQLite unchecked.
fn checked_callback_value(slot: &CallbackError, value: SqlValue) -> rusqlite::Result<SqlValue> {
    let size = match &value {
        SqlValue::Text(text) => text.len(),
        SqlValue::Blob(bytes) => bytes.len(),
        _ => 0,
    };
    if size > MAX_BYTES {
        set_callback_error_with_kind(
            slot,
            ErrorKind::OutOfRange,
            "SQLite callback value exceeds 32 MiB".to_owned(),
        );
        return Err(rusqlite::Error::SqliteFailure(
            ffi::Error::new(ffi::SQLITE_TOOBIG),
            Some("SQLite callback value exceeds 32 MiB".to_owned()),
        ));
    }
    Ok(value)
}

impl ScalarAdapter {
    fn invoke(&self, context: &FunctionContext<'_>) -> rusqlite::Result<SqlValue> {
        let args = read_function_args(context)?;
        let value = self
            .callback
            .call(&args)
            .map_err(|failure| user_function_error(Arc::clone(&self.error), failure))?;
        checked_callback_value(&self.error, value)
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
        let value = self
            .callback
            .start()
            .map_err(|failure| user_function_error(Arc::clone(&self.error), failure))?;
        checked_callback_value(&self.error, value)
    }

    fn step(
        &self,
        context: &mut FunctionContext<'_>,
        accumulator: &mut SqlValue,
    ) -> rusqlite::Result<()> {
        let args = self.args(context)?;
        let value = self
            .callback
            .step(accumulator, &args)
            .map_err(|failure| user_function_error(Arc::clone(&self.error), failure))?;
        *accumulator = checked_callback_value(&self.error, value)?;
        Ok(())
    }

    fn finalize(
        &self,
        _: &mut FunctionContext<'_>,
        accumulator: Option<SqlValue>,
    ) -> rusqlite::Result<SqlValue> {
        let started;
        let accumulator = match accumulator {
            Some(value) => value,
            None => {
                started = self
                    .callback
                    .start()
                    .map_err(|failure| user_function_error(Arc::clone(&self.error), failure))?;
                checked_callback_value(&self.error, started)?
            }
        };
        let value = self
            .callback
            .result(&accumulator)
            .map_err(|failure| user_function_error(Arc::clone(&self.error), failure))?;
        checked_callback_value(&self.error, value)
    }
}

impl WindowAggregate<SqlValue, SqlValue> for AggregateAdapter {
    fn value(&self, accumulator: Option<&mut SqlValue>) -> rusqlite::Result<SqlValue> {
        let started;
        let accumulator: &SqlValue = if let Some(value) = accumulator {
            value
        } else {
            started = self
                .callback
                .start()
                .map_err(|failure| user_function_error(Arc::clone(&self.error), failure))?;
            &started
        };
        let value = self
            .callback
            .result(accumulator)
            .map_err(|failure| user_function_error(Arc::clone(&self.error), failure))?;
        checked_callback_value(&self.error, value)
    }

    fn inverse(
        &self,
        context: &mut FunctionContext<'_>,
        accumulator: &mut SqlValue,
    ) -> rusqlite::Result<()> {
        let args = self.args(context)?;
        if self.window {
            let value = self
                .callback
                .inverse(accumulator, &args)
                .map_err(|failure| user_function_error(Arc::clone(&self.error), failure))?;
            *accumulator = checked_callback_value(&self.error, value)?;
        }
        Ok(())
    }
}

fn function_key(name: &str, n_arg: i32, kind: u8) -> FunctionKey {
    (name.to_ascii_lowercase(), n_arg, kind)
}

impl Drop for Connection {
    fn drop(&mut self) {
        // Finalize every live iterate() cursor while the connection handle
        // is still valid; field drops (which close the handle) run after.
        self.cursors.clear();
    }
}

/// Returns the live `PRAGMA busy_timeout` of a connection, falling back
/// to `fallback` when the pragma cannot be read.
fn pragma_busy_timeout(conn: &SqliteConnection, fallback: Duration) -> Duration {
    conn.query_row("PRAGMA busy_timeout", [], |row| row.get::<_, i64>(0))
        .map(|ms| Duration::from_millis(ms.max(0) as u64))
        .unwrap_or(fallback)
}

/// Temporarily clamps the busy timeouts of the backup source and target
/// connections around a single `Backup::step` (R2), restoring the
/// originals on drop. Without the clamp a step blocked on a locked
/// database could sleep inside SQLite's busy handler far past the
/// caller's overall backup deadline (the source connection may carry a
/// user-configured timeout of up to 60 s).
struct BusyTimeoutGuard {
    source_handle: *mut ffi::sqlite3,
    target_handle: *mut ffi::sqlite3,
    source_original_ms: i32,
    target_original_ms: i32,
}

fn duration_ms(timeout: Duration) -> i32 {
    i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX)
}

impl BusyTimeoutGuard {
    fn clamp(
        source_handle: *mut ffi::sqlite3,
        target_handle: *mut ffi::sqlite3,
        source_original: Duration,
        target_original: Duration,
        clamp: Duration,
    ) -> Self {
        let clamp_ms = duration_ms(clamp);
        // SAFETY: both handles are live for the whole backup (the guard
        // is confined to a single step inside `Connection::backup`), and
        // `sqlite3_busy_timeout` only sets the handle's busy handler.
        unsafe {
            ffi::sqlite3_busy_timeout(source_handle, clamp_ms);
            ffi::sqlite3_busy_timeout(target_handle, clamp_ms);
        }
        Self {
            source_handle,
            target_handle,
            source_original_ms: duration_ms(source_original),
            target_original_ms: duration_ms(target_original),
        }
    }
}

impl Drop for BusyTimeoutGuard {
    fn drop(&mut self) {
        // SAFETY: same confinement as `clamp`; restoring the original
        // busy handlers when the step scope exits, including on error.
        unsafe {
            ffi::sqlite3_busy_timeout(self.source_handle, self.source_original_ms);
            ffi::sqlite3_busy_timeout(self.target_handle, self.target_original_ms);
        }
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
            vacuum: false,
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
            functions: HashSet::new(),
            busy_timeout: Duration::from_millis(u64::from(options.timeout_ms)),
            cursors: HashMap::new(),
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
        // NSQL-08: a lone plain VACUUM keeps its transient empty-name attach
        // even on memory-only/read-only connections. The guard is scoped to
        // this batch, which is exactly one VACUUM statement in that case.
        let _vacuum_guard = if is_single_plain_vacuum(sql) {
            Some(VacuumGuard::enter(&self.authorizer))
        } else {
            None
        };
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

        // NSQL-08: same scoped VACUUM allowance for the prepare/run path.
        // The guard lives until this call returns (including the step loop
        // below), so its transient attach is allowed while guest ATTACH in
        // any other statement stays denied.
        let _vacuum_guard = if first_statement_is_plain_vacuum(source) {
            Some(VacuumGuard::enter(&self.authorizer))
        } else {
            None
        };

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
        // NSQL-02: expanded SQL is computed lazily by `expanded_sql()` only
        // when JavaScript reads `expandedSQL`; never on every statement call.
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

    /// Computes the expanded SQL for `sql` bound with `bindings` (NSQL-02).
    ///
    /// This is the lazy backing for `StatementSync.expandedSQL`: it runs
    /// only when JavaScript reads the getter, instead of on every statement
    /// execution. Returns `None` when SQLite cannot produce an expansion
    /// (for example past the length limit); callers must treat that as
    /// "unavailable", never as "keep the previous value".
    pub fn expanded_sql(&mut self, sql: &str, bindings: &Bindings) -> Result<Option<String>> {
        let result = self.expanded_sql_inner(sql, bindings);
        if let Some(error) = self.take_callback_error() {
            return Err(error);
        }
        result
    }

    fn expanded_sql_inner(&mut self, sql: &str, bindings: &Bindings) -> Result<Option<String>> {
        self.prepare_reset(sql)?;
        let mut statement = self.conn.prepare_cached(sql)?;
        bind(&mut statement, bindings)?;
        let Some(expanded) = statement.expanded_sql() else {
            return Ok(None);
        };
        // `sqlite3_expanded_sql` can return a string past
        // `SQLITE_LIMIT_LENGTH` on some platforms (observed on macOS:
        // a 35 MB expansion of a 17 MiB blob although the limit is
        // 32 MiB). Enforce the configured limit ourselves: past it,
        // expanded SQL is unavailable (`None`), never oversized.
        let Ok(limit) = self
            .conn
            .limit(rusqlite::limits::Limit::SQLITE_LIMIT_LENGTH)
        else {
            return Ok(None);
        };
        if limit >= 0 && expanded.len() > limit as usize {
            return Ok(None);
        }
        Ok(Some(expanded))
    }

    /// Starts a streaming `iterate()` cursor (NSQL-03, R2): prepares and
    /// binds once, then each `cursor_next` steps exactly one row. The
    /// cursor is keyed by `bindings.cursor_id`; starting a cursor for a
    /// statement owner finalizes that owner's previous cursor.
    pub fn cursor_start(&mut self, sql: &str, bindings: &Bindings) -> Result<Output> {
        let result = self.cursor_start_inner(sql, bindings);
        if let Some(error) = self.take_callback_error() {
            return Err(error);
        }
        result
    }

    fn cursor_start_inner(&mut self, sql: &str, bindings: &Bindings) -> Result<Output> {
        let cursor_id = bindings.cursor_id;
        let owner = bindings.instance;
        if cursor_id == 0 {
            return Err(Error::new(
                ErrorKind::InvalidState,
                "iterator was invalidated",
            ));
        }
        // Cap live cursors at MAX_STATEMENTS (R2): a start that replaces
        // the caller's own previous cursor does not grow the table.
        let replacing = self.cursors.contains_key(&cursor_id)
            || (owner != 0 && self.cursors.values().any(|c| c.owner == owner));
        if self.cursors.len() >= MAX_STATEMENTS && !replacing {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                "SQLite cursor limit exceeded",
            ));
        }
        self.prepare_reset(sql)?;
        let input = CString::new(sql)
            .map_err(|_| Error::new(ErrorKind::InvalidArgType, "SQL text cannot contain NUL"))?;
        let mut stmt: *mut ffi::sqlite3_stmt = std::ptr::null_mut();
        // SAFETY: the handle is live, the SQL is NUL-terminated, and SQLite
        // owns the returned statement until it is finalized. The raw
        // pointer is parked in a `RawCursor` (never aliased by a rusqlite
        // `Statement`) precisely so it can outlive this call.
        let code = unsafe {
            ffi::sqlite3_prepare_v2(
                self.conn.handle(),
                input.as_ptr(),
                -1,
                &raw mut stmt,
                std::ptr::null_mut(),
            )
        };
        if code != ffi::SQLITE_OK {
            return Err(sqlite_error(unsafe { self.conn.handle() }));
        }
        if stmt.is_null() {
            return Err(Error::new(
                ErrorKind::InvalidArgValue,
                "SQL text contains no statement",
            ));
        }
        if let Some(old) = self.cursors.remove(&cursor_id) {
            harvest_cursor_stats(&mut self.statement_stats, old.ptr(), old.owner);
            drop(old);
        }
        // Starting a new cursor for this statement invalidates its
        // previous cursor (R2), whatever id the old one carried.
        if owner != 0 {
            let replaced: Vec<u64> = self
                .cursors
                .iter()
                .filter(|(_, cursor)| cursor.owner == owner)
                .map(|(id, _)| *id)
                .collect();
            for replaced_id in replaced {
                if let Some(old) = self.cursors.remove(&replaced_id) {
                    harvest_cursor_stats(&mut self.statement_stats, old.ptr(), old.owner);
                    drop(old);
                }
            }
        }
        if let Err(error) = bind_raw(&self.conn, stmt, bindings) {
            // SAFETY: `stmt` is live and exclusively owned by this call here.
            unsafe {
                ffi::sqlite3_finalize(stmt);
            }
            return Err(error);
        }
        reset_cursor_stats(stmt);
        let names = raw_column_names(stmt);
        let cursor = RawCursor {
            stmt: std::ptr::NonNull::new(stmt).ok_or_else(|| {
                Error::new(ErrorKind::InvalidArgValue, "SQL text contains no statement")
            })?,
            names: names.clone(),
            big_ints: bindings.big_ints,
            owner,
        };
        self.cursors.insert(cursor_id, cursor);
        Ok(Output {
            names,
            ..Output::default()
        })
    }

    /// Steps a streaming cursor once. Returns one row, or an empty `rows`
    /// (with the column names) when the cursor is exhausted and finalized.
    /// There is no total row cap: only the per-row payload budget applies,
    /// since each yielded row is released by JavaScript before the next.
    pub fn cursor_next(&mut self, cursor_id: u64) -> Result<Output> {
        let result = self.cursor_next_inner(cursor_id);
        if let Some(error) = self.take_callback_error() {
            return Err(error);
        }
        result
    }

    fn cursor_next_inner(&mut self, cursor_id: u64) -> Result<Output> {
        self.reset_operation();
        let (stmt, big_ints) = match self.cursors.get(&cursor_id) {
            Some(cursor) => (cursor.ptr(), cursor.big_ints),
            None => {
                return Err(Error::new(
                    ErrorKind::InvalidState,
                    "iterator was invalidated",
                ));
            }
        };
        // SAFETY: the cursor owns the statement and the connection is alive;
        // stepping may run JavaScript callbacks synchronously on this thread.
        let code = unsafe { ffi::sqlite3_step(stmt) };
        match code {
            ffi::SQLITE_ROW => {
                let mut budget = MAX_BYTES;
                let row = read_raw_row(stmt, &mut budget, big_ints)?;
                let names = self
                    .cursors
                    .get(&cursor_id)
                    .map(|cursor| cursor.names.clone())
                    .unwrap_or_default();
                Ok(Output {
                    names,
                    rows: vec![row],
                    ..Output::default()
                })
            }
            ffi::SQLITE_DONE => {
                let names = match self.cursors.remove(&cursor_id) {
                    Some(cursor) => {
                        harvest_cursor_stats(&mut self.statement_stats, cursor.ptr(), cursor.owner);
                        let names = cursor.names.clone();
                        drop(cursor);
                        names
                    }
                    None => Vec::new(),
                };
                Ok(Output {
                    names,
                    ..Output::default()
                })
            }
            _ => {
                let error = sqlite_error(unsafe { self.conn.handle() });
                if let Some(cursor) = self.cursors.remove(&cursor_id) {
                    harvest_cursor_stats(&mut self.statement_stats, cursor.ptr(), cursor.owner);
                    drop(cursor);
                }
                Err(error)
            }
        }
    }

    /// Finalizes a streaming cursor early (iterator `return()` / statement
    /// close). A no-op when no cursor is active for the cursor id.
    pub fn cursor_close(&mut self, cursor_id: u64) {
        if let Some(cursor) = self.cursors.remove(&cursor_id) {
            harvest_cursor_stats(&mut self.statement_stats, cursor.ptr(), cursor.owner);
            drop(cursor);
        }
    }

    fn reset_operation(&self) {
        self.progress.store(PROGRESS_BUDGET, Ordering::Relaxed);
        if let Ok(mut slot) = self.callback_error.lock() {
            *slot = None;
        }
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
        // A finalized statement can no longer be iterated (NSQL-03):
        // drop any cursor it still owns, keyed now by cursor id.
        if instance != 0 {
            let owned: Vec<u64> = self
                .cursors
                .iter()
                .filter(|(_, cursor)| cursor.owner == instance)
                .map(|(id, _)| *id)
                .collect();
            for cursor_id in owned {
                if let Some(cursor) = self.cursors.remove(&cursor_id) {
                    drop(cursor);
                }
            }
        }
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
        // NSQL-09: the deserialized image may carry a different page size,
        // so re-derive the page-count caps from the live page size. This is
        // internal maintenance, so it runs under the same bypass.
        if let Ok(mut slot) = self.authorizer.lock() {
            slot.bypass = true;
        }
        let limits = apply_size_limits(&self.conn);
        if let Ok(mut slot) = self.authorizer.lock() {
            slot.bypass = false;
        }
        limits?;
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
        let n_arg = if options.varargs {
            -1
        } else {
            options.n_arg.max(0)
        };
        let key = function_key(name, n_arg, 0);
        self.check_function_budget(name, &key)?;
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
        self.functions.insert(key);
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
        let n_arg = if options.varargs {
            -1
        } else {
            options.n_arg.max(0)
        };
        let key = function_key(name, n_arg, if window { 2 } else { 1 });
        self.check_function_budget(name, &key)?;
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
        self.functions.insert(key);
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
        // NSQL-09: derive the target page cap from its live page size.
        target.pragma_update(None, "max_page_count", max_pages(&target, "main"))?;
        target.set_prepared_statement_cache_capacity(0);
        // Capture the live busy timeouts before the backup borrows the
        // target, so each step can clamp them to the remaining deadline
        // (R2) and restore them afterwards.
        let target_original = pragma_busy_timeout(&target, Duration::ZERO);
        let source_original = pragma_busy_timeout(&self.conn, self.busy_timeout);
        // SAFETY: both handles stay live for the whole backup; the raw
        // handles let the guard adjust busy timeouts between steps
        // without aliasing the connection the backup borrows.
        let source_handle = unsafe { self.conn.handle() };
        let target_handle = unsafe { target.handle() };
        let backup = Backup::new_with_names(&self.conn, source_name, &mut target, target_name)?;
        let mut steps = 0usize;
        let mut backoff = 0u32;
        // NSQL-12: busy/locked waits share one bounded deadline instead of
        // an open-ended iteration count of thread sleeps (~33 s before).
        let busy_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            steps += 1;
            if steps > MAX_BACKUP_STEPS {
                return Err(Error::new(
                    ErrorKind::OutOfRange,
                    "SQLite backup step limit exceeded",
                ));
            }
            // R2: a single step must never block past the busy deadline
            // inside SQLite's busy handler, whatever timeout the source
            // connection carries. Clamp both connections to the time
            // remaining (at most 5 s) for this step only; the guard
            // restores the originals when the scope exits.
            let remaining = busy_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::new(ErrorKind::Sqlite, "SQLite backup is busy"));
            }
            let clamp_ms = remaining.as_millis().min(5000);
            let clamp = Duration::from_millis(u64::try_from(clamp_ms).unwrap_or(5000));
            let result = {
                let _busy_guard = BusyTimeoutGuard::clamp(
                    source_handle,
                    target_handle,
                    source_original,
                    target_original,
                    clamp,
                );
                backup.step(rate)?
            };
            let progress_state = backup.progress();
            progress(
                u32::try_from(progress_state.pagecount).unwrap_or_default(),
                u32::try_from(progress_state.remaining).unwrap_or_default(),
            )?;
            match result {
                StepResult::Done => break,
                StepResult::More => {
                    backoff = 0;
                }
                StepResult::Busy | StepResult::Locked => {
                    let now = Instant::now();
                    if now >= busy_deadline {
                        return Err(Error::new(ErrorKind::Sqlite, "SQLite backup is busy"));
                    }
                    // Yield instead of spinning, capped exponential backoff
                    // within the shared busy deadline (NSQL-12).
                    backoff = backoff.saturating_add(1).min(64);
                    let sleep = Duration::from_micros(u64::from(500 + backoff * 250))
                        .min(Duration::from_millis(5))
                        .min(busy_deadline - now);
                    std::thread::sleep(sleep);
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

    fn check_function_budget(&self, name: &str, key: &FunctionKey) -> Result<()> {
        if name.is_empty() || name.contains('\0') {
            return Err(Error::new(
                ErrorKind::InvalidArgValue,
                "Function name must be a non-empty string without NUL",
            ));
        }
        // NSQL-10: replacing an existing (name, arity, kind) registration is
        // free; only distinct registrations count toward the budget.
        if !self.functions.contains(key) && self.functions.len() >= MAX_FUNCTIONS {
            return Err(Error::new(
                ErrorKind::OutOfRange,
                format!("SQLite function limit ({MAX_FUNCTIONS}) exceeded"),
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
/// The `temp` schema gets the same cap (NSQL-05): `max_page_count` is
/// per-btree, and `temp_store = MEMORY` would otherwise let guest SQL grow
/// the temp database without bound. Page caps are derived from each
/// schema's live page size (NSQL-09) so the byte bound stays
/// [`MAX_DB_FILE_BYTES`] regardless of 512 B…64 KiB pages.
fn apply_size_limits(conn: &SqliteConnection) -> Result<()> {
    enforce_size_limit(conn)?;
    conn.pragma_update(None, "max_page_count", max_pages(conn, "main"))?;
    conn.pragma_update(Some("temp"), "max_page_count", max_pages(conn, "temp"))?;
    Ok(())
}

/// Live page size of a schema (`main`/`temp`), falling back to SQLite's
/// 4096-byte default when the pragma cannot be read.
fn page_size(conn: &SqliteConnection, schema: &str) -> u64 {
    let sql = format!("PRAGMA {schema}.page_size");
    conn.query_row(&sql, [], |row| row.get::<_, i64>(0))
        .ok()
        .and_then(|value| u64::try_from(value).ok())
        .filter(|value| *value >= 512)
        .unwrap_or(SQLITE_PAGE_SIZE)
}

/// Page-count cap that keeps one schema within [`MAX_DB_FILE_BYTES`].
fn max_pages(conn: &SqliteConnection, schema: &str) -> i64 {
    i64::try_from(MAX_DB_FILE_BYTES / page_size(conn, schema)).unwrap_or(MAX_DB_PAGES as i64)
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

/// Budgets one binding and converts it by reference (NSQL-14): text/blob
/// payloads borrow the `SqlValue`'s existing buffer instead of cloning it
/// into an owned `Value`. SQLite copies transient bindings during the call.
fn charge<'a>(value: &'a SqlValue, budget: &mut usize) -> Result<ToSqlOutput<'a>> {
    let size = match value {
        SqlValue::Text(text) => text.len(),
        SqlValue::Blob(bytes) => bytes.len(),
        _ => 0,
    };
    *budget = budget
        .checked_sub(24 + size)
        .ok_or_else(|| Error::new(ErrorKind::OutOfRange, "SQLite binding data exceeds 32 MiB"))?;
    Ok(value.to_sql()?)
}

/// Converts a failed SQLite call on `handle` into a crate `Error` carrying
/// the extended result code and SQLite's message.
fn sqlite_error(handle: *mut ffi::sqlite3) -> Error {
    // SAFETY: the handle is live; both calls only read connection state.
    let (code, message) = unsafe {
        let code = ffi::sqlite3_extended_errcode(handle);
        let pointer = ffi::sqlite3_errmsg(handle);
        let message = if pointer.is_null() {
            sqlite_errstr(code)
        } else {
            std::ffi::CStr::from_ptr(pointer)
                .to_string_lossy()
                .into_owned()
        };
        (code, message)
    };
    Error::from(rusqlite::Error::SqliteFailure(
        ffi::Error::new(code),
        Some(message),
    ))
}

fn statement_status_code(status: StatementStatus) -> i32 {
    match status {
        StatementStatus::FullscanStep => ffi::SQLITE_STMTSTATUS_FULLSCAN_STEP,
        StatementStatus::Sort => ffi::SQLITE_STMTSTATUS_SORT,
        StatementStatus::AutoIndex => ffi::SQLITE_STMTSTATUS_AUTOINDEX,
        StatementStatus::VmStep => ffi::SQLITE_STMTSTATUS_VM_STEP,
        StatementStatus::RePrepare => ffi::SQLITE_STMTSTATUS_REPREPARE,
        StatementStatus::Run => ffi::SQLITE_STMTSTATUS_RUN,
        StatementStatus::FilterMiss => ffi::SQLITE_STMTSTATUS_FILTER_MISS,
        StatementStatus::FilterHit => ffi::SQLITE_STMTSTATUS_FILTER_HIT,
        StatementStatus::MemUsed => ffi::SQLITE_STMTSTATUS_MEMUSED,
        _ => ffi::SQLITE_STMTSTATUS_RUN,
    }
}

fn reset_cursor_stats(stmt: *mut ffi::sqlite3_stmt) {
    for (_, status) in STATEMENT_COUNTERS {
        // SAFETY: the statement is live and owned by the cursor.
        unsafe {
            ffi::sqlite3_stmt_status(stmt, statement_status_code(status), 1);
        }
    }
}

fn harvest_cursor_stats(
    stats: &mut HashMap<u64, StatementCounters>,
    stmt: *mut ffi::sqlite3_stmt,
    instance: u64,
) {
    if instance == 0 {
        return;
    }
    let mut deltas = StatementCounters::default();
    for (name, status) in STATEMENT_COUNTERS {
        // SAFETY: the statement is live and owned by the cursor.
        let value = unsafe { ffi::sqlite3_stmt_status(stmt, statement_status_code(status), 0) };
        if let Some(slot) = deltas.slot(name) {
            *slot = i64::from(value);
        }
    }
    stats.entry(instance).or_default().accumulate(&deltas);
}

fn raw_column_names(stmt: *mut ffi::sqlite3_stmt) -> Vec<String> {
    // SAFETY: the statement is live; column names are owned by SQLite.
    let count = unsafe { ffi::sqlite3_column_count(stmt) };
    (0..count.max(0))
        .map(|index| unsafe {
            let pointer = ffi::sqlite3_column_name(stmt, index);
            if pointer.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(pointer)
                    .to_string_lossy()
                    .into_owned()
            }
        })
        .collect()
}

fn read_raw_row(
    stmt: *mut ffi::sqlite3_stmt,
    budget: &mut usize,
    big_ints: bool,
) -> Result<Vec<SqlValue>> {
    // SAFETY: every call below touches only the live cursor statement, and
    // the row is consumed before the next step.
    let count = unsafe { ffi::sqlite3_column_count(stmt) };
    let mut values = Vec::with_capacity(count.max(0) as usize);
    for index in 0..count.max(0) {
        let value = unsafe {
            let kind = ffi::sqlite3_column_type(stmt, index);
            match kind {
                ffi::SQLITE_INTEGER => {
                    let raw = ffi::sqlite3_column_int64(stmt, index);
                    if !big_ints && raw.unsigned_abs() > (1u64 << 53) - 1 {
                        return Err(Error::new(
                            ErrorKind::OutOfRange,
                            format!(
                                "Value is too large to be represented as a JavaScript number: {raw}"
                            ),
                        ));
                    }
                    if big_ints {
                        SqlValue::Integer(raw)
                    } else {
                        SqlValue::Real(raw as f64)
                    }
                }
                ffi::SQLITE_FLOAT => SqlValue::Real(ffi::sqlite3_column_double(stmt, index)),
                ffi::SQLITE_TEXT => {
                    let pointer = ffi::sqlite3_column_text(stmt, index);
                    let len =
                        usize::try_from(ffi::sqlite3_column_bytes(stmt, index)).unwrap_or_default();
                    *budget = budget.checked_sub(24 + len).ok_or_else(|| {
                        Error::new(ErrorKind::OutOfRange, "SQLite payload exceeds 32 MiB")
                    })?;
                    if pointer.is_null() || len == 0 {
                        SqlValue::Text(String::new())
                    } else {
                        let bytes = std::slice::from_raw_parts(pointer.cast::<u8>(), len);
                        SqlValue::Text(String::from_utf8_lossy(bytes).into_owned())
                    }
                }
                ffi::SQLITE_BLOB => {
                    let pointer = ffi::sqlite3_column_blob(stmt, index);
                    let len =
                        usize::try_from(ffi::sqlite3_column_bytes(stmt, index)).unwrap_or_default();
                    *budget = budget.checked_sub(24 + len).ok_or_else(|| {
                        Error::new(ErrorKind::OutOfRange, "SQLite payload exceeds 32 MiB")
                    })?;
                    if pointer.is_null() || len == 0 {
                        SqlValue::Blob(Vec::new())
                    } else {
                        let bytes = std::slice::from_raw_parts(pointer.cast::<u8>(), len);
                        SqlValue::Blob(bytes.to_vec())
                    }
                }
                _ => SqlValue::Null,
            }
        };
        if !matches!(value, SqlValue::Text(_) | SqlValue::Blob(_)) {
            *budget = budget.checked_sub(24).ok_or_else(|| {
                Error::new(ErrorKind::OutOfRange, "SQLite payload exceeds 32 MiB")
            })?;
        }
        values.push(value);
    }
    Ok(values)
}

fn bind_raw_value(
    handle: *mut ffi::sqlite3,
    stmt: *mut ffi::sqlite3_stmt,
    index: i32,
    value: &SqlValue,
    budget: &mut usize,
) -> Result<()> {
    let size = match value {
        SqlValue::Text(text) => text.len(),
        SqlValue::Blob(bytes) => bytes.len(),
        _ => 0,
    };
    *budget = budget
        .checked_sub(24 + size)
        .ok_or_else(|| Error::new(ErrorKind::OutOfRange, "SQLite binding data exceeds 32 MiB"))?;
    // SAFETY: `stmt` is live; text/blob bytes borrow `value`, which outlives
    // the call because SQLITE_TRANSIENT makes SQLite copy them.
    let code = unsafe {
        match value {
            SqlValue::Null => ffi::sqlite3_bind_null(stmt, index),
            SqlValue::Integer(v) => ffi::sqlite3_bind_int64(stmt, index, *v),
            SqlValue::Real(v) => ffi::sqlite3_bind_double(stmt, index, *v),
            SqlValue::Text(text) => ffi::sqlite3_bind_text64(
                stmt,
                index,
                text.as_ptr().cast::<std::ffi::c_char>(),
                text.len() as ffi::sqlite3_uint64,
                ffi::SQLITE_TRANSIENT(),
                ffi::SQLITE_UTF8 as std::ffi::c_uchar,
            ),
            SqlValue::Blob(bytes) => {
                if bytes.is_empty() {
                    ffi::sqlite3_bind_zeroblob64(stmt, index, 0)
                } else {
                    ffi::sqlite3_bind_blob64(
                        stmt,
                        index,
                        bytes.as_ptr().cast::<std::ffi::c_void>(),
                        bytes.len() as ffi::sqlite3_uint64,
                        ffi::SQLITE_TRANSIENT(),
                    )
                }
            }
        }
    };
    if code != ffi::SQLITE_OK {
        return Err(sqlite_error(handle));
    }
    Ok(())
}

/// Raw-statement twin of `bind()`: identical named/bare/positional
/// resolution and budget accounting, against FFI parameter APIs.
fn bind_raw(
    conn: &SqliteConnection,
    stmt: *mut ffi::sqlite3_stmt,
    bindings: &Bindings,
) -> Result<()> {
    // SAFETY: the connection is live for this call.
    let handle = unsafe { conn.handle() };
    // SAFETY: the statement is live and exclusively owned by the caller.
    let count = unsafe { ffi::sqlite3_bind_parameter_count(stmt) }.max(0);
    let mut used = vec![false; (count as usize) + 1];
    let mut budget = MAX_BYTES;
    let parameter_name = |index: i32| -> Option<String> {
        // SAFETY: the statement is live; the name is owned by SQLite.
        let pointer = unsafe { ffi::sqlite3_bind_parameter_name(stmt, index) };
        if pointer.is_null() {
            None
        } else {
            Some(
                unsafe { std::ffi::CStr::from_ptr(pointer) }
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    };
    for binding in &bindings.named {
        budget = budget.checked_sub(binding.name.len()).ok_or_else(|| {
            Error::new(ErrorKind::OutOfRange, "SQLite binding data exceeds 32 MiB")
        })?;
        let name = CString::new(binding.name.as_str()).map_err(|_| {
            Error::new(
                ErrorKind::InvalidArgType,
                "parameter name cannot contain NUL",
            )
        })?;
        // SAFETY: `name` is NUL-terminated and the statement is live.
        let mut index = unsafe { ffi::sqlite3_bind_parameter_index(stmt, name.as_ptr()) };
        if index == 0 && bindings.bare && !binding.name.starts_with([':', '$', '@', '?']) {
            let mut matches = (1..=count).filter(|&candidate| {
                parameter_name(candidate).is_some_and(|parameter| {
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
            index = first.unwrap_or(0);
        }
        if index == 0 {
            if bindings.allow_unknown {
                continue;
            }
            return Err(Error::new(
                ErrorKind::InvalidState,
                format!("Unknown named parameter '{}'", binding.name),
            ));
        }
        used[index as usize] = true;
        bind_raw_value(handle, stmt, index, &binding.value, &mut budget)?;
    }
    let mut positions = (1..=count)
        .filter(|&index| {
            !used[index as usize] && parameter_name(index).is_none_or(|name| name.starts_with('?'))
        })
        .collect::<Vec<_>>()
        .into_iter();
    for value in &bindings.positional {
        let Some(index) = positions.next() else {
            return Err(Error::new(
                ErrorKind::InvalidState,
                "Too many positional SQLite parameters",
            ));
        };
        bind_raw_value(handle, stmt, index, value, &mut budget)?;
    }
    Ok(())
}

fn authorize(
    context: &AuthContext<'_>,
    slot: &Arc<Mutex<AuthorizerSlot>>,
    error: &CallbackError,
    deny_attach: bool,
) -> Authorization {
    let event = auth_event(context);
    let (bypass, user, vacuum) = match slot.lock() {
        Ok(slot) => (slot.bypass, slot.user.as_ref().map(Arc::clone), slot.vacuum),
        Err(_) => (false, None, false),
    };
    if bypass {
        return Authorization::Allow;
    }
    if baseline_denies(&event, deny_attach, vacuum) {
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

fn baseline_denies(event: &AuthEvent, deny_attach: bool, vacuum: bool) -> bool {
    match event.action {
        // SQLite passes no filename for non-literal `ATTACH` targets (expressions,
        // bound parameters, function calls), so any `ATTACH` that is not the
        // empty-filename transient attach used internally by `VACUUM` is
        // rejected. Memory-only and read-only connections reject every
        // guest `ATTACH`; while a plain VACUUM executes (NSQL-08) its own
        // transient empty-name attach is allowed, and `VACUUM INTO <path>`
        // (non-empty target) stays denied.
        ffi::SQLITE_ATTACH => (deny_attach && !vacuum) || event.arg1.as_deref() != Some(""),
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
            fn start(&self) -> std::result::Result<SqlValue, CallbackFailure> {
                Ok(SqlValue::Integer(0))
            }
            fn step(
                &self,
                acc: &SqlValue,
                args: &[SqlValue],
            ) -> std::result::Result<SqlValue, CallbackFailure> {
                let SqlValue::Integer(total) = acc else {
                    return Err(CallbackFailure::new("bad accumulator"));
                };
                let SqlValue::Integer(value) = args[0] else {
                    return Err(CallbackFailure::new("bad value"));
                };
                Ok(SqlValue::Integer(total + value))
            }
            fn inverse(
                &self,
                acc: &SqlValue,
                args: &[SqlValue],
            ) -> std::result::Result<SqlValue, CallbackFailure> {
                self.step(acc, args)
            }
            fn result(&self, acc: &SqlValue) -> std::result::Result<SqlValue, CallbackFailure> {
                Ok(acc.clone())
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
    fn vacuum_works_on_memory_only_connections_but_attach_stays_denied() {
        let mut conn = Connection::open(
            ":memory:",
            &OpenOptions {
                memory_only: true,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        conn.exec("CREATE TABLE items (id INTEGER); INSERT INTO items VALUES (1)")
            .unwrap();
        conn.exec("VACUUM").expect("plain VACUUM on :memory:");
        conn.exec("VACUUM main").expect("schema VACUUM on :memory:");
        assert!(
            conn.exec("ATTACH '' AS attached").is_err(),
            "guest ATTACH '' must stay denied on memory-only connections"
        );
        assert!(
            conn.exec("VACUUM INTO '/tmp/vaeljs-vacuum-into-denied.db'")
                .is_err(),
            "VACUUM INTO a path must stay denied"
        );
        let out = conn
            .query(QueryKind::Get, "VACUUM", &Bindings::default(), false)
            .expect("VACUUM through the query path");
        let _ = out;
    }

    #[test]
    fn temp_schema_is_capped_like_main() {
        let mut conn = memory();
        if let Ok(mut slot) = conn.authorizer.lock() {
            slot.bypass = true;
        }
        let temp_pages: i64 = conn
            .conn
            .query_row("PRAGMA temp.max_page_count", [], |row| row.get(0))
            .expect("temp.max_page_count is readable");
        assert_eq!(temp_pages, max_pages(&conn.conn, "temp"));
        conn.conn
            .pragma_update(Some("temp"), "max_page_count", 4)
            .expect("lower temp max_page_count");
        if let Ok(mut slot) = conn.authorizer.lock() {
            slot.bypass = false;
        }
        conn.exec("CREATE TEMP TABLE payload (data BLOB)").unwrap();
        let error = conn
            .exec("INSERT INTO payload VALUES (zeroblob(65536))")
            .expect_err("temp growth past its page cap must fail");
        let message = error.message().to_ascii_lowercase();
        assert!(
            message.contains("full") || message.contains("too big"),
            "{message}"
        );
    }

    #[test]
    fn function_replacement_does_not_consume_budget() {
        struct One;
        impl ScalarCallback for One {
            fn call(&self, _args: &[SqlValue]) -> std::result::Result<SqlValue, CallbackFailure> {
                Ok(SqlValue::Integer(1))
            }
        }
        let mut conn = memory();
        for _ in 0..(MAX_FUNCTIONS + 10) {
            conn.create_function(
                "replaceable",
                FunctionOptions {
                    n_arg: 0,
                    ..FunctionOptions::default()
                },
                Arc::new(One),
            )
            .expect("re-registering the same function must not throw");
        }
        for index in 0..MAX_FUNCTIONS {
            let result = conn.create_function(
                &format!("distinct_{index}"),
                FunctionOptions {
                    n_arg: 0,
                    ..FunctionOptions::default()
                },
                Arc::new(One),
            );
            if index == 0 {
                // 1 (replaceable) + 63 distinct fit; the 64th distinct fails.
                result.unwrap();
            }
        }
        let error = conn
            .create_function(
                "one_too_many",
                FunctionOptions {
                    n_arg: 0,
                    ..FunctionOptions::default()
                },
                Arc::new(One),
            )
            .expect_err("65th distinct function must exceed the budget");
        assert_eq!(error.kind(), ErrorKind::OutOfRange);
    }

    #[test]
    fn oversized_callback_values_are_rejected() {
        struct Big;
        impl ScalarCallback for Big {
            fn call(&self, _args: &[SqlValue]) -> std::result::Result<SqlValue, CallbackFailure> {
                Ok(SqlValue::Blob(vec![0; MAX_BYTES + 1]))
            }
        }
        let mut conn = memory();
        conn.create_function("big", FunctionOptions::default(), Arc::new(Big))
            .unwrap();
        let error = conn
            .query(
                QueryKind::Get,
                "SELECT big() AS v",
                &Bindings::default(),
                false,
            )
            .expect_err("oversized scalar return must be rejected");
        assert_eq!(error.kind(), ErrorKind::OutOfRange);
    }

    #[test]
    fn expanded_sql_is_lazy_and_available_on_demand() {
        let mut conn = memory();
        let bindings = Bindings {
            positional: vec![SqlValue::Text("hello".to_owned())],
            ..Bindings::default()
        };
        let out = conn
            .query(QueryKind::Get, "SELECT ? AS v", &bindings, false)
            .unwrap();
        assert_eq!(out.expanded, None, "query must not expand eagerly");
        let expanded = conn.expanded_sql("SELECT ? AS v", &bindings).unwrap();
        assert_eq!(expanded.as_deref(), Some("SELECT 'hello' AS v"));
    }

    #[test]
    fn expanded_sql_past_length_limit_is_unavailable() {
        // NSQL-02 (macOS): `sqlite3_expanded_sql` returned a string past
        // `SQLITE_LIMIT_LENGTH`; expansions over the limit must be
        // reported unavailable (`None`), never oversized.
        let mut conn = memory();
        conn.set_limit("length", Some(20)).unwrap();
        let bindings = Bindings {
            positional: vec![SqlValue::Text("hello world hello".to_owned())],
            ..Bindings::default()
        };
        let expanded = conn.expanded_sql("SELECT ? AS v", &bindings).unwrap();
        assert_eq!(expanded, None);
    }

    #[test]
    fn cursor_streams_rows_without_materialising_or_row_cap() {
        let mut conn = memory();
        conn.exec(
            "CREATE TABLE items (id INTEGER); \
             WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM cnt LIMIT 100005) \
             INSERT INTO items SELECT x FROM cnt",
        )
        .unwrap();
        let bindings = Bindings {
            instance: 7,
            cursor_id: 42,
            ..Bindings::default()
        };
        let started = conn
            .cursor_start("SELECT id FROM items ORDER BY id", &bindings)
            .unwrap();
        assert_eq!(started.names, vec!["id".to_owned()]);
        let first = conn.cursor_next(42).unwrap();
        assert_eq!(first.rows, vec![vec![SqlValue::Real(1.0)]]);
        conn.cursor_close(42);
        assert!(conn.cursor_next(42).is_err(), "closed cursor must not step");

        // Streaming past MAX_ROWS works when consumed lazily to completion.
        let mut count = 0usize;
        loop {
            let out = conn.cursor_next(42).unwrap_or_else(|_| {
                conn.cursor_start("SELECT id FROM items ORDER BY id", &bindings)
                    .unwrap();
                conn.cursor_next(42).unwrap()
            });
            if out.rows.is_empty() {
                break;
            }
            count += 1;
            if count > 100_005 {
                break;
            }
        }
        assert!(count >= 100_001, "streamed {count} rows");
    }

    #[test]
    fn cursor_start_for_same_statement_invalidates_previous_cursor() {
        let mut conn = memory();
        conn.exec("CREATE TABLE items (id INTEGER); INSERT INTO items VALUES (1), (2), (3)")
            .unwrap();
        let first = Bindings {
            instance: 7,
            cursor_id: 101,
            ..Bindings::default()
        };
        let second = Bindings {
            instance: 7,
            cursor_id: 102,
            ..Bindings::default()
        };
        conn.cursor_start("SELECT id FROM items ORDER BY id", &first)
            .unwrap();
        assert_eq!(
            conn.cursor_next(101).unwrap().rows,
            vec![vec![SqlValue::Real(1.0)]]
        );
        conn.cursor_start("SELECT id FROM items ORDER BY id", &second)
            .unwrap();
        let invalidated = conn
            .cursor_next(101)
            .expect_err("superseded cursor must not step");
        assert_eq!(invalidated.kind(), ErrorKind::InvalidState);
        assert!(
            invalidated.message().contains("invalidated"),
            "{}",
            invalidated.message()
        );
        assert_eq!(
            conn.cursor_next(102).unwrap().rows,
            vec![vec![SqlValue::Real(1.0)]],
            "replacement cursor streams from the start"
        );
        conn.close_statement(7);
        assert!(
            conn.cursor_next(102).is_err(),
            "closing the statement finalizes its cursor"
        );
    }

    #[test]
    fn backup_into_locked_destination_is_bounded_by_busy_deadline() {
        let source_path = temp_path("backup-deadline-source");
        let dest_path = temp_path("backup-deadline-dest");
        let source_text = source_path.to_string_lossy().into_owned();
        let dest_text = dest_path.to_string_lossy().into_owned();
        let mut conn = Connection::open(
            &source_text,
            &OpenOptions {
                timeout_ms: 60_000,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        conn.exec("CREATE TABLE t (id INTEGER); INSERT INTO t VALUES (1), (2), (3)")
            .unwrap();
        let mut locker = Connection::open(&dest_text, &OpenOptions::default()).unwrap();
        locker
            .exec("CREATE TABLE t (id INTEGER); BEGIN EXCLUSIVE; INSERT INTO t VALUES (1)")
            .unwrap();
        let started = Instant::now();
        let result = conn.backup(&dest_text, "main", "main", 5, |_, _| Ok(()));
        let elapsed = started.elapsed();
        let _ = locker.exec("ROLLBACK");
        drop(locker);
        drop(conn);
        assert!(
            result.is_err(),
            "backup into a locked destination must fail"
        );
        assert!(
            elapsed < Duration::from_secs(15),
            "backup must respect the 5s busy deadline, took {elapsed:?}"
        );
        for path in [&source_path, &dest_path] {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::remove_file(format!("{}-wal", path.display()));
            let _ = std::fs::remove_file(format!("{}-shm", path.display()));
            let _ = std::fs::remove_file(format!("{}-journal", path.display()));
        }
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
