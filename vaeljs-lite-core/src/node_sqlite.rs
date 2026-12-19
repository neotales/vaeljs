//! Synchronous, zero-Tokio `node:sqlite` for QuickJS.
//!
//! The safe SQLite work lives in [`vaeljs_sqlite`]; this module translates
//! QuickJS values, installs the host functions consumed by the shared
//! JavaScript module, and keeps one engine per JavaScript database handle.

use std::collections::HashMap;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;

use base64::Engine as _;
use std::cell::RefCell;

use rquickjs::{
    Array, Class, Ctx, Exception, Function, Object, Result, TypedArray, Value, class, qjs,
};
use serde::{Deserialize, Serialize};
use vaeljs_sqlite::{
    AggregateCallback, AuthEvent, Binding, Bindings, Connection, ErrorKind, FunctionOptions,
    Limits, OpenOptions, QueryKind, ScalarCallback, SqlValue,
};

thread_local! {
    static CURRENT_DISPATCH: RefCell<Option<qjs::JSValue>> = const { RefCell::new(None) };
}

struct DispatchGuard {
    previous: Option<qjs::JSValue>,
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        CURRENT_DISPATCH.with(|slot| *slot.borrow_mut() = self.previous);
    }
}

fn with_dispatch<T>(dispatch: &Function<'_>, f: impl FnOnce() -> Result<T>) -> Result<T> {
    let previous = CURRENT_DISPATCH.with(|slot| slot.borrow_mut().replace(dispatch.as_raw()));
    let _guard = DispatchGuard { previous };
    f()
}

struct JsCallbacks {
    ctx: NonNull<qjs::JSContext>,
}

