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
    /// Thread-safe isolate handle for termination checks from callbacks.
    pub(super) isolate_handle: Option<v8::IsolateHandle>,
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
    /// The reentrant op's `PinScope`, captured with full provenance via
    /// `std::ptr::from_mut` at the op entry point (R2). The pointer is
    /// valid only while the guard that pushed this frame is alive on the
    /// stack, which is exactly the window in which SQLite can invoke
    /// JavaScript callbacks synchronously; the guard's phantom lifetime
    /// binds the frame to that window. Lifetimes are erased to `'static`
    /// solely so the frame can live in the thread-local stack — the
    /// guard, not the frame, is what enforces the real lifetimes.
    scope: std::ptr::NonNull<v8::PinScope<'static, 'static>>,
}

struct DispatchGuard<'a, 's, 'i> {
    pushed: bool,
    _scope: std::marker::PhantomData<&'a mut v8::PinScope<'s, 'i>>,
}

impl<'a, 's, 'i> DispatchGuard<'a, 's, 'i> {
    fn enter(
        scope: &'a mut v8::PinScope<'s, 'i>,
        dispatch: v8::Local<v8::Function>,
    ) -> Result<Self, NodeOpError> {
        let function = v8::Global::new(scope, dispatch);
        let pointer: std::ptr::NonNull<v8::PinScope<'s, 'i>> =
            std::ptr::NonNull::new(std::ptr::from_mut(scope))
                .ok_or_else(|| state_error("SQLite callback dispatch is unavailable"))?;
        let stored = pointer.cast::<v8::PinScope<'static, 'static>>();
        DISPATCH_STACK.with(|stack| {
            stack.borrow_mut().push(DispatchFrame {
                function,
                scope: stored,
            });
        });
        Ok(Self {
            pushed: true,
            _scope: std::marker::PhantomData,
        })
    }
}

impl<'a, 's, 'i> Drop for DispatchGuard<'a, 's, 'i> {
    fn drop(&mut self) {
        if self.pushed {
            DISPATCH_STACK.with(|stack| {
                stack.borrow_mut().pop();
            });
        }
    }
}

struct JsCallbacks {
    isolate_handle: v8::IsolateHandle,
    context: v8::Global<v8::Context>,
}

// SAFETY: V8 globals and the isolate pointer are only dereferenced from the
// isolate thread, synchronously inside an op that invoked the engine. rusqlite
// requires `Send`/`Sync` for its callback closures; no callback crosses threads.
unsafe impl Send for JsCallbacks {}
unsafe impl Sync for JsCallbacks {}

