//! Generic embedder host plugin bridge, bidirectional `HostValue` marshaling,
//! callback handle registry, and native module dispatch for `vaeljs-lite-core`
//! (QuickJS-NG).
//!
//! All public contract types (`HostValue`, `HostBigInt`, `HostError`,
//! `HostMarshalLimits`, `HostModule`, `JsFunctionHandle`, etc.) live in
//! `vaeljs_module_policy::host` and are re-exported from `vaeljs_lite_core`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::mem::MaybeUninit;
use std::rc::Rc;
use std::sync::Arc;
#[cfg(all(not(feature = "tokio-reactor"), not(target_arch = "wasm32")))]
use std::sync::atomic::AtomicBool;
use std::task::{Context as TaskContext, Poll, Waker};

use rquickjs::function::Opt;
use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::object::Property;
use rquickjs::{
    Array, Ctx, Function, JsLifetime, Object, Persistent, Promise, Result as QjsResult,
    String as JsString, TypedArray, Value, qjs,
};
use vaeljs_module_policy::host::{
    HostAsyncFn, HostBigInt, HostCallContext, HostError, HostMarshalLimits, HostModule, HostSyncFn,
    HostValue, JsFunctionHandle,
};

/// Internal module specifier used solely by generated `vael-host-native:<specifier>`
/// modules to invoke host sync/async ops without polluting `globalThis`.
pub(crate) const NATIVE_HOST_OPS_SPECIFIER: &str = "vael-host-native:__ops";

/// Maximum decimal digits permitted when converting a `BigInt` across the
/// JS <-> Rust boundary (~3.4 KiB).
const MAX_BIGINT_DECIMAL_DIGITS: usize = 1024;

// ---------------------------------------------------------------------------
// Host Callback Registry (`Persistent<Function<'static>>` handle storage)
// ---------------------------------------------------------------------------

/// Per-runtime storage for JS callback functions captured into [`JsFunctionHandle`]s.
///
/// All `Persistent<Function<'static>>` handles MUST be cleared in
/// `Runtime::drop` before dropping `Context` and `rquickjs::Runtime`.
pub(crate) struct HostCallbackRegistry {
    next_id: u64,
    max_handles: usize,
    handles: HashMap<JsFunctionHandle, Persistent<Function<'static>>>,
}

impl HostCallbackRegistry {
    pub(crate) fn new(max_handles: usize) -> Self {
        Self {
            next_id: 1,
            max_handles,
            handles: HashMap::new(),
        }
    }

    pub(crate) fn insert(
        &mut self,
        func: Persistent<Function<'static>>,
    ) -> Result<JsFunctionHandle, HostMarshalError> {
        if self.handles.len() >= self.max_handles {
            return Err(HostMarshalError::range_error(format!(
                "captured JS function handle limit ({}) exceeded",
                self.max_handles
            )));
        }
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| HostMarshalError::range_error("function handle counter exhausted"))?;
        let handle = JsFunctionHandle::from_raw(id)
            .ok_or_else(|| HostMarshalError::error("allocated zero function handle"))?;
        self.handles.insert(handle, func);
        Ok(handle)
    }

    pub(crate) fn get(&self, handle: JsFunctionHandle) -> Option<Persistent<Function<'static>>> {
        self.handles.get(&handle).cloned()
    }

    pub(crate) fn release(&mut self, handle: JsFunctionHandle) -> bool {
        self.handles.remove(&handle).is_some()
    }

    pub(crate) fn clear(&mut self) {
        self.handles.clear();
    }
}

/// Captured QuickJS intrinsics used for safe marshaling and error construction
/// without consulting mutable `globalThis` bindings.
#[derive(Clone)]
pub(crate) struct HostIntrinsics {
    object_class_id: qjs::JSClassID,
    shared_array_buffer_class_id: Option<qjs::JSClassID>,
    object_proto: Persistent<Value<'static>>,
    bigint_ctor: Persistent<Function<'static>>,
    check_bigint_bounds: Persistent<Function<'static>>,
    error_ctor: Persistent<Function<'static>>,
    type_error_ctor: Persistent<Function<'static>>,
    range_error_ctor: Persistent<Function<'static>>,
}

/// Shared handle to [`HostCallbackRegistry`], [`HostMarshalLimits`], and
/// captured QuickJS intrinsics.
#[derive(Clone)]
pub(crate) struct SharedHostCallbackRegistry {
    pub(crate) callbacks: Rc<RefCell<HostCallbackRegistry>>,
    pub(crate) limits: HostMarshalLimits,
    intrinsics: Rc<RefCell<Option<HostIntrinsics>>>,
}

impl SharedHostCallbackRegistry {
    pub(crate) fn new(limits: HostMarshalLimits) -> Self {
        Self {
            callbacks: Rc::new(RefCell::new(HostCallbackRegistry::new(
                limits.max_captured_functions,
            ))),
            limits,
            intrinsics: Rc::new(RefCell::new(None)),
        }
    }

    pub(crate) fn init_intrinsics(&self, ctx: &Ctx<'_>) -> QjsResult<()> {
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
        let sab_val: Value<'_> = ctx.eval(
            "typeof SharedArrayBuffer === 'function' ? new SharedArrayBuffer(0) : undefined",
        )?;
        let shared_array_buffer_class_id = if sab_val.is_object() {
            Some(unsafe { qjs::JS_GetClassID(sab_val.as_raw()) })
        } else {
            None
        };
        let bounds_factory: Function<'_> = ctx.eval(
            "(maxDigits) => {\
                const limit = 10n ** BigInt(maxDigits);\
                const i64Min = -(1n << 63n);\
                const i64Max = (1n << 63n) - 1n;\
                return (v) => {\
                    if (v >= i64Min && v <= i64Max) return 0;\
                    if (v > -limit && v < limit) return 1;\
                    return -1;\
                };\
            }",
        )?;
        let check_bigint_bounds: Function<'_> =
            bounds_factory.call((MAX_BIGINT_DECIMAL_DIGITS as u32,))?;
        let bigint_ctor: Function<'_> = ctx.globals().get("BigInt")?;
        let error_ctor: Function<'_> = ctx.globals().get("Error")?;
        let type_error_ctor: Function<'_> = ctx.globals().get("TypeError")?;
        let range_error_ctor: Function<'_> = ctx.globals().get("RangeError")?;
        *self.intrinsics.borrow_mut() = Some(HostIntrinsics {
            object_class_id,
            shared_array_buffer_class_id,
            object_proto: Persistent::save(ctx, proto_val),
            bigint_ctor: Persistent::save(ctx, bigint_ctor),
            check_bigint_bounds: Persistent::save(ctx, check_bigint_bounds),
            error_ctor: Persistent::save(ctx, error_ctor),
            type_error_ctor: Persistent::save(ctx, type_error_ctor),
            range_error_ctor: Persistent::save(ctx, range_error_ctor),
        });
        Ok(())
    }

    pub(crate) fn clear(&self) {
        self.callbacks.borrow_mut().clear();
        *self.intrinsics.borrow_mut() = None;
    }

    fn intrinsics(&self) -> Option<HostIntrinsics> {
        self.intrinsics.borrow().clone()
    }
}

