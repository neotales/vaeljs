use std::cell::{Cell, RefCell};
use std::ffi::CString;
use std::ptr;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use deno_core::{JsBuffer, OpState, ToJsBuffer, op2, v8};
use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OpenFlags, Statement, ffi};
use serde::{Deserialize, Serialize};

use super::NodeOpError;

const MAX_OPEN_DBS: usize = 32;
const MAX_STATEMENTS: usize = 256;
const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_SQL_BYTES: usize = 1024 * 1024;
// At most 4 MiB of SQL text in the per-connection LRU (excluding bytecode).
const MAX_CACHED_SQL_BYTES: usize = 16 * 1024;
const MAX_ROWS: usize = 100_000;
const MAX_BUSY_MS: u32 = 60_000;
const PROGRESS_INTERVAL: i32 = 1_000;
const PROGRESS_BUDGET: usize = 10_000;

deno_core::extension!(
    vaeljs_node_sqlite,
    ops = [op_node_sqlite_open, op_node_sqlite]
);

#[derive(Default)]
pub(super) struct SqliteState {
    opened: Rc<Cell<usize>>,
    pub(super) memory_only: bool,
}

pub(super) struct Database(RefCell<Option<Opened>>);

struct Opened {
    connection: Connection,
    opened: Rc<Cell<usize>>,
    progress: Arc<AtomicUsize>,
}

impl Drop for Opened {
    fn drop(&mut self) {
        self.opened.set(self.opened.get() - 1);
    }
}

// SAFETY: the database contains no V8 or cppgc references.
unsafe impl v8::cppgc::GarbageCollected for Database {
    fn trace(&self, _: &mut v8::cppgc::Visitor) {}
    fn get_name(&self) -> &'static std::ffi::CStr {
        c"NodeSqliteDatabase"
    }
}

fn sqlite_error(error: rusqlite::Error) -> NodeOpError {
    // SQLite's detailed diagnostic can contain SQL literals and host paths.
    let message = error.sqlite_error().map_or_else(
        || "Invalid SQLite operation".to_owned(),
        |error| error.to_string(),
    );
    NodeOpError::new("Error", Some("ERR_SQLITE_ERROR"), message)
}

fn state_error(message: &str) -> NodeOpError {
    NodeOpError::new("Error", Some("ERR_INVALID_STATE"), message)
}

fn limit_error() -> NodeOpError {
    NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), "SQLite resource limit exceeded")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Options {
    read_only: bool,
    foreign_keys: bool,
    double_quotes: bool,
    timeout: u32,
}

fn authorize(context: AuthContext<'_>) -> Authorization {
    let unsafe_action = match context.action {
        // Empty filename is SQLite's private transient database for plain VACUUM.
        AuthAction::Attach { filename } => !filename.is_empty(),
        AuthAction::Unknown { code, .. } => code == ffi::SQLITE_ATTACH,
        AuthAction::Function { function_name } => {
            function_name.eq_ignore_ascii_case("load_extension")
        }
        AuthAction::Pragma {
            pragma_name,
            pragma_value,
        } => !allowed_pragma(pragma_name, pragma_value.is_some()),
        _ => false,
    };
    if unsafe_action {
        Authorization::Deny
    } else {
        Authorization::Allow
    }
}

