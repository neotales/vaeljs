//! Host ops for all 8 `vael:win32/*` modules on V8 (`vaeljs-core`).
//!
//! All pure-Rust PE parsing, validation, XML building/parsing, and Win32
//! host integrations live in [`vaeljs_std::win32`]. This module strictly
//! validates V8 arguments (rejecting `Proxy`, `Function`, `Array`, non-plain
//! prototypes, accessors, symbol keys, and detached/`SharedArrayBuffer`
//! views), dispatches async operations onto `tokio::task::spawn_blocking`,
//! manages disposable `RegistryKey` handles in `ResourceTable`, and returns
//! frozen null-prototype outcomes.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use deno_core::{FromV8, OpState, Resource, ResourceId, ToV8, op2, v8};
use deno_error::JsErrorBox;
use vaeljs_std::win32::accounts::{
    CreateUserOptions, LocalGroupInfo, LocalGroupMember, LocalUserInfo, UpdateUserOptions,
};
use vaeljs_std::win32::cred::{
    CredEntry, CredQuery, CredSecret, MAX_CREDENTIAL_BLOB_BYTES, Persistence, SaveSecretOptions,
};
use vaeljs_std::win32::env::EnvScope;
use vaeljs_std::win32::registry::{
    KeyStat, RegValue, RegistryKey, RegistryPath, Rights, RootKey, Wow64View,
};
use vaeljs_std::win32::scheduler::{
    RegisterTaskOptions, ScheduledTaskInfo, ScheduledTaskSummary, TaskTrigger,
};
use vaeljs_std::win32::service::{
    CreateServiceOptions, MAX_WAIT_TIMEOUT_MS, ServiceConfig, ServiceStartType, ServiceState,
    ServiceStatus,
};
use vaeljs_std::win32::shortcut::{CreateShortcutOptions, ShortcutInfo, ShortcutShowCmd};
use vaeljs_std::win32::{Win32Error, accounts, cred, env, registry, scheduler, service, shortcut};
use zeroize::Zeroizing;

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
const MAX_STRING_ARG_BYTES: usize = 2 * 1024 * 1024;
/// Cumulative options-key byte budget, checked BEFORE any key copy.
const MAX_OPTIONS_KEY_BYTES: usize = 2 * 1024 * 1024;
const MAX_REG_KEY_HANDLES: usize = 4_096;
const MAX_SERVICE_ARGS: usize = 256;
/// Maximum combined UTF-16 byte cost of all service arguments
/// (matching the Win32 SCM argument limits), charged from each JS
/// string's UTF-16 length BEFORE it is copied out.
const MAX_SERVICE_ARGS_TOTAL_BYTES: usize = 256 * 1024;
const MAX_MULTI_SZ_ENTRIES: usize = 16_384;

pub(crate) struct Win32State {
    driver: Option<tokio::runtime::Handle>,
}

impl Win32State {
    pub(crate) fn capture() -> Self {
        Self {
            driver: tokio::runtime::Handle::try_current().ok(),
        }
    }
}

#[derive(Default)]
struct RegKeyHandleCount(usize);

struct RegistryKeyResource {
    inner: Arc<Mutex<Option<RegistryKey>>>,
}

impl Resource for RegistryKeyResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::win32::RegistryKey".into()
    }
}

#[derive(Debug)]
enum Win32BindingError {
    Type(&'static str),
    Range(&'static str),
    Win32(Win32Error),
}

impl From<Win32Error> for Win32BindingError {
    fn from(err: Win32Error) -> Self {
        Self::Win32(err)
    }
}

impl std::fmt::Display for Win32BindingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (_, _, msg) = self.error_parts();
        f.write_str(&msg)
    }
}

impl Win32BindingError {
    fn error_parts(&self) -> (&'static str, Option<&'static str>, String) {
        match self {
            Self::Type(msg) => ("TypeError", None, (*msg).to_owned()),
            Self::Range(msg) => ("RangeError", None, (*msg).to_owned()),
            Self::Win32(err) => ("Error", Some(err.code_str()), err.to_string()),
        }
    }
}

fn spawn_blocking_win32<F, R>(
    state: &Rc<RefCell<OpState>>,
    work: F,
) -> Result<tokio::task::JoinHandle<R>, Win32BindingError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        return Ok(tokio::task::spawn_blocking(work));
    }
    let driver = state
        .borrow()
        .try_borrow::<Win32State>()
        .and_then(|s| s.driver.clone());
    if let Some(driver) = driver {
        return Ok(driver.spawn_blocking(work));
    }
    Err(Win32BindingError::Win32(Win32Error::System {
        code: 0,
        message: "async Win32 operation requires a Tokio runtime".to_owned(),
    }))
}

fn acquire_reg_key_slot(state: &mut OpState) -> Result<(), Win32BindingError> {
    let count = if let Some(c) = state.try_borrow::<RegKeyHandleCount>() {
        c.0
    } else {
        state.put(RegKeyHandleCount::default());
        0
    };
    if count >= MAX_REG_KEY_HANDLES {
        return Err(Win32BindingError::Range(
            "open RegistryKey handle count exceeds limit",
        ));
    }
    state.borrow_mut::<RegKeyHandleCount>().0 = count + 1;
    Ok(())
}

fn release_reg_key_slot(state: &mut OpState) {
    if let Some(c) = state.try_borrow_mut::<RegKeyHandleCount>() {
        c.0 = c.0.saturating_sub(1);
    }
}

/// RAII handle-slot reservation for async `openKey`/`createKey`.
///
/// Acquired before the `await`; released on drop unless `disarm()`ed
/// after the resource is inserted into the table (ownership then
/// transfers to the close/finalizer path). A dropped or cancelled
/// future therefore never leaks a slot (WIN32-08).
struct RegKeySlotGuard {
    state: Rc<RefCell<OpState>>,
    armed: bool,
}

impl RegKeySlotGuard {
    fn acquire(state: &Rc<RefCell<OpState>>) -> Result<Self, Win32BindingError> {
        acquire_reg_key_slot(&mut state.borrow_mut())?;
        Ok(Self {
            state: Rc::clone(state),
            armed: true,
        })
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RegKeySlotGuard {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut state) = self.state.try_borrow_mut()
        {
            release_reg_key_slot(&mut state);
        }
    }
}

/// RAII cleanup guard over a freshly inserted registry-key resource,
/// carried inside the [`Win32Payload`] and ONLY disarmed after V8
/// marshaling of the outcome returns `Ok(...)` (see `ToV8 for
/// Win32Outcome`). If marshaling fails, the JS side never receives
/// the resource id, so dropping the guard removes the resource from
/// the table (closing the native handle) and releases its slot —
/// the handle cannot leak into an exhausted slot count. On success
/// `disarm()` transfers ownership to the normal close path.
struct RegKeyCleanupGuard {
    state: Rc<RefCell<OpState>>,
    rid: ResourceId,
    armed: bool,
}

impl RegKeyCleanupGuard {
    fn new(state: Rc<RefCell<OpState>>, rid: ResourceId) -> Self {
        Self {
            state,
            rid,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RegKeyCleanupGuard {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut state) = self.state.try_borrow_mut()
        {
            if let Ok(res) = state.resource_table.take::<RegistryKeyResource>(self.rid)
                && let Ok(mut inner) = res.inner.lock()
            {
                let _ = inner.take();
            }
            release_reg_key_slot(&mut state);
        }
    }
}

fn null_obj<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let proto = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, proto.into(), &[], &[])
}

fn set_prop<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: v8::Local<'s, v8::Value>,
) -> Result<(), Win32BindingError> {
    // Key allocation and insertion failures are explicit errors,
    // never silently discarded (WIN32-15).
    let k = v8::String::new(scope, key).ok_or_else(|| {
        Win32BindingError::Win32(Win32Error::System {
            code: 0,
            message: "failed to allocate property key".to_owned(),
        })
    })?;
    if !obj
        .create_data_property(scope, k.into(), val)
        .unwrap_or(false)
    {
        return Err(Win32BindingError::Win32(Win32Error::System {
            code: 0,
            message: "failed to create data property".to_owned(),
        }));
    }
    Ok(())
}

fn set_str<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: &str,
) -> Result<(), Win32BindingError> {
    // Allocation failure must surface as an error, never a silently
    // missing property (WIN32-15).
    let v = v8::String::new(scope, val).ok_or_else(|| {
        Win32BindingError::Win32(Win32Error::System {
            code: 0,
            message: "failed to allocate string".to_owned(),
        })
    })?;
    set_prop(scope, obj, key, v.into())?;
    Ok(())
}

fn set_opt_str<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<&str>,
) -> Result<(), Win32BindingError> {
    match val {
        Some(s) => set_str(scope, obj, key, s),
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, key, null)?;
            Ok(())
        }
    }
}

fn set_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: bool,
) -> Result<(), Win32BindingError> {
    let v = v8::Boolean::new(scope, val).into();
    set_prop(scope, obj, key, v)
}

fn set_u64_num<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: u64,
) -> Result<(), Win32BindingError> {
    let v = v8::Number::new(scope, val as f64).into();
    set_prop(scope, obj, key, v)
}

fn set_opt_u64_num<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<u64>,
) -> Result<(), Win32BindingError> {
    match val {
        Some(n) => set_u64_num(scope, obj, key, n),
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, key, null)
        }
    }
}

fn freeze_val<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    if obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
        return Err(Win32BindingError::Win32(Win32Error::System {
            code: 0,
            message: "failed to freeze object".to_owned(),
        }));
    }
    Ok(obj.into())
}

/// Defines an own non-enumerable `then: undefined` so Promise
/// resolution never assimilates an inherited `Object.prototype.then`.
/// Call BEFORE freezing.
fn shield_then<'s>(scope: &v8::PinScope<'s, '_>, val: v8::Local<'s, v8::Value>) {
    let Ok(obj) = v8::Local::<v8::Object>::try_from(val) else {
        return;
    };
    if let Some(key) = v8::String::new(scope, "then") {
        obj.define_own_property(
            scope,
            key.into(),
            v8::undefined(scope).into(),
            v8::PropertyAttribute::DONT_ENUM,
        );
    }
}

fn freeze_str_array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    items: &[String],
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    let mut elems = Vec::with_capacity(items.len());
    for item in items {
        // Never substitute "" on allocation failure (WIN32-15).
        let s = v8::String::new(scope, item)
            .map(Into::into)
            .ok_or_else(|| {
                Win32BindingError::Win32(Win32Error::System {
                    code: 0,
                    message: "failed to allocate string array element".to_owned(),
                })
            })?;
        elems.push(s);
    }
    let arr = v8::Array::new_with_elements(scope, &elems);
    shield_then(scope, arr.into());
    if arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
        return Err(Win32BindingError::Win32(Win32Error::System {
            code: 0,
            message: "failed to freeze array".to_owned(),
        }));
    }
    Ok(arr.into())
}

fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    let len = bytes.len();
    let arr = if len == 0 {
        let buf = v8::ArrayBuffer::new(scope, 0);
        v8::Uint8Array::new(scope, buf, 0, 0)
    } else {
        let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
        let shared = store.make_shared();
        let buf = v8::ArrayBuffer::with_backing_store(scope, &shared);
        v8::Uint8Array::new(scope, buf, 0, len)
    };
    arr.map(|arr| {
        let val: v8::Local<'s, v8::Value> = arr.into();
        shield_then(scope, val);
        val
    })
    .ok_or(Win32BindingError::Win32(Win32Error::System {
        code: 0,
        message: "failed to allocate Uint8Array".to_owned(),
    }))
}

fn own_descriptor_bool(
    scope: &v8::PinScope<'_, '_>,
    desc: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, Win32BindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(Win32BindingError::Type("options must be a plain object"));
    };
    if !desc.has_own_property(scope, key.into()).unwrap_or(false) {
        return Ok(false);
    }
    let Some(val) = desc.get(scope, key.into()) else {
        return Err(Win32BindingError::Type("options must be a plain object"));
    };
    Ok(val.boolean_value(scope))
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    desc: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, Win32BindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(Win32BindingError::Type("options must be a plain object"));
    };
    if !desc.has_own_property(scope, key.into()).unwrap_or(false) {
        return Ok(None);
    }
    desc.get(scope, key.into())
        .map(Some)
        .ok_or(Win32BindingError::Type("options must be a plain object"))
}

fn parse_options_v8<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    allow_undefined: bool,
    type_msg: &'static str,
    allowed_keys: &[&str],
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), Win32BindingError>,
) -> Result<(), Win32BindingError> {
    if value.is_undefined() {
        return if allow_undefined {
            Ok(())
        } else {
            Err(Win32BindingError::Type(type_msg))
        };
    }
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(Win32BindingError::Type(type_msg));
    }
    // Reject exotic objects outright via the ONE shared plain-object
    // brand check (see `plain_object::is_plain_object_v8`).
    if !crate::plain_object::is_plain_object_v8(scope, value) {
        return Err(Win32BindingError::Type(type_msg));
    }
    let Ok(obj) = v8::Local::<v8::Object>::try_from(value) else {
        return Err(Win32BindingError::Type(type_msg));
    };
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = obj.get_own_property_names(scope, args) else {
        return Err(Win32BindingError::Type(type_msg));
    };
    if names.length() as usize > 256 {
        return Err(Win32BindingError::Win32(Win32Error::LimitExceeded(
            "options exceed maximum property count".to_owned(),
        )));
    }
    let mut cumulative_key_bytes: usize = 0;
    for i in 0..names.length() {
        let Some(name_val) = names.get_index(scope, i) else {
            return Err(Win32BindingError::Type(type_msg));
        };
        if name_val.is_symbol() {
            return Err(Win32BindingError::Type(
                "options must not contain symbol properties",
            ));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_val) else {
            return Err(Win32BindingError::Type(type_msg));
        };
        let Some(desc_val) = obj.get_own_property_descriptor(scope, name) else {
            return Err(Win32BindingError::Type(type_msg));
        };
        let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
            return Err(Win32BindingError::Type(type_msg));
        };
        if !own_descriptor_bool(scope, desc, "enumerable")? {
            return Err(Win32BindingError::Type(
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, desc, "get")?.is_some()
            || own_descriptor_field(scope, desc, "set")?.is_some()
        {
            return Err(Win32BindingError::Type(
                "options must not contain accessor properties",
            ));
        }
        let field_val = own_descriptor_field(scope, desc, "value")?
            .unwrap_or_else(|| v8::undefined(scope).into());
        // Pre-check the key's byte length against the cumulative
        // budget BEFORE copying it (matching `platform_os/mod.rs`
        // and Lite): `utf8_length` reads V8's cached length with
        // no allocation, and the lossy fallback conversion is
        // removed entirely so an over-budget key is never copied.
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_val) else {
            return Err(Win32BindingError::Type("options key must be a string"));
        };
        let utf8_len = key_str.utf8_length(scope);
        cumulative_key_bytes = cumulative_key_bytes.saturating_add(utf8_len);
        if cumulative_key_bytes > MAX_OPTIONS_KEY_BYTES {
            return Err(Win32BindingError::Win32(Win32Error::LimitExceeded(
                "options key exceeds maximum length".to_owned(),
            )));
        }
        let cap = utf8_len.checked_add(4).ok_or_else(|| {
            Win32BindingError::Win32(Win32Error::LimitExceeded(
                "options key length overflow".to_owned(),
            ))
        })?;
        let mut buf = vec![0u8; cap];
        let written = key_str.write_utf8_v2(scope, &mut buf, v8::WriteFlags::default(), None);
        buf.truncate(written);
        let key = std::str::from_utf8(&buf)
            .map_err(|_| {
                Win32BindingError::Type("options key contains an unpaired UTF-16 surrogate")
            })?
            .to_owned();
        if !allowed_keys.contains(&key.as_str()) {
            return Err(Win32BindingError::Type("unknown property in options"));
        }
        on_field(scope, &key, field_val)?;
    }
    // Post-validation serializer brand probe (see
    // `plain_object::is_plain_object_post_validate_v8`): only after
    // prototype/brand/allowlist/accessor checks passed.
    if !crate::plain_object::is_plain_object_post_validate_v8(scope, obj) {
        return Err(Win32BindingError::Type(type_msg));
    }
    Ok(())
}

