//! Generic embedder host plugin bridge, bidirectional `HostValue` marshaling,
//! callback handle registry, and host output/TTY sinks for `vaeljs-core` (V8).
//!
//! All public contract types (`HostValue`, `HostBigInt`, `HostError`,
//! `HostMarshalLimits`, `HostModule`, `JsFunctionHandle`, etc.) live in
//! `vaeljs_module_policy::host` and are re-exported from `vaeljs_core`. This
//! module implements the V8-specific bridge without leaking `deno_core` or `v8`
//! types into any public signature.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io::{self, IsTerminal as _};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use deno_core::error::CoreError;
use deno_core::{FromV8, OpDecl, OpState, ToV8, op2, v8};
use deno_error::{JsErrorBox, JsErrorClass, PropertyValue};
use vaeljs_module_policy::host::{
    HostAsyncFn, HostBigInt, HostCallContext, HostError, HostMarshalLimits, HostModule, HostSyncFn,
    HostValue, JsFunctionHandle,
};

/// Maximum decimal digits permitted when converting a `BigInt` across the
/// JS <-> Rust boundary (~3.4 KiB).
const MAX_BIGINT_DECIMAL_DIGITS: usize = 1024;
/// Maximum 64-bit limbs accepted when converting a V8 `BigInt` (`64 * 64 = 4096` bits).
const MAX_BIGINT_WORDS: usize = 64;

// ---------------------------------------------------------------------------
// Output & TTY Sinks (`with_stdout`, `with_stderr`, `with_force_tty`)
// ---------------------------------------------------------------------------

/// Thread-safe shared writer handle for redirecting runtime stdout/stderr.
#[derive(Clone)]
pub(crate) struct OutputSink(Arc<Mutex<dyn io::Write + Send>>);

impl OutputSink {
    pub(crate) fn new<W: io::Write + Send + 'static>(writer: Arc<Mutex<W>>) -> Self {
        Self(writer)
    }

    fn write_bytes(&self, bytes: &[u8]) -> io::Result<()> {
        let mut guard = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        guard.write_all(bytes)?;
        guard.flush()
    }
}

impl fmt::Debug for OutputSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OutputSink(..)")
    }
}

/// Optional embedder output sinks and TTY override stored in `OpState`.
#[derive(Clone, Default, Debug)]
pub(crate) struct HostIoSinks {
    pub(crate) stdout: Option<OutputSink>,
    pub(crate) stderr: Option<OutputSink>,
    #[cfg_attr(
        not(any(feature = "vael-ansi", feature = "node-compat")),
        allow(dead_code)
    )]
    pub(crate) force_tty: Option<bool>,
}

impl HostIoSinks {
    /// Writes `bytes` to the configured stdout sink, or process stdout when unset.
    pub(crate) fn write_stdout(&self, bytes: &[u8]) -> io::Result<()> {
        if let Some(sink) = &self.stdout {
            return sink.write_bytes(bytes);
        }
        write_all_retrying(io::stdout().lock(), bytes)
    }

    /// Writes `bytes` to the configured stderr sink, or process stderr when unset.
    pub(crate) fn write_stderr(&self, bytes: &[u8]) -> io::Result<()> {
        if let Some(sink) = &self.stderr {
            return sink.write_bytes(bytes);
        }
        write_all_retrying(io::stderr().lock(), bytes)
    }

    /// Reports whether stdout should be treated as an interactive TTY.
    #[cfg_attr(
        not(any(feature = "vael-ansi", feature = "node-compat")),
        allow(dead_code)
    )]
    pub(crate) fn is_stdout_tty(&self) -> bool {
        if let Some(forced) = self.force_tty {
            return forced;
        }
        self.stdout.is_none() && io::stdout().is_terminal()
    }

    /// Reports whether stderr should be treated as an interactive TTY.
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn is_stderr_tty(&self) -> bool {
        if let Some(forced) = self.force_tty {
            return forced;
        }
        self.stderr.is_none() && io::stderr().is_terminal()
    }
}

/// Writes all `bytes` and flushes, retrying `WouldBlock` and `Interrupted`.
pub(crate) fn write_all_retrying(mut writer: impl io::Write, bytes: &[u8]) -> io::Result<()> {
    let mut pending = bytes;
    while !pending.is_empty() {
        match writer.write(pending) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "the stream accepted no bytes",
                ));
            }
            Ok(written) => pending = &pending[written..],
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => std::thread::yield_now(),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    writer.flush()
}

/// Error thrown when a console write fails for a reason other than a closed
/// pipe or unavailable descriptor. The message never includes host paths or
/// the logged bytes.
#[derive(Debug)]
struct ConsoleWriteError {
    is_err: bool,
}

impl fmt::Display for ConsoleWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.is_err {
            "cannot write to standard error"
        } else {
            "cannot write to standard output"
        })
    }
}

impl std::error::Error for ConsoleWriteError {}