// SAFETY: the QuickJS context pointer and persistent handle are only used
// synchronously on the single runtime thread while an op is executing.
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
        // SAFETY: the context is live and entered; callbacks only run
        // synchronously from the engine during this op.
        let ctx = unsafe { Ctx::from_raw(self.ctx) };
        let raw = CURRENT_DISPATCH
            .with(|slot| *slot.borrow())
            .ok_or_else(|| CallbackFailure::new("SQLite callback dispatch is unavailable"))?;
        // SAFETY: duplicate the dispatcher reference because `Value::from_raw`
        // takes ownership of the reference it wraps. The argument stays alive
        // on the JavaScript stack for the duration of this synchronous call.
        let raw = unsafe { qjs::JS_DupValue(ctx.as_raw().as_ptr(), raw) };
        let value = unsafe { Value::from_raw(ctx.clone(), raw) };
        let function = value
            .into_function()
            .ok_or_else(|| CallbackFailure::new("SQLite callback dispatch is not a function"))?;
        match function.call::<_, Value>((kind.to_owned(), id, payload.to_owned())) {
            Ok(value) => value
                .get::<String>()
                .map_err(|_| CallbackFailure::new("SQLite callback must return a string")),
            Err(_) => {
                let exception = ctx.catch();
                // Uncatchable errors (interrupt handler, stack overflow) must
                // not be flattened into a catchable callback message.
                if exception.is_uncatchable_error() {
                    return Err(CallbackFailure::new(ctx.throw(exception).to_string()));
                }
                // NSQL-04: preserve ERR_OUT_OF_RANGE raised inside the JS
                // dispatch (encodeCallback's budget check) as a typed
                // backend failure instead of a generic callback error.
                let out_of_range = exception
                    .as_object()
                    .and_then(|object| object.get::<_, String>("code").ok())
                    .is_some_and(|code| code == "ERR_OUT_OF_RANGE");
                let message = exception
                    .as_exception()
                    .and_then(|exception| exception.message())
                    .unwrap_or_else(|| "SQLite callback threw".to_owned());
                Err(if out_of_range {
                    CallbackFailure::with_kind(ErrorKind::OutOfRange, message)
                } else {
                    CallbackFailure::new(message)
                })
            }
        }
    }

    fn authorize(&self, id: u32, event: AuthEvent) -> std::result::Result<i32, String> {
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
        values: &[SqlValue],
    ) -> std::result::Result<SqlValue, vaeljs_sqlite::CallbackFailure> {
        use vaeljs_sqlite::CallbackFailure;
        let payload = serde_json::to_string(&JsonValue::list(values))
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
        parsed.into_sql()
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

    fn into_sql(self) -> std::result::Result<SqlValue, vaeljs_sqlite::CallbackFailure> {
        use vaeljs_sqlite::CallbackFailure;
        Ok(match self {
            Self::Null => SqlValue::Null,
            Self::Integer { v } => v.parse::<i64>().map(SqlValue::Integer).map_err(|_| {
                CallbackFailure::new(
                    "SQLite callback returned an integer outside the signed 64-bit range",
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
                    return Err(CallbackFailure::with_kind(
                        ErrorKind::OutOfRange,
                        "SQLite callback value exceeds 32 MiB",
                    ));
                }
                SqlValue::Text(v)
            }
            Self::Blob { v } => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(v)
                    .map_err(|_| {
                        CallbackFailure::new("SQLite callback returned an invalid base64 blob")
                    })?;
                if bytes.len() > vaeljs_sqlite::MAX_BYTES {
                    return Err(CallbackFailure::with_kind(
                        ErrorKind::OutOfRange,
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

struct Handle {
    engine: Connection,
    js: Arc<JsCallbacks>,
}

type SharedHandle = Rc<RefCell<Option<Handle>>>;

#[derive(Default)]
struct Table {
    next_id: u32,
    handles: HashMap<u32, SharedHandle>,
}

/// GC finalizer token. The JavaScript `DatabaseSync` keeps this object alive
/// only while its state is reachable; when QuickJS collects the state, `Drop`
/// releases the native SQLite handle and its `MAX_OPEN_DBS` slot.
struct DatabaseToken {
    table: Rc<std::cell::RefCell<Table>>,
    id: u32,
}

impl Drop for DatabaseToken {
    fn drop(&mut self) {
        release_handle(&self.table, self.id);
    }
}

impl<'js> class::Trace<'js> for DatabaseToken {
    fn trace<'a>(&self, _tracer: class::Tracer<'a, 'js>) {}
}

unsafe impl<'js> rquickjs::JsLifetime<'js> for DatabaseToken {
    type Changed<'to> = DatabaseToken;
}

impl<'js> class::JsClass<'js> for DatabaseToken {
    const NAME: &'static str = "VaelSqliteDatabase";
    type Mutable = class::Readable;

    fn prototype(ctx: &Ctx<'js>) -> Result<Option<Object<'js>>> {
        let _ = ctx;
        Ok(None)
    }

    fn constructor(ctx: &Ctx<'js>) -> Result<Option<rquickjs::Constructor<'js>>> {
        let _ = ctx;
        Ok(None)
    }
}

/// Installs the SQLite host functions on the shared Node comptime host object.
pub(super) fn install<'js>(ctx: &Ctx<'js>, host: &Object<'js>, memory_only: bool) -> Result<()> {
    let table: Rc<std::cell::RefCell<Table>> = Rc::new(std::cell::RefCell::new(Table {
        next_id: 1,
        handles: HashMap::new(),
    }));

    {
        let table = Rc::clone(&table);
        let self_table = Rc::clone(&table);
        host.set(
            "sqliteOpen",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, path: String, options: Object<'js>| -> Result<Object<'js>> {
                    if path != ":memory:" && !crate::perm_state::snapshot(&ctx).fast_path {
                        return Err(crate::node_compat::throw_with_code(
                            &ctx,
                            None,
                            Some("ERR_ACCESS_DENIED"),
                            "Permission denied: fs:read",
                        ));
                    }
                    let open = parse_open_options(&ctx, &options, memory_only)?;
                    let engine = Connection::open(&path, &open)
                        .map_err(|error| throw_engine_error(&ctx, &error))?;
                    let js = Arc::new(JsCallbacks { ctx: ctx.as_raw() });
                    let mut table = table.borrow_mut();
                    if table.handles.len() >= vaeljs_sqlite::MAX_OPEN_DBS {
                        // Reclaim handles whose `DatabaseSync` owners were
                        // garbage collected but whose finalizers have not run
                        // yet before refusing the connection.
                        drop(table);
                        ctx.run_gc();
                        table = self_table.borrow_mut();
                        if table.handles.len() >= vaeljs_sqlite::MAX_OPEN_DBS {
                            return Err(crate::node_compat::throw_with_code(
                                &ctx,
                                Some("RangeError"),
                                Some("ERR_OUT_OF_RANGE"),
                                "SQLite resource limit exceeded",
                            ));
                        }
                    }
                    let id = table.next_id;
                    table.next_id = table.next_id.wrapping_add(1).max(1);
                    table
                        .handles
                        .insert(id, Rc::new(RefCell::new(Some(Handle { engine, js }))));
                    drop(table);
                    let out = Object::new(ctx.clone())?;
                    out.set("id", id)?;
                    out.set(
                        "token",
                        Class::instance(
                            ctx.clone(),
                            DatabaseToken {
                                table: Rc::clone(&self_table),
                                id,
                            },
                        )?,
                    )?;
                    Ok(out)
                },
            )?,
        )?;
    }

    {
        let table = Rc::clone(&table);
        host.set(
            "sqlite",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      id: u32,
                      action: String,
                      sql: String,
                      bindings: Value<'js>,
                      extra: Value<'js>,
                      dispatch: Function<'js>|
                      -> Result<Value<'js>> {
                    with_dispatch(&dispatch, || {
                        call(&ctx, &table, id, &action, &sql, &bindings, &extra)
                    })
                },
            )?,
        )?;
    }

    {
        let table = Rc::clone(&table);
        host.set(
            "sqliteRelease",
            Function::new(ctx.clone(), move |_ctx: Ctx<'js>, id: u32| {
                release_handle(&table, id);
            })?,
        )?;
    }

    {
        let table = Rc::clone(&table);
        host.set(
            "sqliteFunction",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      id: u32,
                      name: String,
                      options: Object<'js>,
                      function_id: u32|
                      -> Result<()> {
                    let shared = shared_handle(&ctx, &table, id)?;
                    let mut slot = shared.try_borrow_mut().map_err(|_| busy_error(&ctx))?;
                    let handle = slot.as_mut().ok_or_else(|| not_open_error(&ctx))?;
                    let flags = parse_callback_options(&ctx, &options)?;
                    let callback = JsonScalar {
                        js: Arc::clone(&handle.js),
                        id: function_id,
                    };
                    handle
                        .engine
                        .create_function(&name, flags, Arc::new(callback))
                        .map_err(|error| throw_engine_error(&ctx, &error))
                },
            )?,
        )?;
    }

    {
        let table = Rc::clone(&table);
        host.set(
            "sqliteAggregate",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      id: u32,
                      name: String,
                      options: Object<'js>,
                      function_id: u32|
                      -> Result<()> {
                    let shared = shared_handle(&ctx, &table, id)?;
                    let mut slot = shared.try_borrow_mut().map_err(|_| busy_error(&ctx))?;
                    let handle = slot.as_mut().ok_or_else(|| not_open_error(&ctx))?;
                    let flags = parse_callback_options(&ctx, &options)?;
                    let window = own_option::<bool>(&options, "window")?.unwrap_or(false);
                    let callback = JsonAggregate {
                        js: Arc::clone(&handle.js),
                        id: function_id,
                    };
                    handle
                        .engine
                        .create_aggregate(&name, flags, window, Arc::new(callback))
                        .map_err(|error| throw_engine_error(&ctx, &error))
                },
            )?,
        )?;
    }

    {
        let table = Rc::clone(&table);
        host.set(
            "sqliteAuthorizer",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, id: u32, callback_id: i32| -> Result<()> {
                    let shared = shared_handle(&ctx, &table, id)?;
                    let slot = shared.try_borrow().map_err(|_| busy_error(&ctx))?;
                    let handle = slot.as_ref().ok_or_else(|| not_open_error(&ctx))?;
                    if callback_id < 0 {
                        handle.engine.set_user_authorizer(None);
                        return Ok(());
                    }
                    let js = Arc::clone(&handle.js);
                    let callback_id = callback_id as u32;
                    handle
                        .engine
                        .set_user_authorizer(Some(Arc::new(move |event| {
                            js.authorize(callback_id, event)
                        })));
                    Ok(())
                },
            )?,
        )?;
    }

    {
        let table = Rc::clone(&table);
        host.set(
            "sqliteBackup",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>,
                      id: u32,
                      path: String,
                      options: Object<'js>,
                      progress_id: i32,
                      dispatch: Function<'js>|
                      -> Result<u32> {
                    if path != ":memory:" && !crate::perm_state::snapshot(&ctx).fast_path {
                        return Err(crate::node_compat::throw_with_code(
                            &ctx,
                            None,
                            Some("ERR_ACCESS_DENIED"),
                            "Permission denied: fs:write",
                        ));
                    }
                    let shared = shared_handle(&ctx, &table, id)?;
                    let slot = shared.try_borrow_mut().map_err(|_| busy_error(&ctx))?;
                    let handle = slot.as_ref().ok_or_else(|| not_open_error(&ctx))?;
                    let rate = own_option::<i64>(&options, "rate")?.unwrap_or(100);
                    if rate <= 0 || rate > i64::from(i32::MAX) {
                        return Err(crate::node_compat::throw_with_code(
                            &ctx,
                            Some("RangeError"),
                            Some("ERR_OUT_OF_RANGE"),
                            "The \"options.rate\" argument must be a positive integer.",
                        ));
                    }
                    let source: String =
                        own_option::<String>(&options, "source")?.unwrap_or_else(|| "main".into());
                    let target: String =
                        own_option::<String>(&options, "target")?.unwrap_or_else(|| "main".into());
                    let js = Arc::clone(&handle.js);
                    with_dispatch(&dispatch, || {
                        handle
                            .engine
                            .backup(&path, &source, &target, rate as i32, |total, remaining| {
                                if progress_id >= 0 {
                                    let payload = format!("[{total},{remaining}]");
                                    let result =
                                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                            || js.call("progress", progress_id as u32, &payload),
                                        ));
                                    match result {
                                        Ok(Ok(_)) => {}
                                        Ok(Err(failure)) => {
                                            return Err(vaeljs_sqlite::Error::new(
                                                failure.kind(),
                                                failure.message().to_owned(),
                                            ));
                                        }
                                        Err(_) => {
                                            return Err(vaeljs_sqlite::Error::new(
                                                ErrorKind::Callback,
                                                "SQLite backup progress callback panicked",
                                            ));
                                        }
                                    }
                                }
                                Ok(())
                            })
                            .map_err(|error| throw_engine_error(&ctx, &error))
                    })
                },
            )?,
        )?;
    }

    Ok(())
}