fn read_str(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<String, Win32BindingError> {
    if !val.is_string() {
        return Err(Win32BindingError::Type(type_msg));
    }
    let s =
        v8::Local::<v8::String>::try_from(val).map_err(|_| Win32BindingError::Type(type_msg))?;
    let len = s.utf8_length(scope);
    if len > max_bytes {
        return Err(Win32BindingError::Win32(Win32Error::LimitExceeded(
            "string argument exceeds maximum byte limit".to_owned(),
        )));
    }
    let cap = len
        .checked_add(4)
        .ok_or(Win32BindingError::Range("string length overflow"))?;
    // The conversion buffer is `Zeroizing` from the start, so a
    // rejected (unpaired-surrogate) input is scrubbed on the error
    // drop instead of leaking (potentially secret) bytes in a plain
    // `Vec` — credential strings pass through this reader.
    let mut buf = Zeroizing::new(Vec::new());
    buf.try_reserve_exact(cap)
        .map_err(|_| Win32BindingError::Range("string buffer allocation failed"))?;
    buf.resize(cap, 0);
    let written = s.write_utf8_v2(scope, &mut buf, v8::WriteFlags::default(), None);
    buf.truncate(written);
    std::str::from_utf8(&buf)
        .map(|text| text.to_owned())
        .map_err(|_| {
            Win32BindingError::Win32(Win32Error::InvalidArgument(
                "string contains an unpaired UTF-16 surrogate".to_owned(),
            ))
        })
}

/// Reads a credential secret string directly into a `Zeroizing` byte
/// buffer (exact UTF-8 length checked via `utf8_length()` BEFORE any
/// copy), used by `SecretBytesArg` so no plain `String` intermediate
/// ever holds secret bytes and rejected buffers are scrubbed.
fn read_secret_str_bytes(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<Zeroizing<Vec<u8>>, Win32BindingError> {
    if !val.is_string() {
        return Err(Win32BindingError::Type(type_msg));
    }
    let s =
        v8::Local::<v8::String>::try_from(val).map_err(|_| Win32BindingError::Type(type_msg))?;
    let len = s.utf8_length(scope);
    if len > max_bytes {
        return Err(Win32BindingError::Win32(Win32Error::LimitExceeded(
            "string argument exceeds maximum byte limit".to_owned(),
        )));
    }
    let cap = len
        .checked_add(4)
        .ok_or(Win32BindingError::Range("string length overflow"))?;
    let mut buf = Zeroizing::new(Vec::new());
    buf.try_reserve_exact(cap)
        .map_err(|_| Win32BindingError::Range("string buffer allocation failed"))?;
    buf.resize(cap, 0);
    let written = s.write_utf8_v2(scope, &mut buf, v8::WriteFlags::default(), None);
    buf.truncate(written);
    std::str::from_utf8(&buf).map_err(|_| {
        Win32BindingError::Win32(Win32Error::InvalidArgument(
            "string contains an unpaired UTF-16 surrogate".to_owned(),
        ))
    })?;
    Ok(buf)
}

fn read_opt_str(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<Option<String>, Win32BindingError> {
    if val.is_undefined() || val.is_null() {
        Ok(None)
    } else {
        read_str(scope, val, type_msg, max_bytes).map(Some)
    }
}

fn read_bool(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<bool, Win32BindingError> {
    if !val.is_boolean() {
        return Err(Win32BindingError::Type(type_msg));
    }
    Ok(val.boolean_value(scope))
}

fn read_int_range(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    min: i64,
    max: i64,
    type_msg: &'static str,
    range_msg: &'static str,
) -> Result<i64, Win32BindingError> {
    if !val.is_number() {
        return Err(Win32BindingError::Type(type_msg));
    }
    let Some(num) = val.number_value(scope) else {
        return Err(Win32BindingError::Type(type_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || num.abs() > MAX_SAFE_INTEGER_F64 {
        return Err(Win32BindingError::Range(range_msg));
    }
    let int_val = num as i64;
    if int_val < min || int_val > max {
        return Err(Win32BindingError::Range(range_msg));
    }
    Ok(int_val)
}

fn read_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<Vec<u8>, Win32BindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(val) else {
        return Err(Win32BindingError::Type(type_msg));
    };
    let Some(buf) = view.buffer(scope) else {
        return Err(Win32BindingError::Type("Uint8Array buffer is detached"));
    };
    if buf.was_detached() {
        return Err(Win32BindingError::Type("Uint8Array buffer is detached"));
    }
    let store = buf.get_backing_store();
    if store.is_shared() {
        return Err(Win32BindingError::Type(
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    if store.is_resizable_by_user_javascript() {
        return Err(Win32BindingError::Type(
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    let len = view.byte_length();
    if len > max_bytes {
        return Err(Win32BindingError::Win32(Win32Error::LimitExceeded(
            "byte buffer exceeds maximum allowed size".to_owned(),
        )));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| Win32BindingError::Range("failed to allocate byte buffer"))?;
    bytes.resize(len, 0);
    if len > 0 && view.copy_contents(&mut bytes) != len {
        return Err(Win32BindingError::Type(
            "Uint8Array buffer is detached or out of bounds",
        ));
    }
    Ok(bytes)
}

fn read_string_array(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_items: usize,
) -> Result<Vec<String>, Win32BindingError> {
    if !val.is_array() || val.is_proxy() {
        return Err(Win32BindingError::Type(type_msg));
    }
    let Ok(arr) = v8::Local::<v8::Array>::try_from(val) else {
        return Err(Win32BindingError::Type(type_msg));
    };
    let len = arr.length() as usize;
    if len > max_items {
        return Err(Win32BindingError::Win32(Win32Error::LimitExceeded(
            "string array exceeds maximum entry limit".to_owned(),
        )));
    }
    let mut out = Vec::with_capacity(len);
    let mut total_arg_bytes: usize = 0;
    for idx in 0..arr.length() {
        let Some(key) = v8::Integer::new_from_unsigned(scope, idx).to_string(scope) else {
            return Err(Win32BindingError::Type(type_msg));
        };
        let key_name: v8::Local<'_, v8::Name> = key.into();
        if !arr.has_own_property(scope, key_name).unwrap_or(false) {
            return Err(Win32BindingError::Type(type_msg));
        }
        let Some(desc_val) = arr.get_own_property_descriptor(scope, key_name) else {
            return Err(Win32BindingError::Type(type_msg));
        };
        let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
            return Err(Win32BindingError::Type(type_msg));
        };
        if own_descriptor_field(scope, desc, "get")?.is_some()
            || own_descriptor_field(scope, desc, "set")?.is_some()
        {
            return Err(Win32BindingError::Type(
                "array must not contain accessor properties",
            ));
        }
        let elem = own_descriptor_field(scope, desc, "value")?
            .unwrap_or_else(|| v8::undefined(scope).into());
        // Charge the element's UTF-16 byte cost against the combined
        // service-argument budget BEFORE copying it out of JS, so
        // repeated references to one large JS string cannot allocate
        // hundreds of MiB of Rust Strings.
        if elem.is_string()
            && let Ok(elem_str) = v8::Local::<v8::String>::try_from(elem)
        {
            let cost = elem_str
                .length()
                .checked_add(1)
                .and_then(|units| units.checked_mul(2))
                .ok_or_else(|| {
                    Win32BindingError::Win32(Win32Error::LimitExceeded(
                        "service arguments exceed maximum total size".to_owned(),
                    ))
                })?;
            total_arg_bytes = total_arg_bytes.checked_add(cost).ok_or_else(|| {
                Win32BindingError::Win32(Win32Error::LimitExceeded(
                    "service arguments exceed maximum total size".to_owned(),
                ))
            })?;
            if total_arg_bytes > MAX_SERVICE_ARGS_TOTAL_BYTES {
                return Err(Win32BindingError::Win32(Win32Error::LimitExceeded(
                    "service arguments exceed maximum total size".to_owned(),
                )));
            }
        }
        out.push(read_str(scope, elem, type_msg, MAX_STRING_ARG_BYTES)?);
    }
    Ok(out)
}

/// Reads a `REG_MULTI_SZ` string array, charging each element's
/// UTF-16 byte cost `(utf16_len + 1) * 2` (plus the final double-NUL
/// terminator) against `MAX_REG_VALUE_BYTES` BEFORE copying that
/// element into a Rust `String`. The cumulative byte cap therefore
/// bounds total copied memory even though the JS array itself is
/// unbounded — an over-budget array is rejected with
/// `LimitExceeded` without ever copying the whole array first.
fn read_multi_sz_array(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<Vec<String>, Win32BindingError> {
    if !val.is_array() || val.is_proxy() {
        return Err(Win32BindingError::Type(type_msg));
    }
    let Ok(arr) = v8::Local::<v8::Array>::try_from(val) else {
        return Err(Win32BindingError::Type(type_msg));
    };
    let len = arr.length() as usize;
    if len > MAX_MULTI_SZ_ENTRIES {
        return Err(Win32BindingError::Win32(Win32Error::LimitExceeded(
            "string array exceeds maximum entry limit".to_owned(),
        )));
    }
    let mut total: usize = 2;
    let mut out = Vec::with_capacity(len);
    for idx in 0..arr.length() {
        let Some(key) = v8::Integer::new_from_unsigned(scope, idx).to_string(scope) else {
            return Err(Win32BindingError::Type(type_msg));
        };
        let key_name: v8::Local<'_, v8::Name> = key.into();
        if !arr.has_own_property(scope, key_name).unwrap_or(false) {
            return Err(Win32BindingError::Type(type_msg));
        }
        let Some(desc_val) = arr.get_own_property_descriptor(scope, key_name) else {
            return Err(Win32BindingError::Type(type_msg));
        };
        let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
            return Err(Win32BindingError::Type(type_msg));
        };
        if own_descriptor_field(scope, desc, "get")?.is_some()
            || own_descriptor_field(scope, desc, "set")?.is_some()
        {
            return Err(Win32BindingError::Type(
                "array must not contain accessor properties",
            ));
        }
        let elem = own_descriptor_field(scope, desc, "value")?
            .unwrap_or_else(|| v8::undefined(scope).into());
        // Pre-copy byte-budget check from the JS string's UTF-16
        // length: reject as soon as the cumulative encoded size
        // would exceed the cap, BEFORE allocating/copying this
        // element. `length()` is the UTF-16 code-unit count.
        if !elem.is_string() {
            return Err(Win32BindingError::Type(type_msg));
        }
        let elem_str = v8::Local::<v8::String>::try_from(elem)
            .map_err(|_| Win32BindingError::Type(type_msg))?;
        let cost = elem_str
            .length()
            .checked_add(1)
            .and_then(|units| units.checked_mul(2))
            .ok_or_else(|| {
                Win32BindingError::Win32(Win32Error::LimitExceeded(
                    "registry value exceeds 16 MiB".to_owned(),
                ))
            })?;
        total = total.checked_add(cost).ok_or_else(|| {
            Win32BindingError::Win32(Win32Error::LimitExceeded(
                "registry value exceeds 16 MiB".to_owned(),
            ))
        })?;
        if total > registry::MAX_REG_VALUE_BYTES {
            return Err(Win32BindingError::Win32(Win32Error::LimitExceeded(
                "registry value exceeds 16 MiB".to_owned(),
            )));
        }
        out.push(read_str(scope, elem, type_msg, MAX_STRING_ARG_BYTES)?);
    }
    Ok(out)
}

// ---------- Input Decoders (FromV8) ----------

struct Win32Input<T>(Result<T, Win32BindingError>);

impl<T> Win32Input<T> {
    fn into_result(self) -> Result<T, Win32BindingError> {
        self.0
    }
}

trait ParseV8Input: Sized {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError>;
}

impl<'a, T: ParseV8Input> FromV8<'a> for Win32Input<T> {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(T::parse_v8(scope, value)))
    }
}

struct StrArg(String);
impl ParseV8Input for StrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        read_str(
            scope,
            val,
            "argument must be a string",
            MAX_STRING_ARG_BYTES,
        )
        .map(Self)
    }
}

struct OptStrArg(Option<String>);
impl ParseV8Input for OptStrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        read_opt_str(
            scope,
            val,
            "argument must be a string",
            MAX_STRING_ARG_BYTES,
        )
        .map(Self)
    }
}

struct BoolArg(bool);
impl ParseV8Input for BoolArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        read_bool(scope, val, "argument must be a boolean").map(Self)
    }
}

struct CredQueryArg(CredQuery);
impl ParseV8Input for CredQueryArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut q = CredQuery::default();
        parse_options_v8(
            scope,
            val,
            false,
            "target must be a plain object",
            &["targetName", "service", "account"],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "targetName" => {
                        q.target_name = Some(read_str(
                            scope,
                            v,
                            "targetName must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "service" => {
                        q.service = Some(read_str(
                            scope,
                            v,
                            "service must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "account" => {
                        q.account = Some(read_str(
                            scope,
                            v,
                            "account must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    _ => return Err(Win32BindingError::Type("unknown property in target")),
                }
                Ok(())
            },
        )?;
        Ok(Self(q))
    }
}

struct SaveSecretOptsArg(SaveSecretOptions);
impl ParseV8Input for SaveSecretOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut opts = SaveSecretOptions::default();
        parse_options_v8(
            scope,
            val,
            false,
            "options must be a plain object",
            &[
                "targetName",
                "service",
                "account",
                "userName",
                "comment",
                "persistence",
            ],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "targetName" => {
                        opts.target_name = Some(read_str(
                            scope,
                            v,
                            "targetName must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "service" => {
                        opts.service = Some(read_str(
                            scope,
                            v,
                            "service must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "account" => {
                        opts.account = Some(read_str(
                            scope,
                            v,
                            "account must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "userName" => {
                        opts.user_name = Some(read_str(
                            scope,
                            v,
                            "userName must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "comment" => {
                        opts.comment = Some(read_str(
                            scope,
                            v,
                            "comment must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?);
                    }
                    "persistence" => {
                        let s = read_str(scope, v, "persistence must be a string", 64)?;
                        opts.persistence = match s.as_str() {
                            "session" => Persistence::Session,
                            "local-machine" => Persistence::LocalMachine,
                            "enterprise" => Persistence::Enterprise,
                            other => {
                                let unknown = other
                                    .strip_prefix("unknown(")
                                    .and_then(|rest| rest.strip_suffix(")"))
                                    .and_then(|digits| digits.parse::<u32>().ok())
                                    .map(Persistence::Unknown);
                                match unknown {
                                    Some(p) => p,
                                    None => {
                                        return Err(Win32BindingError::Win32(
                                            Win32Error::InvalidArgument(
                                                "persistence must be 'session', 'local-machine', 'enterprise', or 'unknown(<u32>)'"
                                                    .to_owned(),
                                            ),
                                        ));
                                    }
                                }
                            }
                        };
                    }
                    _ => return Err(Win32BindingError::Type("unknown property in options")),
                }
                Ok(())
            },
        )?;
        Ok(Self(opts))
    }
}

struct SecretBytesArg(Zeroizing<Vec<u8>>);
impl ParseV8Input for SecretBytesArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        // Exact limit checked by the readers BEFORE copying bytes
        // out of the JS value; the copy is wrapped in `Zeroizing`
        // immediately.
        let bytes: Zeroizing<Vec<u8>> = if val.is_string() {
            read_secret_str_bytes(
                scope,
                val,
                "secret must be a string or Uint8Array",
                MAX_CREDENTIAL_BLOB_BYTES,
            )?
        } else {
            Zeroizing::new(read_uint8_array(
                scope,
                val,
                "secret must be a string or Uint8Array",
                MAX_CREDENTIAL_BLOB_BYTES,
            )?)
        };
        Ok(Self(bytes))
    }
}

struct RootKeyArg(RootKey);
impl ParseV8Input for RootKeyArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let s = read_str(scope, val, "root must be a string", 64)?;
        RootKey::parse(&s).map(Self).map_err(Into::into)
    }
}

fn parse_wow64_view(
    scope: &v8::PinScope<'_, '_>,
    v: v8::Local<'_, v8::Value>,
) -> Result<Wow64View, Win32BindingError> {
    let s = read_str(scope, v, "options.view must be a string", 32)?;
    match s.as_str() {
        "default" => Ok(Wow64View::Default),
        "64" => Ok(Wow64View::View64),
        "32" => Ok(Wow64View::View32),
        _ => Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
            "options.view must be 'default', '64', or '32'".to_owned(),
        ))),
    }
}

struct RegViewArg(Wow64View);
impl ParseV8Input for RegViewArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut view = Wow64View::Default;
        parse_options_v8(
            scope,
            val,
            true,
            "options must be a plain object",
            &["view"],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "view" => view = parse_wow64_view(scope, v)?,
                    _ => return Err(Win32BindingError::Type("unknown property in options")),
                }
                Ok(())
            },
        )?;
        Ok(Self(view))
    }
}

struct OpenKeyOptsArg {
    rights: Rights,
    view: Wow64View,
}

/// `createKey` options: identical shape to [`OpenKeyOptsArg`] but the
/// default rights are `Write` (create-for-write is the only sensible
/// intent; a read-only handle cannot `setValue` or create subkeys).
struct CreateKeyOptsArg {
    rights: Rights,
    view: Wow64View,
}

fn parse_open_key_opts(
    scope: &mut v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    default_rights: Rights,
) -> Result<(Rights, Wow64View), Win32BindingError> {
    {
        let mut rights = default_rights;
        let mut view = Wow64View::Default;
        parse_options_v8(
            scope,
            val,
            true,
            "options must be a plain object",
            &["view", "rights"],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "view" => view = parse_wow64_view(scope, v)?,
                    "rights" => {
                        if v.is_string() {
                            let s = read_str(scope, v, "rights must be a string or integer", 32)?;
                            rights = match s.as_str() {
                                "read" => Rights::Read,
                                "write" => Rights::Write,
                                "all-access" => Rights::AllAccess,
                                _ => {
                                    return Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
                                    "rights must be 'read', 'write', 'all-access', or u32 mask"
                                        .to_owned(),
                                )));
                                }
                            };
                        } else if v.is_number() {
                            let raw = read_int_range(
                                scope,
                                v,
                                0,
                                i64::from(u32::MAX),
                                "rights must be a string or integer",
                                "rights mask must be an unsigned 32-bit integer",
                            )?;
                            rights = Rights::Raw(raw as u32);
                        } else {
                            return Err(Win32BindingError::Type(
                                "rights must be a string or integer",
                            ));
                        }
                    }
                    _ => return Err(Win32BindingError::Type("unknown property in options")),
                }
                Ok(())
            },
        )?;
        Ok((rights, view))
    }
}