impl JsErrorClass for ConsoleWriteError {
    fn get_class(&self) -> Cow<'static, str> {
        Cow::Borrowed("Error")
    }

    fn get_message(&self) -> Cow<'static, str> {
        Cow::Owned(self.to_string())
    }

    fn get_additional_properties(
        &self,
    ) -> Box<dyn Iterator<Item = (Cow<'static, str>, PropertyValue)>> {
        Box::new(std::iter::once((
            Cow::Borrowed("code"),
            PropertyValue::String(Cow::Borrowed("VAEL_CONSOLE_WRITE")),
        )))
    }

    fn get_ref(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
        self
    }
}

/// Returns whether a console output error is an ordinary closed-pipe/full-fd
/// condition that must not turn logging into a thrown exception. Node's console
/// ignores these as well.
fn console_write_is_benign(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected | io::ErrorKind::ConnectionReset
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(error.raw_os_error(), Some(9 | 28 | 32)) {
        // EBADF, ENOSPC, EPIPE
        return true;
    }
    false
}

/// Replaces `deno_core`'s built-in `op_print` via `middleware_fn` so
/// `Deno.core.print`, `vael:console`, and `vael:test` respect `HostIoSinks`.
///
/// Closed-pipe/full-descriptor failures are ignored like Node's console; any
/// other write failure throws a real `Error` with `code = "VAEL_CONSOLE_WRITE"`
/// instead of a bare undefined value.
#[op2(fast)]
fn op_vael_host_print(
    state: &mut OpState,
    #[string] msg: &str,
    is_err: bool,
) -> Result<(), JsErrorBox> {
    let result = if let Some(sinks) = state.try_borrow::<HostIoSinks>() {
        if is_err {
            sinks.write_stderr(msg.as_bytes())
        } else {
            sinks.write_stdout(msg.as_bytes())
        }
    } else if is_err {
        write_all_retrying(io::stderr().lock(), msg.as_bytes())
    } else {
        write_all_retrying(io::stdout().lock(), msg.as_bytes())
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if console_write_is_benign(&error) => Ok(()),
        Err(_) => Err(JsErrorBox::from_err(ConsoleWriteError { is_err })),
    }
}