// ---------------------------------------------------------------------------
// Host Plugin Registry (registered `HostModule` ops)
// ---------------------------------------------------------------------------

struct RegisteredSyncOp {
    ctx: HostCallContext,
    handler: HostSyncFn,
}

struct RegisteredAsyncOp {
    ctx: HostCallContext,
    handler: HostAsyncFn,
}

struct RegisteredPluginModule {
    sync_ops: Vec<RegisteredSyncOp>,
    async_ops: Vec<RegisteredAsyncOp>,
}

/// Per-runtime registry of embedder [`HostModule`]s and their sync/async ops.
#[derive(Clone)]
pub(crate) struct HostPluginRegistry {
    modules: Rc<Vec<RegisteredPluginModule>>,
    limits: HostMarshalLimits,
}

impl HostPluginRegistry {
    pub(crate) fn new(host_modules: &[HostModule], limits: HostMarshalLimits) -> Self {
        let modules = host_modules
            .iter()
            .map(|module| {
                let sync_ops = module
                    .sync_fns()
                    .iter()
                    .map(|(name, handler)| RegisteredSyncOp {
                        ctx: HostCallContext::new(module.specifier(), name.as_str(), limits),
                        handler: Arc::clone(handler),
                    })
                    .collect();
                let async_ops = module
                    .async_fns()
                    .iter()
                    .map(|(name, handler)| RegisteredAsyncOp {
                        ctx: HostCallContext::new(module.specifier(), name.as_str(), limits),
                        handler: Arc::clone(handler),
                    })
                    .collect();
                RegisteredPluginModule {
                    sync_ops,
                    async_ops,
                }
            })
            .collect();
        Self {
            modules: Rc::new(modules),
            limits,
        }
    }

    fn resolve_sync(
        &self,
        module_id: u32,
        fn_id: u32,
    ) -> Result<(HostSyncFn, HostCallContext, HostMarshalLimits), HostMarshalError> {
        let module = self.modules.get(module_id as usize).ok_or_else(|| {
            HostMarshalError::error(format!("unknown host module id {module_id}"))
        })?;
        let op = module
            .sync_ops
            .get(fn_id as usize)
            .ok_or_else(|| HostMarshalError::error(format!("unknown host sync op id {fn_id}")))?;
        Ok((Arc::clone(&op.handler), op.ctx.clone(), self.limits))
    }

    fn resolve_async(
        &self,
        module_id: u32,
        fn_id: u32,
    ) -> Result<(HostAsyncFn, HostCallContext, HostMarshalLimits), HostMarshalError> {
        let module = self.modules.get(module_id as usize).ok_or_else(|| {
            HostMarshalError::error(format!("unknown host module id {module_id}"))
        })?;
        let op = module
            .async_ops
            .get(fn_id as usize)
            .ok_or_else(|| HostMarshalError::error(format!("unknown host async op id {fn_id}")))?;
        Ok((Arc::clone(&op.handler), op.ctx.clone(), self.limits))
    }
}

/// Context userdata storing the host plugin registry, callback registry, and
/// reactor handle. Cleared on `Runtime::drop` before `Context` drops.
pub(crate) struct HostBridgeUserdata {
    pub(crate) plugins: HostPluginRegistry,
    pub(crate) shared: SharedHostCallbackRegistry,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) limits: HostMarshalLimits,
    pub(crate) reactor: Rc<RefCell<crate::reactor::HostReactor>>,
}

unsafe impl<'js> JsLifetime<'js> for HostBridgeUserdata {
    type Changed<'to> = HostBridgeUserdata;
}

/// Generates the internal `"vael-host-native:<specifier>"` ESM source for
/// `module` at `module_id`.
pub(crate) fn generate_native_module_source(module_id: u32, module: &HostModule) -> String {
    let mut out =
        format!("import {{ callSync, callAsync }} from \"{NATIVE_HOST_OPS_SPECIFIER}\";\n");
    for (fn_id, name) in module.sync_fns().keys().enumerate() {
        out.push_str(&format!(
            "export function {name}(...args) {{\n  return callSync({module_id}, {fn_id}, args);\n}}\n"
        ));
    }
    for (fn_id, name) in module.async_fns().keys().enumerate() {
        out.push_str(&format!(
            "export async function {name}(...args) {{\n  return await callAsync({module_id}, {fn_id}, args);\n}}\n"
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// Marshal Error Type
// ---------------------------------------------------------------------------

/// Error raised during JS <-> Rust [`HostValue`] marshaling or invalid host op dispatch.
#[derive(Debug, Clone)]
pub(crate) struct HostMarshalError {
    class: &'static str,
    message: String,
    invalid_handle: Option<u64>,
}

impl HostMarshalError {
    pub(crate) fn type_error(message: impl Into<String>) -> Self {
        Self {
            class: "TypeError",
            message: message.into(),
            invalid_handle: None,
        }
    }

    pub(crate) fn range_error(message: impl Into<String>) -> Self {
        Self {
            class: "RangeError",
            message: message.into(),
            invalid_handle: None,
        }
    }

    pub(crate) fn error(message: impl Into<String>) -> Self {
        Self {
            class: "Error",
            message: message.into(),
            invalid_handle: None,
        }
    }

    pub(crate) fn invalid_handle(handle: JsFunctionHandle) -> Self {
        Self {
            class: "Error",
            message: format!(
                "invalid or released JS function handle: {}",
                handle.as_raw()
            ),
            invalid_handle: Some(handle.as_raw()),
        }
    }

    pub(crate) fn into_crate_error(self) -> crate::Error {
        if let Some(raw) = self.invalid_handle {
            crate::Error::InvalidFunctionHandle(raw)
        } else {
            crate::Error::HostMarshal(self.message)
        }
    }

    pub(crate) fn into_js_error<'js>(
        self,
        ctx: &Ctx<'js>,
        shared: &SharedHostCallbackRegistry,
    ) -> QjsResult<Value<'js>> {
        let host_err = HostError {
            name: self.class.to_string(),
            code: None,
            message: self.message,
            meta: None,
        };
        host_error_to_js(ctx, &host_err, shared, shared.limits)
    }

    fn throw<'js>(self, ctx: &Ctx<'js>, shared: &SharedHostCallbackRegistry) -> rquickjs::Error {
        match self.into_js_error(ctx, shared) {
            Ok(err_val) => ctx.throw(err_val),
            Err(err) => err,
        }
    }
}

impl fmt::Display for HostMarshalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HostMarshalError {}

// ---------------------------------------------------------------------------
// Bidirectional QuickJS <-> HostValue Conversion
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

struct FromJsContext<'js> {
    limits: HostMarshalLimits,
    values_count: usize,
    bytes_count: usize,
    ancestors: Vec<usize>,
    intrinsics: Option<HostIntrinsics>,
    cached_object_proto: Option<Value<'js>>,
    callbacks: Rc<RefCell<HostCallbackRegistry>>,
    captured_handles: Vec<JsFunctionHandle>,
}

impl Drop for FromJsContext<'_> {
    fn drop(&mut self) {
        if self.captured_handles.is_empty() {
            return;
        }
        if let Ok(mut reg) = self.callbacks.try_borrow_mut() {
            for handle in self.captured_handles.drain(..) {
                reg.release(handle);
            }
        }
    }
}