fn allowed_pragma(name: &str, has_argument: bool) -> bool {
    let in_list = |names: &[&str]| names.iter().any(|item| name.eq_ignore_ascii_case(item));
    // Fail closed for new SQLite PRAGMAs and for side effects that do not
    // require an argument (e.g. shrink_memory). Only known local operations
    // and introspection are allowed; in particular SQL cannot raise busy_timeout.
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

#[op2]
#[cppgc]
pub(super) fn op_node_sqlite_open(
    state: &OpState,
    #[string] path: &str,
    #[serde] options: Options,
) -> Result<Database, NodeOpError> {
    let state = state.borrow::<SqliteState>();
    if state.opened.get() >= MAX_OPEN_DBS || options.timeout > MAX_BUSY_MS {
        return Err(limit_error());
    }
    if path.is_empty() || path.contains('\0') || path.starts_with("file:") {
        return Err(NodeOpError::type_err(
            "Expected a SQLite filesystem path or :memory:",
        ));
    }
    if state.memory_only && path != ":memory:" {
        return Err(NodeOpError::new(
            "Error",
            Some("ERR_ACCESS_DENIED"),
            "SQLite filesystem access is disabled",
        ));
    }
    // No SQLITE_OPEN_URI: guest path text cannot supply SQLite/VFS options.
    let access = if options.read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    };
    let mut connection = Connection::open_with_flags(path, access).map_err(sqlite_error)?;
    connection
        .busy_timeout(Duration::from_millis(options.timeout.into()))
        .map_err(sqlite_error)?;
    for (flag, enabled) in [
        (DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, options.foreign_keys),
        (DbConfig::SQLITE_DBCONFIG_DQS_DDL, options.double_quotes),
        (DbConfig::SQLITE_DBCONFIG_DQS_DML, options.double_quotes),
        (DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false),
        (DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true),
    ] {
        connection
            .set_db_config(flag, enabled)
            .map_err(sqlite_error)?;
    }
    connection
        .set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_BYTES as i32)
        .map_err(sqlite_error)?;
    connection
        .set_limit(Limit::SQLITE_LIMIT_SQL_LENGTH, MAX_SQL_BYTES as i32)
        .map_err(sqlite_error)?;
    connection
        .set_limit(Limit::SQLITE_LIMIT_VARIABLE_NUMBER, 4096)
        .map_err(sqlite_error)?;
    connection
        .pragma_update(None, "temp_store", "MEMORY")
        .map_err(sqlite_error)?;
    connection
        .authorizer(Some(authorize))
        .map_err(sqlite_error)?;
    let progress = Arc::new(AtomicUsize::new(PROGRESS_BUDGET));
    let remaining = Arc::clone(&progress);
    connection
        .progress_handler(
            PROGRESS_INTERVAL,
            Some(move || {
                // This connection is entered serially. Atomic storage only
                // satisfies rusqlite's Send requirement for hook state.
                let left = remaining.load(Ordering::Relaxed).saturating_sub(1);
                remaining.store(left, Ordering::Relaxed);
                left == 0
            }),
        )
        .map_err(sqlite_error)?;
    connection.set_prepared_statement_cache_capacity(MAX_STATEMENTS);
    state.opened.set(state.opened.get() + 1);
    Ok(Database(RefCell::new(Some(Opened {
        connection,
        opened: Rc::clone(&state.opened),
        progress,
    }))))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Bindings {
    #[serde(default)]
    named: Vec<(String, CellValue<JsBuffer>)>,
    #[serde(default)]
    positional: Vec<CellValue<JsBuffer>>,
    #[serde(default)]
    bare: bool,
    #[serde(default)]
    big_ints: bool,
}

#[derive(Deserialize, Serialize)]
enum CellValue<Blob = ToJsBuffer> {
    Null,
    Integer(String),
    Real(f64),
    Text(String),
    Blob(Blob),
}

impl CellValue<JsBuffer> {
    fn into_sql(self, budget: &mut usize) -> Result<Value, NodeOpError> {
        let size = match &self {
            Self::Text(text) | Self::Integer(text) => text.len(),
            Self::Blob(bytes) => bytes.len(),
            _ => 0,
        };
        *budget = budget.checked_sub(24 + size).ok_or_else(limit_error)?;
        Ok(match self {
            Self::Null => Value::Null,
            Self::Integer(decimal) => Value::Integer(decimal.parse().map_err(|_| {
                NodeOpError::range_err(
                    Some("ERR_OUT_OF_RANGE"),
                    "SQLite integer is outside the signed 64-bit range",
                )
            })?),
            Self::Real(value) => Value::Real(value),
            Self::Text(value) => Value::Text(value),
            Self::Blob(value) => Value::Blob(value.to_vec()),
        })
    }
}