/// Extension that overrides `deno_core`'s `op_print` with [`op_vael_host_print`].
pub(crate) fn io_override_extension() -> deno_core::Extension {
    let print_decl: OpDecl = op_vael_host_print();
    deno_core::Extension {
        name: "vaeljs_host_io",
        middleware_fn: Some(Box::new(move |op| match op.name {
            "op_print" => op.with_implementation_from(&print_decl),
            _ => op,
        })),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Host Callback Registry (`v8::Global<v8::Function>` handle storage)
// ---------------------------------------------------------------------------

/// Per-runtime storage for JS callback functions captured into [`JsFunctionHandle`]s.
///
/// Stored in both `OpState` and `v8::Isolate`'s slot so `FromV8`/`ToV8`
/// marshalers can register and resolve handles without holding `OpState` across
/// host calls. All `v8::Global<v8::Function>` handles MUST be cleared in
/// `Runtime::drop` before dropping `JsRuntime`.
pub(crate) struct HostCallbackRegistry {
    next_id: u64,
    max_handles: usize,
    handles: HashMap<JsFunctionHandle, v8::Global<v8::Function>>,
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
        func: v8::Global<v8::Function>,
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

    pub(crate) fn get(&self, handle: JsFunctionHandle) -> Option<v8::Global<v8::Function>> {
        self.handles.get(&handle).cloned()
    }

    pub(crate) fn release(&mut self, handle: JsFunctionHandle) -> bool {
        self.handles.remove(&handle).is_some()
    }

    pub(crate) fn clear(&mut self) {
        self.handles.clear();
    }
}

/// Shared handle to [`HostCallbackRegistry`] plus active [`HostMarshalLimits`],
/// stored in both `OpState` and `v8::Isolate`'s slot.
#[derive(Clone)]
pub(crate) struct SharedHostCallbackRegistry {
    pub(crate) callbacks: Rc<RefCell<HostCallbackRegistry>>,
    pub(crate) limits: HostMarshalLimits,
}

impl SharedHostCallbackRegistry {
    pub(crate) fn new(limits: HostMarshalLimits) -> Self {
        Self {
            callbacks: Rc::new(RefCell::new(HostCallbackRegistry::new(
                limits.max_captured_functions,
            ))),
            limits,
        }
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
pub(crate) struct HostPluginRegistry {
    modules: Vec<RegisteredPluginModule>,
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
        Self { modules, limits }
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

/// Generates the internal `"vael-host-native:<specifier>"` ESM source for
/// `module` at `module_id`.
pub(crate) fn generate_native_module_source(module_id: u32, module: &HostModule) -> String {
    let mut out = String::from(
        "const { op_vael_host_call_sync, op_vael_host_call_async } = Deno.core.ops;\n\
         function __unwrap(outcome) {\n\
           if (outcome[0]) return outcome[1];\n\
           throw outcome[1];\n\
         }\n",
    );
    for (fn_id, name) in module.sync_fns().keys().enumerate() {
        out.push_str(&format!(
            "export function {name}(...args) {{\n  return __unwrap(op_vael_host_call_sync({module_id}, {fn_id}, args));\n}}\n"
        ));
    }
    for (fn_id, name) in module.async_fns().keys().enumerate() {
        out.push_str(&format!(
            "export async function {name}(...args) {{\n  return __unwrap(await op_vael_host_call_async({module_id}, {fn_id}, args));\n}}\n"
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// Marshal Error Type (implements `deno_error::JsErrorClass`)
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
}

impl fmt::Display for HostMarshalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HostMarshalError {}

impl JsErrorClass for HostMarshalError {
    fn get_class(&self) -> Cow<'static, str> {
        Cow::Borrowed(self.class)
    }

    fn get_message(&self) -> Cow<'static, str> {
        Cow::Owned(self.message.clone())
    }

    fn get_additional_properties(
        &self,
    ) -> Box<dyn Iterator<Item = (Cow<'static, str>, PropertyValue)>> {
        Box::new(std::iter::empty())
    }

    fn get_ref(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
        self
    }
}

// ---------------------------------------------------------------------------
// Bidirectional V8 <-> HostValue Conversion
// ---------------------------------------------------------------------------

struct FromV8Context<'s> {
    limits: HostMarshalLimits,
    values_count: usize,
    bytes_count: usize,
    ancestors: Vec<v8::Local<'s, v8::Object>>,
    cached_object_proto: Option<v8::Local<'s, v8::Value>>,
    callbacks: Rc<RefCell<HostCallbackRegistry>>,
    captured_handles: Vec<JsFunctionHandle>,
    committed: bool,
}

impl<'s> FromV8Context<'s> {
    fn new(shared: &SharedHostCallbackRegistry) -> Self {
        Self {
            limits: shared.limits,
            values_count: 0,
            bytes_count: 0,
            ancestors: Vec::new(),
            cached_object_proto: None,
            callbacks: Rc::clone(&shared.callbacks),
            captured_handles: Vec::new(),
            committed: false,
        }
    }

    fn commit(&mut self) {
        self.committed = true;
        self.captured_handles.clear();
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

    fn enter_container(
        &mut self,
        obj: v8::Local<'s, v8::Object>,
        depth: usize,
    ) -> Result<(), HostMarshalError> {
        if depth >= self.limits.max_depth {
            return Err(HostMarshalError::range_error(format!(
                "host value exceeds maximum nesting depth ({})",
                self.limits.max_depth
            )));
        }
        if self.ancestors.contains(&obj) {
            return Err(HostMarshalError::type_error(
                "cyclic object value is not allowed across host boundary",
            ));
        }
        self.ancestors.push(obj);
        Ok(())
    }

    fn exit_container(&mut self) {
        self.ancestors.pop();
    }
}

impl Drop for FromV8Context<'_> {
    fn drop(&mut self) {
        if !self.committed && !self.captured_handles.is_empty() {
            let mut callbacks = self.callbacks.borrow_mut();
            for handle in self.captured_handles.drain(..) {
                callbacks.release(handle);
            }
        }
    }
}

fn read_own_data_property<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: v8::Local<'s, v8::Name>,
) -> Result<Option<v8::Local<'s, v8::Value>>, HostMarshalError> {
    let Some(descriptor_value) = object.get_own_property_descriptor(scope, key) else {
        return Ok(None);
    };
    if descriptor_value.is_undefined() {
        return Ok(None);
    }
    let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
        return Err(HostMarshalError::type_error(
            "host value property descriptor must be an object",
        ));
    };
    let get_key = v8::String::new(scope, "get")
        .ok_or_else(|| HostMarshalError::error("V8 string allocation failed"))?;
    if descriptor.has_own_property(scope, get_key.into()) != Some(false) {
        return Err(HostMarshalError::type_error(
            "accessor properties (get/set) are not allowed across host boundary",
        ));
    }
    let set_key = v8::String::new(scope, "set")
        .ok_or_else(|| HostMarshalError::error("V8 string allocation failed"))?;
    if descriptor.has_own_property(scope, set_key.into()) != Some(false) {
        return Err(HostMarshalError::type_error(
            "accessor properties (get/set) are not allowed across host boundary",
        ));
    }
    let value_key = v8::String::new(scope, "value")
        .ok_or_else(|| HostMarshalError::error("V8 string allocation failed"))?;
    if descriptor.has_own_property(scope, value_key.into()) != Some(true) {
        return Err(HostMarshalError::type_error(
            "host value property must be an own data property",
        ));
    }
    let value = descriptor
        .get(scope, value_key.into())
        .ok_or_else(|| HostMarshalError::error("failed to read property value"))?;
    Ok(Some(value))
}

fn is_plain_object_cached<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    value: v8::Local<'s, v8::Value>,
    cached_object_proto: &mut Option<v8::Local<'s, v8::Value>>,
) -> bool {
    if value.is_array()
        || value.is_typed_array()
        || value.is_array_buffer()
        || value.is_array_buffer_view()
        || value.is_shared_array_buffer()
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

fn v8_bigint_to_host(bigint: v8::Local<'_, v8::BigInt>) -> Result<HostBigInt, HostMarshalError> {
    let (i, lossless) = bigint.i64_value();
    if lossless {
        return Ok(HostBigInt::from_i64(i));
    }
    let (u, lossless) = bigint.u64_value();
    if lossless {
        return Ok(HostBigInt::from_u64(u));
    }
    let word_count = bigint.word_count();
    if word_count > MAX_BIGINT_WORDS {
        return Err(HostMarshalError::range_error(format!(
            "BigInt exceeds maximum word limit ({MAX_BIGINT_WORDS})"
        )));
    }
    let mut words = vec![0u64; word_count];
    let (negative, used_words) = bigint.to_words_array(&mut words);
    if used_words.is_empty() {
        return Ok(HostBigInt::from_i64(0));
    }
    let decimal = words_to_decimal(negative, used_words);
    let digit_count = decimal.trim_start_matches('-').len();
    if digit_count > MAX_BIGINT_DECIMAL_DIGITS {
        return Err(HostMarshalError::range_error(format!(
            "BigInt exceeds maximum decimal digit limit ({MAX_BIGINT_DECIMAL_DIGITS})"
        )));
    }
    HostBigInt::parse_decimal(&decimal).map_err(|err| HostMarshalError::range_error(err.message))
}

fn words_to_decimal(negative: bool, le_words: &[u64]) -> String {
    const BASE: u128 = 1_000_000_000;
    let mut mag: Vec<u64> = le_words.to_vec();
    while mag.last() == Some(&0) {
        mag.pop();
    }
    if mag.is_empty() {
        return "0".to_string();
    }
    let mut chunks: Vec<u32> = Vec::new();
    while !mag.is_empty() {
        let mut rem: u128 = 0;
        for word in mag.iter_mut().rev() {
            let cur = (rem << 64) | u128::from(*word);
            *word = (cur / BASE) as u64;
            rem = cur % BASE;
        }
        chunks.push(rem as u32);
        while mag.last() == Some(&0) {
            mag.pop();
        }
    }
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if let Some(msd) = chunks.pop() {
        out.push_str(&msd.to_string());
    }
    for chunk in chunks.into_iter().rev() {
        out.push_str(&format!("{chunk:09}"));
    }
    out
}

fn host_bigint_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bi: &HostBigInt,
) -> Result<v8::Local<'s, v8::BigInt>, HostMarshalError> {
    if let Some(i) = bi.to_i64() {
        return Ok(v8::BigInt::new_from_i64(scope, i));
    }
    if let Some(u) = bi.to_u64() {
        return Ok(v8::BigInt::new_from_u64(scope, u));
    }
    let dec = bi.as_decimal();
    let (negative, digits) = match dec.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, dec),
    };
    if digits.len() > MAX_BIGINT_DECIMAL_DIGITS {
        return Err(HostMarshalError::range_error(format!(
            "BigInt exceeds maximum decimal digit limit ({MAX_BIGINT_DECIMAL_DIGITS})"
        )));
    }
    let mut words: Vec<u64> = Vec::new();
    for chunk in digits.as_bytes().chunks(9) {
        let chunk_str = std::str::from_utf8(chunk)
            .map_err(|_| HostMarshalError::range_error("invalid BigInt decimal digits"))?;
        let chunk_val: u64 = chunk_str
            .parse()
            .map_err(|_| HostMarshalError::range_error("invalid BigInt decimal digits"))?;
        let base = 10_u128.pow(chunk.len() as u32);
        let mut carry = u128::from(chunk_val);
        for word in &mut words {
            let cur = u128::from(*word) * base + carry;
            *word = cur as u64;
            carry = cur >> 64;
        }
        if carry > 0 {
            words.push(carry as u64);
        }
    }
    v8::BigInt::new_from_words(scope, negative, &words)
        .ok_or_else(|| HostMarshalError::error("V8 BigInt allocation failed"))
}