fn shared_handle(
    ctx: &Ctx<'_>,
    table: &Rc<std::cell::RefCell<Table>>,
    id: u32,
) -> Result<SharedHandle> {
    table
        .borrow()
        .handles
        .get(&id)
        .cloned()
        .ok_or_else(|| not_open_error(ctx))
}

fn release_handle(table: &Rc<std::cell::RefCell<Table>>, id: u32) {
    let shared = table.borrow_mut().handles.remove(&id);
    if let Some(shared) = shared
        && let Ok(mut slot) = shared.try_borrow_mut()
        && let Some(handle) = slot.take()
    {
        drop(handle);
    }
}

fn busy_error(ctx: &Ctx<'_>) -> rquickjs::Error {
    crate::node_compat::throw_with_code(ctx, None, Some("ERR_INVALID_STATE"), "Database is busy")
}

fn not_open_error(ctx: &Ctx<'_>) -> rquickjs::Error {
    crate::node_compat::throw_with_code(
        ctx,
        None,
        Some("ERR_INVALID_STATE"),
        "database is not open",
    )
}

/// Own-property presence via one `JS_GetOwnProperty` probe (null
/// descriptor), without materialising the object's whole key list
/// (NSQL-13). Never invokes a getter or setter.
fn own_present(object: &Object<'_>, name: &str) -> Result<bool> {
    let ctx = object.ctx();
    let raw = ctx.as_raw().as_ptr();
    let Ok(cname) = std::ffi::CString::new(name) else {
        return Ok(false);
    };
    // SAFETY: `raw` is the live context of `object`; the atom is created
    // and freed exactly once on every path.
    let atom = unsafe { qjs::JS_NewAtom(raw, cname.as_ptr()) };
    if atom == qjs::JS_ATOM_NULL {
        return Err(rquickjs::Error::Unknown);
    }
    let found = unsafe { qjs::JS_GetOwnProperty(raw, std::ptr::null_mut(), object.as_raw(), atom) };
    unsafe { qjs::JS_FreeAtom(raw, atom) };
    if found < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(found == 1)
}