impl<'js> FromJsContext<'js> {
    fn new(shared: &SharedHostCallbackRegistry) -> Self {
        Self {
            limits: shared.limits,
            values_count: 0,
            bytes_count: 0,
            ancestors: Vec::new(),
            intrinsics: shared.intrinsics(),
            cached_object_proto: None,
            callbacks: Rc::clone(&shared.callbacks),
            captured_handles: Vec::new(),
        }
    }

    fn record_handle(&mut self, handle: JsFunctionHandle) {
        self.captured_handles.push(handle);
    }

    fn commit(&mut self) {
        self.captured_handles.clear();
    }

    fn is_shared_array_buffer(&self, value: &Value<'js>) -> bool {
        self.intrinsics
            .as_ref()
            .and_then(|intr| intr.shared_array_buffer_class_id)
            .is_some_and(|sab_id| unsafe { qjs::JS_GetClassID(value.as_raw()) } == sab_id)
    }

    fn count_value(&mut self) -> Result<(), HostMarshalError> {
        self.values_count = self.values_count.saturating_add(1);
        if self.values_count > self.limits.max_values {
            return Err(HostMarshalError::range_error(format!(
                "host value exceeds maximum value count ({})",
                self.limits.max_values
            )));
        }
        Ok(())
    }

    fn add_bytes(&mut self, len: usize) -> Result<(), HostMarshalError> {
        let next = self.bytes_count.checked_add(len);
        match next {
            Some(total) if total <= self.limits.max_bytes => {
                self.bytes_count = total;
                Ok(())
            }
            _ => Err(HostMarshalError::range_error(format!(
                "host value payload exceeds maximum byte limit ({})",
                self.limits.max_bytes
            ))),
        }
    }

    fn enter_container(&mut self, obj_ptr: usize, depth: usize) -> Result<(), HostMarshalError> {
        if depth >= self.limits.max_depth {
            return Err(HostMarshalError::range_error(format!(
                "host value exceeds maximum nesting depth ({})",
                self.limits.max_depth
            )));
        }
        if self.ancestors.contains(&obj_ptr) {
            return Err(HostMarshalError::type_error(
                "cyclic object value is not allowed across host boundary",
            ));
        }
        self.ancestors.push(obj_ptr);
        Ok(())
    }

    fn exit_container(&mut self) {
        self.ancestors.pop();
    }

    fn object_proto(
        &mut self,
        ctx: &Ctx<'js>,
    ) -> Result<(Option<qjs::JSClassID>, Value<'js>), HostMarshalError> {
        if let Some(ref proto) = self.cached_object_proto {
            let class_id = self.intrinsics.as_ref().map(|i| i.object_class_id);
            return Ok((class_id, proto.clone()));
        }
        if let Some(ref intr) = self.intrinsics {
            let proto = intr
                .object_proto
                .clone()
                .restore(ctx)
                .map_err(|_| HostMarshalError::error("failed to restore Object.prototype"))?;
            self.cached_object_proto = Some(proto.clone());
            return Ok((Some(intr.object_class_id), proto));
        }
        let plain = Object::new(ctx.clone())
            .map_err(|_| HostMarshalError::error("QuickJS Object allocation failed"))?;
        let proto_raw = unsafe { qjs::JS_GetPrototype(ctx.as_raw().as_ptr(), plain.as_raw()) };
        if unsafe { qjs::JS_IsException(proto_raw) } {
            if ctx.has_exception() {
                let _ = ctx.catch();
            }
            return Err(HostMarshalError::error("failed to read Object.prototype"));
        }
        let proto = unsafe { Value::from_raw(ctx.clone(), proto_raw) };
        let class_id = unsafe { qjs::JS_GetClassID(plain.as_raw()) };
        self.cached_object_proto = Some(proto.clone());
        Ok((Some(class_id), proto))
    }
}

fn read_js_string_lossy(ctx: &Ctx<'_>, val: qjs::JSValue) -> Result<String, HostMarshalError> {
    let raw = ctx.as_raw().as_ptr();
    let mut len: qjs::size_t = 0;
    let ptr = unsafe { qjs::JS_ToCStringLen2(raw, &mut len, val, false) };
    if ptr.is_null() {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(HostMarshalError::type_error("failed to read JS string"));
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let text = String::from_utf8_lossy(bytes).into_owned();
    unsafe { qjs::JS_FreeCString(raw, ptr) };
    Ok(text)
}

fn js_bigint_to_host<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    fctx: &FromJsContext<'js>,
) -> Result<HostBigInt, HostMarshalError> {
    let raw = ctx.as_raw().as_ptr();
    let class = if let Some(ref intr) = fctx.intrinsics {
        let checker = intr
            .check_bigint_bounds
            .clone()
            .restore(ctx)
            .map_err(|_| HostMarshalError::error("failed to restore BigInt bounds helper"))?;
        checker.call::<_, i32>((value.clone(),)).map_err(|_| {
            if ctx.has_exception() {
                let _ = ctx.catch();
            }
            HostMarshalError::type_error("failed to inspect BigInt")
        })?
    } else {
        let checker: Function<'js> = ctx
            .eval(format!(
                "(() => {{ const l = 10n ** {MAX_BIGINT_DECIMAL_DIGITS}n; const mn = -(1n << 63n); const mx = (1n << 63n) - 1n; return (v) => (v >= mn && v <= mx) ? 0 : (v > -l && v < l) ? 1 : -1; }})()"
            ))
            .map_err(|_| {
                if ctx.has_exception() {
                    let _ = ctx.catch();
                }
                HostMarshalError::type_error("failed to inspect BigInt")
            })?;
        checker.call::<_, i32>((value.clone(),)).map_err(|_| {
            if ctx.has_exception() {
                let _ = ctx.catch();
            }
            HostMarshalError::type_error("failed to inspect BigInt")
        })?
    };

    if class == 0 {
        let mut i: i64 = 0;
        let rc = unsafe { qjs::JS_ToBigInt64(raw, &mut i, value.as_raw()) };
        if rc < 0 {
            if ctx.has_exception() {
                let _ = ctx.catch();
            }
            return Err(HostMarshalError::type_error("failed to convert BigInt"));
        }
        return Ok(HostBigInt::from_i64(i));
    }

    if class < 0 {
        return Err(HostMarshalError::range_error(format!(
            "BigInt exceeds maximum decimal digit limit ({MAX_BIGINT_DECIMAL_DIGITS})"
        )));
    }

    // Magnitude is strictly less than 10^MAX_BIGINT_DECIMAL_DIGITS, so
    // `JS_ToString` is bounded and cannot trigger unbounded CPU/memory work.
    let str_raw = unsafe { qjs::JS_ToString(raw, value.as_raw()) };
    if unsafe { qjs::JS_IsException(str_raw) } {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(HostMarshalError::type_error("failed to convert BigInt"));
    }
    let str_val = unsafe { Value::from_raw(ctx.clone(), str_raw) };
    let decimal = read_js_string_lossy(ctx, str_val.as_raw())?;
    let digit_count = decimal.trim_start_matches('-').len();
    if digit_count > MAX_BIGINT_DECIMAL_DIGITS {
        return Err(HostMarshalError::range_error(format!(
            "BigInt exceeds maximum decimal digit limit ({MAX_BIGINT_DECIMAL_DIGITS})"
        )));
    }
    HostBigInt::parse_decimal(&decimal).map_err(|err| HostMarshalError::range_error(err.message))
}