fn v8_to_host_inner<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    ctx: &mut FromV8Context<'s>,
    depth: usize,
) -> Result<HostValue, HostMarshalError> {
    ctx.count_value()?;

    if value.is_undefined() {
        return Ok(HostValue::Undefined);
    }
    if value.is_null() {
        return Ok(HostValue::Null);
    }
    if value.is_boolean() {
        return Ok(HostValue::Bool(value.boolean_value(scope)));
    }
    if value.is_number() {
        let n = value
            .number_value(scope)
            .ok_or_else(|| HostMarshalError::type_error("failed to read JS number"))?;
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
        let bi = v8::Local::<v8::BigInt>::try_from(value)
            .map_err(|_| HostMarshalError::type_error("failed to convert V8 BigInt"))?;
        return Ok(HostValue::BigInt(v8_bigint_to_host(bi)?));
    }
    if value.is_string() {
        let s = v8::Local::<v8::String>::try_from(value)
            .map_err(|_| HostMarshalError::type_error("failed to convert V8 string"))?;
        let byte_len = s.utf8_length(scope);
        ctx.add_bytes(byte_len)?;
        return Ok(HostValue::String(s.to_rust_string_lossy(scope)));
    }
    if value.is_proxy() {
        return Err(HostMarshalError::type_error(
            "Proxy objects cannot cross the host boundary",
        ));
    }
    if value.is_function() {
        let func = v8::Local::<v8::Function>::try_from(value)
            .map_err(|_| HostMarshalError::type_error("failed to convert V8 function"))?;
        let global = v8::Global::new(scope, func);
        let handle = ctx.callbacks.borrow_mut().insert(global)?;
        ctx.captured_handles.push(handle);
        return Ok(HostValue::Function(handle));
    }
    if value.is_shared_array_buffer() {
        return Err(HostMarshalError::type_error(
            "SharedArrayBuffer cannot be marshaled across the host boundary",
        ));
    }
    if value.is_uint8_array() {
        let view = v8::Local::<v8::Uint8Array>::try_from(value)
            .map_err(|_| HostMarshalError::type_error("failed to convert Uint8Array"))?;
        let Some(buffer) = view.buffer(scope) else {
            return Err(HostMarshalError::type_error(
                "Uint8Array backing buffer is detached",
            ));
        };
        if buffer.was_detached() {
            return Err(HostMarshalError::type_error(
                "Uint8Array backing buffer is detached",
            ));
        }
        if buffer.get_backing_store().is_shared() {
            return Err(HostMarshalError::type_error(
                "SharedArrayBuffer-backed views cannot be marshaled across the host boundary",
            ));
        }
        let len = view.byte_length();
        ctx.add_bytes(len)?;
        if len > i32::MAX as usize {
            return Err(HostMarshalError::range_error(
                "Uint8Array exceeds maximum marshaled byte length",
            ));
        }
        let mut bytes = vec![0u8; len];
        let copied = view.copy_contents(&mut bytes);
        if copied != len {
            return Err(HostMarshalError::type_error(
                "Uint8Array backing buffer is detached",
            ));
        }
        return Ok(HostValue::Bytes(bytes));
    }
    if value.is_array_buffer() {
        let ab = v8::Local::<v8::ArrayBuffer>::try_from(value)
            .map_err(|_| HostMarshalError::type_error("failed to convert ArrayBuffer"))?;
        if ab.was_detached() {
            return Err(HostMarshalError::type_error("ArrayBuffer is detached"));
        }
        if ab.get_backing_store().is_shared() {
            return Err(HostMarshalError::type_error(
                "SharedArrayBuffer cannot be marshaled across the host boundary",
            ));
        }
        let len = ab.byte_length();
        ctx.add_bytes(len)?;
        if len > i32::MAX as usize {
            return Err(HostMarshalError::range_error(
                "ArrayBuffer exceeds maximum marshaled byte length",
            ));
        }
        let mut bytes = vec![0u8; len];
        if len > 0 {
            let view = v8::Uint8Array::new(scope, ab, 0, len)
                .ok_or_else(|| HostMarshalError::error("failed to view ArrayBuffer"))?;
            let copied = view.copy_contents(&mut bytes);
            if copied != len {
                return Err(HostMarshalError::type_error("ArrayBuffer is detached"));
            }
        }
        return Ok(HostValue::Bytes(bytes));
    }
    if value.is_array() {
        let arr = v8::Local::<v8::Array>::try_from(value)
            .map_err(|_| HostMarshalError::type_error("failed to convert V8 Array"))?;
        let obj: v8::Local<'s, v8::Object> = arr.into();
        ctx.enter_container(obj, depth)?;

        let len = arr.length() as usize;
        let remaining_values = ctx.limits.max_values.saturating_sub(ctx.values_count);
        if len > remaining_values {
            ctx.exit_container();
            return Err(HostMarshalError::range_error(format!(
                "array length ({len}) exceeds remaining host value budget ({remaining_values})"
            )));
        }

        let mut items = Vec::with_capacity(len);
        let res = (|| {
            for idx in 0..arr.length() {
                let number = v8::Integer::new_from_unsigned(scope, idx);
                let key_str = number
                    .to_string(scope)
                    .ok_or_else(|| HostMarshalError::error("array index formatting failed"))?;
                let elem = match read_own_data_property(scope, obj, key_str.into())? {
                    Some(v) => v8_to_host_inner(scope, v, ctx, depth + 1)?,
                    None => {
                        ctx.count_value()?;
                        HostValue::Undefined
                    }
                };
                items.push(elem);
            }
            Ok(HostValue::Array(items))
        })();
        ctx.exit_container();
        return res;
    }
    if value.is_object() {
        let obj = v8::Local::<v8::Object>::try_from(value)
            .map_err(|_| HostMarshalError::type_error("failed to convert V8 Object"))?;
        if !is_plain_object_cached(scope, obj, value, &mut ctx.cached_object_proto) {
            return Err(HostMarshalError::type_error(
                "unsupported JS object type across host boundary; expected plain object, Array, Uint8Array, ArrayBuffer, or Function",
            ));
        }
        ctx.enter_container(obj, depth)?;
        let res = (|| {
            let keys = obj
                .get_own_property_names(
                    scope,
                    v8::GetPropertyNamesArgs {
                        mode: v8::KeyCollectionMode::OwnOnly,
                        property_filter: v8::PropertyFilter::ONLY_ENUMERABLE
                            | v8::PropertyFilter::SKIP_SYMBOLS,
                        index_filter: v8::IndexFilter::IncludeIndices,
                        key_conversion: v8::KeyConversionMode::ConvertToString,
                    },
                )
                .ok_or_else(|| HostMarshalError::error("failed to enumerate object keys"))?;
            let key_count = keys.length() as usize;
            if key_count > ctx.limits.max_object_keys {
                return Err(HostMarshalError::range_error(format!(
                    "object key count ({key_count}) exceeds limit ({})",
                    ctx.limits.max_object_keys
                )));
            }
            let mut map = BTreeMap::new();
            for idx in 0..keys.length() {
                let k_val = keys
                    .get_index(scope, idx)
                    .ok_or_else(|| HostMarshalError::error("failed to read object key"))?;
                let k_str = v8::Local::<v8::String>::try_from(k_val)
                    .map_err(|_| HostMarshalError::type_error("object key is not a string"))?;
                ctx.add_bytes(k_str.utf8_length(scope))?;
                let key_name = k_str.to_rust_string_lossy(scope);
                let Some(prop_val) = read_own_data_property(scope, obj, k_str.into())? else {
                    continue;
                };
                let converted = v8_to_host_inner(scope, prop_val, ctx, depth + 1)?;
                map.insert(key_name, converted);
            }
            Ok(HostValue::Object(map))
        })();
        ctx.exit_container();
        return res;
    }

    Err(HostMarshalError::type_error(
        "unsupported JS value type (e.g. Symbol) across host boundary",
    ))
}

