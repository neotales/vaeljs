use std::cell::{Cell, RefCell};
use std::sync::Arc;

use base64::Engine as _;
use deno_core::{OpState, ToJsBuffer, op2, v8};
use serde::{Deserialize, Serialize};
use vaeljs_sqlite::{
    AggregateCallback, AuthEvent, Binding, Bindings, Connection, ErrorKind, FunctionOptions,
    Limits, OpenOptions, QueryKind, ScalarCallback, SqlValue,
};

use super::NodeOpError;

deno_core::extension!(
    vaeljs_node_sqlite,
    ops = [
        op_node_sqlite_open,
        op_node_sqlite,
        op_node_sqlite_function,
        op_node_sqlite_aggregate,
        op_node_sqlite_authorizer,
        op_node_sqlite_backup
    ]
);

#[derive(Default)]
pub(super) struct SqliteState {
    opened: std::rc::Rc<Cell<usize>>,
    pub(super) memory_only: bool,
    /// Stable raw isolate pointer captured at runtime construction. Callbacks
    /// only run synchronously on this isolate's thread while an op executes.
    pub(super) isolate: Option<v8::UnsafeRawIsolatePtr>,
    pub(super) context: Option<v8::Global<v8::Context>>,
}

pub(super) struct Database(RefCell<Option<Opened>>);

struct Opened {
    engine: Connection,
    js: Arc<JsCallbacks>,
    opened: std::rc::Rc<Cell<usize>>,
}

impl Drop for Opened {
    fn drop(&mut self) {
        self.opened.set(self.opened.get().saturating_sub(1));
    }
}

thread_local! {
    /// Stack of JavaScript dispatcher functions for the ops currently running
    /// on this isolate thread. Each nesting level pushes one frame, so a
    /// re-entrant call on a second `DatabaseSync` restores the outer
    /// dispatcher when it returns. Frames are never stored on the database
    /// object, which keeps unclosed `DatabaseSync` instances collectable.
    static DISPATCH_STACK: RefCell<Vec<DispatchFrame>> = const { RefCell::new(Vec::new()) };
}

struct DispatchFrame {
    function: v8::Global<v8::Function>,
}

struct DispatchGuard {
    pushed: bool,
}

impl DispatchGuard {
    fn enter(
        isolate: &mut v8::Isolate,
        dispatch: v8::Local<v8::Function>,
    ) -> Result<Self, NodeOpError> {
        let function = v8::Global::new(isolate, dispatch);
        DISPATCH_STACK.with(|stack| stack.borrow_mut().push(DispatchFrame { function }));
        Ok(Self { pushed: true })
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        if self.pushed {
            DISPATCH_STACK.with(|stack| {
                stack.borrow_mut().pop();
            });
        }
    }
}

struct JsCallbacks {
    isolate: v8::UnsafeRawIsolatePtr,
    context: v8::Global<v8::Context>,
}

// SAFETY: V8 globals and the isolate pointer are only dereferenced from the
// isolate thread, synchronously inside an op that invoked the engine. rusqlite
// requires `Send`/`Sync` for its callback closures; no callback crosses threads.
unsafe impl Send for JsCallbacks {}
unsafe impl Sync for JsCallbacks {}