impl JsCallbacks {
    fn call(
        &self,
        kind: &str,
        id: u32,
        payload: &str,
    ) -> std::result::Result<String, vaeljs_sqlite::CallbackFailure> {
        use vaeljs_sqlite::CallbackFailure;
        let (function, scope_pointer) = DISPATCH_STACK
            .with(|stack| {
                stack
                    .borrow()
                    .last()
                    .map(|frame| (frame.function.clone(), frame.scope))
            })
            .ok_or_else(|| CallbackFailure::new("SQLite callback dispatch is unavailable"))?;
        if self.isolate_handle.is_execution_terminating() {
            return Err(CallbackFailure::new(
                "SQLite callback execution was terminated",
            ));
        }
        // NSQL-07/R2: build nested scopes from the reentrant op's own
        // `PinScope` (pushed by `DispatchGuard`) instead of fabricating a
        // second `&mut v8::Isolate` from a raw pointer while deno_core owns
        // the isolate for the op, and without a redundant `CallbackScope`:
        // `outer` already carries the isolate and context, so it goes
        // straight into `TryCatch`. The guard is alive on the stack for
        // the whole engine call, so the scope pointer is valid here; the
        // original `&mut PinScope` in the op frame is not used again while
        // the engine runs, and this callback runs synchronously on the
        // same thread inside that window.
        let mut scope_pointer = scope_pointer;
        // SAFETY: see the invariant above; `scope_pointer` was captured
        // from the live op `PinScope` by the still-alive guard.
        let pin_scope: &mut v8::PinScope<'_, '_> = unsafe { scope_pointer.as_mut() };
        v8::scope_with_context!(let outer, pin_scope, &self.context);
        let catch_storage = std::pin::pin!(v8::TryCatch::new(outer));
        let mut try_catch = catch_storage.init();
        let function = v8::Local::new(&try_catch, &function);
        let kind: v8::Local<v8::Value> = v8::String::new(&try_catch, kind)
            .ok_or_else(|| CallbackFailure::new("SQLite callback dispatch failed"))?
            .into();
        let id: v8::Local<v8::Value> = v8::Number::new(&try_catch, f64::from(id)).into();
        let payload: v8::Local<v8::Value> = v8::String::new(&try_catch, payload)
            .ok_or_else(|| CallbackFailure::new("SQLite callback dispatch failed"))?
            .into();
        let receiver = v8::undefined(&try_catch).into();
        let Some(value) = function.call(&try_catch, receiver, &[kind, id, payload]) else {
            if try_catch.has_terminated() {
                return Err(CallbackFailure::new(
                    "SQLite callback execution was terminated",
                ));
            }
            // NSQL-04: preserve ERR_OUT_OF_RANGE raised inside the JS
            // dispatch (e.g. encodeCallback's budget check) as a typed
            // backend failure instead of flattening it to a generic
            // callback error.
            let (message, out_of_range) = try_catch
                .exception()
                .map(|exception| {
                    let mut out_of_range = false;
                    let mut message = None;
                    if exception.is_object()
                        && let Some(object) = exception.to_object(&try_catch)
                    {
                        if let Some(key) = v8::String::new(&try_catch, "code")
                            && let Some(code) = object
                                .get(&try_catch, key.into())
                                .and_then(|value| value.to_string(&try_catch))
                            && code.to_rust_string_lossy(&try_catch) == "ERR_OUT_OF_RANGE"
                        {
                            out_of_range = true;
                        }
                        if let Some(key) = v8::String::new(&try_catch, "message") {
                            message = object
                                .get(&try_catch, key.into())
                                .and_then(|value| value.to_string(&try_catch));
                        }
                    }
                    let message = message
                        .or_else(|| exception.to_string(&try_catch))
                        .map(|string| string.to_rust_string_lossy(&try_catch))
                        .unwrap_or_else(|| "SQLite callback threw".to_owned());
                    (message, out_of_range)
                })
                .unwrap_or_else(|| ("SQLite callback threw".to_owned(), false));
            try_catch.reset();
            return Err(if out_of_range {
                CallbackFailure::with_kind(ErrorKind::OutOfRange, message)
            } else {
                CallbackFailure::new(message)
            });
        };
        value
            .to_string(&try_catch)
            .map(|string| string.to_rust_string_lossy(&try_catch))
            .ok_or_else(|| CallbackFailure::new("SQLite callback must return a string"))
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
        self.call("authorize", id, &payload)
            .map_err(|failure| failure.message().to_owned())?
            .trim()
            .parse::<i32>()
            .map_err(|_| "Authorizer callback returned an invalid authorization code".to_owned())
    }