/// Converts a single V8 value into [`HostValue`] while enforcing `limits` and
/// registering any functions into `shared`.
pub(crate) fn v8_to_host_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    shared: &SharedHostCallbackRegistry,
) -> Result<HostValue, HostMarshalError> {
    let mut ctx = FromV8Context::new(shared);
    let converted = v8_to_host_inner(scope, value, &mut ctx, 0)?;
    ctx.commit();
    Ok(converted)
}

struct ToV8Context {
    limits: HostMarshalLimits,
    values_count: usize,
    bytes_count: usize,
    callbacks: Rc<RefCell<HostCallbackRegistry>>,
}

impl ToV8Context {
    fn new(shared: &SharedHostCallbackRegistry, limits: HostMarshalLimits) -> Self {
        Self {
            limits,
            values_count: 0,
            bytes_count: 0,
            callbacks: Rc::clone(&shared.callbacks),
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

fn host_to_v8_inner<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: &HostValue,
    ctx: &mut ToV8Context,
    depth: usize,
) -> Result<v8::Local<'s, v8::Value>, HostMarshalError> {
    ctx.count_value()?;
    match value {
        HostValue::Undefined => Ok(v8::undefined(scope).into()),
        HostValue::Null => Ok(v8::null(scope).into()),
        HostValue::Bool(b) => Ok(v8::Boolean::new(scope, *b).into()),
        HostValue::Int(i) => {
            if !(HostValue::MIN_SAFE_INTEGER..=HostValue::MAX_SAFE_INTEGER).contains(i) {
                return Err(HostMarshalError::range_error(format!(
                    "HostValue::Int({i}) is outside JS safe integer range; use HostValue::BigInt"
                )));
            }
            if let Ok(small) = i32::try_from(*i) {
                Ok(v8::Integer::new(scope, small).into())
            } else {
                #[allow(clippy::cast_precision_loss)]
                Ok(v8::Number::new(scope, *i as f64).into())
            }
        }
        HostValue::Float(f) => Ok(v8::Number::new(scope, *f).into()),
        HostValue::BigInt(bi) => Ok(host_bigint_to_v8(scope, bi)?.into()),
        HostValue::String(s) => {
            ctx.add_bytes(s.len())?;
            let v8_str = v8::String::new(scope, s)
                .ok_or_else(|| HostMarshalError::error("V8 string allocation failed"))?;
            Ok(v8_str.into())
        }
        HostValue::Bytes(bytes) => {
            let len = bytes.len();
            ctx.add_bytes(len)?;
            if len == 0 {
                let ab = v8::ArrayBuffer::new(scope, 0);
                let arr = v8::Uint8Array::new(scope, ab, 0, 0)
                    .ok_or_else(|| HostMarshalError::error("Uint8Array allocation failed"))?;
                return Ok(arr.into());
            }
            let store =
                v8::ArrayBuffer::new_backing_store_from_bytes(bytes.clone().into_boxed_slice());
            let store = store.make_shared();
            let ab = v8::ArrayBuffer::with_backing_store(scope, &store);
            let arr = v8::Uint8Array::new(scope, ab, 0, len)
                .ok_or_else(|| HostMarshalError::error("Uint8Array allocation failed"))?;
            Ok(arr.into())
        }
        HostValue::Array(items) => {
            if depth >= ctx.limits.max_depth {
                return Err(HostMarshalError::range_error(format!(
                    "host array exceeds maximum nesting depth ({})",
                    ctx.limits.max_depth
                )));
            }
            let mut v8_items = Vec::with_capacity(items.len());
            for item in items {
                v8_items.push(host_to_v8_inner(scope, item, ctx, depth + 1)?);
            }
            Ok(v8::Array::new_with_elements(scope, &v8_items).into())
        }
        HostValue::Object(map) => {
            if depth >= ctx.limits.max_depth {
                return Err(HostMarshalError::range_error(format!(
                    "host object exceeds maximum nesting depth ({})",
                    ctx.limits.max_depth
                )));
            }
            if map.len() > ctx.limits.max_object_keys {
                return Err(HostMarshalError::range_error(format!(
                    "host object key count ({}) exceeds limit ({})",
                    map.len(),
                    ctx.limits.max_object_keys
                )));
            }
            let obj = v8::Object::new(scope);
            for (k, v) in map {
                ctx.add_bytes(k.len())?;
                let k_v8 = v8::String::new(scope, k)
                    .ok_or_else(|| HostMarshalError::error("V8 key allocation failed"))?;
                let v_v8 = host_to_v8_inner(scope, v, ctx, depth + 1)?;
                if obj.create_data_property(scope, k_v8.into(), v_v8) != Some(true) {
                    return Err(HostMarshalError::error(
                        "failed to define property on host object",
                    ));
                }
            }
            Ok(obj.into())
        }
        HostValue::Function(handle) => {
            let global = ctx
                .callbacks
                .borrow()
                .get(*handle)
                .ok_or_else(|| HostMarshalError::invalid_handle(*handle))?;
            Ok(v8::Local::new(scope, global).into())
        }
    }
}

/// Converts a [`HostValue`] into a V8 local value under `limits`.
pub(crate) fn host_value_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: &HostValue,
    shared: &SharedHostCallbackRegistry,
    limits: HostMarshalLimits,
) -> Result<v8::Local<'s, v8::Value>, HostMarshalError> {
    let mut ctx = ToV8Context::new(shared, limits);
    host_to_v8_inner(scope, value, &mut ctx, 0)
}