/// Reads an own enumerable property, ignoring `Object.prototype` pollution.
fn own_option<'js, T>(object: &Object<'js>, name: &str) -> Result<Option<T>>
where
    T: rquickjs::FromJs<'js>,
{
    if !own_present(object, name)? {
        return Ok(None);
    }
    object.get::<_, Option<T>>(name)
}

fn parse_open_options(
    ctx: &Ctx<'_>,
    options: &Object<'_>,
    memory_only: bool,
) -> Result<OpenOptions> {
    let mut limits = Limits::secure_defaults();
    if let Some(limit_options) = own_option::<Object>(options, "limits")? {
        for name in [
            "length",
            "sqlLength",
            "column",
            "exprDepth",
            "compoundSelect",
            "vdbeOp",
            "functionArg",
            "attach",
            "likePatternLength",
            "variableNumber",
            "triggerDepth",
        ] {
            let value = own_option::<f64>(&limit_options, name)?;
            let Some(value) = value else { continue };
            if value == f64::INFINITY {
                continue;
            }
            if !value.is_finite() || value < 0.0 || value > i32::MAX as f64 {
                return Err(crate::node_compat::throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "Limit value must be a non-negative integer or Infinity.",
                ));
            }
            let value = value as u64;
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
    }
    Ok(OpenOptions {
        read_only: own_option::<bool>(options, "readOnly")?.unwrap_or(false),
        foreign_keys: own_option::<bool>(options, "foreignKeys")?.unwrap_or(true),
        double_quotes: own_option::<bool>(options, "doubleQuotes")?.unwrap_or(false),
        timeout_ms: own_option::<u32>(options, "timeout")?.unwrap_or(0),
        defensive: own_option::<bool>(options, "defensive")?.unwrap_or(true),
        memory_only,
        limits,
    })
}

fn parse_callback_options(ctx: &Ctx<'_>, options: &Object<'_>) -> Result<FunctionOptions> {
    let _ = ctx;
    Ok(FunctionOptions {
        deterministic: own_option(options, "deterministic")?.unwrap_or(false),
        direct_only: own_option(options, "directOnly")?.unwrap_or(false),
        varargs: own_option(options, "varargs")?.unwrap_or(false),
        n_arg: own_option::<i32>(options, "nArg")?.unwrap_or(0),
    })
}