impl ParseV8Input for OpenKeyOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let (rights, view) = parse_open_key_opts(scope, val, Rights::Read)?;
        Ok(Self { rights, view })
    }
}

impl ParseV8Input for CreateKeyOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let (rights, view) = parse_open_key_opts(scope, val, Rights::Write)?;
        Ok(Self { rights, view })
    }
}

struct RegValueArg(RegValue);
impl ParseV8Input for RegValueArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut kind: Option<String> = None;
        let mut payload: Option<v8::Local<'_, v8::Value>> = None;
        let mut raw_type: Option<u32> = None;
        parse_options_v8(
            scope,
            val,
            false,
            "value must be a plain object",
            &["type", "value", "rawType"],
            |scope, k, v| {
                match k {
                    "type" => {
                        kind = Some(read_str(scope, v, "value.type must be a string", 32)?);
                    }
                    "value" => payload = Some(v),
                    "rawType" => {
                        let n = read_int_range(
                            scope,
                            v,
                            0,
                            i64::from(u32::MAX),
                            "RegValue.rawType must be a number",
                            "rawType must be an unsigned 32-bit integer",
                        )?;
                        raw_type = Some(n as u32);
                    }
                    _ => return Err(Win32BindingError::Type("unknown property in RegValue")),
                }
                Ok(())
            },
        )?;
        let kind = kind.ok_or(Win32BindingError::Type("RegValue.type is required"))?;
        let payload = payload.ok_or(Win32BindingError::Type("RegValue.value is required"))?;
        let reg_val = match kind.as_str() {
            "sz" => RegValue::Sz(read_str(
                scope,
                payload,
                "RegValue.value must be a string",
                MAX_STRING_ARG_BYTES,
            )?),
            "expand-sz" => RegValue::ExpandSz(read_str(
                scope,
                payload,
                "RegValue.value must be a string",
                MAX_STRING_ARG_BYTES,
            )?),
            "multi-sz" => {
                // Pre-copy cumulative UTF-16 byte cap: each element's
                // cost is charged from its JS UTF-16 length before
                // that element is copied (see `read_multi_sz_array`).
                let items = read_multi_sz_array(
                    scope,
                    payload,
                    "RegValue.value must be an array of strings",
                )?;
                RegValue::MultiSz(items)
            }
            "binary" => RegValue::Binary(read_uint8_array(
                scope,
                payload,
                "RegValue.value must be a Uint8Array",
                registry::MAX_REG_VALUE_BYTES,
            )?),
            "dword" => {
                let n = read_int_range(
                    scope,
                    payload,
                    0,
                    i64::from(u32::MAX),
                    "RegValue.value for dword must be a number",
                    "dword value must be between 0 and 4294967295",
                )?;
                RegValue::Dword(n as u32)
            }
            "qword" => {
                if !payload.is_big_int() {
                    return Err(Win32BindingError::Type(
                        "RegValue.value for qword must be a bigint",
                    ));
                }
                let bi = v8::Local::<v8::BigInt>::try_from(payload).map_err(|_| {
                    Win32BindingError::Type("RegValue.value for qword must be a bigint")
                })?;
                let (v, lossless) = bi.u64_value();
                if !lossless {
                    return Err(Win32BindingError::Range(
                        "qword value must be between 0n and 18446744073709551615n",
                    ));
                }
                RegValue::Qword(v)
            }
            "raw" => {
                let raw_type = raw_type.ok_or(Win32BindingError::Type(
                    "RegValue.rawType is required for type 'raw'",
                ))?;
                RegValue::Raw {
                    raw_type,
                    bytes: read_uint8_array(
                        scope,
                        payload,
                        "RegValue.value must be a Uint8Array",
                        registry::MAX_REG_VALUE_BYTES,
                    )?,
                }
            }
            _ => {
                return Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
                    "RegValue.type must be 'sz', 'expand-sz', 'multi-sz', 'binary', 'dword', 'qword', or 'raw'"
                        .to_owned(),
                )));
            }
        };
        Ok(Self(reg_val))
    }
}

struct EnvScopeArg(EnvScope);
impl ParseV8Input for EnvScopeArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let s = read_str(scope, val, "scope must be a string", 32)?;
        match s.as_str() {
            "user" => Ok(Self(EnvScope::User)),
            "machine" => Ok(Self(EnvScope::Machine)),
            _ => Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
                "scope must be 'user' or 'machine'".to_owned(),
            ))),
        }
    }
}

struct BroadcastTimeoutArg(u32);
impl ParseV8Input for BroadcastTimeoutArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        if val.is_undefined() {
            return Ok(Self(env::DEFAULT_BROADCAST_TIMEOUT_MS));
        }
        let n = read_int_range(
            scope,
            val,
            0,
            i64::from(u32::MAX),
            "timeoutMs must be a number",
            "timeoutMs must be a non-negative 32-bit integer",
        )?;
        Ok(Self(n as u32))
    }
}