/// Converts a [`HostError`] into a real JS `Error` instance with `.name`,
/// `.message`, optional `.code`, and optional `.meta`.
fn host_error_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    err: &HostError,
    shared: &SharedHostCallbackRegistry,
    limits: HostMarshalLimits,
) -> Result<v8::Local<'s, v8::Value>, HostMarshalError> {
    let msg_v8 = v8::String::new(scope, &err.message)
        .ok_or_else(|| HostMarshalError::error("V8 error message allocation failed"))?;
    let exc = match err.name.as_str() {
        "TypeError" => v8::Exception::type_error(scope, msg_v8),
        "RangeError" => v8::Exception::range_error(scope, msg_v8),
        _ => v8::Exception::error(scope, msg_v8),
    };
    let obj = exc
        .to_object(scope)
        .ok_or_else(|| HostMarshalError::error("V8 error object conversion failed"))?;

    let name_key = v8::String::new(scope, "name")
        .ok_or_else(|| HostMarshalError::error("V8 string allocation failed"))?;
    let name_val = v8::String::new(scope, &err.name)
        .ok_or_else(|| HostMarshalError::error("V8 string allocation failed"))?;
    let mut name_desc = v8::PropertyDescriptor::new_from_value_writable(name_val.into(), true);
    name_desc.set_enumerable(false);
    name_desc.set_configurable(true);
    if obj.define_property(scope, name_key.into(), &name_desc) != Some(true) {
        return Err(HostMarshalError::error("failed to set error name property"));
    }

    if let Some(code) = &err.code {
        let code_key = v8::String::new(scope, "code")
            .ok_or_else(|| HostMarshalError::error("V8 string allocation failed"))?;
        let code_val = v8::String::new(scope, code)
            .ok_or_else(|| HostMarshalError::error("V8 string allocation failed"))?;
        if obj.create_data_property(scope, code_key.into(), code_val.into()) != Some(true) {
            return Err(HostMarshalError::error("failed to set error code property"));
        }
    }

    if let Some(meta) = &err.meta {
        let meta_key = v8::String::new(scope, "meta")
            .ok_or_else(|| HostMarshalError::error("V8 string allocation failed"))?;
        let meta_val = host_value_to_v8(scope, &HostValue::Object(meta.clone()), shared, limits)?;
        if obj.create_data_property(scope, meta_key.into(), meta_val) != Some(true) {
            return Err(HostMarshalError::error("failed to set error meta property"));
        }
    }

    Ok(obj.into())
}