impl CellValue {
    fn read(value: ValueRef<'_>, budget: &mut usize, big_ints: bool) -> Result<Self, NodeOpError> {
        let size = match value {
            ValueRef::Blob(bytes) | ValueRef::Text(bytes) => bytes.len(),
            _ => 0,
        };
        *budget = budget.checked_sub(24 + size).ok_or_else(limit_error)?;
        Ok(match value {
            ValueRef::Null => Self::Null,
            ValueRef::Integer(value) if big_ints => Self::Integer(value.to_string()),
            ValueRef::Integer(value) if value.unsigned_abs() > ((1u64 << 53) - 1) => {
                return Err(NodeOpError::range_err(
                    Some("ERR_OUT_OF_RANGE"),
                    "SQLite integer cannot be represented safely as Number",
                ));
            }
            ValueRef::Integer(value) => Self::Real(value as f64),
            ValueRef::Real(value) => Self::Real(value),
            ValueRef::Text(bytes) => Self::Text(String::from_utf8_lossy(bytes).into_owned()),
            ValueRef::Blob(bytes) => Self::Blob(ToJsBuffer::from(bytes.to_vec())),
        })
    }
}

fn bind(statement: &mut Statement<'_>, bindings: Bindings) -> Result<(), NodeOpError> {
    statement.clear_bindings();
    let count = statement.parameter_count();
    let mut used = vec![false; count + 1];
    let mut budget = MAX_BYTES;
    for (name, value) in bindings.named {
        budget = budget.checked_sub(name.len()).ok_or_else(limit_error)?;
        let exact = statement
            .parameter_index(name.as_str())
            .map_err(sqlite_error)?;
        let index = if exact.is_none() && bindings.bare && !name.starts_with([':', '$', '@', '?']) {
            let mut matches = (1..=count).filter(|&i| {
                statement.parameter_name(i).is_some_and(|parameter| {
                    parameter.starts_with([':', '$', '@'])
                        && parameter.get(1..) == Some(name.as_str())
                })
            });
            let first = matches.next();
            if matches.next().is_some() {
                return Err(state_error("Ambiguous bare named SQLite parameter"));
            }
            first
        } else {
            exact
        };
        let index = index.ok_or_else(|| state_error("Unknown named SQLite parameter"))?;
        used[index] = true;
        statement
            .raw_bind_parameter(index, value.into_sql(&mut budget)?)
            .map_err(sqlite_error)?;
    }
    let mut positions = (1..=count)
        .filter(|&i| {
            !used[i]
                && statement
                    .parameter_name(i)
                    .is_none_or(|name| name.starts_with('?'))
        })
        .collect::<Vec<_>>()
        .into_iter();
    for value in bindings.positional {
        let index = positions
            .next()
            .ok_or_else(|| state_error("Too many positional SQLite parameters"))?;
        statement
            .raw_bind_parameter(index, value.into_sql(&mut budget)?)
            .map_err(sqlite_error)?;
    }
    Ok(())
}

// rusqlite keeps the parsed SQL and tail pointer private. Ask SQLite for the
// exact end of the first statement, rather than splitting on semicolons
// inside literals, comments, or trigger bodies.
fn statement_source<'a>(conn: &Connection, sql: &'a str) -> Result<&'a str, NodeOpError> {
    let input =
        CString::new(sql).map_err(|_| NodeOpError::type_err("SQL text cannot contain NUL"))?;
    let mut stmt = ptr::null_mut();
    let mut tail = ptr::null();
    // SAFETY: the connection stays borrowed throughout this call and only
    // this isolate accesses it. `input` is NUL-terminated and bounded to 1 MiB.
    // SQLite owns any resulting statement until we finalize it here.
    let (code, consumed) = unsafe {
        let code = ffi::sqlite3_prepare_v3(
            conn.handle(),
            input.as_ptr(),
            input.as_bytes_with_nul().len() as i32,
            0,
            &mut stmt,
            &mut tail,
        );
        let consumed = if stmt.is_null() || tail.is_null() {
            None
        } else {
            Some(tail.offset_from(input.as_ptr()) as usize)
        };
        ffi::sqlite3_finalize(stmt);
        (code, consumed)
    };
    if code != ffi::SQLITE_OK {
        return Err(sqlite_error(rusqlite::Error::SqliteFailure(
            ffi::Error::new(code),
            None,
        )));
    }
    consumed.and_then(|end| sql.get(..end)).ok_or_else(|| {
        NodeOpError::new(
            "TypeError",
            Some("ERR_INVALID_ARG_VALUE"),
            "SQL text contains no statement",
        )
    })
}