fn read_own_data_property_by_atom<'js>(
    ctx: &Ctx<'js>,
    object: qjs::JSValue,
    atom: qjs::JSAtom,
) -> Result<Option<(bool, Value<'js>)>, HostMarshalError> {
    let raw = ctx.as_raw().as_ptr();
    let mut desc = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
    let found = unsafe { qjs::JS_GetOwnProperty(raw, desc.as_mut_ptr(), object, atom) };
    if found < 0 {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Err(HostMarshalError::type_error(
            "failed to inspect property descriptor",
        ));
    }
    if found == 0 {
        return Ok(None);
    }
    let desc = unsafe { desc.assume_init() };
    let value = unsafe { Value::from_raw(ctx.clone(), desc.value) };
    let _getter = unsafe { Value::from_raw(ctx.clone(), desc.getter) };
    let _setter = unsafe { Value::from_raw(ctx.clone(), desc.setter) };
    if (desc.flags as u32 & qjs::JS_PROP_GETSET) != 0 {
        return Err(HostMarshalError::type_error(
            "accessor properties (get/set) are not allowed across host boundary",
        ));
    }
    let enumerable = (desc.flags as u32 & qjs::JS_PROP_ENUMERABLE) != 0;
    Ok(Some((enumerable, value)))
}

fn is_plain_object_cached<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    fctx: &mut FromJsContext<'js>,
) -> Result<bool, HostMarshalError> {
    let raw_val = value.as_raw();
    let raw_ctx = ctx.as_raw().as_ptr();
    if value.is_proxy()
        || value.is_array()
        || value.is_function()
        || value.is_error()
        || value.is_promise()
        || unsafe { qjs::JS_IsDate(raw_val) }
    {
        return Ok(false);
    }
    let (expected_class_id, object_proto) = fctx.object_proto(ctx)?;
    if let Some(expected_id) = expected_class_id {
        let actual_id = unsafe { qjs::JS_GetClassID(raw_val) };
        if actual_id != expected_id {
            return Ok(false);
        }
    }
    let proto_raw = unsafe { qjs::JS_GetPrototype(raw_ctx, raw_val) };
    if unsafe { qjs::JS_IsException(proto_raw) } {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        return Ok(false);
    }
    let proto = unsafe { Value::from_raw(ctx.clone(), proto_raw) };
    Ok(proto.is_null() || proto == object_proto)
}