// ---------------------------------------------------------------------------
// Op Input / Output Wrappers & Generic Ops
// ---------------------------------------------------------------------------

/// `FromV8` input wrapper decoding the JS `...args` array into `Vec<HostValue>`.
pub(crate) struct HostArgsInput(Vec<HostValue>);

impl HostArgsInput {
    fn into_vec(self) -> Vec<HostValue> {
        self.0
    }
}

impl<'a> FromV8<'a> for HostArgsInput {
    type Error = HostMarshalError;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        let shared = scope
            .get_slot::<SharedHostCallbackRegistry>()
            .cloned()
            .ok_or_else(|| HostMarshalError::error("host callback registry slot missing"))?;

        if value.is_proxy() || !value.is_array() {
            return Err(HostMarshalError::type_error(
                "host call arguments must be an Array",
            ));
        }
        let arr = v8::Local::<v8::Array>::try_from(value)
            .map_err(|_| HostMarshalError::type_error("host call arguments must be an Array"))?;
        let obj: v8::Local<'a, v8::Object> = arr.into();
        let len = arr.length();
        let mut ctx = FromV8Context::new(&shared);
        let remaining = ctx.limits.max_values;
        if len as usize > remaining {
            return Err(HostMarshalError::range_error(format!(
                "argument count ({len}) exceeds host value budget ({remaining})"
            )));
        }