struct CreateUserOptsArg(CreateUserOptions);
impl ParseV8Input for CreateUserOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut name: Option<String> = None;
        let mut password: Option<Zeroizing<String>> = None;
        let mut full_name: Option<String> = None;
        let mut comment: Option<String> = None;
        let mut home_dir: Option<String> = None;
        let mut disabled = false;
        let mut dont_expire_password = false;

        parse_options_v8(
            scope,
            val,
            false,
            "options must be a plain object",
            &[
                "name",
                "password",
                "fullName",
                "comment",
                "homeDir",
                "disabled",
                "dontExpirePassword",
            ],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "name" => {
                        name = Some(read_str(
                            scope,
                            v,
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "password" => {
                        password = Some(Zeroizing::new(read_str(
                            scope,
                            v,
                            "password must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?));
                    }
                    "fullName" => {
                        full_name = Some(read_str(
                            scope,
                            v,
                            "fullName must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "comment" => {
                        comment = Some(read_str(
                            scope,
                            v,
                            "comment must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "homeDir" => {
                        home_dir = Some(read_str(
                            scope,
                            v,
                            "homeDir must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "disabled" => disabled = read_bool(scope, v, "disabled must be a boolean")?,
                    "dontExpirePassword" => {
                        dont_expire_password =
                            read_bool(scope, v, "dontExpirePassword must be a boolean")?;
                    }
                    _ => return Err(Win32BindingError::Type("unknown property in options")),
                }
                Ok(())
            },
        )?;

        Ok(Self(CreateUserOptions {
            name: name.ok_or(Win32BindingError::Type("options.name is required"))?,
            password: password.ok_or(Win32BindingError::Type("options.password is required"))?,
            full_name,
            comment,
            home_dir,
            disabled,
            dont_expire_password,
        }))
    }
}

struct UpdateUserOptsArg(UpdateUserOptions);
impl ParseV8Input for UpdateUserOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut opts = UpdateUserOptions::default();
        parse_options_v8(
            scope,
            val,
            false,
            "options must be a plain object",
            &["password", "comment", "homeDir", "disabled"],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "password" => {
                        opts.password = Some(Zeroizing::new(read_str(
                            scope,
                            v,
                            "password must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?));
                    }
                    "comment" => {
                        opts.comment = Some(read_str(
                            scope,
                            v,
                            "comment must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "homeDir" => {
                        opts.home_dir = Some(read_str(
                            scope,
                            v,
                            "homeDir must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "disabled" => {
                        opts.disabled = Some(read_bool(scope, v, "disabled must be a boolean")?)
                    }
                    _ => return Err(Win32BindingError::Type("unknown property in options")),
                }
                Ok(())
            },
        )?;
        Ok(Self(opts))
    }
}

struct CreateShortcutOptsArg(CreateShortcutOptions);
impl ParseV8Input for CreateShortcutOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut lnk_path: Option<PathBuf> = None;
        let mut target: Option<String> = None;
        let mut arguments: Option<String> = None;
        let mut working_dir: Option<String> = None;
        let mut description: Option<String> = None;
        let mut icon_location: Option<String> = None;
        let mut icon_index: i32 = 0;
        let mut hotkey: u16 = 0;
        let mut show_cmd = ShortcutShowCmd::Normal;

        parse_options_v8(
            scope,
            val,
            false,
            "options must be a plain object",
            &[
                "lnkPath",
                "target",
                "arguments",
                "workingDir",
                "description",
                "iconLocation",
                "iconIndex",
                "hotkey",
                "showCmd",
            ],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "lnkPath" => {
                        lnk_path = Some(PathBuf::from(read_str(
                            scope,
                            v,
                            "lnkPath must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?))
                    }
                    "target" => {
                        target = Some(read_str(
                            scope,
                            v,
                            "target must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "arguments" => {
                        arguments = Some(read_str(
                            scope,
                            v,
                            "arguments must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "workingDir" => {
                        working_dir = Some(read_str(
                            scope,
                            v,
                            "workingDir must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "description" => {
                        description = Some(read_str(
                            scope,
                            v,
                            "description must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "iconLocation" => {
                        icon_location = Some(read_str(
                            scope,
                            v,
                            "iconLocation must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "iconIndex" => {
                        let n = read_int_range(
                            scope,
                            v,
                            i64::from(i32::MIN),
                            i64::from(i32::MAX),
                            "iconIndex must be a number",
                            "iconIndex out of i32 range",
                        )?;
                        icon_index = n as i32;
                    }
                    "hotkey" => {
                        let n = read_int_range(
                            scope,
                            v,
                            0,
                            i64::from(u16::MAX),
                            "hotkey must be a number",
                            "hotkey must be between 0 and 65535",
                        )?;
                        hotkey = n as u16;
                    }
                    "showCmd" => {
                        let s = read_str(scope, v, "showCmd must be a string", 32)?;
                        show_cmd = match s.as_str() {
                            "normal" => ShortcutShowCmd::Normal,
                            "maximized" => ShortcutShowCmd::Maximized,
                            "minimized" => ShortcutShowCmd::Minimized,
                            "minimized-active" => ShortcutShowCmd::MinimizedActive,
                            _ => {
                                return Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
                                    "showCmd must be 'normal', 'maximized', 'minimized', or 'minimized-active'"
                                        .to_owned(),
                                )));
                            }
                        };
                    }
                    _ => return Err(Win32BindingError::Type("unknown property in options")),
                }
                Ok(())
            },
        )?;

        Ok(Self(CreateShortcutOptions {
            lnk_path: lnk_path.ok_or(Win32BindingError::Type("options.lnkPath is required"))?,
            target: target.ok_or(Win32BindingError::Type("options.target is required"))?,
            arguments,
            working_dir,
            description,
            icon_location,
            icon_index,
            hotkey,
            show_cmd,
        }))
    }
}

fn parse_service_start_type(
    scope: &v8::PinScope<'_, '_>,
    v: v8::Local<'_, v8::Value>,
) -> Result<ServiceStartType, Win32BindingError> {
    let s = read_str(scope, v, "startType must be a string", 32)?;
    match s.as_str() {
        "boot" => Ok(ServiceStartType::Boot),
        "system" => Ok(ServiceStartType::System),
        "auto" => Ok(ServiceStartType::Auto),
        "demand" => Ok(ServiceStartType::Demand),
        "disabled" => Ok(ServiceStartType::Disabled),
        _ => Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
            "startType must be 'boot', 'system', 'auto', 'demand', or 'disabled'".to_owned(),
        ))),
    }
}

struct ServiceStartTypeArg(ServiceStartType);
impl ParseV8Input for ServiceStartTypeArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        parse_service_start_type(scope, val).map(Self)
    }
}

struct ServiceStateArg(ServiceState);
impl ParseV8Input for ServiceStateArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let s = read_str(scope, val, "targetState must be a string", 32)?;
        let st = match s.as_str() {
            "stopped" => ServiceState::Stopped,
            "start-pending" => ServiceState::StartPending,
            "stop-pending" => ServiceState::StopPending,
            "running" => ServiceState::Running,
            "continue-pending" => ServiceState::ContinuePending,
            "pause-pending" => ServiceState::PausePending,
            "paused" => ServiceState::Paused,
            _ => {
                return Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
                    "invalid service targetState".to_owned(),
                )));
            }
        };
        Ok(Self(st))
    }
}

struct OptServiceArgsArg(Vec<String>);
impl ParseV8Input for OptServiceArgsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        if val.is_undefined() {
            return Ok(Self(Vec::new()));
        }
        read_string_array(
            scope,
            val,
            "args must be an array of strings",
            MAX_SERVICE_ARGS,
        )
        .map(Self)
    }
}

struct ServiceTimeoutArg(u32);
impl ParseV8Input for ServiceTimeoutArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        if val.is_undefined() {
            return Ok(Self(30_000));
        }
        let n = read_int_range(
            scope,
            val,
            0,
            i64::from(MAX_WAIT_TIMEOUT_MS),
            "timeoutMs must be a number",
            "timeoutMs must be between 0 and 300000",
        )?;
        Ok(Self(n as u32))
    }
}

struct CreateServiceOptsArg(CreateServiceOptions);
impl ParseV8Input for CreateServiceOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut name: Option<String> = None;
        let mut display_name: Option<String> = None;
        let mut binary_path: Option<String> = None;
        let mut start_type = ServiceStartType::Demand;
        let mut account: Option<String> = None;
        let mut password: Option<Zeroizing<String>> = None;

        parse_options_v8(
            scope,
            val,
            false,
            "options must be a plain object",
            &[
                "name",
                "displayName",
                "binaryPath",
                "startType",
                "account",
                "password",
            ],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "name" => {
                        name = Some(read_str(
                            scope,
                            v,
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "displayName" => {
                        display_name = Some(read_str(
                            scope,
                            v,
                            "displayName must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "binaryPath" => {
                        binary_path = Some(read_str(
                            scope,
                            v,
                            "binaryPath must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "startType" => start_type = parse_service_start_type(scope, v)?,
                    "account" => {
                        account = Some(read_str(
                            scope,
                            v,
                            "account must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "password" => {
                        password = Some(Zeroizing::new(read_str(
                            scope,
                            v,
                            "password must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?));
                    }
                    _ => return Err(Win32BindingError::Type("unknown property in options")),
                }
                Ok(())
            },
        )?;

        Ok(Self(CreateServiceOptions {
            name: name.ok_or(Win32BindingError::Type("options.name is required"))?,
            display_name,
            binary_path: binary_path
                .ok_or(Win32BindingError::Type("options.binaryPath is required"))?,
            start_type,
            account,
            password,
        }))
    }
}

fn parse_task_trigger(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
) -> Result<TaskTrigger, Win32BindingError> {
    let mut kind: Option<String> = None;
    let mut start_boundary: Option<String> = None;
    let mut interval_days: Option<u32> = None;
    let mut weeks_interval: Option<u32> = None;
    let mut user_id: Option<String> = None;

    parse_options_v8(
        scope,
        val,
        false,
        "trigger must be a plain object",
        &[
            "kind",
            "startBoundary",
            "intervalDays",
            "weeksInterval",
            "userId",
        ],
        |scope, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "kind" => kind = Some(read_str(scope, v, "trigger.kind must be a string", 32)?),
                "startBoundary" => {
                    start_boundary = Some(read_str(
                        scope,
                        v,
                        "trigger.startBoundary must be a string",
                        128,
                    )?);
                }
                "intervalDays" => {
                    let n = read_int_range(
                        scope,
                        v,
                        1,
                        i64::from(u32::MAX),
                        "trigger.intervalDays must be a number",
                        "trigger.intervalDays must be >= 1",
                    )?;
                    interval_days = Some(n as u32);
                }
                "weeksInterval" => {
                    let n = read_int_range(
                        scope,
                        v,
                        1,
                        i64::from(u32::MAX),
                        "trigger.weeksInterval must be a number",
                        "trigger.weeksInterval must be >= 1",
                    )?;
                    weeks_interval = Some(n as u32);
                }
                "userId" => {
                    user_id = Some(read_str(
                        scope,
                        v,
                        "trigger.userId must be a string",
                        MAX_STRING_ARG_BYTES,
                    )?)
                }
                _ => return Err(Win32BindingError::Type("unknown property in trigger")),
            }
            Ok(())
        },
    )?;

    match kind.as_deref() {
        Some("once") => Ok(TaskTrigger::Once {
            start_boundary: start_boundary
                .ok_or(Win32BindingError::Type("trigger.startBoundary is required"))?,
        }),
        Some("daily") => Ok(TaskTrigger::Daily {
            start_boundary: start_boundary
                .ok_or(Win32BindingError::Type("trigger.startBoundary is required"))?,
            interval_days: interval_days.unwrap_or(1),
        }),
        Some("weekly") => Ok(TaskTrigger::Weekly {
            start_boundary: start_boundary
                .ok_or(Win32BindingError::Type("trigger.startBoundary is required"))?,
            weeks_interval: weeks_interval.unwrap_or(1),
        }),
        Some("at-logon") => Ok(TaskTrigger::AtLogon { user_id }),
        Some("at-startup") => Ok(TaskTrigger::AtStartup),
        _ => Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
            "trigger.kind must be 'once', 'daily', 'weekly', 'at-logon', or 'at-startup'"
                .to_owned(),
        ))),
    }
}

struct RegisterTaskOptsArg(RegisterTaskOptions);
impl ParseV8Input for RegisterTaskOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut name: Option<String> = None;
        let mut command: Option<String> = None;
        let mut arguments: Option<String> = None;
        let mut working_dir: Option<String> = None;
        let mut description: Option<String> = None;
        let mut author: Option<String> = None;
        let mut user_id: Option<String> = None;
        let mut run_level_highest = false;
        let mut enabled = true;
        let mut trigger: Option<TaskTrigger> = None;

        parse_options_v8(
            scope,
            val,
            false,
            "options must be a plain object",
            &[
                "name",
                "command",
                "arguments",
                "workingDir",
                "description",
                "author",
                "userId",
                "runLevelHighest",
                "enabled",
                "trigger",
            ],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "name" => {
                        name = Some(read_str(
                            scope,
                            v,
                            "name must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "command" => {
                        command = Some(read_str(
                            scope,
                            v,
                            "command must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "arguments" => {
                        arguments = Some(read_str(
                            scope,
                            v,
                            "arguments must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "workingDir" => {
                        working_dir = Some(read_str(
                            scope,
                            v,
                            "workingDir must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "description" => {
                        description = Some(read_str(
                            scope,
                            v,
                            "description must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "author" => {
                        author = Some(read_str(
                            scope,
                            v,
                            "author must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "userId" => {
                        user_id = Some(read_str(
                            scope,
                            v,
                            "userId must be a string",
                            MAX_STRING_ARG_BYTES,
                        )?)
                    }
                    "runLevelHighest" => {
                        run_level_highest =
                            read_bool(scope, v, "runLevelHighest must be a boolean")?
                    }
                    "enabled" => enabled = read_bool(scope, v, "enabled must be a boolean")?,
                    "trigger" => trigger = Some(parse_task_trigger(scope, v)?),
                    _ => return Err(Win32BindingError::Type("unknown property in options")),
                }
                Ok(())
            },
        )?;

        Ok(Self(RegisterTaskOptions {
            name: name.ok_or(Win32BindingError::Type("options.name is required"))?,
            command: command.ok_or(Win32BindingError::Type("options.command is required"))?,
            arguments,
            working_dir,
            description,
            author,
            user_id,
            run_level_highest,
            enabled,
            trigger: trigger.ok_or(Win32BindingError::Type("options.trigger is required"))?,
        }))
    }
}

struct RegisterOptsForceArg(bool);
impl ParseV8Input for RegisterOptsForceArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        // Default is fail-closed: overwriting an existing task requires
        // an explicit `{ force: true }` (WIN32-18).
        let mut force = false;
        parse_options_v8(
            scope,
            val,
            true,
            "registerOptions must be a plain object",
            &["force"],
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "force" => {
                        force = read_bool(scope, v, "registerOptions.force must be a boolean")?
                    }
                    _ => {
                        return Err(Win32BindingError::Type(
                            "unknown property in registerOptions",
                        ));
                    }
                }
                Ok(())
            },
        )?;
        Ok(Self(force))
    }
}

// ---------- Output Encoders (ToV8) ----------

enum Win32Payload {
    Unit,
    Bool(bool),
    Str(String),
    OptStr(Option<String>),
    OptSecretStr(Option<Zeroizing<String>>),
    StrList(Vec<String>),
    CredSecret(Option<CredSecret>),
    CredEntries(Vec<CredEntry>),
    RegPath(RegistryPath),
    OptRegValue(Option<RegValue>),
    NamedRegValues(Vec<(String, RegValue)>),
    KeyStat(KeyStat),
    RegKeyRid(ResourceId, Option<RegKeyCleanupGuard>),
    CreateKey {
        rid: ResourceId,
        created: bool,
        cleanup_guard: Option<RegKeyCleanupGuard>,
    },
    EnvMap(BTreeMap<String, String>),
    Users(Vec<LocalUserInfo>),
    OptUser(Option<LocalUserInfo>),
    Groups(Vec<LocalGroupInfo>),
    OptGroup(Option<LocalGroupInfo>),
    GroupMembers(Vec<LocalGroupMember>),
    Shortcut(ShortcutInfo),
    ServiceList(Vec<ServiceStatus>),
    ServiceStatus(ServiceStatus),
    ServiceConfig(ServiceConfig),
    TaskList(Vec<ScheduledTaskSummary>),
    TaskInfo(ScheduledTaskInfo),
}

struct Win32Outcome(Result<Win32Payload, Win32BindingError>);

impl Win32Outcome {
    fn from_res<T, E: Into<Win32BindingError>>(
        res: Result<T, E>,
        map_ok: impl FnOnce(T) -> Win32Payload,
    ) -> Self {
        Self(res.map(map_ok).map_err(Into::into))
    }
}

fn str_payload<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    s: &str,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    v8::String::new(scope, s).map(Into::into).ok_or_else(|| {
        Win32BindingError::Win32(Win32Error::System {
            code: 0,
            message: "failed to allocate string".to_owned(),
        })
    })
}

fn reg_value_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    val: RegValue,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    let obj = null_obj(scope);
    match val {
        RegValue::Sz(s) => {
            set_str(scope, obj, "type", "sz")?;
            set_str(scope, obj, "value", &s)?;
        }
        RegValue::ExpandSz(s) => {
            set_str(scope, obj, "type", "expand-sz")?;
            set_str(scope, obj, "value", &s)?;
        }
        RegValue::MultiSz(list) => {
            set_str(scope, obj, "type", "multi-sz")?;
            let arr = freeze_str_array(scope, &list)?;
            set_prop(scope, obj, "value", arr)?;
        }
        RegValue::Binary(bytes) => {
            set_str(scope, obj, "type", "binary")?;
            let u8arr = bytes_to_v8(scope, bytes)?;
            set_prop(scope, obj, "value", u8arr)?;
        }
        RegValue::Dword(n) => {
            set_str(scope, obj, "type", "dword")?;
            set_u64_num(scope, obj, "value", u64::from(n))?;
        }
        RegValue::Qword(n) => {
            set_str(scope, obj, "type", "qword")?;
            let bi = v8::BigInt::new_from_u64(scope, n);
            set_prop(scope, obj, "value", bi.into())?;
        }
        RegValue::Raw { raw_type, bytes } => {
            set_str(scope, obj, "type", "raw")?;
            set_u64_num(scope, obj, "rawType", u64::from(raw_type))?;
            let u8arr = bytes_to_v8(scope, bytes)?;
            set_prop(scope, obj, "value", u8arr)?;
        }
    }
    freeze_val(scope, obj)
}

fn cred_entry_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    e: &CredEntry,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    let obj = null_obj(scope);
    set_str(scope, obj, "targetName", &e.target_name)?;
    set_opt_str(scope, obj, "service", e.service.as_deref())?;
    set_opt_str(scope, obj, "account", e.account.as_deref())?;
    set_opt_str(scope, obj, "userName", e.user_name.as_deref())?;
    set_opt_str(scope, obj, "comment", e.comment.as_deref())?;
    set_str(scope, obj, "persistence", &e.persistence.as_str())?;
    set_opt_u64_num(scope, obj, "lastWrittenUnixMs", e.last_written_unix_ms)?;
    freeze_val(scope, obj)
}

fn user_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    u: &LocalUserInfo,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    let obj = null_obj(scope);
    set_str(scope, obj, "name", &u.name)?;
    set_opt_str(scope, obj, "fullName", u.full_name.as_deref())?;
    set_opt_str(scope, obj, "comment", u.comment.as_deref())?;
    set_opt_str(scope, obj, "homeDir", u.home_dir.as_deref())?;
    set_bool(scope, obj, "disabled", u.disabled)?;
    set_bool(scope, obj, "passwordCantChange", u.password_cant_change)?;
    set_bool(scope, obj, "dontExpirePassword", u.dont_expire_password)?;
    set_bool(scope, obj, "lockout", u.lockout)?;
    set_u64_num(
        scope,
        obj,
        "passwordAgeSecs",
        u64::from(u.password_age_secs),
    )?;
    set_u64_num(scope, obj, "privilege", u64::from(u.privilege))?;
    freeze_val(scope, obj)
}

fn service_status_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    s: &ServiceStatus,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    let obj = null_obj(scope);
    set_str(scope, obj, "name", &s.name)?;
    set_opt_str(scope, obj, "displayName", s.display_name.as_deref())?;
    set_str(scope, obj, "state", s.state.as_str())?;
    set_u64_num(scope, obj, "serviceType", u64::from(s.service_type))?;
    set_u64_num(
        scope,
        obj,
        "controlsAccepted",
        u64::from(s.controls_accepted),
    )?;
    set_u64_num(scope, obj, "win32ExitCode", u64::from(s.win32_exit_code))?;
    set_u64_num(
        scope,
        obj,
        "serviceExitCode",
        u64::from(s.service_exit_code),
    )?;
    set_u64_num(scope, obj, "checkPoint", u64::from(s.check_point))?;
    set_u64_num(scope, obj, "waitHintMs", u64::from(s.wait_hint_ms))?;
    set_opt_u64_num(scope, obj, "pid", s.pid.map(u64::from))?;
    freeze_val(scope, obj)
}

fn task_info_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    t: &ScheduledTaskInfo,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    let obj = null_obj(scope);
    set_str(scope, obj, "name", &t.name)?;
    set_opt_str(scope, obj, "command", t.command.as_deref())?;
    set_opt_str(scope, obj, "arguments", t.arguments.as_deref())?;
    set_opt_str(scope, obj, "workingDir", t.working_dir.as_deref())?;
    set_opt_str(scope, obj, "description", t.description.as_deref())?;
    set_opt_str(scope, obj, "author", t.author.as_deref())?;
    set_opt_str(scope, obj, "userId", t.user_id.as_deref())?;
    set_bool(scope, obj, "enabled", t.enabled)?;
    set_bool(scope, obj, "runLevelHighest", t.run_level_highest)?;
    set_str(scope, obj, "rawXml", &t.raw_xml)?;
    freeze_val(scope, obj)
}

impl<'a> ToV8<'a> for Win32Outcome {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let out = null_obj(scope);
        let payload = match self.0 {
            Ok(p) => p,
            Err(err) => {
                let (name, code, msg) = err.error_parts();
                set_bool(scope, out, "ok", false)
                    .map_err(|e| JsErrorBox::generic(e.to_string()))?;
                set_str(scope, out, "name", name)
                    .map_err(|e| JsErrorBox::generic(e.to_string()))?;
                if let Some(code) = code {
                    set_str(scope, out, "code", code)
                        .map_err(|e| JsErrorBox::generic(e.to_string()))?;
                }
                set_str(scope, out, "message", &msg)
                    .map_err(|e| JsErrorBox::generic(e.to_string()))?;
                return Ok(out.into());
            }
        };

        // Extract any registry cleanup guard BEFORE marshaling so it
        // outlives the payload match: it is disarmed only after the
        // full outcome marshaling below returns Ok, and dropped
        // armed (removing the resource + releasing its slot) if
        // marshaling fails and the JS side never sees the rid.
        let (payload, mut reg_cleanup_guard) = match payload {
            Win32Payload::RegKeyRid(rid, guard) => (Win32Payload::RegKeyRid(rid, None), guard),
            Win32Payload::CreateKey {
                rid,
                created,
                cleanup_guard,
            } => (
                Win32Payload::CreateKey {
                    rid,
                    created,
                    cleanup_guard: None,
                },
                cleanup_guard,
            ),
            other => (other, None),
        };

        let val_res: Result<v8::Local<'a, v8::Value>, Win32BindingError> = (|| match payload {
            Win32Payload::Unit => Ok(v8::undefined(scope).into()),
            Win32Payload::Bool(b) => Ok(v8::Boolean::new(scope, b).into()),
            Win32Payload::Str(s) => str_payload(scope, &s),
            Win32Payload::OptStr(opt) => match opt {
                Some(s) => str_payload(scope, &s),
                None => Ok(v8::null(scope).into()),
            },
            Win32Payload::OptSecretStr(opt) => match opt {
                Some(s) => str_payload(scope, &s),
                None => Ok(v8::null(scope).into()),
            },
            Win32Payload::StrList(items) => freeze_str_array(scope, &items),
            Win32Payload::CredSecret(opt) => match opt {
                None => Ok(v8::null(scope).into()),
                Some(sec) => {
                    let obj = null_obj(scope);
                    set_str(scope, obj, "targetName", &sec.target_name)?;
                    set_opt_str(scope, obj, "service", sec.service.as_deref())?;
                    set_opt_str(scope, obj, "account", sec.account.as_deref())?;
                    set_opt_str(scope, obj, "userName", sec.user_name.as_deref())?;
                    set_opt_str(scope, obj, "comment", sec.comment.as_deref())?;
                    set_str(scope, obj, "persistence", &sec.persistence.as_str())?;
                    let bytes = bytes_to_v8(scope, sec.secret.to_vec())?;
                    set_prop(scope, obj, "secret", bytes)?;
                    set_opt_u64_num(scope, obj, "lastWrittenUnixMs", sec.last_written_unix_ms)?;
                    freeze_val(scope, obj)
                }
            },
            Win32Payload::CredEntries(entries) => {
                let mut elems = Vec::with_capacity(entries.len());
                for e in &entries {
                    elems.push(cred_entry_to_v8(scope, e)?);
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                shield_then(scope, arr.into());
                if arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
                    return Err(Win32BindingError::Win32(Win32Error::System {
                        code: 0,
                        message: "failed to freeze array".to_owned(),
                    }));
                }
                Ok(arr.into())
            }
            Win32Payload::RegPath(p) => {
                let obj = null_obj(scope);
                set_str(scope, obj, "root", p.root.as_str())?;
                set_str(scope, obj, "subkey", &p.subkey)?;
                freeze_val(scope, obj)
            }
            Win32Payload::OptRegValue(opt) => match opt {
                None => Ok(v8::null(scope).into()),
                Some(rv) => reg_value_to_v8(scope, rv),
            },
            Win32Payload::NamedRegValues(items) => {
                let mut elems = Vec::with_capacity(items.len());
                for (name, data) in items {
                    let item = null_obj(scope);
                    set_str(scope, item, "name", &name)?;
                    let d = reg_value_to_v8(scope, data)?;
                    set_prop(scope, item, "data", d)?;
                    elems.push(freeze_val(scope, item)?);
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                shield_then(scope, arr.into());
                if arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
                    return Err(Win32BindingError::Win32(Win32Error::System {
                        code: 0,
                        message: "failed to freeze array".to_owned(),
                    }));
                }
                Ok(arr.into())
            }
            Win32Payload::KeyStat(st) => {
                let obj = null_obj(scope);
                set_u64_num(scope, obj, "subkeyCount", u64::from(st.subkey_count))?;
                set_u64_num(scope, obj, "valueCount", u64::from(st.value_count))?;
                set_u64_num(scope, obj, "maxSubkeyLen", u64::from(st.max_subkey_len))?;
                set_u64_num(
                    scope,
                    obj,
                    "maxValueNameLen",
                    u64::from(st.max_value_name_len),
                )?;
                set_u64_num(scope, obj, "maxValueLen", u64::from(st.max_value_len))?;
                set_opt_u64_num(scope, obj, "lastWrittenUnixMs", st.last_written_unix_ms)?;
                freeze_val(scope, obj)
            }
            Win32Payload::RegKeyRid(rid, _) => {
                Ok(v8::Integer::new_from_unsigned(scope, rid).into())
            }
            Win32Payload::CreateKey {
                rid,
                created,
                cleanup_guard: _,
            } => {
                let obj = null_obj(scope);
                set_prop(
                    scope,
                    obj,
                    "rid",
                    v8::Integer::new_from_unsigned(scope, rid).into(),
                )?;
                set_bool(scope, obj, "created", created)?;
                Ok(obj.into())
            }
            Win32Payload::EnvMap(map) => {
                let obj = null_obj(scope);
                for (k, v) in map {
                    set_str(scope, obj, &k, &v)?;
                }
                freeze_val(scope, obj)
            }
            Win32Payload::Users(users) => {
                let mut elems = Vec::with_capacity(users.len());
                for u in &users {
                    elems.push(user_to_v8(scope, u)?);
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                shield_then(scope, arr.into());
                if arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
                    return Err(Win32BindingError::Win32(Win32Error::System {
                        code: 0,
                        message: "failed to freeze array".to_owned(),
                    }));
                }
                Ok(arr.into())
            }
            Win32Payload::OptUser(opt) => match opt {
                None => Ok(v8::null(scope).into()),
                Some(u) => user_to_v8(scope, &u),
            },
            Win32Payload::Groups(groups) => {
                let mut elems = Vec::with_capacity(groups.len());
                for g in groups {
                    let obj = null_obj(scope);
                    set_str(scope, obj, "name", &g.name)?;
                    set_opt_str(scope, obj, "comment", g.comment.as_deref())?;
                    elems.push(freeze_val(scope, obj)?);
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                shield_then(scope, arr.into());
                if arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
                    return Err(Win32BindingError::Win32(Win32Error::System {
                        code: 0,
                        message: "failed to freeze array".to_owned(),
                    }));
                }
                Ok(arr.into())
            }
            Win32Payload::OptGroup(opt) => match opt {
                None => Ok(v8::null(scope).into()),
                Some(g) => {
                    let obj = null_obj(scope);
                    set_str(scope, obj, "name", &g.name)?;
                    set_opt_str(scope, obj, "comment", g.comment.as_deref())?;
                    freeze_val(scope, obj)
                }
            },
            Win32Payload::GroupMembers(members) => {
                let mut elems = Vec::with_capacity(members.len());
                for m in members {
                    let obj = null_obj(scope);
                    set_str(scope, obj, "domainAndName", &m.domain_and_name)?;
                    elems.push(freeze_val(scope, obj)?);
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                shield_then(scope, arr.into());
                if arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
                    return Err(Win32BindingError::Win32(Win32Error::System {
                        code: 0,
                        message: "failed to freeze array".to_owned(),
                    }));
                }
                Ok(arr.into())
            }
            Win32Payload::Shortcut(s) => {
                let obj = null_obj(scope);
                set_str(scope, obj, "path", &s.path)?;
                set_str(scope, obj, "target", &s.target)?;
                set_str(scope, obj, "arguments", &s.arguments)?;
                set_str(scope, obj, "workingDir", &s.working_dir)?;
                set_str(scope, obj, "description", &s.description)?;
                set_str(scope, obj, "iconLocation", &s.icon_location)?;
                set_prop(
                    scope,
                    obj,
                    "iconIndex",
                    v8::Number::new(scope, f64::from(s.icon_index)).into(),
                )?;
                set_u64_num(scope, obj, "hotkey", u64::from(s.hotkey))?;
                let cmd = match s.show_cmd {
                    ShortcutShowCmd::Normal => "normal",
                    ShortcutShowCmd::Maximized => "maximized",
                    ShortcutShowCmd::Minimized => "minimized",
                    ShortcutShowCmd::MinimizedActive => "minimized-active",
                };
                set_str(scope, obj, "showCmd", cmd)?;
                freeze_val(scope, obj)
            }
            Win32Payload::ServiceList(list) => {
                let mut elems = Vec::with_capacity(list.len());
                for s in &list {
                    elems.push(service_status_to_v8(scope, s)?);
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                shield_then(scope, arr.into());
                if arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
                    return Err(Win32BindingError::Win32(Win32Error::System {
                        code: 0,
                        message: "failed to freeze array".to_owned(),
                    }));
                }
                Ok(arr.into())
            }
            Win32Payload::ServiceStatus(st) => service_status_to_v8(scope, &st),
            Win32Payload::ServiceConfig(cfg) => {
                let obj = null_obj(scope);
                set_str(scope, obj, "name", &cfg.name)?;
                set_str(scope, obj, "displayName", &cfg.display_name)?;
                set_str(scope, obj, "binaryPath", &cfg.binary_path)?;
                set_str(scope, obj, "startType", cfg.start_type.as_str())?;
                set_u64_num(scope, obj, "errorControl", u64::from(cfg.error_control))?;
                set_u64_num(scope, obj, "serviceType", u64::from(cfg.service_type))?;
                set_opt_str(
                    scope,
                    obj,
                    "loadOrderGroup",
                    cfg.load_order_group.as_deref(),
                )?;
                set_opt_str(scope, obj, "account", cfg.account.as_deref())?;
                freeze_val(scope, obj)
            }
            Win32Payload::TaskList(list) => {
                let mut elems = Vec::with_capacity(list.len());
                for t in list {
                    let obj = null_obj(scope);
                    set_str(scope, obj, "name", &t.name)?;
                    set_opt_str(scope, obj, "nextRunTime", t.next_run_time.as_deref())?;
                    set_opt_str(scope, obj, "status", t.status.as_deref())?;
                    elems.push(freeze_val(scope, obj)?);
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                shield_then(scope, arr.into());
                if arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
                    return Err(Win32BindingError::Win32(Win32Error::System {
                        code: 0,
                        message: "failed to freeze array".to_owned(),
                    }));
                }
                Ok(arr.into())
            }
            Win32Payload::TaskInfo(info) => task_info_to_v8(scope, &info),
        })();

        let marshaled_ok = val_res.is_ok();
        match val_res {
            Ok(v) => {
                set_bool(scope, out, "ok", true).map_err(|e| JsErrorBox::generic(e.to_string()))?;
                set_prop(scope, out, "value", v).map_err(|e| JsErrorBox::generic(e.to_string()))?;
            }
            Err(err) => {
                let (name, code, msg) = err.error_parts();
                set_bool(scope, out, "ok", false)
                    .map_err(|e| JsErrorBox::generic(e.to_string()))?;
                set_str(scope, out, "name", name)
                    .map_err(|e| JsErrorBox::generic(e.to_string()))?;
                if let Some(code) = code {
                    set_str(scope, out, "code", code)
                        .map_err(|e| JsErrorBox::generic(e.to_string()))?;
                }
                set_str(scope, out, "message", &msg)
                    .map_err(|e| JsErrorBox::generic(e.to_string()))?;
            }
        }
        // Marshaling succeeded: disarm the registry cleanup guard so
        // ownership of the handle transfers to the JS-visible rid.
        // (On any earlier `?` exit or a marshaling error above, the
        // guard instead drops armed at scope exit and cleans up.)
        if marshaled_ok && let Some(mut guard) = reg_cleanup_guard.take() {
            guard.disarm();
        }
        Ok(out.into())
    }
}

async fn run_blocking<F, T, E>(
    state: Rc<RefCell<OpState>>,
    work: F,
    map_ok: impl FnOnce(T) -> Win32Payload,
) -> Win32Outcome
where
    F: FnOnce() -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: Into<Win32BindingError> + Send + 'static,
{
    match spawn_blocking_win32(&state, work) {
        Err(err) => Win32Outcome(Err(err)),
        Ok(handle) => match handle.await {
            Ok(res) => Win32Outcome::from_res(res, map_ok),
            Err(join_err) => Win32Outcome(Err(Win32BindingError::Win32(Win32Error::System {
                code: 0,
                message: format!("worker panicked: {join_err}"),
            }))),
        },
    }
}

/// Cancellation token for async service wait/restart sequences.
/// Dropping the guard (op future cancelled/timed out) flips the flag
/// so queued blocking closures skip their SCM call entirely.
struct ServiceWaitCancelGuard(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for ServiceWaitCancelGuard {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }
}

fn service_wait_expired(
    deadline: tokio::time::Instant,
    cancel: &std::sync::atomic::AtomicBool,
) -> bool {
    cancel.load(std::sync::atomic::Ordering::Acquire) || tokio::time::Instant::now() >= deadline
}

/// Runs one short blocking SCM call bounded by `deadline`:
/// expiry/cancellation is checked BEFORE dispatch and again inside
/// the blocking closure right before the Win32 call, and
/// `tokio::time::timeout_at` settles promptly at the deadline even
/// if the blocking work is still queued.
async fn blocking_res_bounded<F>(
    state: &Rc<RefCell<OpState>>,
    deadline: tokio::time::Instant,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    work: F,
) -> Result<ServiceStatus, Win32BindingError>
where
    F: FnOnce() -> Result<ServiceStatus, Win32Error> + Send + 'static,
{
    if service_wait_expired(deadline, &cancel) {
        return Err(Win32BindingError::Win32(Win32Error::Timeout));
    }
    let std_deadline =
        std::time::Instant::now() + deadline.saturating_duration_since(tokio::time::Instant::now());
    let cancel_inner = std::sync::Arc::clone(&cancel);
    let handle = spawn_blocking_win32(state, move || {
        if cancel_inner.load(std::sync::atomic::Ordering::Acquire)
            || std::time::Instant::now() >= std_deadline
        {
            return Err(Win32Error::Timeout);
        }
        work()
    })?;
    match tokio::time::timeout_at(deadline, handle).await {
        Ok(Ok(Ok(v))) => {
            // The blocking call may have returned its result after
            // the deadline crossed while it was in flight; a result
            // observed strictly after expiry is a Timeout, never a
            // late success.
            if service_wait_expired(deadline, &cancel) {
                Err(Win32BindingError::Win32(Win32Error::Timeout))
            } else {
                Ok(v)
            }
        }
        Ok(Ok(Err(e))) => Err(e.into()),
        Ok(Err(join_err)) => Err(Win32BindingError::Win32(Win32Error::System {
            code: 0,
            message: format!("worker panicked: {join_err}"),
        })),
        Err(_) => Err(Win32BindingError::Win32(Win32Error::Timeout)),
    }
}

/// Like [`blocking_res_bounded`] for `()`-returning SCM mutations
/// (`start`/`stop`): never dispatched after expiry/cancellation.
async fn blocking_unit_bounded<F>(
    state: &Rc<RefCell<OpState>>,
    deadline: tokio::time::Instant,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    work: F,
) -> Result<(), Win32BindingError>
where
    F: FnOnce() -> Result<(), Win32Error> + Send + 'static,
{
    if service_wait_expired(deadline, &cancel) {
        return Err(Win32BindingError::Win32(Win32Error::Timeout));
    }
    let std_deadline =
        std::time::Instant::now() + deadline.saturating_duration_since(tokio::time::Instant::now());
    let cancel_inner = std::sync::Arc::clone(&cancel);
    let handle = spawn_blocking_win32(state, move || {
        if cancel_inner.load(std::sync::atomic::Ordering::Acquire)
            || std::time::Instant::now() >= std_deadline
        {
            return Err(Win32Error::Timeout);
        }
        work()
    })?;
    match tokio::time::timeout_at(deadline, handle).await {
        Ok(Ok(Ok(()))) => {
            if service_wait_expired(deadline, &cancel) {
                Err(Win32BindingError::Win32(Win32Error::Timeout))
            } else {
                Ok(())
            }
        }
        Ok(Ok(Err(e))) => Err(e.into()),
        Ok(Err(join_err)) => Err(Win32BindingError::Win32(Win32Error::System {
            code: 0,
            message: format!("worker panicked: {join_err}"),
        })),
        Err(_) => Err(Win32BindingError::Win32(Win32Error::Timeout)),
    }
}

/// Async timer-poll wait (WIN32-04): each iteration dispatches only a
/// single short SCM status check to the blocking pool and sleeps on
/// the async timer in between, instead of pinning a shared worker
/// thread for the whole wait (up to 300 s). Deadline and
/// cancellation are enforced before every poll dispatch and inside
/// the blocking closure.
async fn wait_until_async(
    state: &Rc<RefCell<OpState>>,
    name: &str,
    target: ServiceState,
    deadline: tokio::time::Instant,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<ServiceStatus, Win32BindingError> {
    loop {
        if service_wait_expired(deadline, &cancel) {
            return Err(Win32BindingError::Win32(Win32Error::Timeout));
        }
        let n = name.to_owned();
        let c = std::sync::Arc::clone(&cancel);
        let st = blocking_res_bounded(state, deadline, c, move || service::status(&n)).await?;
        // Deadline/cancellation re-checked AFTER the poll returns:
        // a target state observed strictly after expiry is a
        // Timeout, never a success.
        if service_wait_expired(deadline, &cancel) {
            return Err(Win32BindingError::Win32(Win32Error::Timeout));
        }
        if st.state == target {
            return Ok(st);
        }
        let now = tokio::time::Instant::now();
        if service_wait_expired(deadline, &cancel) {
            return Err(Win32BindingError::Win32(Win32Error::Timeout));
        }
        let sleep_ms = u64::from(st.wait_hint_ms.clamp(50, 500));
        let remaining = deadline.saturating_duration_since(now);
        tokio::time::sleep(remaining.min(std::time::Duration::from_millis(sleep_ms))).await;
    }
}

fn with_reg_key<T>(
    slot: &Arc<Mutex<Option<RegistryKey>>>,
    f: impl FnOnce(&RegistryKey) -> Result<T, Win32Error>,
) -> Result<T, Win32Error> {
    let guard = slot.lock().map_err(|_| Win32Error::System {
        code: 0,
        message: "registry key lock poisoned".to_owned(),
    })?;
    let key = guard
        .as_ref()
        .ok_or_else(|| Win32Error::InvalidArgument("registry key handle is closed".to_owned()))?;
    f(key)
}

fn clone_reg_key_slot(
    state: &Rc<RefCell<OpState>>,
    id: ResourceId,
) -> Result<Arc<Mutex<Option<RegistryKey>>>, Win32BindingError> {
    let st = state.borrow();
    let res = st
        .resource_table
        .get::<RegistryKeyResource>(id)
        .map_err(|_| {
            Win32BindingError::Win32(Win32Error::InvalidArgument(
                "registry key handle is closed".to_owned(),
            ))
        })?;
    Ok(Arc::clone(&res.inner))
}

// ---------- Availability ops ----------

#[op2(fast)]
fn op_vael_win32_cred_is_available() -> bool {
    cred::is_available()
}
#[op2(fast)]
fn op_vael_win32_reg_is_available() -> bool {
    registry::is_available()
}
#[op2(fast)]
fn op_vael_win32_env_is_available() -> bool {
    env::is_available()
}
#[op2(fast)]
fn op_vael_win32_acct_is_available() -> bool {
    accounts::is_available()
}
#[op2(fast)]
fn op_vael_win32_shortcut_is_available() -> bool {
    shortcut::is_available()
}
#[op2(fast)]
fn op_vael_win32_svc_is_available() -> bool {
    service::is_available()
}
#[op2(fast)]
fn op_vael_win32_sched_is_available() -> bool {
    scheduler::is_available()
}

// ---------- vael:win32/cred ----------

#[op2]
#[scoped]
fn op_vael_win32_cred_get_secret_sync(#[scoped] q: Win32Input<CredQueryArg>) -> Win32Outcome {
    match q.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CredQueryArg(q)) => {
            Win32Outcome::from_res(cred::get_secret(&q), Win32Payload::CredSecret)
        }
    }
}

#[op2]
async fn op_vael_win32_cred_get_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] q: Win32Input<CredQueryArg>,
) -> Win32Outcome {
    match q.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CredQueryArg(q)) => {
            run_blocking(
                state,
                move || cred::get_secret(&q),
                Win32Payload::CredSecret,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_cred_get_secret_string_sync(
    #[scoped] q: Win32Input<CredQueryArg>,
) -> Win32Outcome {
    match q.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CredQueryArg(q)) => {
            Win32Outcome::from_res(cred::get_secret_string(&q), Win32Payload::OptSecretStr)
        }
    }
}