fn js_to_host_inner<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    fctx: &mut FromJsContext<'js>,
    depth: usize,
) -> Result<HostValue, HostMarshalError> {
    fctx.count_value()?;

    if value.is_undefined() {
        return Ok(HostValue::Undefined);
    }
    if value.is_null() {
        return Ok(HostValue::Null);
    }
    if let Some(b) = value.as_bool() {
        return Ok(HostValue::Bool(b));
    }
    if let Some(i) = value.as_int() {
        return Ok(HostValue::Int(i64::from(i)));
    }
    if let Some(n) = value.as_float() {
        if n.is_finite()
            && n.fract() == 0.0
            && n.abs() <= 9_007_199_254_740_991.0
            && n.to_bits() != (-0.0_f64).to_bits()
        {
            #[allow(clippy::cast_possible_truncation)]
            return Ok(HostValue::Int(n as i64));
        }
        return Ok(HostValue::Float(n));
    }
    if value.is_big_int() {
        return Ok(HostValue::BigInt(js_bigint_to_host(ctx, value, fctx)?));
    }
    if value.is_string() {
        let text = read_js_string_lossy(ctx, value.as_raw())?;
        fctx.add_bytes(text.len())?;
        return Ok(HostValue::String(text));
    }
    if value.is_proxy() {
        return Err(HostMarshalError::type_error(
            "Proxy objects cannot cross the host boundary",
        ));
    }
    if value.is_function() {
        let func = value
            .clone()
            .into_function()
            .ok_or_else(|| HostMarshalError::type_error("failed to convert JS function"))?;
        let persistent = Persistent::save(ctx, func);
        let handle = fctx.callbacks.borrow_mut().insert(persistent)?;
        fctx.record_handle(handle);
        return Ok(HostValue::Function(handle));
    }
    if value.is_object() {
        let raw_ctx = ctx.as_raw().as_ptr();
        let raw_val = value.as_raw();

        // Check `Uint8Array` and `ArrayBuffer` (plus reject `SharedArrayBuffer`)
        // using pure C-API predicates so non-buffer objects never arm a pending
        // `TypeError` on `rt->current_exception`.
        // Windows MSVC bindgen emits `i32` for this enum while Unix emits `u32`.
        #[allow(clippy::unnecessary_cast)]
        const UINT8_TYPED_ARRAY: i32 = qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_UINT8 as i32;
        if unsafe { qjs::JS_GetTypedArrayType(raw_val) } == UINT8_TYPED_ARRAY {
            let mut byte_offset: qjs::size_t = 0;
            let mut byte_len: qjs::size_t = 0;
            let buf_raw = unsafe {
                qjs::JS_GetTypedArrayBuffer(
                    raw_ctx,
                    raw_val,
                    &mut byte_offset,
                    &mut byte_len,
                    std::ptr::null_mut(),
                )
            };
            if unsafe { qjs::JS_IsException(buf_raw) } {
                if ctx.has_exception() {
                    let _ = ctx.catch();
                }
                return Err(HostMarshalError::type_error(
                    "Uint8Array backing buffer is detached or out of bounds",
                ));
            }
            let buf_val = unsafe { Value::from_raw(ctx.clone(), buf_raw) };
            if !unsafe { qjs::JS_IsArrayBuffer(buf_val.as_raw()) } {
                return Err(HostMarshalError::type_error(
                    "SharedArrayBuffer-backed Uint8Array cannot cross the host boundary",
                ));
            }
            let mut buf_size: qjs::size_t = 0;
            let buf_ptr =
                unsafe { qjs::JS_GetArrayBuffer(raw_ctx, &mut buf_size, buf_val.as_raw()) };
            if buf_ptr.is_null() {
                if ctx.has_exception() {
                    let _ = ctx.catch();
                }
                return Err(HostMarshalError::type_error(
                    "Uint8Array backing buffer is detached",
                ));
            }
            let offset = byte_offset as usize;
            let len = byte_len as usize;
            let total_size = buf_size as usize;
            if offset.checked_add(len).is_none_or(|end| end > total_size) {
                return Err(HostMarshalError::type_error(
                    "Uint8Array backing buffer is out of bounds",
                ));
            }
            fctx.add_bytes(len)?;
            let slice = unsafe { std::slice::from_raw_parts(buf_ptr.add(offset), len) };
            return Ok(HostValue::Bytes(slice.to_vec()));
        }

        if unsafe { qjs::JS_IsArrayBuffer(raw_val) } {
            let mut buf_size: qjs::size_t = 0;
            let buf_ptr = unsafe { qjs::JS_GetArrayBuffer(raw_ctx, &mut buf_size, raw_val) };
            if buf_ptr.is_null() {
                if ctx.has_exception() {
                    let _ = ctx.catch();
                }
                return Err(HostMarshalError::type_error("ArrayBuffer is detached"));
            }
            let len = buf_size as usize;
            fctx.add_bytes(len)?;
            let slice = unsafe { std::slice::from_raw_parts(buf_ptr, len) };
            return Ok(HostValue::Bytes(slice.to_vec()));
        }

        if fctx.is_shared_array_buffer(value) {
            return Err(HostMarshalError::type_error(
                "SharedArrayBuffer cannot cross the host boundary",
            ));
        }
        if value.is_array() {
            let arr = value
                .clone()
                .into_array()
                .ok_or_else(|| HostMarshalError::type_error("failed to convert JS Array"))?;
            let obj_ptr = unsafe { qjs::JS_VALUE_GET_PTR(value.as_raw()) } as usize;
            fctx.enter_container(obj_ptr, depth)?;

            let len = arr.len();
            let remaining_values = fctx.limits.max_values.saturating_sub(fctx.values_count);
            if len > remaining_values {
                fctx.exit_container();
                return Err(HostMarshalError::range_error(format!(
                    "array length ({len}) exceeds remaining host value budget ({remaining_values})"
                )));
            }
            let len_u32 = u32::try_from(len).map_err(|_| {
                HostMarshalError::range_error("array length exceeds u32 index range")
            })?;

            let raw_ctx = ctx.as_raw().as_ptr();
            let mut items = Vec::with_capacity(len);
            let res = (|| {
                for idx in 0..len_u32 {
                    let atom = unsafe { qjs::JS_NewAtomUInt32(raw_ctx, idx) };
                    if atom == qjs::JS_ATOM_NULL {
                        return Err(HostMarshalError::error(
                            "array index atom allocation failed",
                        ));
                    }
                    let prop = read_own_data_property_by_atom(ctx, value.as_raw(), atom);
                    unsafe { qjs::JS_FreeAtom(raw_ctx, atom) };
                    let elem = match prop? {
                        Some((_enum, v)) => js_to_host_inner(ctx, &v, fctx, depth + 1)?,
                        None => {
                            fctx.count_value()?;
                            HostValue::Undefined
                        }
                    };
                    items.push(elem);
                }
                Ok(HostValue::Array(items))
            })();
            fctx.exit_container();
            return res;
        }

        if !is_plain_object_cached(ctx, value, fctx)? {
            return Err(HostMarshalError::type_error(
                "unsupported JS object type across host boundary; expected plain object, Array, Uint8Array, ArrayBuffer, or Function",
            ));
        }

        let obj_ptr = unsafe { qjs::JS_VALUE_GET_PTR(value.as_raw()) } as usize;
        fctx.enter_container(obj_ptr, depth)?;
        let raw_ctx = ctx.as_raw().as_ptr();
        let res = (|| {
            let mut tab: *mut qjs::JSPropertyEnum = std::ptr::null_mut();
            let mut len: u32 = 0;
            let flags = (qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_ENUM_ONLY) as std::ffi::c_int;
            let rc = unsafe {
                qjs::JS_GetOwnPropertyNames(raw_ctx, &mut tab, &mut len, value.as_raw(), flags)
            };
            let _guard = PropertyEnumGuard {
                raw: raw_ctx,
                tab,
                len,
            };
            if rc < 0 {
                if ctx.has_exception() {
                    let _ = ctx.catch();
                }
                return Err(HostMarshalError::error("failed to enumerate object keys"));
            }
            if (len as usize) > fctx.limits.max_object_keys {
                return Err(HostMarshalError::range_error(format!(
                    "object key count ({len}) exceeds limit ({})",
                    fctx.limits.max_object_keys
                )));
            }
            let mut map = BTreeMap::new();
            for i in 0..len {
                let atom = unsafe { (*tab.add(i as usize)).atom };
                let Some((enumerable, prop_val)) =
                    read_own_data_property_by_atom(ctx, value.as_raw(), atom)?
                else {
                    continue;
                };
                if !enumerable {
                    continue;
                }
                let key_val =
                    unsafe { Value::from_raw(ctx.clone(), qjs::JS_AtomToValue(raw_ctx, atom)) };
                let key_name = read_js_string_lossy(ctx, key_val.as_raw())?;
                fctx.add_bytes(key_name.len())?;
                let converted = js_to_host_inner(ctx, &prop_val, fctx, depth + 1)?;
                map.insert(key_name, converted);
            }
            Ok(HostValue::Object(map))
        })();
        fctx.exit_container();
        return res;
    }

    Err(HostMarshalError::type_error(
        "unsupported JS value type (e.g. Symbol) across host boundary",
    ))
}

/// Converts a single QuickJS value into [`HostValue`] while enforcing `limits`
/// and capturing functions into `shared`.
pub(crate) fn js_to_host_value<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    shared: &SharedHostCallbackRegistry,
) -> Result<HostValue, HostMarshalError> {
    let mut fctx = FromJsContext::new(shared);
    let out = js_to_host_inner(ctx, value, &mut fctx, 0)?;
    fctx.commit();
    Ok(out)
}

struct ToJsContext {
    limits: HostMarshalLimits,
    values_count: usize,
    bytes_count: usize,
    callbacks: Rc<RefCell<HostCallbackRegistry>>,
    intrinsics: Option<HostIntrinsics>,
}

impl ToJsContext {
    fn new(shared: &SharedHostCallbackRegistry, limits: HostMarshalLimits) -> Self {
        Self {
            limits,
            values_count: 0,
            bytes_count: 0,
            callbacks: Rc::clone(&shared.callbacks),
            intrinsics: shared.intrinsics(),
        }
    }

    fn count_value(&mut self) -> Result<(), HostMarshalError> {
        self.values_count = self.values_count.saturating_add(1);
        if self.values_count > self.limits.max_values {
            return Err(HostMarshalError::range_error(format!(
                "host value exceeds maximum value count ({})",
                self.limits.max_values
            )));
        }
        Ok(())
    }

    fn add_bytes(&mut self, len: usize) -> Result<(), HostMarshalError> {
        let next = self.bytes_count.checked_add(len);
        match next {
            Some(total) if total <= self.limits.max_bytes => {
                self.bytes_count = total;
                Ok(())
            }
            _ => Err(HostMarshalError::range_error(format!(
                "host value payload exceeds maximum byte limit ({})",
                self.limits.max_bytes
            ))),
        }
    }
}