#[derive(Serialize)]
pub(super) struct Column {
    name: String,
    column: Option<String>,
    database: Option<String>,
    table: Option<String>,
    r#type: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Output {
    transaction: bool,
    location: Option<String>,
    source: Option<String>,
    expanded: Option<String>,
    columns: Vec<Column>,
    names: Vec<String>,
    rows: Vec<Vec<CellValue>>,
    changes: Option<CellValue>,
    last_insert_rowid: Option<CellValue>,
}

#[op2]
#[serde]
pub(super) fn op_node_sqlite(
    #[cppgc] database: &Database,
    #[string] action: &str,
    #[string] sql: &str,
    #[serde] bindings: Bindings,
) -> Result<Output, NodeOpError> {
    let mut slot = database
        .0
        .try_borrow_mut()
        .map_err(|_| state_error("Database is busy"))?;
    let mut out = Output::default();
    if action == "close" {
        slot.take();
        return Ok(out);
    }
    let opened = slot
        .as_ref()
        .ok_or_else(|| state_error("Database is not open"))?;
    let conn = &opened.connection;
    if sql.contains('\0') {
        return Err(NodeOpError::type_err("SQL text cannot contain NUL"));
    }
    if sql.len() > MAX_SQL_BYTES {
        return Err(limit_error());
    }
    opened.progress.store(PROGRESS_BUDGET, Ordering::Relaxed);
    match action {
        "transaction" => out.transaction = !conn.is_autocommit(),
        "location" => {
            if sql == "main" {
                out.location = conn
                    .path()
                    .filter(|path| !path.is_empty())
                    .map(str::to_owned);
            }
        }
        "exec" => conn.execute_batch(sql).map_err(sqlite_error)?,
        _ => {
            let sql = if action == "prepare" {
                let source = statement_source(conn, sql)?;
                out.source = Some(source.to_owned());
                source
            } else {
                sql
            };
            let mut cached;
            let mut uncached;
            let stmt = if sql.len() <= MAX_CACHED_SQL_BYTES {
                cached = conn.prepare_cached(sql).map_err(sqlite_error)?;
                &mut *cached
            } else {
                uncached = conn.prepare(sql).map_err(sqlite_error)?;
                &mut uncached
            };
            let big_ints = bindings.big_ints;
            bind(stmt, bindings)?;
            out.expanded = stmt.expanded_sql();
            if action == "prepare" {
                return Ok(out);
            }
            if action == "columns" {
                out.columns = stmt
                    .columns_with_metadata()
                    .zip(stmt.columns())
                    .map(|(meta, decl)| Column {
                        name: meta.name().into(),
                        column: meta.origin_name().map(str::to_owned),
                        database: meta.database_name().map(str::to_owned),
                        table: meta.table_name().map(str::to_owned),
                        r#type: decl.decl_type().map(str::to_owned),
                    })
                    .collect();
                return Ok(out);
            }
            let mut budget = MAX_BYTES;
            let mut rows = stmt.raw_query();
            let mut stepped = 0;
            while let Some(row) = rows.next().map_err(sqlite_error)? {
                stepped += 1;
                if stepped > MAX_ROWS {
                    return Err(limit_error());
                }
                if action == "run" {
                    continue;
                }
                let current = row.as_ref();
                if stepped == 1 {
                    // A cached SELECT * can recompile on the first step
                    // after DDL. Pre-step metadata may describe the old table.
                    out.names = current.column_names().map(str::to_owned).collect();
                }
                let values = (0..current.column_count())
                    .map(|index| {
                        let value = row.get_ref(index).map_err(sqlite_error)?;
                        CellValue::read(value, &mut budget, big_ints)
                    })
                    .collect::<Result<_, _>>()?;
                out.rows.push(values);
                if action == "get" {
                    break;
                }
            }
            if action == "run" {
                out.changes = Some(CellValue::read(
                    ValueRef::Integer(conn.changes() as i64),
                    &mut budget,
                    big_ints,
                )?);
                out.last_insert_rowid = Some(CellValue::read(
                    ValueRef::Integer(conn.last_insert_rowid()),
                    &mut budget,
                    big_ints,
                )?);
            }
        }
    }
    Ok(out)
}