        let mut args = Vec::with_capacity(len as usize);
        for idx in 0..len {
            let number = v8::Integer::new_from_unsigned(scope, idx);
            let key_str = number
                .to_string(scope)
                .ok_or_else(|| HostMarshalError::error("argument index formatting failed"))?;
            let elem = match read_own_data_property(scope, obj, key_str.into())? {
                Some(v) => v8_to_host_inner(scope, v, &mut ctx, 0)?,
                None => {
                    ctx.count_value()?;
                    HostValue::Undefined
                }
            };
            args.push(elem);
        }
        ctx.commit();
        Ok(Self(args))
    }
}

/// `ToV8` outcome wrapper serializing `Result<HostValue, HostError>` into
/// `[true, value]` or `[false, jsError]`.
pub(crate) struct HostCallOutcome {
    result: Result<HostValue, HostError>,
    limits: HostMarshalLimits,
}

impl HostCallOutcome {
    fn new(result: Result<HostValue, HostError>, limits: HostMarshalLimits) -> Self {
        Self { result, limits }
    }
}

impl<'a> ToV8<'a> for HostCallOutcome {
    type Error = HostMarshalError;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let shared = scope
            .get_slot::<SharedHostCallbackRegistry>()
            .cloned()
            .ok_or_else(|| HostMarshalError::error("host callback registry slot missing"))?;

        let (ok, payload) = match &self.result {
            Ok(val) => (true, host_value_to_v8(scope, val, &shared, self.limits)?),
            Err(err) => (false, host_error_to_v8(scope, err, &shared, self.limits)?),
        };
        let ok_v8: v8::Local<'a, v8::Value> = v8::Boolean::new(scope, ok).into();
        Ok(v8::Array::new_with_elements(scope, &[ok_v8, payload]).into())
    }
}

#[op2]
#[scoped]
fn op_vael_host_call_sync(
    state: Rc<RefCell<OpState>>,
    #[smi] module_id: u32,
    #[smi] fn_id: u32,
    #[scoped] args: HostArgsInput,
) -> Result<HostCallOutcome, HostMarshalError> {
    let (handler, ctx, limits) = {
        let st = state.borrow();
        let reg = st.borrow::<HostPluginRegistry>();
        reg.resolve_sync(module_id, fn_id)?
    };
    let outcome = handler(&ctx, args.into_vec());
    Ok(HostCallOutcome::new(outcome, limits))
}

#[op2]
async fn op_vael_host_call_async(
    state: Rc<RefCell<OpState>>,
    #[smi] module_id: u32,
    #[smi] fn_id: u32,
    #[scoped] args: HostArgsInput,
) -> Result<HostCallOutcome, HostMarshalError> {
    let (handler, ctx, limits) = {
        let st = state.borrow();
        let reg = st.borrow::<HostPluginRegistry>();
        reg.resolve_async(module_id, fn_id)?
    };
    // No `OpState` or `HostCallbackRegistry` borrow is held across `.await`.
    let fut = handler(&ctx, args.into_vec());
    let outcome = fut.await;
    Ok(HostCallOutcome::new(outcome, limits))
}

deno_core::extension!(
    vaeljs_host_plugin,
    ops = [op_vael_host_call_sync, op_vael_host_call_async],
    docs = "Generic embedder host plugin sync and async op bridge."
);

// ---------------------------------------------------------------------------
// Synchronous Future Poller (for pre-loading `vael:*` host modules at boot)
// ---------------------------------------------------------------------------

/// Polls a future that is expected to resolve synchronously without needing a
/// Tokio reactor (used for pre-loading `HostModule` ESM sources at `Runtime`
/// assembly, which may itself be invoked inside an active Tokio runtime).
pub(crate) fn poll_sync_module_future<F, T>(mut fut: F) -> Result<T, CoreError>
where
    F: std::future::Future<Output = Result<T, CoreError>> + Unpin,
{
    use std::task::{Context, Poll, Waker};

    let mut cx = Context::from_waker(Waker::noop());
    for _ in 0..1024 {
        if let Poll::Ready(res) = std::pin::Pin::new(&mut fut).poll(&mut cx) {
            return res;
        }
    }
    Err(deno_core::error::CoreErrorKind::PendingPromiseResolution.into_box())
}