fn host_bigint_to_js<'js>(
    ctx: &Ctx<'js>,
    bi: &HostBigInt,
    tctx: &ToJsContext,
) -> Result<Value<'js>, HostMarshalError> {
    if let Some(i) = bi.to_i64() {
        let raw = unsafe { qjs::JS_NewBigInt64(ctx.as_raw().as_ptr(), i) };
        if unsafe { qjs::JS_IsException(raw) } {
            if ctx.has_exception() {
                let _ = ctx.catch();
            }
            return Err(HostMarshalError::error("QuickJS BigInt allocation failed"));
        }
        return Ok(unsafe { Value::from_raw(ctx.clone(), raw) });
    }
    if let Some(u) = bi.to_u64() {
        let raw = unsafe { qjs::JS_NewBigUint64(ctx.as_raw().as_ptr(), u) };
        if unsafe { qjs::JS_IsException(raw) } {
            if ctx.has_exception() {
                let _ = ctx.catch();
            }
            return Err(HostMarshalError::error("QuickJS BigInt allocation failed"));
        }
        return Ok(unsafe { Value::from_raw(ctx.clone(), raw) });
    }
    let digit_count = bi.as_decimal().trim_start_matches('-').len();
    if digit_count > MAX_BIGINT_DECIMAL_DIGITS {
        return Err(HostMarshalError::range_error(format!(
            "BigInt exceeds maximum decimal digit limit ({MAX_BIGINT_DECIMAL_DIGITS})"
        )));
    }
    let ctor = match tctx.intrinsics.as_ref() {
        Some(intr) => intr
            .bigint_ctor
            .clone()
            .restore(ctx)
            .map_err(|_| HostMarshalError::error("failed to restore BigInt constructor"))?,
        None => ctx
            .globals()
            .get::<_, Function<'js>>("BigInt")
            .map_err(|_| HostMarshalError::error("BigInt constructor unavailable"))?,
    };
    ctor.call::<_, Value<'js>>((bi.as_decimal(),)).map_err(|_| {
        if ctx.has_exception() {
            let _ = ctx.catch();
        }
        HostMarshalError::range_error("failed to construct BigInt from decimal")
    })
}

fn host_to_js_inner<'js>(
    ctx: &Ctx<'js>,
    value: &HostValue,
    tctx: &mut ToJsContext,
    depth: usize,
) -> Result<Value<'js>, HostMarshalError> {
    tctx.count_value()?;
    match value {
        HostValue::Undefined => Ok(Value::new_undefined(ctx.clone())),
        HostValue::Null => Ok(Value::new_null(ctx.clone())),
        HostValue::Bool(b) => Ok(Value::new_bool(ctx.clone(), *b)),
        HostValue::Int(i) => {
            if !(HostValue::MIN_SAFE_INTEGER..=HostValue::MAX_SAFE_INTEGER).contains(i) {
                return Err(HostMarshalError::range_error(format!(
                    "HostValue::Int({i}) is outside JS safe integer range; use HostValue::BigInt"
                )));
            }
            if let Ok(small) = i32::try_from(*i) {
                Ok(Value::new_int(ctx.clone(), small))
            } else {
                #[allow(clippy::cast_precision_loss)]
                Ok(Value::new_float(ctx.clone(), *i as f64))
            }
        }
        HostValue::Float(f) => Ok(Value::new_float(ctx.clone(), *f)),
        HostValue::BigInt(bi) => host_bigint_to_js(ctx, bi, tctx),
        HostValue::String(s) => {
            tctx.add_bytes(s.len())?;
            JsString::from_str(ctx.clone(), s)
                .map(|js| js.into_value())
                .map_err(|_| HostMarshalError::error("QuickJS string allocation failed"))
        }
        HostValue::Bytes(bytes) => {
            tctx.add_bytes(bytes.len())?;
            TypedArray::<u8>::new_copy(ctx.clone(), bytes.as_slice())
                .map(|ta| ta.into_value())
                .map_err(|_| HostMarshalError::error("Uint8Array allocation failed"))
        }
        HostValue::Array(items) => {
            if depth >= tctx.limits.max_depth {
                return Err(HostMarshalError::range_error(format!(
                    "host array exceeds maximum nesting depth ({})",
                    tctx.limits.max_depth
                )));
            }
            let arr = Array::new(ctx.clone())
                .map_err(|_| HostMarshalError::error("QuickJS Array allocation failed"))?;
            let raw_ctx = ctx.as_raw().as_ptr();
            for (idx, item) in items.iter().enumerate() {
                let idx_u32 = u32::try_from(idx).map_err(|_| {
                    HostMarshalError::range_error("host array index exceeds u32 range")
                })?;
                let js_item = host_to_js_inner(ctx, item, tctx, depth + 1)?;
                let rc = unsafe {
                    qjs::JS_DefinePropertyValueUint32(
                        raw_ctx,
                        arr.as_raw(),
                        idx_u32,
                        qjs::JS_DupValue(raw_ctx, js_item.as_raw()),
                        qjs::JS_PROP_C_W_E as i32,
                    )
                };
                if rc < 0 {
                    if ctx.has_exception() {
                        let _ = ctx.catch();
                    }
                    return Err(HostMarshalError::error(
                        "QuickJS Array element write failed",
                    ));
                }
            }
            Ok(arr.into_value())
        }
        HostValue::Object(map) => {
            if depth >= tctx.limits.max_depth {
                return Err(HostMarshalError::range_error(format!(
                    "host object exceeds maximum nesting depth ({})",
                    tctx.limits.max_depth
                )));
            }
            if map.len() > tctx.limits.max_object_keys {
                return Err(HostMarshalError::range_error(format!(
                    "host object key count ({}) exceeds limit ({})",
                    map.len(),
                    tctx.limits.max_object_keys
                )));
            }
            let obj = Object::new(ctx.clone())
                .map_err(|_| HostMarshalError::error("QuickJS Object allocation failed"))?;
            let raw_ctx = ctx.as_raw().as_ptr();
            for (k, v) in map {
                tctx.add_bytes(k.len())?;
                let js_v = host_to_js_inner(ctx, v, tctx, depth + 1)?;
                let atom = unsafe { qjs::JS_NewAtomLen(raw_ctx, k.as_ptr().cast(), k.len() as _) };
                if atom == qjs::JS_ATOM_NULL {
                    if ctx.has_exception() {
                        let _ = ctx.catch();
                    }
                    return Err(HostMarshalError::error(
                        "QuickJS Object property key allocation failed",
                    ));
                }
                // Define own data property via atom so NUL bytes in keys
                // round-trip without truncation and `__proto__` creates an
                // own property without mutating the prototype chain.
                let rc = unsafe {
                    qjs::JS_DefinePropertyValue(
                        raw_ctx,
                        obj.as_raw(),
                        atom,
                        qjs::JS_DupValue(raw_ctx, js_v.as_raw()),
                        qjs::JS_PROP_C_W_E as i32,
                    )
                };
                unsafe { qjs::JS_FreeAtom(raw_ctx, atom) };
                if rc < 0 {
                    if ctx.has_exception() {
                        let _ = ctx.catch();
                    }
                    return Err(HostMarshalError::error(
                        "QuickJS Object property write failed",
                    ));
                }
            }
            Ok(obj.into_value())
        }
        HostValue::Function(handle) => {
            let persistent = tctx
                .callbacks
                .borrow()
                .get(*handle)
                .ok_or_else(|| HostMarshalError::invalid_handle(*handle))?;
            persistent
                .restore(ctx)
                .map(|f| f.into_value())
                .map_err(|_| HostMarshalError::invalid_handle(*handle))
        }
    }
}