fn parse_wire_value<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
    budget: &mut usize,
) -> Result<SqlValue> {
    let object = value
        .as_object()
        .ok_or_else(|| Exception::throw_type(ctx, "Invalid SQLite binding"))?;
    let kind: String = own_value(object, "k")
        .and_then(|value| value.get::<String>().ok())
        .ok_or_else(|| Exception::throw_type(ctx, "Invalid SQLite binding"))?;
    let sql = match kind.as_str() {
        "null" => SqlValue::Null,
        "integer" => {
            let text: String = own_value(object, "v")
                .and_then(|value| value.get::<String>().ok())
                .ok_or_else(|| Exception::throw_type(ctx, "Invalid SQLite binding"))?;
            SqlValue::Integer(text.parse().map_err(|_| {
                crate::node_compat::throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "SQLite integer is outside the signed 64-bit range",
                )
            })?)
        }
        "real" => SqlValue::Real(
            own_value(object, "v")
                .and_then(|value| value.get::<f64>().ok())
                .ok_or_else(|| Exception::throw_type(ctx, "Invalid SQLite binding"))?,
        ),
        "infinity" => SqlValue::Real(f64::INFINITY),
        "negativeInfinity" => SqlValue::Real(f64::NEG_INFINITY),
        "nan" => SqlValue::Real(f64::NAN),
        "text" => SqlValue::Text(
            own_value(object, "v")
                .and_then(|value| value.get::<String>().ok())
                .ok_or_else(|| Exception::throw_type(ctx, "Invalid SQLite binding"))?,
        ),
        "blob" => {
            let text: String = own_value(object, "v")
                .and_then(|value| value.get::<String>().ok())
                .ok_or_else(|| Exception::throw_type(ctx, "Invalid SQLite binding"))?;
            SqlValue::Blob(
                base64::engine::general_purpose::STANDARD
                    .decode(text)
                    .map_err(|_| Exception::throw_type(ctx, "Invalid SQLite blob binding"))?,
            )
        }
        _ => return Err(Exception::throw_type(ctx, "Invalid SQLite binding")),
    };
    let size = match &sql {
        SqlValue::Text(text) => text.len(),
        SqlValue::Blob(bytes) => bytes.len(),
        _ => 0,
    };
    *budget = budget.checked_sub(24 + size).ok_or_else(|| {
        crate::node_compat::throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            "SQLite binding data exceeds 32 MiB",
        )
    })?;
    Ok(sql)
}

fn parse_bindings<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Bindings> {
    let Some(object) = value.as_object() else {
        return Ok(Bindings::default());
    };
    let mut budget = vaeljs_sqlite::MAX_BYTES;
    let mut named = Vec::new();
    if let Some(array) = own_option::<Array<'js>>(object, "named")? {
        for entry in array.iter::<Array<'js>>() {
            let entry = entry?;
            let name: String = own_value(&entry, "0")
                .and_then(|value| value.get::<String>().ok())
                .ok_or_else(|| Exception::throw_type(ctx, "Invalid SQLite binding"))?;
            let value: Value<'js> = own_value(&entry, "1")
                .ok_or_else(|| Exception::throw_type(ctx, "Invalid SQLite binding"))?;
            budget = budget.checked_sub(name.len()).ok_or_else(|| {
                crate::node_compat::throw_with_code(
                    ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "SQLite binding data exceeds 32 MiB",
                )
            })?;
            named.push(Binding {
                name,
                value: parse_wire_value(ctx, value, &mut budget)?,
            });
        }
    }
    let mut positional = Vec::new();
    if let Some(array) = own_option::<Array<'js>>(object, "positional")? {
        for entry in array.iter::<Value<'js>>() {
            positional.push(parse_wire_value(ctx, entry?, &mut budget)?);
        }
    }
    Ok(Bindings {
        named,
        positional,
        bare: own_option(object, "bare")?.unwrap_or(true),
        big_ints: own_option(object, "bigInts")?.unwrap_or(false),
        allow_unknown: own_option(object, "allowUnknown")?.unwrap_or(false),
        instance: own_option::<f64>(object, "instance")?.map_or(0, |value| value as u64),
        cursor_id: own_option::<f64>(object, "cursorId")?.map_or(0, |value| value as u64),
    })
}