impl JsCallbacks {
    fn call(&self, kind: &str, id: u32, payload: &str) -> Result<String, String> {
        let function = DISPATCH_STACK
            .with(|stack| stack.borrow().last().map(|frame| frame.function.clone()))
            .ok_or_else(|| "SQLite callback dispatch is unavailable".to_owned())?;
        // SAFETY: the isolate is live and current; the engine invokes callbacks
        // synchronously on the isolate thread during an active op. The `&mut`
        // borrow is confined to this callback and dropped before returning to
        // the engine, so no nested op observes it.
        let mut raw = self.isolate;
        // SAFETY: the raw isolate pointer is live for the runtime lifetime.
        let isolate = unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut(&mut raw) };
        if isolate.is_execution_terminating() {
            return Err("SQLite callback execution was terminated".to_owned());
        }
        v8::scope_with_context!(let outer, isolate, &self.context);
        let context = outer.get_current_context();
        let callback_storage = std::pin::pin!(unsafe { v8::CallbackScope::new(context) });
        let mut callback_scope = callback_storage.init();
        let catch_storage = std::pin::pin!(v8::TryCatch::new(&mut callback_scope));
        let mut try_catch = catch_storage.init();
        let function = v8::Local::new(&try_catch, &function);
        let kind: v8::Local<v8::Value> = v8::String::new(&try_catch, kind)
            .ok_or_else(|| "SQLite callback dispatch failed".to_owned())?
            .into();
        let id: v8::Local<v8::Value> = v8::Number::new(&try_catch, f64::from(id)).into();
        let payload: v8::Local<v8::Value> = v8::String::new(&try_catch, payload)
            .ok_or_else(|| "SQLite callback dispatch failed".to_owned())?
            .into();
        let receiver = v8::undefined(&try_catch).into();
        let Some(value) = function.call(&try_catch, receiver, &[kind, id, payload]) else {
            if try_catch.has_terminated() {
                return Err("SQLite callback execution was terminated".to_owned());
            }
            let message = try_catch
                .exception()
                .and_then(|exception| {
                    let object_message = if exception.is_object() {
                        exception
                            .to_object(&try_catch)
                            .and_then(|object| {
                                let key = v8::String::new(&try_catch, "message")?;
                                object.get(&try_catch, key.into())
                            })
                            .and_then(|value| value.to_string(&try_catch))
                    } else {
                        None
                    };
                    object_message.or_else(|| exception.to_string(&try_catch))
                })
                .map(|string| string.to_rust_string_lossy(&try_catch))
                .unwrap_or_else(|| "SQLite callback threw".to_owned());
            try_catch.reset();
            return Err(message);
        };
        value
            .to_string(&try_catch)
            .map(|string| string.to_rust_string_lossy(&try_catch))
            .ok_or_else(|| "SQLite callback must return a string".to_owned())
    }

    fn authorize(&self, id: u32, event: AuthEvent) -> Result<i32, String> {
        let payload = serde_json::to_string(&(
            event.action,
            event.arg1,
            event.arg2,
            event.database,
            event.accessor,
        ))
        .map_err(|error| error.to_string())?;
        self.call("authorize", id, &payload)?
            .trim()
            .parse::<i32>()
            .map_err(|_| "Authorizer callback returned an invalid authorization code".to_owned())
    }

    fn value_call(&self, kind: &str, id: u32, value: &[SqlValue]) -> Result<SqlValue, String> {
        let payload =
            serde_json::to_string(&JsonValue::list(value)).map_err(|error| error.to_string())?;
        let response = self.call(kind, id, &payload)?;
        let parsed = serde_json::from_str::<JsonValue>(&response)
            .map_err(|_| "SQLite callback returned an invalid value".to_owned())?;
        parsed.into_sql().map_err(|error| error.to_string())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "camelCase")]
enum JsonValue {
    Null,
    Integer {
        v: String,
    },
    Real {
        v: f64,
    },
    Infinity,
    NegativeInfinity,
    #[serde(rename = "nan")]
    NaN,
    Text {
        v: String,
    },
    Blob {
        v: String,
    },
}

impl JsonValue {
    fn list(values: &[SqlValue]) -> Vec<Self> {
        values.iter().map(Self::from_sql).collect()
    }

    fn from_sql(value: &SqlValue) -> Self {
        match value {
            SqlValue::Null => Self::Null,
            SqlValue::Integer(value) => Self::Integer {
                v: value.to_string(),
            },
            SqlValue::Real(value) if value.is_nan() => Self::NaN,
            SqlValue::Real(value) if *value == f64::INFINITY => Self::Infinity,
            SqlValue::Real(value) if *value == f64::NEG_INFINITY => Self::NegativeInfinity,
            SqlValue::Real(value) => Self::Real { v: *value },
            SqlValue::Text(value) => Self::Text { v: value.clone() },
            SqlValue::Blob(value) => Self::Blob {
                v: base64::engine::general_purpose::STANDARD.encode(value),
            },
        }
    }