/// Converts a [`HostValue`] into a QuickJS value under `limits`.
pub(crate) fn host_value_to_js<'js>(
    ctx: &Ctx<'js>,
    value: &HostValue,
    shared: &SharedHostCallbackRegistry,
    limits: HostMarshalLimits,
) -> Result<Value<'js>, HostMarshalError> {
    let mut tctx = ToJsContext::new(shared, limits);
    host_to_js_inner(ctx, value, &mut tctx, 0)
}

/// Converts a [`HostError`] into a real JS `Error` instance with `.name`,
/// `.message`, optional `.code`, and optional `.meta`.
pub(crate) fn host_error_to_js<'js>(
    ctx: &Ctx<'js>,
    err: &HostError,
    shared: &SharedHostCallbackRegistry,
    limits: HostMarshalLimits,
) -> QjsResult<Value<'js>> {
    let intr = shared.intrinsics();
    let ctor: Option<Function<'js>> = match (err.name.as_str(), intr.as_ref()) {
        ("TypeError", Some(i)) => Some(i.type_error_ctor.clone().restore(ctx)?),
        ("RangeError", Some(i)) => Some(i.range_error_ctor.clone().restore(ctx)?),
        (_, Some(i)) => Some(i.error_ctor.clone().restore(ctx)?),
        _ => None,
    };

    let obj: Object<'js> = if let Some(ctor) = ctor {
        let val: Value<'js> = ctor.call((err.message.as_str(),))?;
        val.into_object().ok_or(rquickjs::Error::Unknown)?
    } else {
        let raw = unsafe { qjs::JS_NewError(ctx.as_raw().as_ptr()) };
        if unsafe { qjs::JS_IsException(raw) } {
            return Err(if ctx.has_exception() {
                rquickjs::Error::Exception
            } else {
                rquickjs::Error::Unknown
            });
        }
        let val = unsafe { Value::from_raw(ctx.clone(), raw) };
        let obj = val.into_object().ok_or(rquickjs::Error::Unknown)?;
        obj.prop(
            "message",
            Property::from(err.message.as_str())
                .writable()
                .configurable(),
        )?;
        obj
    };

    obj.prop(
        "name",
        Property::from(err.name.as_str()).writable().configurable(),
    )?;

    if let Some(code) = &err.code {
        obj.prop(
            "code",
            Property::from(code.as_str())
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }

    if let Some(meta) = &err.meta {
        let meta_val = host_value_to_js(ctx, &HostValue::Object(meta.clone()), shared, limits)
            .map_err(|marshal_err| marshal_err.throw(ctx, shared))?;
        obj.prop(
            "meta",
            Property::from(meta_val)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }

    Ok(obj.into_value())
}

// ---------------------------------------------------------------------------
// Native Host Dispatch (`vael-host-native:__ops`)
// ---------------------------------------------------------------------------

fn unpack_host_args<'js>(
    ctx: &Ctx<'js>,
    args_val: &Value<'js>,
    shared: &SharedHostCallbackRegistry,
) -> Result<Vec<HostValue>, HostMarshalError> {
    if args_val.is_proxy() || !args_val.is_array() {
        return Err(HostMarshalError::type_error(
            "host call arguments must be an Array",
        ));
    }
    let arr = args_val
        .clone()
        .into_array()
        .ok_or_else(|| HostMarshalError::type_error("host call arguments must be an Array"))?;
    let mut fctx = FromJsContext::new(shared);
    let len = arr.len();
    if len > fctx.limits.max_values {
        return Err(HostMarshalError::range_error(format!(
            "argument count ({len}) exceeds host value budget ({})",
            fctx.limits.max_values
        )));
    }
    let len_u32 = u32::try_from(len)
        .map_err(|_| HostMarshalError::range_error("argument count exceeds u32 index range"))?;
    let raw_ctx = ctx.as_raw().as_ptr();
    let mut out = Vec::with_capacity(len);
    for idx in 0..len_u32 {
        let atom = unsafe { qjs::JS_NewAtomUInt32(raw_ctx, idx) };
        if atom == qjs::JS_ATOM_NULL {
            return Err(HostMarshalError::error(
                "argument index atom allocation failed",
            ));
        }
        let prop = read_own_data_property_by_atom(ctx, args_val.as_raw(), atom);
        unsafe { qjs::JS_FreeAtom(raw_ctx, atom) };
        let elem = match prop? {
            Some((_enum, v)) => js_to_host_inner(ctx, &v, &mut fctx, 0)?,
            None => {
                fctx.count_value()?;
                HostValue::Undefined
            }
        };
        out.push(elem);
    }
    fctx.commit();
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn outcome_to_js<'js>(
    ctx: &Ctx<'js>,
    outcome: Result<HostValue, HostError>,
    shared: &SharedHostCallbackRegistry,
    limits: HostMarshalLimits,
) -> QjsResult<crate::reactor::JsOutcome<'js>> {
    match outcome {
        Ok(val) => match host_value_to_js(ctx, &val, shared, limits) {
            Ok(js_val) => Ok(crate::reactor::JsOutcome::Resolve(js_val)),
            Err(marshal_err) => {
                let err_val = marshal_err.into_js_error(ctx, shared)?;
                Ok(crate::reactor::JsOutcome::Reject(err_val))
            }
        },
        Err(host_err) => {
            let err_val = host_error_to_js(ctx, &host_err, shared, limits)?;
            Ok(crate::reactor::JsOutcome::Reject(err_val))
        }
    }
}

fn rejected_promise_from_value<'js>(ctx: &Ctx<'js>, err_val: Value<'js>) -> QjsResult<Value<'js>> {
    let (promise, _resolve, reject) = Promise::new(ctx)?;
    let _ = reject.call::<_, Value<'js>>((err_val,))?;
    Ok(promise.into_value())
}

fn settled_promise_from_outcome<'js>(
    ctx: &Ctx<'js>,
    outcome: Result<HostValue, HostError>,
    shared: &SharedHostCallbackRegistry,
    limits: HostMarshalLimits,
) -> QjsResult<Value<'js>> {
    let (promise, resolve, reject) = Promise::new(ctx)?;
    match outcome {
        Ok(val) => match host_value_to_js(ctx, &val, shared, limits) {
            Ok(js_val) => {
                let _ = resolve.call::<_, Value<'js>>((js_val,))?;
            }
            Err(marshal_err) => {
                let err_val = marshal_err.into_js_error(ctx, shared)?;
                let _ = reject.call::<_, Value<'js>>((err_val,))?;
            }
        },
        Err(host_err) => {
            let err_val = host_error_to_js(ctx, &host_err, shared, limits)?;
            let _ = reject.call::<_, Value<'js>>((err_val,))?;
        }
    }
    Ok(promise.into_value())
}