fn call<'js>(
    ctx: &Ctx<'js>,
    table: &Rc<std::cell::RefCell<Table>>,
    id: u32,
    action: &str,
    sql: &str,
    bindings: &Value<'js>,
    extra: &Value<'js>,
) -> Result<Value<'js>> {
    if action == "close" {
        let shared = shared_handle(ctx, table, id)?;
        {
            let mut slot = shared.try_borrow_mut().map_err(|_| busy_error(ctx))?;
            if let Some(handle) = slot.take() {
                drop(handle);
            }
        }
        table.borrow_mut().handles.remove(&id);
        return Ok(Value::new_undefined(ctx.clone()));
    }
    let shared = shared_handle(ctx, table, id)?;
    let mut slot = shared.try_borrow_mut().map_err(|_| busy_error(ctx))?;
    let handle = slot.as_mut().ok_or_else(|| not_open_error(ctx))?;
    let engine = &mut handle.engine;
    let extra = extra.as_object();
    let field = |name: &str| -> Option<Value<'js>> {
        extra.as_ref().and_then(|object| own_value(object, name))
    };
    let mut output = OutputBuilder::default();
    match action {
        "transaction" => output.transaction = engine.is_transaction(),
        "location" => output.location = engine.location(sql),
        "exec" => engine
            .exec(sql)
            .map_err(|error| throw_engine_error(ctx, &error))?,
        "prepare" => {
            let result = engine
                .query(QueryKind::Prepare, sql, &Bindings::default(), false)
                .map_err(|error| throw_engine_error(ctx, &error))?;
            output = OutputBuilder::from_output(result);
        }
        "all" | "iterate" => {
            let bindings = parse_bindings(ctx, bindings)?;
            let result = engine
                .query(QueryKind::All, sql, &bindings, false)
                .map_err(|error| throw_engine_error(ctx, &error))?;
            output = OutputBuilder::from_output(result);
        }
        "get" => {
            let bindings = parse_bindings(ctx, bindings)?;
            let result = engine
                .query(QueryKind::Get, sql, &bindings, false)
                .map_err(|error| throw_engine_error(ctx, &error))?;
            output = OutputBuilder::from_output(result);
        }
        "run" => {
            let bindings = parse_bindings(ctx, bindings)?;
            let result = engine
                .query(QueryKind::Run, sql, &bindings, false)
                .map_err(|error| throw_engine_error(ctx, &error))?;
            output = OutputBuilder::from_output(result);
        }
        "columns" => {
            let bindings = parse_bindings(ctx, bindings)?;
            let result = engine
                .query(QueryKind::Columns, sql, &bindings, false)
                .map_err(|error| throw_engine_error(ctx, &error))?;
            output = OutputBuilder::from_output(result);
        }
        "expanded" => {
            // NSQL-02: lazy expandedSQL backing for StatementSync.expandedSQL.
            let bindings = parse_bindings(ctx, bindings)?;
            output.expanded = engine
                .expanded_sql(sql, &bindings)
                .map_err(|error| throw_engine_error(ctx, &error))?;
        }
        "iterateStart" => {
            let bindings = parse_bindings(ctx, bindings)?;
            let result = engine
                .cursor_start(sql, &bindings)
                .map_err(|error| throw_engine_error(ctx, &error))?;
            output = OutputBuilder::from_output(result);
        }
        "iterateNext" => {
            let parsed = parse_bindings(ctx, bindings)?;
            let cursor_id = if parsed.cursor_id != 0 {
                parsed.cursor_id
            } else {
                extra
                    .as_ref()
                    .and_then(|object| own_value(object, "cursorId"))
                    .and_then(|value| value.get::<f64>().ok())
                    .map_or(0, |value| value as u64)
            };
            let result = engine
                .cursor_next(cursor_id)
                .map_err(|error| throw_engine_error(ctx, &error))?;
            output = OutputBuilder::from_output(result);
        }
        "iterateClose" => {
            let parsed = parse_bindings(ctx, bindings).unwrap_or_default();
            let cursor_id = if parsed.cursor_id != 0 {
                parsed.cursor_id
            } else {
                extra
                    .as_ref()
                    .and_then(|object| own_value(object, "cursorId"))
                    .and_then(|value| value.get::<f64>().ok())
                    .map_or(0, |value| value as u64)
            };
            engine.cursor_close(cursor_id);
        }
        "stat" => {
            let counter = field("counter")
                .and_then(|value| value.get::<String>().ok())
                .ok_or_else(|| Exception::throw_type(ctx, "Expected a string counter"))?;
            let reset = field("resetStats")
                .and_then(|value| value.get::<bool>().ok())
                .unwrap_or(false);
            let instance = field("instance")
                .and_then(|value| value.get::<f64>().ok())
                .map_or(0, |value| value as u64);
            output.stat = Some(
                engine
                    .stat(sql, &counter, reset, instance)
                    .map_err(|error| throw_engine_error(ctx, &error))?,
            );
        }
        "resetStats" => {
            let instance = field("instance")
                .and_then(|value| value.get::<f64>().ok())
                .map_or(0, |value| value as u64);
            engine
                .reset_stats(sql, instance)
                .map_err(|error| throw_engine_error(ctx, &error))?;
        }
        "closeStatement" => {
            let instance = field("instance")
                .and_then(|value| value.get::<f64>().ok())
                .map_or(0, |value| value as u64);
            engine.close_statement(instance);
        }
        "limitGet" => {
            let name = field("name")
                .and_then(|value| value.get::<String>().ok())
                .ok_or_else(|| Exception::throw_type(ctx, "Expected a limit name"))?;
            output.limit = Some(
                engine
                    .limit(&name)
                    .map_err(|error| throw_engine_error(ctx, &error))?,
            );
        }
        "limitSet" => {
            let name = field("name")
                .and_then(|value| value.get::<String>().ok())
                .ok_or_else(|| Exception::throw_type(ctx, "Expected a limit name"))?;
            let reset = field("reset")
                .and_then(|value| value.get::<bool>().ok())
                .unwrap_or(false);
            let value = if reset {
                None
            } else {
                let value = field("value")
                    .and_then(|value| value.get::<f64>().ok())
                    .ok_or_else(|| Exception::throw_type(ctx, "Expected a limit value"))?;
                if !value.is_finite() || value < 0.0 || value > i32::MAX as f64 {
                    return Err(crate::node_compat::throw_with_code(
                        ctx,
                        Some("RangeError"),
                        Some("ERR_OUT_OF_RANGE"),
                        "Limit value must be a non-negative integer or Infinity.",
                    ));
                }
                Some(value as u64)
            };
            output.limit = Some(
                engine
                    .set_limit(&name, value)
                    .map_err(|error| throw_engine_error(ctx, &error))?,
            );
        }
        "defensive" => {
            let active = field("active")
                .and_then(|value| value.get::<bool>().ok())
                .unwrap_or(true);
            engine
                .set_defensive(active)
                .map_err(|error| throw_engine_error(ctx, &error))?;
        }
        "serialize" => {
            let data = engine
                .serialize(sql)
                .map_err(|error| throw_engine_error(ctx, &error))?;
            output.data = Some(data);
        }
        "deserialize" => {
            let buffer = field("buffer")
                .and_then(|value| value.get::<String>().ok())
                .ok_or_else(|| Exception::throw_type(ctx, "Expected a buffer"))?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(buffer)
                .map_err(|_| Exception::throw_type(ctx, "Expected a buffer"))?;
            engine
                .deserialize(&bytes, sql)
                .map_err(|error| throw_engine_error(ctx, &error))?;
        }
        _ => {
            return Err(crate::node_compat::throw_with_code(
                ctx,
                None,
                Some("ERR_INVALID_STATE"),
                "Unknown SQLite operation",
            ));
        }
    }
    output.into_js(ctx)
}