    fn into_sql(self) -> Result<SqlValue, NodeOpError> {
        Ok(match self {
            Self::Null => SqlValue::Null,
            Self::Integer { v } => v.parse::<i64>().map(SqlValue::Integer).map_err(|_| {
                NodeOpError::range_err(
                    Some("ERR_OUT_OF_RANGE"),
                    "SQLite integer is outside the signed 64-bit range",
                )
            })?,
            Self::Real { v } => SqlValue::Real(v),
            Self::Infinity => SqlValue::Real(f64::INFINITY),
            Self::NegativeInfinity => SqlValue::Real(f64::NEG_INFINITY),
            Self::NaN => SqlValue::Real(f64::NAN),
            Self::Text { v } => SqlValue::Text(v),
            Self::Blob { v } => SqlValue::Blob(
                base64::engine::general_purpose::STANDARD
                    .decode(v)
                    .map_err(|_| NodeOpError::type_err("Invalid SQLite blob value"))?,
            ),
        })
    }
}

struct JsonScalar {
    js: Arc<JsCallbacks>,
    id: u32,
}

impl ScalarCallback for JsonScalar {
    fn call(&self, args: &[SqlValue]) -> Result<SqlValue, String> {
        self.js.value_call("scalar", self.id, args)
    }
}

struct JsonAggregate {
    js: Arc<JsCallbacks>,
    id: u32,
}

impl AggregateCallback for JsonAggregate {
    fn start(&self) -> Result<SqlValue, String> {
        self.js.value_call("aggregateStart", self.id, &[])
    }

    fn step(&self, acc: SqlValue, args: &[SqlValue]) -> Result<SqlValue, String> {
        let mut values = Vec::with_capacity(args.len() + 1);
        values.push(acc);
        values.extend_from_slice(args);
        self.js.value_call("aggregateStep", self.id, &values)
    }

    fn inverse(&self, acc: SqlValue, args: &[SqlValue]) -> Result<SqlValue, String> {
        let mut values = Vec::with_capacity(args.len() + 1);
        values.push(acc);
        values.extend_from_slice(args);
        self.js.value_call("aggregateInverse", self.id, &values)
    }