fn call_sync<'js>(
    ctx: Ctx<'js>,
    module_id: u32,
    fn_id: u32,
    args_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let (handler, call_ctx, limits, shared) = {
        let ud = ctx
            .userdata::<HostBridgeUserdata>()
            .ok_or(rquickjs::Error::Unknown)?;
        let shared = ud.shared.clone();
        let resolved = ud.plugins.resolve_sync(module_id, fn_id);
        drop(ud);
        match resolved {
            Ok((h, c, l)) => (h, c, l, shared),
            Err(marshal_err) => return Err(marshal_err.throw(&ctx, &shared)),
        }
    };

    let args_val = args_val
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let rust_args = match unpack_host_args(&ctx, &args_val, &shared) {
        Ok(args) => args,
        Err(marshal_err) => return Err(marshal_err.throw(&ctx, &shared)),
    };

    // Zero userdata/RefCell borrows held across host call.
    match handler(&call_ctx, rust_args) {
        Ok(val) => match host_value_to_js(&ctx, &val, &shared, limits) {
            Ok(js_val) => Ok(js_val),
            Err(marshal_err) => Err(marshal_err.throw(&ctx, &shared)),
        },
        Err(host_err) => {
            let err_val = host_error_to_js(&ctx, &host_err, &shared, limits)?;
            Err(ctx.throw(err_val))
        }
    }
}

fn call_async<'js>(
    ctx: Ctx<'js>,
    module_id: u32,
    fn_id: u32,
    args_val: Opt<Value<'js>>,
) -> QjsResult<Value<'js>> {
    let (handler, call_ctx, _limits, shared, reactor) = {
        let ud = ctx
            .userdata::<HostBridgeUserdata>()
            .ok_or(rquickjs::Error::Unknown)?;
        let shared = ud.shared.clone();
        let reactor = Rc::clone(&ud.reactor);
        let resolved = ud.plugins.resolve_async(module_id, fn_id);
        drop(ud);
        match resolved {
            Ok((h, c, l)) => (h, c, l, shared, reactor),
            Err(marshal_err) => {
                let err_val = marshal_err.into_js_error(&ctx, &shared)?;
                return rejected_promise_from_value(&ctx, err_val);
            }
        }
    };

    let args_val = args_val
        .0
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let rust_args = match unpack_host_args(&ctx, &args_val, &shared) {
        Ok(args) => args,
        Err(marshal_err) => {
            let err_val = marshal_err.into_js_error(&ctx, &shared)?;
            return rejected_promise_from_value(&ctx, err_val);
        }
    };

    // Zero userdata/RefCell borrows held while constructing the future.
    #[allow(unused_mut)]
    let mut fut = handler(&call_ctx, rust_args);

    #[cfg(target_arch = "wasm32")]
    {
        let _ = reactor;
        let mut cx = TaskContext::from_waker(Waker::noop());
        if let Poll::Ready(outcome) = fut.as_mut().poll(&mut cx) {
            return settled_promise_from_outcome(&ctx, outcome, &shared, _limits);
        }
        let err_val = HostMarshalError::error(
            "async host operations that suspend are not supported on wasm32 without Tokio/threads",
        )
        .into_js_error(&ctx, &shared)?;
        rejected_promise_from_value(&ctx, err_val)
    }

    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    {
        if !reactor.borrow().allow_host_workers()
            && reactor.borrow().existing_tokio_handle().is_none()
        {
            let mut cx = TaskContext::from_waker(Waker::noop());
            if let Poll::Ready(outcome) = fut.as_mut().poll(&mut cx) {
                return settled_promise_from_outcome(&ctx, outcome, &shared, _limits);
            }
            let err_val = HostMarshalError::error(
                "async host operations that yield are not available in virtual-fs mode",
            )
            .into_js_error(&ctx, &shared)?;
            return rejected_promise_from_value(&ctx, err_val);
        }
        let (op_id, promise) = reactor.borrow_mut().create_promise(&ctx, false, None)?;
        let handle = match reactor.borrow_mut().tokio_handle() {
            Ok(h) => h,
            Err(msg) => {
                let _ = reactor.borrow_mut().take_pending_promise(op_id);
                let err_val = HostMarshalError::error(msg).into_js_error(&ctx, &shared)?;
                return rejected_promise_from_value(&ctx, err_val);
            }
        };
        let completions = reactor.borrow().completions_handle();
        let join = handle.spawn(async move {
            let outcome = fut.await;
            completions.push_resolve(
                op_id,
                Box::new(move |ctx| {
                    let ud = ctx
                        .userdata::<HostBridgeUserdata>()
                        .ok_or(rquickjs::Error::Unknown)?;
                    let shared = ud.shared.clone();
                    let limits = ud.limits;
                    drop(ud);
                    outcome_to_js(ctx, outcome, &shared, limits)
                }),
            );
        });
        let abort = join.abort_handle();
        reactor.borrow_mut().attach_cancel(
            op_id,
            crate::reactor::CancelHandle::Custom(Box::new(move || abort.abort())),
        );
        Ok(promise.into_value())
    }

    #[cfg(all(not(feature = "tokio-reactor"), not(target_arch = "wasm32")))]
    {
        if !reactor.borrow().allow_host_workers() {
            let mut cx = TaskContext::from_waker(Waker::noop());
            if let Poll::Ready(outcome) = fut.as_mut().poll(&mut cx) {
                return settled_promise_from_outcome(&ctx, outcome, &shared, _limits);
            }
            let err_val = HostMarshalError::error(
                "async host operations that yield are not available in virtual-fs mode",
            )
            .into_js_error(&ctx, &shared)?;
            return rejected_promise_from_value(&ctx, err_val);
        }

        let (op_id, promise) = reactor.borrow_mut().create_promise(&ctx, false, None)?;
        let cancel = Arc::new(AtomicBool::new(false));
        reactor.borrow_mut().attach_cancel(
            op_id,
            crate::reactor::CancelHandle::Flag(Arc::clone(&cancel)),
        );
        let completions = reactor.borrow().completions_handle();
        let spawn_res = reactor.borrow_mut().spawn_worker(Box::new(move || {
            if let Ok(outcome) = crate::reactor::block_on_cancellable(fut, &cancel, None) {
                completions.push_resolve(
                    op_id,
                    Box::new(move |ctx| {
                        let ud = ctx
                            .userdata::<HostBridgeUserdata>()
                            .ok_or(rquickjs::Error::Unknown)?;
                        let shared = ud.shared.clone();
                        let limits = ud.limits;
                        drop(ud);
                        outcome_to_js(ctx, outcome, &shared, limits)
                    }),
                );
            }
        }));
        if spawn_res.is_err() {
            let _ = reactor.borrow_mut().cancel_op(op_id);
            let err_val = HostMarshalError::error(
                "async host worker pool is unavailable or queue limit exceeded",
            )
            .into_js_error(&ctx, &shared)?;
            return rejected_promise_from_value(&ctx, err_val);
        }
        Ok(promise.into_value())
    }
}

/// Native QuickJS module backing `"vael-host-native:__ops"`.
pub(crate) struct HostOpsModule;

impl ModuleDef for HostOpsModule {
    fn declare(define: &Declarations<'_>) -> QjsResult<()> {
        define.declare("callSync")?;
        define.declare("callAsync")?;
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> QjsResult<()> {
        exports.export("callSync", Function::new(ctx.clone(), call_sync)?)?;
        exports.export("callAsync", Function::new(ctx.clone(), call_async)?)?;
        Ok(())
    }
}