    fn value_call(
        &self,
        kind: &str,
        id: u32,
        value: &[SqlValue],
    ) -> std::result::Result<SqlValue, vaeljs_sqlite::CallbackFailure> {
        use vaeljs_sqlite::CallbackFailure;
        let payload = serde_json::to_string(&JsonValue::list(value))
            .map_err(|error| CallbackFailure::new(error.to_string()))?;
        let response = self.call(kind, id, &payload)?;
        // R2 (Sec M2): bound the response before JSON/base64 decoding so
        // an oversized callback payload cannot force a giant allocation
        // past the 32 MiB value budget (48 MiB covers base64 overhead).
        if response.len() > vaeljs_sqlite::MAX_CALLBACK_JSON_BYTES {
            return Err(CallbackFailure::with_kind(
                ErrorKind::OutOfRange,
                "SQLite callback value exceeds 32 MiB",
            ));
        }
        let parsed = serde_json::from_str::<JsonValue>(&response)
            .map_err(|_| CallbackFailure::new("SQLite callback returned an invalid value"))?;
        parsed.into_sql().map_err(|error| {
            if error.code == Some("ERR_OUT_OF_RANGE") {
                CallbackFailure::with_kind(ErrorKind::OutOfRange, error.to_string())
            } else {
                CallbackFailure::new(error.to_string())
            }
        })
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
            Self::Text { v } => {
                // NSQL-04: charge callback returns against MAX_BYTES here
                // too (the backend re-checks with a typed error kind).
                if v.len() > vaeljs_sqlite::MAX_BYTES {
                    return Err(NodeOpError::range_err(
                        Some("ERR_OUT_OF_RANGE"),
                        "SQLite callback value exceeds 32 MiB",
                    ));
                }
                SqlValue::Text(v)
            }
            Self::Blob { v } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(v)
                    .map_err(|_| NodeOpError::type_err("Invalid SQLite blob value"))?;
                if bytes.len() > vaeljs_sqlite::MAX_BYTES {
                    return Err(NodeOpError::range_err(
                        Some("ERR_OUT_OF_RANGE"),
                        "SQLite callback value exceeds 32 MiB",
                    ));
                }
                SqlValue::Blob(bytes)
            }
        })
    }
}

struct JsonScalar {
    js: Arc<JsCallbacks>,
    id: u32,
}

impl ScalarCallback for JsonScalar {
    fn call(
        &self,
        args: &[SqlValue],
    ) -> std::result::Result<SqlValue, vaeljs_sqlite::CallbackFailure> {
        self.js.value_call("scalar", self.id, args)
    }
}

struct JsonAggregate {
    js: Arc<JsCallbacks>,
    id: u32,
}

impl AggregateCallback for JsonAggregate {
    fn start(&self) -> std::result::Result<SqlValue, vaeljs_sqlite::CallbackFailure> {
        self.js.value_call("aggregateStart", self.id, &[])
    }

    fn step(
        &self,
        acc: &SqlValue,
        args: &[SqlValue],
    ) -> std::result::Result<SqlValue, vaeljs_sqlite::CallbackFailure> {
        let mut values = Vec::with_capacity(args.len() + 1);
        values.push(acc.clone());
        values.extend_from_slice(args);
        self.js.value_call("aggregateStep", self.id, &values)
    }

    fn inverse(
        &self,
        acc: &SqlValue,
        args: &[SqlValue],
    ) -> std::result::Result<SqlValue, vaeljs_sqlite::CallbackFailure> {
        let mut values = Vec::with_capacity(args.len() + 1);
        values.push(acc.clone());
        values.extend_from_slice(args);
        self.js.value_call("aggregateInverse", self.id, &values)
    }