    fn result(&self, acc: SqlValue) -> Result<SqlValue, String> {
        self.js.value_call("aggregateResult", self.id, &[acc])
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Options {
    read_only: bool,
    foreign_keys: bool,
    double_quotes: bool,
    timeout: u32,
    defensive: bool,
    #[serde(default)]
    limits: LimitValues,
}

#[derive(Default, Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase", default)]
struct LimitValues {
    length: Option<u64>,
    sql_length: Option<u64>,
    column: Option<u64>,
    expr_depth: Option<u64>,
    compound_select: Option<u64>,
    vdbe_op: Option<u64>,
    function_arg: Option<u64>,
    attach: Option<u64>,
    like_pattern_length: Option<u64>,
    variable_number: Option<u64>,
    trigger_depth: Option<u64>,
}

impl LimitValues {
    fn limits(self) -> Limits {
        let mut limits = Limits::secure_defaults();
        for (name, value) in [
            ("length", self.length),
            ("sqlLength", self.sql_length),
            ("column", self.column),
            ("exprDepth", self.expr_depth),
            ("compoundSelect", self.compound_select),
            ("vdbeOp", self.vdbe_op),
            ("functionArg", self.function_arg),
            ("attach", self.attach),
            ("likePatternLength", self.like_pattern_length),
            ("variableNumber", self.variable_number),
            ("triggerDepth", self.trigger_depth),
        ] {
            let Some(value) = value else { continue };
            match name {
                "length" => limits.length = value,
                "sqlLength" => limits.sql_length = value,
                "column" => limits.column = value,
                "exprDepth" => limits.expr_depth = value,
                "compoundSelect" => limits.compound_select = value,
                "vdbeOp" => limits.vdbe_op = value,
                "functionArg" => limits.function_arg = value,
                "attach" => limits.attach = value,
                "likePatternLength" => limits.like_pattern_length = value,
                "variableNumber" => limits.variable_number = value,
                "triggerDepth" => limits.trigger_depth = value,
                _ => {}
            }
        }
        limits
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct WireBindings {
    named: Vec<(String, WireValue)>,
    positional: Vec<WireValue>,
    bare: bool,
    big_ints: bool,
    allow_unknown: bool,
    instance: u64,
}

#[derive(Deserialize)]
#[serde(tag = "k", rename_all = "camelCase")]
enum WireValue {
    Null,
    Integer {
        v: String,
    },
    Real {
        v: f64,
    },
    Infinity,
    NegativeInfinity,
    #[serde(rename = "nan")]
    NaN,
    Text {
        v: String,
    },
    Blob {
        v: String,
    },
}

impl WireValue {
    fn into_sql(self) -> Result<SqlValue, NodeOpError> {
        Ok(match self {
            Self::Null => SqlValue::Null,
            Self::Integer { v } => v.parse::<i64>().map(SqlValue::Integer).map_err(|_| {
                NodeOpError::range_err(
                    Some("ERR_OUT_OF_RANGE"),
                    "SQLite integer is outside the signed 64-bit range",
                )
            })?,
            Self::Real { v } => SqlValue::Real(v),
            Self::Infinity => SqlValue::Real(f64::INFINITY),
            Self::NegativeInfinity => SqlValue::Real(f64::NEG_INFINITY),
            Self::NaN => SqlValue::Real(f64::NAN),
            Self::Text { v } => SqlValue::Text(v),
            Self::Blob { v } => SqlValue::Blob(
                base64::engine::general_purpose::STANDARD
                    .decode(v)
                    .map_err(|_| NodeOpError::type_err("Invalid SQLite blob binding"))?,
            ),
        })
    }
}

impl WireBindings {
    fn bindings(self) -> Result<Bindings, NodeOpError> {
        Ok(Bindings {
            named: self
                .named
                .into_iter()
                .map(|(name, value)| {
                    Ok(Binding {
                        name,
                        value: value.into_sql()?,
                    })
                })
                .collect::<Result<Vec<_>, NodeOpError>>()?,
            positional: self
                .positional
                .into_iter()
                .map(WireValue::into_sql)
                .collect::<Result<Vec<_>, NodeOpError>>()?,
            bare: self.bare,
            big_ints: self.big_ints,
            allow_unknown: self.allow_unknown,
            instance: self.instance,
        })
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Extra {
    name: Option<String>,
    value: Option<f64>,
    reset: bool,
    active: Option<bool>,
    db: Option<String>,
    buffer: Option<String>,
    counter: Option<String>,
    reset_stats: bool,
    instance: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireColumn {
    name: String,
    column: Option<String>,
    database: Option<String>,
    table: Option<String>,
    r#type: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "k", rename_all = "camelCase")]
enum OutValue {
    Null,
    Integer { v: String },
    Real { v: f64 },
    Text { v: String },
    Blob { v: ToJsBuffer },
}

impl OutValue {
    fn from_sql(value: &SqlValue) -> Self {
        match value {
            SqlValue::Null => Self::Null,
            SqlValue::Integer(value) => Self::Integer {
                v: value.to_string(),
            },
            SqlValue::Real(value) => Self::Real { v: *value },
            SqlValue::Text(value) => Self::Text { v: value.clone() },
            SqlValue::Blob(value) => Self::Blob {
                v: ToJsBuffer::from(value.clone()),
            },
        }
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireOutput {
    transaction: bool,
    location: Option<String>,
    source: Option<String>,
    expanded: Option<String>,
    columns: Vec<WireColumn>,
    names: Vec<String>,
    rows: Vec<Vec<OutValue>>,
    changes: Option<OutValue>,
    last_insert_rowid: Option<OutValue>,
    stat: Option<i64>,
    limit: Option<u64>,
    data: Option<ToJsBuffer>,
}

impl WireOutput {
    fn from_output(output: vaeljs_sqlite::Output) -> Self {
        Self {
            transaction: output.transaction,
            location: output.location,
            source: output.source,
            expanded: output.expanded,
            columns: output
                .columns
                .into_iter()
                .map(|column| WireColumn {
                    name: column.name,
                    column: column.column,
                    database: column.database,
                    table: column.table,
                    r#type: column.type_name,
                })
                .collect(),
            names: output.names,
            rows: output
                .rows
                .iter()
                .map(|row| row.iter().map(OutValue::from_sql).collect())
                .collect(),
            changes: output.changes.as_ref().map(OutValue::from_sql),
            last_insert_rowid: output.last_insert_rowid.as_ref().map(OutValue::from_sql),
            ..Self::default()
        }
    }
}

fn engine_error(error: vaeljs_sqlite::Error) -> NodeOpError {
    match error.kind() {
        ErrorKind::InvalidArgType => {
            NodeOpError::new("TypeError", Some("ERR_INVALID_ARG_TYPE"), error.message())
        }
        ErrorKind::InvalidArgValue => {
            NodeOpError::new("TypeError", Some("ERR_INVALID_ARG_VALUE"), error.message())
        }
        ErrorKind::OutOfRange => NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), error.message()),
        ErrorKind::InvalidState => {
            NodeOpError::new("Error", Some("ERR_INVALID_STATE"), error.message())
        }
        ErrorKind::AccessDenied => {
            NodeOpError::new("Error", Some("ERR_ACCESS_DENIED"), error.message())
        }
        ErrorKind::Callback => NodeOpError::new("Error", None, error.message()),
        ErrorKind::Sqlite => NodeOpError::new("Error", Some("ERR_SQLITE_ERROR"), error.message())
            .with_sqlite(error.errcode(), error.errstr().map(str::to_owned)),
    }
}

fn state_error(message: &str) -> NodeOpError {
    NodeOpError::new("Error", Some("ERR_INVALID_STATE"), message)
}

fn limit_error() -> NodeOpError {
    NodeOpError::range_err(Some("ERR_OUT_OF_RANGE"), "SQLite resource limit exceeded")
}

// SAFETY: the database contains no V8 or cppgc references that require tracing.
unsafe impl v8::cppgc::GarbageCollected for Database {
    fn trace(&self, _: &mut v8::cppgc::Visitor) {}
    fn get_name(&self) -> &'static std::ffi::CStr {
        c"NodeSqliteDatabase"
    }
}

#[op2]
#[cppgc]
pub(super) fn op_node_sqlite_open(
    state: &OpState,
    #[string] path: &str,
    #[serde] options: Options,
    _dispatch: v8::Local<v8::Function>,
) -> Result<Database, NodeOpError> {
    let state = state.borrow::<SqliteState>();
    if state.opened.get() >= vaeljs_sqlite::MAX_OPEN_DBS
        && let Some(mut raw_isolate) = state.isolate
    {
        // Unclosed `DatabaseSync` objects may still be awaiting collection.
        // Force a full GC before refusing the connection so their cppgc
        // `Database` (and its MAX_OPEN_DBS slot) is reclaimed.
        // SAFETY: the isolate is live and current on this thread.
        let isolate = unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut(&mut raw_isolate) };
        isolate.low_memory_notification();
    }
    if state.opened.get() >= vaeljs_sqlite::MAX_OPEN_DBS {
        return Err(limit_error());
    }
    let Some(raw_isolate) = state.isolate else {
        return Err(state_error("SQLite backend is unavailable"));
    };
    let open_options = OpenOptions {
        read_only: options.read_only,
        foreign_keys: options.foreign_keys,
        double_quotes: options.double_quotes,
        timeout_ms: options.timeout,
        defensive: options.defensive,
        memory_only: state.memory_only,
        limits: options.limits.limits(),
    };
    let engine = Connection::open(path, &open_options).map_err(engine_error)?;
    let context = state
        .context
        .as_ref()
        .ok_or_else(|| state_error("SQLite backend is unavailable"))?
        .clone();
    let js = Arc::new(JsCallbacks {
        isolate: raw_isolate,
        context,
    });
    state.opened.set(state.opened.get() + 1);
    Ok(Database(RefCell::new(Some(Opened {
        engine,
        js,
        opened: std::rc::Rc::clone(&state.opened),
    }))))
}

#[op2(reentrant)]
#[serde]
pub(super) fn op_node_sqlite(
    #[cppgc] database: &Database,
    #[string] action: &str,
    #[string] sql: &str,
    #[serde] bindings: WireBindings,
    #[serde] extra: Extra,
    dispatch: v8::Local<v8::Function>,
) -> Result<WireOutput, NodeOpError> {
    let mut slot = database
        .0
        .try_borrow_mut()
        .map_err(|_| state_error("Database is busy"))?;
    let Some(opened) = slot.as_mut() else {
        return Err(state_error("database is not open"));
    };
    let isolate_ptr = opened.js.isolate;
    // SAFETY: the op is running on the isolate thread while the runtime keeps
    // the isolate alive; the guard drops before this op returns.
    let mut raw = isolate_ptr;
    let isolate = unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut(&mut raw) };
    let _guard = DispatchGuard::enter(isolate, dispatch)?;
    let connection = &mut opened.engine;
    let mut output = WireOutput::default();
    match action {
        "close" => {
            slot.take();
            return Ok(output);
        }
        "transaction" => output.transaction = connection.is_transaction(),
        "location" => output.location = connection.location(sql),
        "exec" => connection.exec(sql).map_err(engine_error)?,
        "prepare" => {
            output = WireOutput::from_output(
                connection
                    .query(QueryKind::Prepare, sql, &bindings.bindings()?, false)
                    .map_err(engine_error)?,
            );
        }
        "all" | "iterate" => {
            output = WireOutput::from_output(
                connection
                    .query(QueryKind::All, sql, &bindings.bindings()?, false)
                    .map_err(engine_error)?,
            );
        }
        "get" => {
            output = WireOutput::from_output(
                connection
                    .query(QueryKind::Get, sql, &bindings.bindings()?, false)
                    .map_err(engine_error)?,
            );
        }
        "run" => {
            output = WireOutput::from_output(
                connection
                    .query(QueryKind::Run, sql, &bindings.bindings()?, false)
                    .map_err(engine_error)?,
            );
        }
        "columns" => {
            output = WireOutput::from_output(
                connection
                    .query(QueryKind::Columns, sql, &bindings.bindings()?, false)
                    .map_err(engine_error)?,
            );
        }
        "stat" => {
            let counter = extra
                .counter
                .as_deref()
                .ok_or_else(|| NodeOpError::type_err("Expected a string counter"))?;
            output.stat = Some(
                connection
                    .stat(sql, counter, extra.reset_stats, extra.instance)
                    .map_err(engine_error)?,
            );
        }
        "resetStats" => connection
            .reset_stats(sql, extra.instance)
            .map_err(engine_error)?,
        "closeStatement" => connection.close_statement(extra.instance),
        "limitGet" => {
            let name = extra
                .name
                .as_deref()
                .ok_or_else(|| NodeOpError::type_err("Expected a limit name"))?;
            output.limit = Some(connection.limit(name).map_err(engine_error)?);
        }
        "limitSet" => {
            let name = extra
                .name
                .as_deref()
                .ok_or_else(|| NodeOpError::type_err("Expected a limit name"))?;
            let value = if extra.reset {
                None
            } else {
                let value = extra
                    .value
                    .ok_or_else(|| NodeOpError::type_err("Expected a limit value"))?;
                if !value.is_finite() || value < 0.0 {
                    return Err(NodeOpError::type_err(
                        "Limit value must be a non-negative integer or Infinity.",
                    ));
                }
                Some(value as u64)
            };
            output.limit = Some(connection.set_limit(name, value).map_err(engine_error)?);
        }
        "defensive" => connection
            .set_defensive(extra.active.unwrap_or(true))
            .map_err(engine_error)?,
        "serialize" => {
            let data = connection.serialize(sql).map_err(engine_error)?;
            output.data = Some(ToJsBuffer::from(data));
        }
        "deserialize" => {
            let buffer = extra
                .buffer
                .as_deref()
                .ok_or_else(|| NodeOpError::type_err("Expected a buffer"))?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(buffer)
                .map_err(|_| NodeOpError::type_err("Expected a buffer"))?;
            connection.deserialize(&bytes, sql).map_err(engine_error)?;
        }
        _ => return Err(state_error("Unknown SQLite operation")),
    }
    Ok(output)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CallbackOptions {
    deterministic: bool,
    direct_only: bool,
    varargs: bool,
    n_arg: i32,
    window: bool,
}

#[op2]
pub(super) fn op_node_sqlite_function(
    #[cppgc] database: &Database,
    #[string] name: &str,
    #[serde] options: CallbackOptions,
    #[smi] id: i32,
) -> Result<(), NodeOpError> {
    let mut slot = database
        .0
        .try_borrow_mut()
        .map_err(|_| state_error("Database is busy"))?;
    let opened = slot
        .as_mut()
        .ok_or_else(|| state_error("database is not open"))?;
    let callback = JsonScalar {
        js: Arc::clone(&opened.js),
        id: id as u32,
    };
    opened
        .engine
        .create_function(
            name,
            FunctionOptions {
                deterministic: options.deterministic,
                direct_only: options.direct_only,
                varargs: options.varargs,
                n_arg: options.n_arg,
            },
            Arc::new(callback),
        )
        .map_err(engine_error)
}

#[op2]
pub(super) fn op_node_sqlite_aggregate(
    #[cppgc] database: &Database,
    #[string] name: &str,
    #[serde] options: CallbackOptions,
    #[smi] id: i32,
) -> Result<(), NodeOpError> {
    let mut slot = database
        .0
        .try_borrow_mut()
        .map_err(|_| state_error("Database is busy"))?;
    let opened = slot
        .as_mut()
        .ok_or_else(|| state_error("database is not open"))?;
    let callback = JsonAggregate {
        js: Arc::clone(&opened.js),
        id: id as u32,
    };
    opened
        .engine
        .create_aggregate(
            name,
            FunctionOptions {
                deterministic: options.deterministic,
                direct_only: options.direct_only,
                varargs: options.varargs,
                n_arg: options.n_arg,
            },
            options.window,
            Arc::new(callback),
        )
        .map_err(engine_error)
}

#[op2(fast)]
pub(super) fn op_node_sqlite_authorizer(
    #[cppgc] database: &Database,
    #[smi] id: i32,
) -> Result<(), NodeOpError> {
    let slot = database
        .0
        .try_borrow()
        .map_err(|_| state_error("Database is busy"))?;
    let opened = slot
        .as_ref()
        .ok_or_else(|| state_error("database is not open"))?;
    if id < 0 {
        opened.engine.set_user_authorizer(None);
        return Ok(());
    }
    let js = Arc::clone(&opened.js);
    let id = id as u32;
    opened
        .engine
        .set_user_authorizer(Some(Arc::new(move |event| js.authorize(id, event))));
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupOptions {
    rate: i32,
    source: String,
    target: String,
}

#[op2(reentrant)]
pub(super) fn op_node_sqlite_backup(
    #[cppgc] database: &Database,
    #[string] path: &str,
    #[serde] options: BackupOptions,
    #[smi] progress_id: i32,
    dispatch: v8::Local<v8::Function>,
) -> Result<u32, NodeOpError> {
    let slot = database
        .0
        .try_borrow()
        .map_err(|_| state_error("Database is busy"))?;
    let opened = slot
        .as_ref()
        .ok_or_else(|| state_error("database is not open"))?;
    if options.rate <= 0 {
        return Err(NodeOpError::range_err(
            Some("ERR_OUT_OF_RANGE"),
            "The \"options.rate\" argument must be a positive integer.",
        ));
    }
    let mut raw = opened.js.isolate;
    // SAFETY: the op runs on the isolate thread and the runtime keeps the
    // isolate alive; the guard drops before returning.
    let isolate = unsafe { v8::Isolate::ref_from_raw_isolate_ptr_mut(&mut raw) };
    let _guard = DispatchGuard::enter(isolate, dispatch)?;
    let js = Arc::clone(&opened.js);
    opened
        .engine
        .backup(
            path,
            &options.source,
            &options.target,
            options.rate,
            |total, remaining| {
                if progress_id >= 0 {
                    let payload = format!("[{total},{remaining}]");
                    js.call("progress", progress_id as u32, &payload)
                        .map_err(|message| {
                            vaeljs_sqlite::Error::new(ErrorKind::Callback, message)
                        })?;
                }
                Ok(())
            },
        )
        .map_err(engine_error)
}