fn own_value<'js>(object: &Object<'js>, name: &str) -> Option<Value<'js>> {
    if !own_present(object, name).ok()? {
        return None;
    }
    object.get(name).ok()
}

#[derive(Default)]
struct OutputBuilder {
    transaction: bool,
    location: Option<String>,
    source: Option<String>,
    expanded: Option<String>,
    columns: Vec<vaeljs_sqlite::Column>,
    names: Vec<String>,
    rows: Vec<Vec<SqlValue>>,
    changes: Option<SqlValue>,
    last_insert_rowid: Option<SqlValue>,
    stat: Option<i64>,
    limit: Option<u64>,
    data: Option<Vec<u8>>,
}

impl OutputBuilder {
    /// Consumes the engine `Output` by value (NSQL-06): the previous
    /// `copy_output(&Output)` deep-cloned every row, string, and blob that
    /// the query had just allocated, doubling peak payload per call.
    fn from_output(output: vaeljs_sqlite::Output) -> Self {
        Self {
            transaction: output.transaction,
            location: output.location,
            source: output.source,
            expanded: output.expanded,
            columns: output.columns,
            names: output.names,
            rows: output.rows,
            changes: output.changes,
            last_insert_rowid: output.last_insert_rowid,
            ..Self::default()
        }
    }

    fn into_js<'js>(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let object = Object::new(ctx.clone())?;
        define_own(ctx, &object, "transaction", self.transaction)?;
        set_optional_string(ctx, &object, "location", self.location.as_deref())?;
        set_optional_string(ctx, &object, "source", self.source.as_deref())?;
        set_optional_string(ctx, &object, "expanded", self.expanded.as_deref())?;

        let columns = Array::new(ctx.clone())?;
        for (index, column) in self.columns.into_iter().enumerate() {
            let item = Object::new(ctx.clone())?;
            define_own(ctx, &item, "name", column.name)?;
            set_optional_string_inner(ctx, &item, "column", column.column.as_deref())?;
            set_optional_string_inner(ctx, &item, "database", column.database.as_deref())?;
            set_optional_string_inner(ctx, &item, "table", column.table.as_deref())?;
            set_optional_string_inner(ctx, &item, "type", column.type_name.as_deref())?;
            define_array_item(ctx, &columns, index, item)?;
        }
        define_own(ctx, &object, "columns", columns)?;

        let names = Array::new(ctx.clone())?;
        for (index, name) in self.names.into_iter().enumerate() {
            define_array_item(ctx, &names, index, name)?;
        }
        define_own(ctx, &object, "names", names)?;

        let rows = Array::new(ctx.clone())?;
        for (row_index, row) in self.rows.into_iter().enumerate() {
            let values = Array::new(ctx.clone())?;
            for (index, value) in row.into_iter().enumerate() {
                define_array_item(ctx, &values, index, sql_value_to_js(ctx, value)?)?;
            }
            define_array_item(ctx, &rows, row_index, values)?;
        }
        define_own(ctx, &object, "rows", rows)?;