    fn result(
        &self,
        acc: &SqlValue,
    ) -> std::result::Result<SqlValue, vaeljs_sqlite::CallbackFailure> {
        self.js
            .value_call("aggregateResult", self.id, std::slice::from_ref(acc))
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
    cursor_id: u64,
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
            cursor_id: self.cursor_id,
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
    cursor_id: u64,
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
    /// Consumes the backend value so text/blob payloads move into the wire
    /// representation instead of being cloned a second time (NSQL-06).
    fn from_sql(value: SqlValue) -> Self {
        match value {
            SqlValue::Null => Self::Null,
            SqlValue::Integer(value) => Self::Integer {
                v: value.to_string(),
            },
            SqlValue::Real(value) => Self::Real { v: value },
            SqlValue::Text(value) => Self::Text { v: value },
            SqlValue::Blob(value) => Self::Blob {
                v: ToJsBuffer::from(value),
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
                .into_iter()
                .map(|row| row.into_iter().map(OutValue::from_sql).collect())
                .collect(),
            changes: output.changes.map(OutValue::from_sql),
            last_insert_rowid: output.last_insert_rowid.map(OutValue::from_sql),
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
    scope: &mut v8::PinScope<'_, '_>,
    state: &OpState,
    #[string] path: &str,
    #[serde] options: Options,
    _dispatch: v8::Local<v8::Function>,
) -> Result<Database, NodeOpError> {
    // File-backed opens fail closed in checked mode (`:memory:` allowed).
    if path != ":memory:" {
        let fast = state
            .try_borrow::<crate::perm_state::PermissionRuntimeState>()
            .is_some_and(|perm| perm.is_unrestricted_fast_path());
        if !fast {
            return Err(NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                "Permission denied: fs:read",
            ));
        }
    }
    let state = state.borrow::<SqliteState>();
    if state.opened.get() >= vaeljs_sqlite::MAX_OPEN_DBS {
        // Unclosed `DatabaseSync` objects may still be awaiting collection.
        // Force a full GC before refusing the connection so their cppgc
        // `Database` (and its MAX_OPEN_DBS slot) is reclaimed. The op's
        // own `PinScope` carries the isolate, so no raw pointer is needed.
        scope.low_memory_notification();
    }
    if state.opened.get() >= vaeljs_sqlite::MAX_OPEN_DBS {
        return Err(limit_error());
    }
    let Some(isolate_handle) = state.isolate_handle.clone() else {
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
        isolate_handle,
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
    scope: &mut v8::PinScope<'_, '_>,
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
    let _guard = DispatchGuard::enter(scope, dispatch)?;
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
        "expanded" => {
            // NSQL-02: lazy expandedSQL backing for StatementSync.expandedSQL.
            output.expanded = connection
                .expanded_sql(sql, &bindings.bindings()?)
                .map_err(engine_error)?;
        }
        "iterateStart" => {
            output = WireOutput::from_output(
                connection
                    .cursor_start(sql, &bindings.bindings()?)
                    .map_err(engine_error)?,
            );
        }
        "iterateNext" => {
            let cursor_id = if bindings.cursor_id != 0 {
                bindings.cursor_id
            } else {
                extra.cursor_id
            };
            output =
                WireOutput::from_output(connection.cursor_next(cursor_id).map_err(engine_error)?);
        }
        "iterateClose" => {
            let cursor_id = if bindings.cursor_id != 0 {
                bindings.cursor_id
            } else {
                extra.cursor_id
            };
            connection.cursor_close(cursor_id);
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
    scope: &mut v8::PinScope<'_, '_>,
    state: &OpState,
    #[cppgc] database: &Database,
    #[string] path: &str,
    #[serde] options: BackupOptions,
    #[smi] progress_id: i32,
    dispatch: v8::Local<v8::Function>,
) -> Result<u32, NodeOpError> {
    if path != ":memory:" {
        let fast = state
            .try_borrow::<crate::perm_state::PermissionRuntimeState>()
            .is_some_and(|perm| perm.is_unrestricted_fast_path());
        if !fast {
            return Err(NodeOpError::new(
                "Error",
                Some("ERR_ACCESS_DENIED"),
                "Permission denied: fs:write",
            ));
        }
    }
    // R2 (Sec L2): a mutable borrow, matching QuickJS and `op_node_sqlite`,
    // so a reentrant `backup()`/`setAuthorizer()` from inside a progress
    // callback is refused instead of aliasing the live backup.
    let slot = database
        .0
        .try_borrow_mut()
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
    let _guard = DispatchGuard::enter(scope, dispatch)?;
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
                        .map_err(|failure| {
                            vaeljs_sqlite::Error::new(failure.kind(), failure.message().to_owned())
                        })?;
                }
                Ok(())
            },
        )
        .map_err(engine_error)
}