#[op2]
async fn op_vael_win32_cred_get_secret_string(
    state: Rc<RefCell<OpState>>,
    #[scoped] q: Win32Input<CredQueryArg>,
) -> Win32Outcome {
    match q.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CredQueryArg(q)) => {
            run_blocking(
                state,
                move || cred::get_secret_string(&q),
                Win32Payload::OptSecretStr,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_cred_save_secret_sync(
    #[scoped] opts: Win32Input<SaveSecretOptsArg>,
    #[scoped] secret: Win32Input<SecretBytesArg>,
) -> Win32Outcome {
    match (opts.into_result(), secret.into_result()) {
        (Ok(SaveSecretOptsArg(opts)), Ok(SecretBytesArg(sec))) => {
            Win32Outcome::from_res(cred::save_secret(&opts, &sec), |()| Win32Payload::Unit)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_cred_save_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] opts: Win32Input<SaveSecretOptsArg>,
    #[scoped] secret: Win32Input<SecretBytesArg>,
) -> Win32Outcome {
    match (opts.into_result(), secret.into_result()) {
        (Ok(SaveSecretOptsArg(opts)), Ok(SecretBytesArg(sec))) => {
            run_blocking(
                state,
                move || cred::save_secret(&opts, &sec),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_cred_remove_secret_sync(#[scoped] q: Win32Input<CredQueryArg>) -> Win32Outcome {
    match q.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CredQueryArg(q)) => Win32Outcome::from_res(cred::remove_secret(&q), Win32Payload::Bool),
    }
}

#[op2]
async fn op_vael_win32_cred_remove_secret(
    state: Rc<RefCell<OpState>>,
    #[scoped] q: Win32Input<CredQueryArg>,
) -> Win32Outcome {
    match q.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CredQueryArg(q)) => {
            run_blocking(state, move || cred::remove_secret(&q), Win32Payload::Bool).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_cred_list_secrets_sync(#[scoped] svc: Win32Input<OptStrArg>) -> Win32Outcome {
    match svc.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(OptStrArg(svc)) => Win32Outcome::from_res(
            cred::list_secrets(svc.as_deref()),
            Win32Payload::CredEntries,
        ),
    }
}

#[op2]
async fn op_vael_win32_cred_list_secrets(
    state: Rc<RefCell<OpState>>,
    #[scoped] svc: Win32Input<OptStrArg>,
) -> Win32Outcome {
    match svc.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(OptStrArg(svc)) => {
            run_blocking(
                state,
                move || cred::list_secrets(svc.as_deref()),
                Win32Payload::CredEntries,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_cred_list_accounts_sync(#[scoped] svc: Win32Input<StrArg>) -> Win32Outcome {
    match svc.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(svc)) => Win32Outcome::from_res(cred::list_accounts(&svc), Win32Payload::StrList),
    }
}

#[op2]
async fn op_vael_win32_cred_list_accounts(
    state: Rc<RefCell<OpState>>,
    #[scoped] svc: Win32Input<StrArg>,
) -> Win32Outcome {
    match svc.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(svc)) => {
            run_blocking(
                state,
                move || cred::list_accounts(&svc),
                Win32Payload::StrList,
            )
            .await
        }
    }
}

// ---------- vael:win32/registry ----------

#[op2]
#[scoped]
fn op_vael_win32_reg_parse_path(#[scoped] path: Win32Input<StrArg>) -> Win32Outcome {
    match path.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(p)) => {
            Win32Outcome::from_res(registry::parse_registry_path(&p), Win32Payload::RegPath)
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_get_value_sync(
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] name: Win32Input<OptStrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (
        root.into_result(),
        subkey.into_result(),
        name.into_result(),
        opts.into_result(),
    ) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(OptStrArg(n)), Ok(RegViewArg(v))) => {
            Win32Outcome::from_res(
                registry::get_value(r, &s, n.as_deref(), v),
                Win32Payload::OptRegValue,
            )
        }
        (Err(e), _, _, _) | (_, Err(e), _, _) | (_, _, Err(e), _) | (_, _, _, Err(e)) => {
            Win32Outcome(Err(e))
        }
    }
}

#[op2]
async fn op_vael_win32_reg_get_value(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] name: Win32Input<OptStrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (
        root.into_result(),
        subkey.into_result(),
        name.into_result(),
        opts.into_result(),
    ) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(OptStrArg(n)), Ok(RegViewArg(v))) => {
            run_blocking(
                state,
                move || registry::get_value(r, &s, n.as_deref(), v),
                Win32Payload::OptRegValue,
            )
            .await
        }
        (Err(e), _, _, _) | (_, Err(e), _, _) | (_, _, Err(e), _) | (_, _, _, Err(e)) => {
            Win32Outcome(Err(e))
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_set_value_sync(
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] name: Win32Input<OptStrArg>,
    #[scoped] value: Win32Input<RegValueArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (
        root.into_result(),
        subkey.into_result(),
        name.into_result(),
        value.into_result(),
        opts.into_result(),
    ) {
        (
            Ok(RootKeyArg(r)),
            Ok(StrArg(s)),
            Ok(OptStrArg(n)),
            Ok(RegValueArg(val)),
            Ok(RegViewArg(v)),
        ) => Win32Outcome::from_res(registry::set_value(r, &s, n.as_deref(), &val, v), |()| {
            Win32Payload::Unit
        }),
        (Err(e), _, _, _, _)
        | (_, Err(e), _, _, _)
        | (_, _, Err(e), _, _)
        | (_, _, _, Err(e), _)
        | (_, _, _, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_reg_set_value(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] name: Win32Input<OptStrArg>,
    #[scoped] value: Win32Input<RegValueArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (
        root.into_result(),
        subkey.into_result(),
        name.into_result(),
        value.into_result(),
        opts.into_result(),
    ) {
        (
            Ok(RootKeyArg(r)),
            Ok(StrArg(s)),
            Ok(OptStrArg(n)),
            Ok(RegValueArg(val)),
            Ok(RegViewArg(v)),
        ) => {
            run_blocking(
                state,
                move || registry::set_value(r, &s, n.as_deref(), &val, v),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _, _, _, _)
        | (_, Err(e), _, _, _)
        | (_, _, Err(e), _, _)
        | (_, _, _, Err(e), _)
        | (_, _, _, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_delete_value_sync(
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] name: Win32Input<OptStrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (
        root.into_result(),
        subkey.into_result(),
        name.into_result(),
        opts.into_result(),
    ) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(OptStrArg(n)), Ok(RegViewArg(v))) => {
            Win32Outcome::from_res(
                registry::delete_value(r, &s, n.as_deref(), v),
                Win32Payload::Bool,
            )
        }
        (Err(e), _, _, _) | (_, Err(e), _, _) | (_, _, Err(e), _) | (_, _, _, Err(e)) => {
            Win32Outcome(Err(e))
        }
    }
}

#[op2]
async fn op_vael_win32_reg_delete_value(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] name: Win32Input<OptStrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (
        root.into_result(),
        subkey.into_result(),
        name.into_result(),
        opts.into_result(),
    ) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(OptStrArg(n)), Ok(RegViewArg(v))) => {
            run_blocking(
                state,
                move || registry::delete_value(r, &s, n.as_deref(), v),
                Win32Payload::Bool,
            )
            .await
        }
        (Err(e), _, _, _) | (_, Err(e), _, _) | (_, _, Err(e), _) | (_, _, _, Err(e)) => {
            Win32Outcome(Err(e))
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_delete_key_sync(
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(RegViewArg(v))) => {
            Win32Outcome::from_res(registry::delete_key(r, &s, v), Win32Payload::Bool)
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_reg_delete_key(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(RegViewArg(v))) => {
            run_blocking(
                state,
                move || registry::delete_key(r, &s, v),
                Win32Payload::Bool,
            )
            .await
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_delete_tree_sync(
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(RegViewArg(v))) => {
            Win32Outcome::from_res(registry::delete_tree(r, &s, v), Win32Payload::Bool)
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_reg_delete_tree(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(RegViewArg(v))) => {
            run_blocking(
                state,
                move || registry::delete_tree(r, &s, v),
                Win32Payload::Bool,
            )
            .await
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_list_keys_sync(
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(RegViewArg(v))) => {
            Win32Outcome::from_res(registry::list_keys(r, &s, v), Win32Payload::StrList)
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_reg_list_keys(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(RegViewArg(v))) => {
            run_blocking(
                state,
                move || registry::list_keys(r, &s, v),
                Win32Payload::StrList,
            )
            .await
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_list_values_sync(
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(RegViewArg(v))) => Win32Outcome::from_res(
            registry::list_values(r, &s, v),
            Win32Payload::NamedRegValues,
        ),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_reg_list_values(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(RegViewArg(v))) => {
            run_blocking(
                state,
                move || registry::list_values(r, &s, v),
                Win32Payload::NamedRegValues,
            )
            .await
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_stat_key_sync(
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(RegViewArg(v))) => {
            Win32Outcome::from_res(registry::stat_key(r, &s, v), Win32Payload::KeyStat)
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_reg_stat_key(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<RegViewArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(RegViewArg(v))) => {
            run_blocking(
                state,
                move || registry::stat_key(r, &s, v),
                Win32Payload::KeyStat,
            )
            .await
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_open_key_sync(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<OpenKeyOptsArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(OpenKeyOptsArg { rights, view })) => {
            if let Err(e) = acquire_reg_key_slot(&mut state.borrow_mut()) {
                return Win32Outcome(Err(e));
            }
            match registry::open_key(r, &s, rights, view) {
                Ok(key) => {
                    let rid = state.borrow_mut().resource_table.add(RegistryKeyResource {
                        inner: Arc::new(Mutex::new(Some(key))),
                    });
                    Win32Outcome(Ok(Win32Payload::RegKeyRid(
                        rid,
                        Some(RegKeyCleanupGuard::new(Rc::clone(&state), rid)),
                    )))
                }
                Err(e) => {
                    release_reg_key_slot(&mut state.borrow_mut());
                    Win32Outcome(Err(e.into()))
                }
            }
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_reg_open_key(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<OpenKeyOptsArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(OpenKeyOptsArg { rights, view })) => {
            let mut slot_guard = match RegKeySlotGuard::acquire(&state) {
                Ok(g) => g,
                Err(e) => return Win32Outcome(Err(e)),
            };
            let handle =
                match spawn_blocking_win32(&state, move || registry::open_key(r, &s, rights, view))
                {
                    Ok(h) => h,
                    Err(e) => return Win32Outcome(Err(e)),
                };
            match handle.await {
                Ok(Ok(key)) => {
                    let rid = state.borrow_mut().resource_table.add(RegistryKeyResource {
                        inner: Arc::new(Mutex::new(Some(key))),
                    });
                    // Slot ownership transfers to the cleanup guard,
                    // which disarms only after V8 marshaling succeeds.
                    slot_guard.disarm();
                    Win32Outcome(Ok(Win32Payload::RegKeyRid(
                        rid,
                        Some(RegKeyCleanupGuard::new(Rc::clone(&state), rid)),
                    )))
                }
                Ok(Err(e)) => Win32Outcome(Err(e.into())),
                Err(join_err) => Win32Outcome(Err(Win32BindingError::Win32(Win32Error::System {
                    code: 0,
                    message: format!("worker panicked: {join_err}"),
                }))),
            }
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_create_key_sync(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<CreateKeyOptsArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(CreateKeyOptsArg { rights, view })) => {
            if let Err(e) = acquire_reg_key_slot(&mut state.borrow_mut()) {
                return Win32Outcome(Err(e));
            }
            match registry::create_key(r, &s, rights, view) {
                Ok((key, created)) => {
                    let rid = state.borrow_mut().resource_table.add(RegistryKeyResource {
                        inner: Arc::new(Mutex::new(Some(key))),
                    });
                    Win32Outcome(Ok(Win32Payload::CreateKey {
                        rid,
                        created,
                        cleanup_guard: Some(RegKeyCleanupGuard::new(Rc::clone(&state), rid)),
                    }))
                }
                Err(e) => {
                    release_reg_key_slot(&mut state.borrow_mut());
                    Win32Outcome(Err(e.into()))
                }
            }
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_reg_create_key(
    state: Rc<RefCell<OpState>>,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<CreateKeyOptsArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(CreateKeyOptsArg { rights, view })) => {
            let mut slot_guard = match RegKeySlotGuard::acquire(&state) {
                Ok(g) => g,
                Err(e) => return Win32Outcome(Err(e)),
            };
            let handle = match spawn_blocking_win32(&state, move || {
                registry::create_key(r, &s, rights, view)
            }) {
                Ok(h) => h,
                Err(e) => return Win32Outcome(Err(e)),
            };
            match handle.await {
                Ok(Ok((key, created))) => {
                    let rid = state.borrow_mut().resource_table.add(RegistryKeyResource {
                        inner: Arc::new(Mutex::new(Some(key))),
                    });
                    slot_guard.disarm();
                    Win32Outcome(Ok(Win32Payload::CreateKey {
                        rid,
                        created,
                        cleanup_guard: Some(RegKeyCleanupGuard::new(Rc::clone(&state), rid)),
                    }))
                }
                Ok(Err(e)) => Win32Outcome(Err(e.into())),
                Err(join_err) => Win32Outcome(Err(Win32BindingError::Win32(Win32Error::System {
                    code: 0,
                    message: format!("worker panicked: {join_err}"),
                }))),
            }
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_key_get_value_sync(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
    #[scoped] name: Win32Input<OptStrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(OptStrArg(n)) => match clone_reg_key_slot(&state, id) {
            Err(e) => Win32Outcome(Err(e)),
            Ok(slot) => Win32Outcome::from_res(
                with_reg_key(&slot, |k| k.get_value(n.as_deref())),
                Win32Payload::OptRegValue,
            ),
        },
    }
}

#[op2]
async fn op_vael_win32_reg_key_get_value(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
    #[scoped] name: Win32Input<OptStrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(OptStrArg(n)) => match clone_reg_key_slot(&state, id) {
            Err(e) => Win32Outcome(Err(e)),
            Ok(slot) => {
                run_blocking(
                    state,
                    move || with_reg_key(&slot, |k| k.get_value(n.as_deref())),
                    Win32Payload::OptRegValue,
                )
                .await
            }
        },
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_key_set_value_sync(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
    #[scoped] name: Win32Input<OptStrArg>,
    #[scoped] value: Win32Input<RegValueArg>,
) -> Win32Outcome {
    match (name.into_result(), value.into_result()) {
        (Ok(OptStrArg(n)), Ok(RegValueArg(v))) => match clone_reg_key_slot(&state, id) {
            Err(e) => Win32Outcome(Err(e)),
            Ok(slot) => Win32Outcome::from_res(
                with_reg_key(&slot, |k| k.set_value(n.as_deref(), &v)),
                |()| Win32Payload::Unit,
            ),
        },
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_reg_key_set_value(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
    #[scoped] name: Win32Input<OptStrArg>,
    #[scoped] value: Win32Input<RegValueArg>,
) -> Win32Outcome {
    match (name.into_result(), value.into_result()) {
        (Ok(OptStrArg(n)), Ok(RegValueArg(v))) => match clone_reg_key_slot(&state, id) {
            Err(e) => Win32Outcome(Err(e)),
            Ok(slot) => {
                run_blocking(
                    state,
                    move || with_reg_key(&slot, |k| k.set_value(n.as_deref(), &v)),
                    |()| Win32Payload::Unit,
                )
                .await
            }
        },
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_key_delete_value_sync(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
    #[scoped] name: Win32Input<OptStrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(OptStrArg(n)) => match clone_reg_key_slot(&state, id) {
            Err(e) => Win32Outcome(Err(e)),
            Ok(slot) => Win32Outcome::from_res(
                with_reg_key(&slot, |k| k.delete_value(n.as_deref())),
                Win32Payload::Bool,
            ),
        },
    }
}

#[op2]
async fn op_vael_win32_reg_key_delete_value(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
    #[scoped] name: Win32Input<OptStrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(OptStrArg(n)) => match clone_reg_key_slot(&state, id) {
            Err(e) => Win32Outcome(Err(e)),
            Ok(slot) => {
                run_blocking(
                    state,
                    move || with_reg_key(&slot, |k| k.delete_value(n.as_deref())),
                    Win32Payload::Bool,
                )
                .await
            }
        },
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_key_list_keys_sync(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
) -> Win32Outcome {
    match clone_reg_key_slot(&state, id) {
        Err(e) => Win32Outcome(Err(e)),
        Ok(slot) => Win32Outcome::from_res(
            with_reg_key(&slot, RegistryKey::list_keys),
            Win32Payload::StrList,
        ),
    }
}

#[op2]
async fn op_vael_win32_reg_key_list_keys(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
) -> Win32Outcome {
    match clone_reg_key_slot(&state, id) {
        Err(e) => Win32Outcome(Err(e)),
        Ok(slot) => {
            run_blocking(
                state,
                move || with_reg_key(&slot, RegistryKey::list_keys),
                Win32Payload::StrList,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_key_list_values_sync(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
) -> Win32Outcome {
    match clone_reg_key_slot(&state, id) {
        Err(e) => Win32Outcome(Err(e)),
        Ok(slot) => Win32Outcome::from_res(
            with_reg_key(&slot, RegistryKey::list_values),
            Win32Payload::NamedRegValues,
        ),
    }
}

#[op2]
async fn op_vael_win32_reg_key_list_values(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
) -> Win32Outcome {
    match clone_reg_key_slot(&state, id) {
        Err(e) => Win32Outcome(Err(e)),
        Ok(slot) => {
            run_blocking(
                state,
                move || with_reg_key(&slot, RegistryKey::list_values),
                Win32Payload::NamedRegValues,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_key_stat_sync(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
) -> Win32Outcome {
    match clone_reg_key_slot(&state, id) {
        Err(e) => Win32Outcome(Err(e)),
        Ok(slot) => Win32Outcome::from_res(
            with_reg_key(&slot, RegistryKey::stat),
            Win32Payload::KeyStat,
        ),
    }
}

#[op2]
async fn op_vael_win32_reg_key_stat(
    state: Rc<RefCell<OpState>>,
    #[smi] id: ResourceId,
) -> Win32Outcome {
    match clone_reg_key_slot(&state, id) {
        Err(e) => Win32Outcome(Err(e)),
        Ok(slot) => {
            run_blocking(
                state,
                move || with_reg_key(&slot, RegistryKey::stat),
                Win32Payload::KeyStat,
            )
            .await
        }
    }
}

#[op2(fast)]
fn op_vael_win32_reg_key_close(state: &mut OpState, #[smi] id: ResourceId) -> bool {
    if let Ok(res) = state.resource_table.take::<RegistryKeyResource>(id) {
        if let Ok(mut guard) = res.inner.lock() {
            let _ = guard.take();
        }
        release_reg_key_slot(state);
        true
    } else {
        false
    }
}

// ---------- vael:win32/env ----------

#[op2]
#[scoped]
fn op_vael_win32_env_get_sync(
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), name.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(n))) => {
            Win32Outcome::from_res(env::get(sc, &n), Win32Payload::OptStr)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_env_get(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), name.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(n))) => {
            run_blocking(state, move || env::get(sc, &n), Win32Payload::OptStr).await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_env_set_sync(
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] value: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), name.into_result(), value.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(n)), Ok(StrArg(v))) => {
            Win32Outcome::from_res(env::set(sc, &n, &v), |()| Win32Payload::Unit)
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_env_set(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] value: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), name.into_result(), value.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(n)), Ok(StrArg(v))) => {
            run_blocking(state, move || env::set(sc, &n, &v), |()| Win32Payload::Unit).await
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_env_set_expand_sync(
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] value: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), name.into_result(), value.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(n)), Ok(StrArg(v))) => {
            Win32Outcome::from_res(env::set_expand(sc, &n, &v), |()| Win32Payload::Unit)
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_env_set_expand(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] value: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), name.into_result(), value.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(n)), Ok(StrArg(v))) => {
            run_blocking(
                state,
                move || env::set_expand(sc, &n, &v),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_env_remove_sync(
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), name.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(n))) => {
            Win32Outcome::from_res(env::remove(sc, &n), Win32Payload::Bool)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_env_remove(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), name.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(n))) => {
            run_blocking(state, move || env::remove(sc, &n), Win32Payload::Bool).await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_env_list_sync(#[scoped] scope: Win32Input<EnvScopeArg>) -> Win32Outcome {
    match scope.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(EnvScopeArg(sc)) => Win32Outcome::from_res(env::list(sc), Win32Payload::EnvMap),
    }
}

#[op2]
async fn op_vael_win32_env_list(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: Win32Input<EnvScopeArg>,
) -> Win32Outcome {
    match scope.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(EnvScopeArg(sc)) => {
            run_blocking(state, move || env::list(sc), Win32Payload::EnvMap).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_env_get_path_sync(#[scoped] scope: Win32Input<EnvScopeArg>) -> Win32Outcome {
    match scope.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(EnvScopeArg(sc)) => Win32Outcome::from_res(env::get_path(sc), Win32Payload::StrList),
    }
}

#[op2]
async fn op_vael_win32_env_get_path(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: Win32Input<EnvScopeArg>,
) -> Win32Outcome {
    match scope.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(EnvScopeArg(sc)) => {
            run_blocking(state, move || env::get_path(sc), Win32Payload::StrList).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_env_append_path_sync(
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] entry: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), entry.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(e))) => {
            Win32Outcome::from_res(env::append_path(sc, &e), Win32Payload::StrList)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_env_append_path(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] entry: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), entry.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(e))) => {
            run_blocking(
                state,
                move || env::append_path(sc, &e),
                Win32Payload::StrList,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_env_prepend_path_sync(
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] entry: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), entry.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(e))) => {
            Win32Outcome::from_res(env::prepend_path(sc, &e), Win32Payload::StrList)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_env_prepend_path(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] entry: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), entry.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(e))) => {
            run_blocking(
                state,
                move || env::prepend_path(sc, &e),
                Win32Payload::StrList,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_env_remove_path_sync(
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] entry: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), entry.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(e))) => {
            Win32Outcome::from_res(env::remove_path(sc, &e), Win32Payload::StrList)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_env_remove_path(
    state: Rc<RefCell<OpState>>,
    #[scoped] scope: Win32Input<EnvScopeArg>,
    #[scoped] entry: Win32Input<StrArg>,
) -> Win32Outcome {
    match (scope.into_result(), entry.into_result()) {
        (Ok(EnvScopeArg(sc)), Ok(StrArg(e))) => {
            run_blocking(
                state,
                move || env::remove_path(sc, &e),
                Win32Payload::StrList,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_env_broadcast_sync(
    #[scoped] timeout_ms: Win32Input<BroadcastTimeoutArg>,
) -> Win32Outcome {
    match timeout_ms.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(BroadcastTimeoutArg(ms)) => {
            Win32Outcome::from_res(env::broadcast_change(ms), |()| Win32Payload::Unit)
        }
    }
}

#[op2]
async fn op_vael_win32_env_broadcast(
    state: Rc<RefCell<OpState>>,
    #[scoped] timeout_ms: Win32Input<BroadcastTimeoutArg>,
) -> Win32Outcome {
    match timeout_ms.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(BroadcastTimeoutArg(ms)) => {
            run_blocking(
                state,
                move || env::broadcast_change(ms),
                |()| Win32Payload::Unit,
            )
            .await
        }
    }
}

// ---------- vael:win32/accounts ----------

#[op2]
#[scoped]
fn op_vael_win32_acct_list_users_sync() -> Win32Outcome {
    Win32Outcome::from_res(accounts::list_users(), Win32Payload::Users)
}
#[op2]
async fn op_vael_win32_acct_list_users(state: Rc<RefCell<OpState>>) -> Win32Outcome {
    run_blocking(state, accounts::list_users, Win32Payload::Users).await
}

#[op2]
#[scoped]
fn op_vael_win32_acct_get_user_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(accounts::get_user(&n), Win32Payload::OptUser),
    }
}
#[op2]
async fn op_vael_win32_acct_get_user(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(state, move || accounts::get_user(&n), Win32Payload::OptUser).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_acct_create_user_sync(
    #[scoped] opts: Win32Input<CreateUserOptsArg>,
) -> Win32Outcome {
    match opts.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CreateUserOptsArg(o)) => {
            Win32Outcome::from_res(accounts::create_user(&o), |()| Win32Payload::Unit)
        }
    }
}
#[op2]
async fn op_vael_win32_acct_create_user(
    state: Rc<RefCell<OpState>>,
    #[scoped] opts: Win32Input<CreateUserOptsArg>,
) -> Win32Outcome {
    match opts.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CreateUserOptsArg(o)) => {
            run_blocking(
                state,
                move || accounts::create_user(&o),
                |()| Win32Payload::Unit,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_acct_update_user_sync(
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<UpdateUserOptsArg>,
) -> Win32Outcome {
    match (name.into_result(), opts.into_result()) {
        (Ok(StrArg(n)), Ok(UpdateUserOptsArg(o))) => {
            Win32Outcome::from_res(accounts::update_user(&n, &o), |()| Win32Payload::Unit)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_acct_update_user(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<UpdateUserOptsArg>,
) -> Win32Outcome {
    match (name.into_result(), opts.into_result()) {
        (Ok(StrArg(n)), Ok(UpdateUserOptsArg(o))) => {
            run_blocking(
                state,
                move || accounts::update_user(&n, &o),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_acct_delete_user_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(accounts::delete_user(&n), Win32Payload::Bool),
    }
}
#[op2]
async fn op_vael_win32_acct_delete_user(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(state, move || accounts::delete_user(&n), Win32Payload::Bool).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_acct_list_groups_sync() -> Win32Outcome {
    Win32Outcome::from_res(accounts::list_groups(), Win32Payload::Groups)
}
#[op2]
async fn op_vael_win32_acct_list_groups(state: Rc<RefCell<OpState>>) -> Win32Outcome {
    run_blocking(state, accounts::list_groups, Win32Payload::Groups).await
}

#[op2]
#[scoped]
fn op_vael_win32_acct_get_group_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(accounts::get_group(&n), Win32Payload::OptGroup),
    }
}
#[op2]
async fn op_vael_win32_acct_get_group(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(
                state,
                move || accounts::get_group(&n),
                Win32Payload::OptGroup,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_acct_create_group_sync(
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] comment: Win32Input<OptStrArg>,
) -> Win32Outcome {
    match (name.into_result(), comment.into_result()) {
        (Ok(StrArg(n)), Ok(OptStrArg(c))) => {
            Win32Outcome::from_res(accounts::create_group(&n, c.as_deref()), |()| {
                Win32Payload::Unit
            })
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_acct_create_group(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] comment: Win32Input<OptStrArg>,
) -> Win32Outcome {
    match (name.into_result(), comment.into_result()) {
        (Ok(StrArg(n)), Ok(OptStrArg(c))) => {
            run_blocking(
                state,
                move || accounts::create_group(&n, c.as_deref()),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_acct_delete_group_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(accounts::delete_group(&n), Win32Payload::Bool),
    }
}
#[op2]
async fn op_vael_win32_acct_delete_group(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(
                state,
                move || accounts::delete_group(&n),
                Win32Payload::Bool,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_acct_list_group_members_sync(#[scoped] group: Win32Input<StrArg>) -> Win32Outcome {
    match group.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(g)) => {
            Win32Outcome::from_res(accounts::list_group_members(&g), Win32Payload::GroupMembers)
        }
    }
}
#[op2]
async fn op_vael_win32_acct_list_group_members(
    state: Rc<RefCell<OpState>>,
    #[scoped] group: Win32Input<StrArg>,
) -> Win32Outcome {
    match group.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(g)) => {
            run_blocking(
                state,
                move || accounts::list_group_members(&g),
                Win32Payload::GroupMembers,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_acct_add_group_member_sync(
    #[scoped] group: Win32Input<StrArg>,
    #[scoped] member: Win32Input<StrArg>,
) -> Win32Outcome {
    match (group.into_result(), member.into_result()) {
        (Ok(StrArg(g)), Ok(StrArg(m))) => {
            Win32Outcome::from_res(accounts::add_group_member(&g, &m), |()| Win32Payload::Unit)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_acct_add_group_member(
    state: Rc<RefCell<OpState>>,
    #[scoped] group: Win32Input<StrArg>,
    #[scoped] member: Win32Input<StrArg>,
) -> Win32Outcome {
    match (group.into_result(), member.into_result()) {
        (Ok(StrArg(g)), Ok(StrArg(m))) => {
            run_blocking(
                state,
                move || accounts::add_group_member(&g, &m),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_acct_remove_group_member_sync(
    #[scoped] group: Win32Input<StrArg>,
    #[scoped] member: Win32Input<StrArg>,
) -> Win32Outcome {
    match (group.into_result(), member.into_result()) {
        (Ok(StrArg(g)), Ok(StrArg(m))) => {
            Win32Outcome::from_res(accounts::remove_group_member(&g, &m), |()| {
                Win32Payload::Unit
            })
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_acct_remove_group_member(
    state: Rc<RefCell<OpState>>,
    #[scoped] group: Win32Input<StrArg>,
    #[scoped] member: Win32Input<StrArg>,
) -> Win32Outcome {
    match (group.into_result(), member.into_result()) {
        (Ok(StrArg(g)), Ok(StrArg(m))) => {
            run_blocking(
                state,
                move || accounts::remove_group_member(&g, &m),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

// ---------- vael:win32/shortcut ----------

#[op2]
#[scoped]
fn op_vael_win32_shortcut_create_sync(
    #[scoped] opts: Win32Input<CreateShortcutOptsArg>,
) -> Win32Outcome {
    match opts.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CreateShortcutOptsArg(o)) => {
            Win32Outcome::from_res(shortcut::create(&o), |()| Win32Payload::Unit)
        }
    }
}
#[op2]
async fn op_vael_win32_shortcut_create(
    state: Rc<RefCell<OpState>>,
    #[scoped] opts: Win32Input<CreateShortcutOptsArg>,
) -> Win32Outcome {
    match opts.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CreateShortcutOptsArg(o)) => {
            run_blocking(state, move || shortcut::create(&o), |()| Win32Payload::Unit).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_shortcut_read_sync(#[scoped] path: Win32Input<StrArg>) -> Win32Outcome {
    match path.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(p)) => Win32Outcome::from_res(
            shortcut::read(PathBuf::from(p).as_path()),
            Win32Payload::Shortcut,
        ),
    }
}
#[op2]
async fn op_vael_win32_shortcut_read(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: Win32Input<StrArg>,
) -> Win32Outcome {
    match path.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(p)) => {
            run_blocking(
                state,
                move || shortcut::read(PathBuf::from(p).as_path()),
                Win32Payload::Shortcut,
            )
            .await
        }
    }
}

// ---------- vael:win32/service ----------

#[op2]
#[scoped]
fn op_vael_win32_svc_list_sync() -> Win32Outcome {
    Win32Outcome::from_res(service::list(), Win32Payload::ServiceList)
}
#[op2]
async fn op_vael_win32_svc_list(state: Rc<RefCell<OpState>>) -> Win32Outcome {
    run_blocking(state, service::list, Win32Payload::ServiceList).await
}

#[op2]
#[scoped]
fn op_vael_win32_svc_status_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(service::status(&n), Win32Payload::ServiceStatus),
    }
}
#[op2]
async fn op_vael_win32_svc_status(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(
                state,
                move || service::status(&n),
                Win32Payload::ServiceStatus,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_svc_config_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(service::config(&n), Win32Payload::ServiceConfig),
    }
}
#[op2]
async fn op_vael_win32_svc_config(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(
                state,
                move || service::config(&n),
                Win32Payload::ServiceConfig,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_svc_start_sync(
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] args: Win32Input<OptServiceArgsArg>,
) -> Win32Outcome {
    match (name.into_result(), args.into_result()) {
        (Ok(StrArg(n)), Ok(OptServiceArgsArg(a))) => {
            let refs: Vec<&str> = a.iter().map(String::as_str).collect();
            Win32Outcome::from_res(service::start(&n, &refs), |()| Win32Payload::Unit)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_svc_start(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] args: Win32Input<OptServiceArgsArg>,
) -> Win32Outcome {
    match (name.into_result(), args.into_result()) {
        (Ok(StrArg(n)), Ok(OptServiceArgsArg(a))) => {
            run_blocking(
                state,
                move || {
                    let refs: Vec<&str> = a.iter().map(String::as_str).collect();
                    service::start(&n, &refs)
                },
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_svc_stop_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(service::stop(&n), Win32Payload::ServiceStatus),
    }
}
#[op2]
async fn op_vael_win32_svc_stop(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(
                state,
                move || service::stop(&n),
                Win32Payload::ServiceStatus,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_svc_restart_sync(
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] timeout_ms: Win32Input<ServiceTimeoutArg>,
) -> Win32Outcome {
    match (name.into_result(), timeout_ms.into_result()) {
        (Ok(StrArg(n)), Ok(ServiceTimeoutArg(ms))) => {
            Win32Outcome::from_res(service::restart(&n, ms), Win32Payload::ServiceStatus)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_svc_restart(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] timeout_ms: Win32Input<ServiceTimeoutArg>,
) -> Win32Outcome {
    match (name.into_result(), timeout_ms.into_result()) {
        (Ok(StrArg(n)), Ok(ServiceTimeoutArg(ms))) => {
            // Async sequence (WIN32-04): short blocking SCM calls plus
            // timer-poll waits; no worker is pinned across the waits.
            let clamped = ms.min(MAX_WAIT_TIMEOUT_MS);
            let deadline =
                tokio::time::Instant::now() + std::time::Duration::from_millis(u64::from(clamped));
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let _cancel_guard = ServiceWaitCancelGuard(std::sync::Arc::clone(&cancel));
            let step = async {
                if service_wait_expired(deadline, &cancel) {
                    return Err(Win32BindingError::Win32(Win32Error::Timeout));
                }
                let cur_name = n.clone();
                let c = std::sync::Arc::clone(&cancel);
                let cur =
                    blocking_res_bounded(&state, deadline, c, move || service::status(&cur_name))
                        .await?;
                if cur.state != ServiceState::Stopped {
                    if service_wait_expired(deadline, &cancel) {
                        return Err(Win32BindingError::Win32(Win32Error::Timeout));
                    }
                    let stop_name = n.clone();
                    let c = std::sync::Arc::clone(&cancel);
                    let c_bounded = std::sync::Arc::clone(&cancel);
                    blocking_unit_bounded(&state, deadline, c, move || {
                        // Bounded mutation: deadline+cancel are
                        // re-checked inside `stop_bounded` after the
                        // SCM/service handles are acquired, right
                        // before `ControlService(STOP)`.
                        let std_deadline = std::time::Instant::now()
                            + deadline.saturating_duration_since(tokio::time::Instant::now());
                        service::stop_bounded(&stop_name, std_deadline, &c_bounded).map(|_| ())
                    })
                    .await?;
                    wait_until_async(
                        &state,
                        &n,
                        ServiceState::Stopped,
                        deadline,
                        std::sync::Arc::clone(&cancel),
                    )
                    .await?;
                }
                if service_wait_expired(deadline, &cancel) {
                    return Err(Win32BindingError::Win32(Win32Error::Timeout));
                }
                let start_name = n.clone();
                let c = std::sync::Arc::clone(&cancel);
                let c_bounded = std::sync::Arc::clone(&cancel);
                blocking_unit_bounded(&state, deadline, c, move || {
                    // Bounded mutation: re-checked inside
                    // `start_bounded` after handle acquisition,
                    // right before `StartServiceW`.
                    let std_deadline = std::time::Instant::now()
                        + deadline.saturating_duration_since(tokio::time::Instant::now());
                    service::start_bounded(&start_name, &[], std_deadline, &c_bounded)
                })
                .await?;
                wait_until_async(
                    &state,
                    &n,
                    ServiceState::Running,
                    deadline,
                    std::sync::Arc::clone(&cancel),
                )
                .await
            };
            match step.await {
                Ok(st) => Win32Outcome(Ok(Win32Payload::ServiceStatus(st))),
                Err(e) => Win32Outcome(Err(e)),
            }
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_svc_create_sync(#[scoped] opts: Win32Input<CreateServiceOptsArg>) -> Win32Outcome {
    match opts.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CreateServiceOptsArg(o)) => {
            Win32Outcome::from_res(service::create(&o), |()| Win32Payload::Unit)
        }
    }
}
#[op2]
async fn op_vael_win32_svc_create(
    state: Rc<RefCell<OpState>>,
    #[scoped] opts: Win32Input<CreateServiceOptsArg>,
) -> Win32Outcome {
    match opts.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(CreateServiceOptsArg(o)) => {
            run_blocking(state, move || service::create(&o), |()| Win32Payload::Unit).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_svc_delete_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(service::delete(&n), |()| Win32Payload::Unit),
    }
}
#[op2]
async fn op_vael_win32_svc_delete(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(state, move || service::delete(&n), |()| Win32Payload::Unit).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_svc_set_start_type_sync(
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] start_type: Win32Input<ServiceStartTypeArg>,
) -> Win32Outcome {
    match (name.into_result(), start_type.into_result()) {
        (Ok(StrArg(n)), Ok(ServiceStartTypeArg(st))) => {
            Win32Outcome::from_res(service::set_start_type(&n, st), |()| Win32Payload::Unit)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_svc_set_start_type(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] start_type: Win32Input<ServiceStartTypeArg>,
) -> Win32Outcome {
    match (name.into_result(), start_type.into_result()) {
        (Ok(StrArg(n)), Ok(ServiceStartTypeArg(st))) => {
            run_blocking(
                state,
                move || service::set_start_type(&n, st),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_svc_wait_for_state_sync(
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] target_state: Win32Input<ServiceStateArg>,
    #[scoped] timeout_ms: Win32Input<ServiceTimeoutArg>,
) -> Win32Outcome {
    match (
        name.into_result(),
        target_state.into_result(),
        timeout_ms.into_result(),
    ) {
        (Ok(StrArg(n)), Ok(ServiceStateArg(st)), Ok(ServiceTimeoutArg(ms))) => {
            Win32Outcome::from_res(
                service::wait_for_state(&n, st, ms),
                Win32Payload::ServiceStatus,
            )
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_svc_wait_for_state(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] target_state: Win32Input<ServiceStateArg>,
    #[scoped] timeout_ms: Win32Input<ServiceTimeoutArg>,
) -> Win32Outcome {
    match (
        name.into_result(),
        target_state.into_result(),
        timeout_ms.into_result(),
    ) {
        (Ok(StrArg(n)), Ok(ServiceStateArg(st)), Ok(ServiceTimeoutArg(ms))) => {
            let clamped = ms.min(MAX_WAIT_TIMEOUT_MS);
            let deadline =
                tokio::time::Instant::now() + std::time::Duration::from_millis(u64::from(clamped));
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let _cancel_guard = ServiceWaitCancelGuard(std::sync::Arc::clone(&cancel));
            match wait_until_async(&state, &n, st, deadline, cancel).await {
                Ok(status) => Win32Outcome(Ok(Win32Payload::ServiceStatus(status))),
                Err(e) => Win32Outcome(Err(e)),
            }
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

// ---------- vael:win32/scheduler ----------

#[op2]
#[scoped]
fn op_vael_win32_sched_build_xml(#[scoped] opts: Win32Input<RegisterTaskOptsArg>) -> Win32Outcome {
    match opts.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(RegisterTaskOptsArg(o)) => {
            Win32Outcome::from_res(scheduler::build_task_xml(&o), Win32Payload::Str)
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_sched_parse_xml(
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] xml: Win32Input<StrArg>,
) -> Win32Outcome {
    match (name.into_result(), xml.into_result()) {
        (Ok(StrArg(n)), Ok(StrArg(x))) => {
            Win32Outcome::from_res(scheduler::parse_task_xml(&n, &x), Win32Payload::TaskInfo)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_sched_list_sync() -> Win32Outcome {
    Win32Outcome::from_res(scheduler::list(), Win32Payload::TaskList)
}
#[op2]
async fn op_vael_win32_sched_list(state: Rc<RefCell<OpState>>) -> Win32Outcome {
    run_blocking(state, scheduler::list, Win32Payload::TaskList).await
}

#[op2]
#[scoped]
fn op_vael_win32_sched_get_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(scheduler::get(&n), Win32Payload::TaskInfo),
    }
}
#[op2]
async fn op_vael_win32_sched_get(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(state, move || scheduler::get(&n), Win32Payload::TaskInfo).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_sched_register_sync(
    #[scoped] opts: Win32Input<RegisterTaskOptsArg>,
    #[scoped] reg_opts: Win32Input<RegisterOptsForceArg>,
) -> Win32Outcome {
    match (opts.into_result(), reg_opts.into_result()) {
        (Ok(RegisterTaskOptsArg(o)), Ok(RegisterOptsForceArg(f))) => {
            Win32Outcome::from_res(scheduler::register(&o, f), |()| Win32Payload::Unit)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_sched_register(
    state: Rc<RefCell<OpState>>,
    #[scoped] opts: Win32Input<RegisterTaskOptsArg>,
    #[scoped] reg_opts: Win32Input<RegisterOptsForceArg>,
) -> Win32Outcome {
    match (opts.into_result(), reg_opts.into_result()) {
        (Ok(RegisterTaskOptsArg(o)), Ok(RegisterOptsForceArg(f))) => {
            run_blocking(
                state,
                move || scheduler::register(&o, f),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_sched_register_xml_sync(
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] xml: Win32Input<StrArg>,
    #[scoped] reg_opts: Win32Input<RegisterOptsForceArg>,
) -> Win32Outcome {
    match (
        name.into_result(),
        xml.into_result(),
        reg_opts.into_result(),
    ) {
        (Ok(StrArg(n)), Ok(StrArg(x)), Ok(RegisterOptsForceArg(f))) => {
            Win32Outcome::from_res(scheduler::register_xml(&n, &x, f), |()| Win32Payload::Unit)
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_sched_register_xml(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] xml: Win32Input<StrArg>,
    #[scoped] reg_opts: Win32Input<RegisterOptsForceArg>,
) -> Win32Outcome {
    match (
        name.into_result(),
        xml.into_result(),
        reg_opts.into_result(),
    ) {
        (Ok(StrArg(n)), Ok(StrArg(x)), Ok(RegisterOptsForceArg(f))) => {
            run_blocking(
                state,
                move || scheduler::register_xml(&n, &x, f),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_sched_delete_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(scheduler::delete(&n), |()| Win32Payload::Unit),
    }
}
#[op2]
async fn op_vael_win32_sched_delete(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(
                state,
                move || scheduler::delete(&n),
                |()| Win32Payload::Unit,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_sched_run_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(scheduler::run(&n), |()| Win32Payload::Unit),
    }
}
#[op2]
async fn op_vael_win32_sched_run(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(state, move || scheduler::run(&n), |()| Win32Payload::Unit).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_sched_stop_sync(#[scoped] name: Win32Input<StrArg>) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => Win32Outcome::from_res(scheduler::stop(&n), |()| Win32Payload::Unit),
    }
}
#[op2]
async fn op_vael_win32_sched_stop(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
) -> Win32Outcome {
    match name.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(n)) => {
            run_blocking(state, move || scheduler::stop(&n), |()| Win32Payload::Unit).await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_sched_set_enabled_sync(
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] enabled: Win32Input<BoolArg>,
) -> Win32Outcome {
    match (name.into_result(), enabled.into_result()) {
        (Ok(StrArg(n)), Ok(BoolArg(en))) => {
            Win32Outcome::from_res(scheduler::set_enabled(&n, en), |()| Win32Payload::Unit)
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}
#[op2]
async fn op_vael_win32_sched_set_enabled(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: Win32Input<StrArg>,
    #[scoped] enabled: Win32Input<BoolArg>,
) -> Win32Outcome {
    match (name.into_result(), enabled.into_result()) {
        (Ok(StrArg(n)), Ok(BoolArg(en))) => {
            run_blocking(
                state,
                move || scheduler::set_enabled(&n, en),
                |()| Win32Payload::Unit,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

deno_core::extension!(
    vaeljs_win32,
    ops = [
        op_vael_win32_cred_is_available,
        op_vael_win32_cred_get_secret,
        op_vael_win32_cred_get_secret_sync,
        op_vael_win32_cred_get_secret_string,
        op_vael_win32_cred_get_secret_string_sync,
        op_vael_win32_cred_save_secret,
        op_vael_win32_cred_save_secret_sync,
        op_vael_win32_cred_remove_secret,
        op_vael_win32_cred_remove_secret_sync,
        op_vael_win32_cred_list_secrets,
        op_vael_win32_cred_list_secrets_sync,
        op_vael_win32_cred_list_accounts,
        op_vael_win32_cred_list_accounts_sync,
        op_vael_win32_reg_is_available,
        op_vael_win32_reg_parse_path,
        op_vael_win32_reg_get_value,
        op_vael_win32_reg_get_value_sync,
        op_vael_win32_reg_set_value,
        op_vael_win32_reg_set_value_sync,
        op_vael_win32_reg_delete_value,
        op_vael_win32_reg_delete_value_sync,
        op_vael_win32_reg_delete_key,
        op_vael_win32_reg_delete_key_sync,
        op_vael_win32_reg_delete_tree,
        op_vael_win32_reg_delete_tree_sync,
        op_vael_win32_reg_list_keys,
        op_vael_win32_reg_list_keys_sync,
        op_vael_win32_reg_list_values,
        op_vael_win32_reg_list_values_sync,
        op_vael_win32_reg_stat_key,
        op_vael_win32_reg_stat_key_sync,
        op_vael_win32_reg_open_key,
        op_vael_win32_reg_open_key_sync,
        op_vael_win32_reg_create_key,
        op_vael_win32_reg_create_key_sync,
        op_vael_win32_reg_key_get_value,
        op_vael_win32_reg_key_get_value_sync,
        op_vael_win32_reg_key_set_value,
        op_vael_win32_reg_key_set_value_sync,
        op_vael_win32_reg_key_delete_value,
        op_vael_win32_reg_key_delete_value_sync,
        op_vael_win32_reg_key_list_keys,
        op_vael_win32_reg_key_list_keys_sync,
        op_vael_win32_reg_key_list_values,
        op_vael_win32_reg_key_list_values_sync,
        op_vael_win32_reg_key_stat,
        op_vael_win32_reg_key_stat_sync,
        op_vael_win32_reg_key_close,
        op_vael_win32_env_is_available,
        op_vael_win32_env_get,
        op_vael_win32_env_get_sync,
        op_vael_win32_env_set,
        op_vael_win32_env_set_sync,
        op_vael_win32_env_set_expand,
        op_vael_win32_env_set_expand_sync,
        op_vael_win32_env_remove,
        op_vael_win32_env_remove_sync,
        op_vael_win32_env_list,
        op_vael_win32_env_list_sync,
        op_vael_win32_env_get_path,
        op_vael_win32_env_get_path_sync,
        op_vael_win32_env_append_path,
        op_vael_win32_env_append_path_sync,
        op_vael_win32_env_prepend_path,
        op_vael_win32_env_prepend_path_sync,
        op_vael_win32_env_remove_path,
        op_vael_win32_env_remove_path_sync,
        op_vael_win32_env_broadcast,
        op_vael_win32_env_broadcast_sync,
        op_vael_win32_acct_is_available,
        op_vael_win32_acct_list_users,
        op_vael_win32_acct_list_users_sync,
        op_vael_win32_acct_get_user,
        op_vael_win32_acct_get_user_sync,
        op_vael_win32_acct_create_user,
        op_vael_win32_acct_create_user_sync,
        op_vael_win32_acct_update_user,
        op_vael_win32_acct_update_user_sync,
        op_vael_win32_acct_delete_user,
        op_vael_win32_acct_delete_user_sync,
        op_vael_win32_acct_list_groups,
        op_vael_win32_acct_list_groups_sync,
        op_vael_win32_acct_get_group,
        op_vael_win32_acct_get_group_sync,
        op_vael_win32_acct_create_group,
        op_vael_win32_acct_create_group_sync,
        op_vael_win32_acct_delete_group,
        op_vael_win32_acct_delete_group_sync,
        op_vael_win32_acct_list_group_members,
        op_vael_win32_acct_list_group_members_sync,
        op_vael_win32_acct_add_group_member,
        op_vael_win32_acct_add_group_member_sync,
        op_vael_win32_acct_remove_group_member,
        op_vael_win32_acct_remove_group_member_sync,
        op_vael_win32_shortcut_is_available,
        op_vael_win32_shortcut_create,
        op_vael_win32_shortcut_create_sync,
        op_vael_win32_shortcut_read,
        op_vael_win32_shortcut_read_sync,
        op_vael_win32_svc_is_available,
        op_vael_win32_svc_list,
        op_vael_win32_svc_list_sync,
        op_vael_win32_svc_status,
        op_vael_win32_svc_status_sync,
        op_vael_win32_svc_config,
        op_vael_win32_svc_config_sync,
        op_vael_win32_svc_start,
        op_vael_win32_svc_start_sync,
        op_vael_win32_svc_stop,
        op_vael_win32_svc_stop_sync,
        op_vael_win32_svc_restart,
        op_vael_win32_svc_restart_sync,
        op_vael_win32_svc_create,
        op_vael_win32_svc_create_sync,
        op_vael_win32_svc_delete,
        op_vael_win32_svc_delete_sync,
        op_vael_win32_svc_set_start_type,
        op_vael_win32_svc_set_start_type_sync,
        op_vael_win32_svc_wait_for_state,
        op_vael_win32_svc_wait_for_state_sync,
        op_vael_win32_sched_is_available,
        op_vael_win32_sched_build_xml,
        op_vael_win32_sched_parse_xml,
        op_vael_win32_sched_list,
        op_vael_win32_sched_list_sync,
        op_vael_win32_sched_get,
        op_vael_win32_sched_get_sync,
        op_vael_win32_sched_register,
        op_vael_win32_sched_register_sync,
        op_vael_win32_sched_register_xml,
        op_vael_win32_sched_register_xml_sync,
        op_vael_win32_sched_delete,
        op_vael_win32_sched_delete_sync,
        op_vael_win32_sched_run,
        op_vael_win32_sched_run_sync,
        op_vael_win32_sched_stop,
        op_vael_win32_sched_stop_sync,
        op_vael_win32_sched_set_enabled,
        op_vael_win32_sched_set_enabled_sync,
    ],
    state = |state| {
        state.put(Win32State::capture());
    },
    docs = "Win32 host integration and PE metadata ops behind `vael:win32/*`."
);