        set_optional_value(ctx, &object, "changes", self.changes)?;
        set_optional_value(ctx, &object, "lastInsertRowid", self.last_insert_rowid)?;
        define_own(
            ctx,
            &object,
            "stat",
            match self.stat {
                Some(value) => Value::new_float(ctx.clone(), value as f64),
                None => Value::new_undefined(ctx.clone()),
            },
        )?;
        define_own(
            ctx,
            &object,
            "limit",
            match self.limit {
                Some(value) => Value::new_float(ctx.clone(), value as f64),
                None => Value::new_undefined(ctx.clone()),
            },
        )?;
        define_own(
            ctx,
            &object,
            "data",
            match self.data {
                Some(bytes) => TypedArray::<u8>::new(ctx.clone(), bytes)?.into_value(),
                None => Value::new_undefined(ctx.clone()),
            },
        )?;
        Ok(object.into_value())
    }
}

/// Defines an own data property, never running a prototype setter.
fn define_own<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    value: impl rquickjs::IntoJs<'js>,
) -> Result<()> {
    crate::native::define_own_prop(ctx, object, name, value)
}

/// Defines an array element as an own data property, never running a
/// prototype setter installed on `Object.prototype`.
fn define_array_item<'js>(
    ctx: &Ctx<'js>,
    array: &Array<'js>,
    index: usize,
    value: impl rquickjs::IntoJs<'js>,
) -> Result<()> {
    crate::native::define_own_prop(ctx, array.as_object(), &index.to_string(), value)
}

fn set_optional_string<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    value: Option<&str>,
) -> Result<()> {
    set_optional_string_inner(ctx, object, name, value)
}

fn set_optional_string_inner<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    value: Option<&str>,
) -> Result<()> {
    match value {
        Some(value) => define_own(
            ctx,
            object,
            name,
            rquickjs::String::from_str(ctx.clone(), value)?.into_value(),
        ),
        None => define_own(ctx, object, name, Value::new_null(ctx.clone())),
    }
}

fn set_optional_value<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
    value: Option<SqlValue>,
) -> Result<()> {
    match value {
        Some(value) => define_own(ctx, object, name, sql_value_to_js(ctx, value)?),
        None => define_own(ctx, object, name, Value::new_null(ctx.clone())),
    }
}

/// NSQL-15: cells convert directly to typed JavaScript values (null,
/// number — including NaN/Infinity, which QuickJS represents natively —
/// string, BigInt for readBigInts integers, owned `Uint8Array` blobs)
/// instead of a `{k, v}` wire object per cell that JS then re-walks. The
/// shared decoder distinguishes these primitives from the V8 tagged
/// objects by type.
fn sql_value_to_js<'js>(ctx: &Ctx<'js>, value: SqlValue) -> Result<Value<'js>> {
    use rquickjs::IntoJs as _;
    Ok(match value {
        SqlValue::Null => Value::new_null(ctx.clone()),
        SqlValue::Integer(value) => rquickjs::BigInt::from_i64(ctx.clone(), value)?.into_js(ctx)?,
        SqlValue::Real(value) => Value::new_float(ctx.clone(), value),
        SqlValue::Text(value) => value.into_js(ctx)?,
        SqlValue::Blob(value) => TypedArray::<u8>::new(ctx.clone(), value)?.into_value(),
    })
}

fn throw_engine_error(ctx: &Ctx<'_>, error: &vaeljs_sqlite::Error) -> rquickjs::Error {
    // A callback that raised an uncatchable exception (interrupt, stack
    // overflow) leaves it pending. Wrapping the SQLite error would mask the
    // runtime-level failure, so rethrow the original exception unchanged.
    if ctx.has_exception() {
        let pending = ctx.catch();
        return ctx.throw(pending);
    }
    if error.kind() == ErrorKind::Sqlite
        && let Some(errcode) = error.errcode()
    {
        let _ = Exception::throw_message(ctx, error.message());
        if ctx.has_exception() {
            let exc = ctx.catch();
            if let Some(object) = exc.as_object() {
                let _ = object.set("code", "ERR_SQLITE_ERROR");
                let _ = object.set("errcode", errcode);
                if let Some(errstr) = error.errstr() {
                    let _ = object.set("errstr", errstr);
                }
            }
            return ctx.throw(exc);
        }
    }
    let kind = match error.kind() {
        ErrorKind::InvalidArgType => Some("TypeError"),
        ErrorKind::InvalidArgValue => Some("TypeError"),
        ErrorKind::OutOfRange => Some("RangeError"),
        ErrorKind::InvalidState => None,
        ErrorKind::AccessDenied => None,
        ErrorKind::Callback => None,
        ErrorKind::Sqlite => None,
    };
    let code = match error.kind() {
        ErrorKind::InvalidArgType => Some("ERR_INVALID_ARG_TYPE"),
        ErrorKind::InvalidArgValue => Some("ERR_INVALID_ARG_VALUE"),
        ErrorKind::OutOfRange => Some("ERR_OUT_OF_RANGE"),
        ErrorKind::InvalidState => Some("ERR_INVALID_STATE"),
        ErrorKind::AccessDenied => Some("ERR_ACCESS_DENIED"),
        ErrorKind::Callback => None,
        ErrorKind::Sqlite => Some("ERR_SQLITE_ERROR"),
    };
    crate::node_compat::throw_with_code(ctx, kind, code, error.message())
}
