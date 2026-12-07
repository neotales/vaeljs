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
use vaeljs_std::win32::pe::{PeError, PeVersionInfo, SignatureInfo, VerifySignatureOptions};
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
use vaeljs_std::win32::{
    Win32Error, accounts, cred, env, pe, registry, scheduler, service, shortcut,
};
use zeroize::Zeroizing;

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
const MAX_STRING_ARG_BYTES: usize = 2 * 1024 * 1024;
const MAX_REG_KEY_HANDLES: usize = 4_096;
const MAX_SERVICE_ARGS: usize = 256;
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
    Pe(PeError),
}

impl From<Win32Error> for Win32BindingError {
    fn from(err: Win32Error) -> Self {
        Self::Win32(err)
    }
}

impl From<PeError> for Win32BindingError {
    fn from(err: PeError) -> Self {
        Self::Pe(err)
    }
}

impl Win32BindingError {
    fn error_parts(&self) -> (&'static str, Option<&'static str>, String) {
        match self {
            Self::Type(msg) => ("TypeError", None, (*msg).to_owned()),
            Self::Range(msg) => ("RangeError", None, (*msg).to_owned()),
            Self::Win32(err) => ("Error", Some(err.code_str()), err.to_string()),
            Self::Pe(err) => {
                let code = match err {
                    PeError::TooLarge(_) => "VAEL_WIN32_LIMIT_EXCEEDED",
                    PeError::MissingVersionResource => "VAEL_WIN32_NOT_FOUND",
                    PeError::InvalidHeader(_) | PeError::InvalidVersionResource(_) => {
                        "VAEL_WIN32_INVALID_ARGUMENT"
                    }
                };
                ("Error", Some(code), err.to_string())
            }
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

fn null_obj<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let proto = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, proto.into(), &[], &[])
}

fn set_prop<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: v8::Local<'s, v8::Value>,
) {
    if let Some(k) = v8::String::new(scope, key) {
        obj.create_data_property(scope, k.into(), val);
    }
}

fn set_str<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: &str,
) {
    if let Some(v) = v8::String::new(scope, val) {
        set_prop(scope, obj, key, v.into());
    }
}

fn set_opt_str<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<&str>,
) {
    match val {
        Some(s) => set_str(scope, obj, key, s),
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, key, null);
        }
    }
}

fn set_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: bool,
) {
    let v = v8::Boolean::new(scope, val).into();
    set_prop(scope, obj, key, v);
}

fn set_u64_num<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: u64,
) {
    let v = v8::Number::new(scope, val as f64).into();
    set_prop(scope, obj, key, v);
}

fn set_opt_u64_num<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<u64>,
) {
    match val {
        Some(n) => set_u64_num(scope, obj, key, n),
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, key, null);
        }
    }
}

fn freeze_val<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Value> {
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

fn freeze_str_array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    items: &[String],
) -> v8::Local<'s, v8::Value> {
    let mut elems = Vec::with_capacity(items.len());
    for item in items {
        let s = v8::String::new(scope, item)
            .map(Into::into)
            .unwrap_or_else(|| v8::String::empty(scope).into());
        elems.push(s);
    }
    let arr = v8::Array::new_with_elements(scope, &elems);
    let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    arr.into()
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
    arr.map(Into::into)
        .ok_or(Win32BindingError::Win32(Win32Error::System {
            code: 0,
            message: "failed to allocate Uint8Array".to_owned(),
        }))
}

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    let obj = v8::Object::new(scope);
    obj.get_prototype(scope)
        .ok_or(Win32BindingError::Type("options must be a plain object"))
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
    let Ok(obj) = v8::Local::<v8::Object>::try_from(value) else {
        return Err(Win32BindingError::Type(type_msg));
    };
    let Some(proto) = obj.get_prototype(scope) else {
        return Err(Win32BindingError::Type(type_msg));
    };
    if !proto.is_null() && proto != plain_object_prototype(scope)? {
        return Err(Win32BindingError::Type(type_msg));
    }
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = obj.get_own_property_names(scope, args) else {
        return Err(Win32BindingError::Type(type_msg));
    };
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
        let key = name.to_rust_string_lossy(scope);
        on_field(scope, &key, field_val)?;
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
    let mut buf = Vec::new();
    buf.try_reserve_exact(cap)
        .map_err(|_| Win32BindingError::Range("string buffer allocation failed"))?;
    buf.resize(cap, 0);
    let written = s.write_utf8_v2(scope, &mut buf, v8::WriteFlags::default(), None);
    buf.truncate(written);
    String::from_utf8(buf).map_err(|_| {
        Win32BindingError::Win32(Win32Error::InvalidArgument(
            "string contains an unpaired UTF-16 surrogate".to_owned(),
        ))
    })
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

struct PeBytesArg(Vec<u8>);
impl ParseV8Input for PeBytesArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        // Allow slightly over MAX_PE_BYTES to preserve exact PeError::TooLarge code.
        read_uint8_array(
            scope,
            val,
            "bytes must be a Uint8Array",
            pe::MAX_PE_BYTES + 1,
        )
        .map(Self)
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
                            _ => {
                                return Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
                                "persistence must be 'session', 'local-machine', or 'enterprise'"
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
        Ok(Self(opts))
    }
}

struct SecretBytesArg(Zeroizing<Vec<u8>>);
impl ParseV8Input for SecretBytesArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let bytes = if val.is_string() {
            read_str(
                scope,
                val,
                "secret must be a string or Uint8Array",
                MAX_CREDENTIAL_BLOB_BYTES + 1,
            )?
            .into_bytes()
        } else {
            read_uint8_array(
                scope,
                val,
                "secret must be a string or Uint8Array",
                MAX_CREDENTIAL_BLOB_BYTES + 1,
            )?
        };
        if bytes.len() > MAX_CREDENTIAL_BLOB_BYTES {
            return Err(Win32BindingError::Range(
                "secret exceeds 2560 byte Credential Manager limit",
            ));
        }
        Ok(Self(Zeroizing::new(bytes)))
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
impl ParseV8Input for OpenKeyOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut rights = Rights::Read;
        let mut view = Wow64View::Default;
        parse_options_v8(
            scope,
            val,
            true,
            "options must be a plain object",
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
        parse_options_v8(
            scope,
            val,
            false,
            "value must be a plain object",
            |scope, k, v| {
                match k {
                    "type" => {
                        kind = Some(read_str(scope, v, "value.type must be a string", 32)?);
                    }
                    "value" => payload = Some(v),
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
            "multi-sz" => RegValue::MultiSz(read_string_array(
                scope,
                payload,
                "RegValue.value must be an array of strings",
                MAX_MULTI_SZ_ENTRIES,
            )?),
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
            _ => {
                return Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
                    "RegValue.type must be 'sz', 'expand-sz', 'multi-sz', 'binary', 'dword', or 'qword'"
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

struct VerifySigOptsArg(VerifySignatureOptions);
impl ParseV8Input for VerifySigOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, Win32BindingError> {
        let mut opts = VerifySignatureOptions::default();
        parse_options_v8(
            scope,
            val,
            true,
            "options must be a plain object",
            |scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "revocationCheck" => {
                        opts.revocation_check =
                            read_bool(scope, v, "options.revocationCheck must be a boolean")?;
                    }
                    "disableWeakHashes" => {
                        opts.disable_weak_hashes =
                            read_bool(scope, v, "options.disableWeakHashes must be a boolean")?;
                    }
                    _ => return Err(Win32BindingError::Type("unknown property in options")),
                }
                Ok(())
            },
        )?;
        Ok(Self(opts))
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
                            _ => {
                                return Err(Win32BindingError::Win32(Win32Error::InvalidArgument(
                                    "showCmd must be 'normal', 'maximized', or 'minimized'"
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
        let mut force = true;
        parse_options_v8(
            scope,
            val,
            true,
            "registerOptions must be a plain object",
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
    RegKeyRid(ResourceId),
    CreateKey { rid: ResourceId, created: bool },
    EnvMap(BTreeMap<String, String>),
    PeVersion(PeVersionInfo),
    Signature(SignatureInfo),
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

fn reg_value_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    val: RegValue,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    let obj = null_obj(scope);
    match val {
        RegValue::Sz(s) => {
            set_str(scope, obj, "type", "sz");
            set_str(scope, obj, "value", &s);
        }
        RegValue::ExpandSz(s) => {
            set_str(scope, obj, "type", "expand-sz");
            set_str(scope, obj, "value", &s);
        }
        RegValue::MultiSz(list) => {
            set_str(scope, obj, "type", "multi-sz");
            let arr = freeze_str_array(scope, &list);
            set_prop(scope, obj, "value", arr);
        }
        RegValue::Binary(bytes) => {
            set_str(scope, obj, "type", "binary");
            let u8arr = bytes_to_v8(scope, bytes)?;
            set_prop(scope, obj, "value", u8arr);
        }
        RegValue::Dword(n) => {
            set_str(scope, obj, "type", "dword");
            set_u64_num(scope, obj, "value", u64::from(n));
        }
        RegValue::Qword(n) => {
            set_str(scope, obj, "type", "qword");
            let bi = v8::BigInt::new_from_u64(scope, n);
            set_prop(scope, obj, "value", bi.into());
        }
    }
    Ok(freeze_val(scope, obj))
}

fn cred_entry_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    e: &CredEntry,
) -> v8::Local<'s, v8::Value> {
    let obj = null_obj(scope);
    set_str(scope, obj, "targetName", &e.target_name);
    set_opt_str(scope, obj, "service", e.service.as_deref());
    set_opt_str(scope, obj, "account", e.account.as_deref());
    set_opt_str(scope, obj, "userName", e.user_name.as_deref());
    set_opt_str(scope, obj, "comment", e.comment.as_deref());
    set_str(scope, obj, "persistence", e.persistence.as_str());
    set_opt_u64_num(scope, obj, "lastWrittenUnixMs", e.last_written_unix_ms);
    freeze_val(scope, obj)
}

fn user_to_v8<'s>(scope: &mut v8::PinScope<'s, '_>, u: &LocalUserInfo) -> v8::Local<'s, v8::Value> {
    let obj = null_obj(scope);
    set_str(scope, obj, "name", &u.name);
    set_opt_str(scope, obj, "fullName", u.full_name.as_deref());
    set_opt_str(scope, obj, "comment", u.comment.as_deref());
    set_opt_str(scope, obj, "homeDir", u.home_dir.as_deref());
    set_bool(scope, obj, "disabled", u.disabled);
    set_bool(scope, obj, "passwordCantChange", u.password_cant_change);
    set_bool(scope, obj, "dontExpirePassword", u.dont_expire_password);
    set_bool(scope, obj, "lockout", u.lockout);
    set_u64_num(
        scope,
        obj,
        "passwordAgeSecs",
        u64::from(u.password_age_secs),
    );
    set_u64_num(scope, obj, "privilege", u64::from(u.privilege));
    freeze_val(scope, obj)
}

fn service_status_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    s: &ServiceStatus,
) -> v8::Local<'s, v8::Value> {
    let obj = null_obj(scope);
    set_str(scope, obj, "name", &s.name);
    set_opt_str(scope, obj, "displayName", s.display_name.as_deref());
    set_str(scope, obj, "state", s.state.as_str());
    set_u64_num(scope, obj, "serviceType", u64::from(s.service_type));
    set_u64_num(
        scope,
        obj,
        "controlsAccepted",
        u64::from(s.controls_accepted),
    );
    set_u64_num(scope, obj, "win32ExitCode", u64::from(s.win32_exit_code));
    set_u64_num(
        scope,
        obj,
        "serviceExitCode",
        u64::from(s.service_exit_code),
    );
    set_u64_num(scope, obj, "checkPoint", u64::from(s.check_point));
    set_u64_num(scope, obj, "waitHintMs", u64::from(s.wait_hint_ms));
    set_opt_u64_num(scope, obj, "pid", s.pid.map(u64::from));
    freeze_val(scope, obj)
}

fn task_info_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    t: &ScheduledTaskInfo,
) -> v8::Local<'s, v8::Value> {
    let obj = null_obj(scope);
    set_str(scope, obj, "name", &t.name);
    set_opt_str(scope, obj, "command", t.command.as_deref());
    set_opt_str(scope, obj, "arguments", t.arguments.as_deref());
    set_opt_str(scope, obj, "workingDir", t.working_dir.as_deref());
    set_opt_str(scope, obj, "description", t.description.as_deref());
    set_opt_str(scope, obj, "author", t.author.as_deref());
    set_opt_str(scope, obj, "userId", t.user_id.as_deref());
    set_bool(scope, obj, "enabled", t.enabled);
    set_bool(scope, obj, "runLevelHighest", t.run_level_highest);
    set_str(scope, obj, "rawXml", &t.raw_xml);
    freeze_val(scope, obj)
}

fn pe_version_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    info: &PeVersionInfo,
) -> v8::Local<'s, v8::Value> {
    let obj = null_obj(scope);
    set_u64_num(scope, obj, "machine", u64::from(info.machine));
    set_str(scope, obj, "machineArch", info.machine_arch);
    set_u64_num(scope, obj, "subsystem", u64::from(info.subsystem));
    match &info.fixed {
        Some(f) => {
            let fixed = null_obj(scope);
            set_str(scope, fixed, "fileVersion", &f.file_version_string());
            set_str(scope, fixed, "productVersion", &f.product_version_string());
            set_u64_num(scope, fixed, "fileFlags", u64::from(f.file_flags));
            set_u64_num(scope, fixed, "fileOs", u64::from(f.file_os));
            set_u64_num(scope, fixed, "fileType", u64::from(f.file_type));
            set_u64_num(scope, fixed, "fileSubtype", u64::from(f.file_subtype));
            let fval = freeze_val(scope, fixed);
            set_prop(scope, obj, "fixed", fval);
        }
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, "fixed", null);
        }
    }
    let strings = null_obj(scope);
    for (k, v) in &info.strings {
        set_str(scope, strings, k, v);
    }
    let strings_val = freeze_val(scope, strings);
    set_prop(scope, obj, "strings", strings_val);

    let mut tables = Vec::with_capacity(info.string_tables.len());
    for tbl in &info.string_tables {
        let tobj = null_obj(scope);
        set_str(scope, tobj, "languageCodepage", &tbl.language_codepage);
        let entries = null_obj(scope);
        for (k, v) in &tbl.entries {
            set_str(scope, entries, k, v);
        }
        let entries_val = freeze_val(scope, entries);
        set_prop(scope, tobj, "entries", entries_val);
        tables.push(freeze_val(scope, tobj));
    }
    let tables_arr = v8::Array::new_with_elements(scope, &tables);
    let _ = tables_arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    set_prop(scope, obj, "stringTables", tables_arr.into());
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
                set_bool(scope, out, "ok", false);
                set_str(scope, out, "name", name);
                if let Some(code) = code {
                    set_str(scope, out, "code", code);
                }
                set_str(scope, out, "message", &msg);
                return Ok(out.into());
            }
        };

        let val_res: Result<v8::Local<'a, v8::Value>, Win32BindingError> = (|| match payload {
            Win32Payload::Unit => Ok(v8::undefined(scope).into()),
            Win32Payload::Bool(b) => Ok(v8::Boolean::new(scope, b).into()),
            Win32Payload::Str(s) => Ok(v8::String::new(scope, &s)
                .map(Into::into)
                .unwrap_or_else(|| v8::String::empty(scope).into())),
            Win32Payload::OptStr(opt) => Ok(match opt {
                Some(s) => v8::String::new(scope, &s)
                    .map(Into::into)
                    .unwrap_or_else(|| v8::String::empty(scope).into()),
                None => v8::null(scope).into(),
            }),
            Win32Payload::OptSecretStr(opt) => Ok(match opt {
                Some(s) => v8::String::new(scope, &s)
                    .map(Into::into)
                    .unwrap_or_else(|| v8::String::empty(scope).into()),
                None => v8::null(scope).into(),
            }),
            Win32Payload::StrList(items) => Ok(freeze_str_array(scope, &items)),
            Win32Payload::CredSecret(opt) => match opt {
                None => Ok(v8::null(scope).into()),
                Some(sec) => {
                    let obj = null_obj(scope);
                    set_str(scope, obj, "targetName", &sec.target_name);
                    set_opt_str(scope, obj, "service", sec.service.as_deref());
                    set_opt_str(scope, obj, "account", sec.account.as_deref());
                    set_opt_str(scope, obj, "userName", sec.user_name.as_deref());
                    set_opt_str(scope, obj, "comment", sec.comment.as_deref());
                    set_str(scope, obj, "persistence", sec.persistence.as_str());
                    let bytes = bytes_to_v8(scope, sec.secret.to_vec())?;
                    set_prop(scope, obj, "secret", bytes);
                    set_opt_u64_num(scope, obj, "lastWrittenUnixMs", sec.last_written_unix_ms);
                    Ok(freeze_val(scope, obj))
                }
            },
            Win32Payload::CredEntries(entries) => {
                let elems: Vec<_> = entries.iter().map(|e| cred_entry_to_v8(scope, e)).collect();
                let arr = v8::Array::new_with_elements(scope, &elems);
                let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
                Ok(arr.into())
            }
            Win32Payload::RegPath(p) => {
                let obj = null_obj(scope);
                set_str(scope, obj, "root", p.root.as_str());
                set_str(scope, obj, "subkey", &p.subkey);
                Ok(freeze_val(scope, obj))
            }
            Win32Payload::OptRegValue(opt) => match opt {
                None => Ok(v8::null(scope).into()),
                Some(rv) => reg_value_to_v8(scope, rv),
            },
            Win32Payload::NamedRegValues(items) => {
                let mut elems = Vec::with_capacity(items.len());
                for (name, data) in items {
                    let item = null_obj(scope);
                    set_str(scope, item, "name", &name);
                    let d = reg_value_to_v8(scope, data)?;
                    set_prop(scope, item, "data", d);
                    elems.push(freeze_val(scope, item));
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
                Ok(arr.into())
            }
            Win32Payload::KeyStat(st) => {
                let obj = null_obj(scope);
                set_u64_num(scope, obj, "subkeyCount", u64::from(st.subkey_count));
                set_u64_num(scope, obj, "valueCount", u64::from(st.value_count));
                set_u64_num(scope, obj, "maxSubkeyLen", u64::from(st.max_subkey_len));
                set_u64_num(
                    scope,
                    obj,
                    "maxValueNameLen",
                    u64::from(st.max_value_name_len),
                );
                set_u64_num(scope, obj, "maxValueLen", u64::from(st.max_value_len));
                set_opt_u64_num(scope, obj, "lastWrittenUnixMs", st.last_written_unix_ms);
                Ok(freeze_val(scope, obj))
            }
            Win32Payload::RegKeyRid(rid) => Ok(v8::Integer::new_from_unsigned(scope, rid).into()),
            Win32Payload::CreateKey { rid, created } => {
                let obj = null_obj(scope);
                set_prop(
                    scope,
                    obj,
                    "rid",
                    v8::Integer::new_from_unsigned(scope, rid).into(),
                );
                set_bool(scope, obj, "created", created);
                Ok(obj.into())
            }
            Win32Payload::EnvMap(map) => {
                let obj = null_obj(scope);
                for (k, v) in map {
                    set_str(scope, obj, &k, &v);
                }
                Ok(freeze_val(scope, obj))
            }
            Win32Payload::PeVersion(info) => Ok(pe_version_to_v8(scope, &info)),
            Win32Payload::Signature(sig) => {
                let obj = null_obj(scope);
                set_bool(scope, obj, "valid", sig.valid);
                set_prop(
                    scope,
                    obj,
                    "statusCode",
                    v8::Number::new(scope, f64::from(sig.status_code)).into(),
                );
                set_opt_str(scope, obj, "subject", sig.subject.as_deref());
                set_opt_str(scope, obj, "issuer", sig.issuer.as_deref());
                set_opt_str(scope, obj, "thumbprintSha1", sig.thumbprint_sha1.as_deref());
                Ok(freeze_val(scope, obj))
            }
            Win32Payload::Users(users) => {
                let elems: Vec<_> = users.iter().map(|u| user_to_v8(scope, u)).collect();
                let arr = v8::Array::new_with_elements(scope, &elems);
                let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
                Ok(arr.into())
            }
            Win32Payload::OptUser(opt) => Ok(match opt {
                None => v8::null(scope).into(),
                Some(u) => user_to_v8(scope, &u),
            }),
            Win32Payload::Groups(groups) => {
                let mut elems = Vec::with_capacity(groups.len());
                for g in groups {
                    let obj = null_obj(scope);
                    set_str(scope, obj, "name", &g.name);
                    set_opt_str(scope, obj, "comment", g.comment.as_deref());
                    elems.push(freeze_val(scope, obj));
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
                Ok(arr.into())
            }
            Win32Payload::OptGroup(opt) => Ok(match opt {
                None => v8::null(scope).into(),
                Some(g) => {
                    let obj = null_obj(scope);
                    set_str(scope, obj, "name", &g.name);
                    set_opt_str(scope, obj, "comment", g.comment.as_deref());
                    freeze_val(scope, obj)
                }
            }),
            Win32Payload::GroupMembers(members) => {
                let mut elems = Vec::with_capacity(members.len());
                for m in members {
                    let obj = null_obj(scope);
                    set_str(scope, obj, "domainAndName", &m.domain_and_name);
                    elems.push(freeze_val(scope, obj));
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
                Ok(arr.into())
            }
            Win32Payload::Shortcut(s) => {
                let obj = null_obj(scope);
                set_str(scope, obj, "path", &s.path);
                set_str(scope, obj, "target", &s.target);
                set_str(scope, obj, "arguments", &s.arguments);
                set_str(scope, obj, "workingDir", &s.working_dir);
                set_str(scope, obj, "description", &s.description);
                set_str(scope, obj, "iconLocation", &s.icon_location);
                set_prop(
                    scope,
                    obj,
                    "iconIndex",
                    v8::Number::new(scope, f64::from(s.icon_index)).into(),
                );
                set_u64_num(scope, obj, "hotkey", u64::from(s.hotkey));
                let cmd = match s.show_cmd {
                    ShortcutShowCmd::Normal => "normal",
                    ShortcutShowCmd::Maximized => "maximized",
                    ShortcutShowCmd::Minimized => "minimized",
                };
                set_str(scope, obj, "showCmd", cmd);
                Ok(freeze_val(scope, obj))
            }
            Win32Payload::ServiceList(list) => {
                let elems: Vec<_> = list
                    .iter()
                    .map(|s| service_status_to_v8(scope, s))
                    .collect();
                let arr = v8::Array::new_with_elements(scope, &elems);
                let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
                Ok(arr.into())
            }
            Win32Payload::ServiceStatus(st) => Ok(service_status_to_v8(scope, &st)),
            Win32Payload::ServiceConfig(cfg) => {
                let obj = null_obj(scope);
                set_str(scope, obj, "name", &cfg.name);
                set_str(scope, obj, "displayName", &cfg.display_name);
                set_str(scope, obj, "binaryPath", &cfg.binary_path);
                set_str(scope, obj, "startType", cfg.start_type.as_str());
                set_u64_num(scope, obj, "errorControl", u64::from(cfg.error_control));
                set_u64_num(scope, obj, "serviceType", u64::from(cfg.service_type));
                set_opt_str(
                    scope,
                    obj,
                    "loadOrderGroup",
                    cfg.load_order_group.as_deref(),
                );
                set_opt_str(scope, obj, "account", cfg.account.as_deref());
                Ok(freeze_val(scope, obj))
            }
            Win32Payload::TaskList(list) => {
                let mut elems = Vec::with_capacity(list.len());
                for t in list {
                    let obj = null_obj(scope);
                    set_str(scope, obj, "name", &t.name);
                    set_opt_str(scope, obj, "nextRunTime", t.next_run_time.as_deref());
                    set_opt_str(scope, obj, "status", t.status.as_deref());
                    elems.push(freeze_val(scope, obj));
                }
                let arr = v8::Array::new_with_elements(scope, &elems);
                let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
                Ok(arr.into())
            }
            Win32Payload::TaskInfo(info) => Ok(task_info_to_v8(scope, &info)),
        })();

        match val_res {
            Ok(v) => {
                set_bool(scope, out, "ok", true);
                set_prop(scope, out, "value", v);
            }
            Err(err) => {
                let (name, code, msg) = err.error_parts();
                set_bool(scope, out, "ok", false);
                set_str(scope, out, "name", name);
                if let Some(code) = code {
                    set_str(scope, out, "code", code);
                }
                set_str(scope, out, "message", &msg);
            }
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
fn op_vael_win32_pe_is_available() -> bool {
    pe::is_available()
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
    state: &mut OpState,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<OpenKeyOptsArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(OpenKeyOptsArg { rights, view })) => {
            if let Err(e) = acquire_reg_key_slot(state) {
                return Win32Outcome(Err(e));
            }
            match registry::open_key(r, &s, rights, view) {
                Ok(key) => {
                    let rid = state.resource_table.add(RegistryKeyResource {
                        inner: Arc::new(Mutex::new(Some(key))),
                    });
                    Win32Outcome(Ok(Win32Payload::RegKeyRid(rid)))
                }
                Err(e) => {
                    release_reg_key_slot(state);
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
            if let Err(e) = acquire_reg_key_slot(&mut state.borrow_mut()) {
                return Win32Outcome(Err(e));
            }
            let handle =
                match spawn_blocking_win32(&state, move || registry::open_key(r, &s, rights, view))
                {
                    Ok(h) => h,
                    Err(e) => {
                        release_reg_key_slot(&mut state.borrow_mut());
                        return Win32Outcome(Err(e));
                    }
                };
            match handle.await {
                Ok(Ok(key)) => {
                    let rid = state.borrow_mut().resource_table.add(RegistryKeyResource {
                        inner: Arc::new(Mutex::new(Some(key))),
                    });
                    Win32Outcome(Ok(Win32Payload::RegKeyRid(rid)))
                }
                Ok(Err(e)) => {
                    release_reg_key_slot(&mut state.borrow_mut());
                    Win32Outcome(Err(e.into()))
                }
                Err(join_err) => {
                    release_reg_key_slot(&mut state.borrow_mut());
                    Win32Outcome(Err(Win32BindingError::Win32(Win32Error::System {
                        code: 0,
                        message: format!("worker panicked: {join_err}"),
                    })))
                }
            }
        }
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_reg_create_key_sync(
    state: &mut OpState,
    #[scoped] root: Win32Input<RootKeyArg>,
    #[scoped] subkey: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<OpenKeyOptsArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(OpenKeyOptsArg { rights, view })) => {
            if let Err(e) = acquire_reg_key_slot(state) {
                return Win32Outcome(Err(e));
            }
            match registry::create_key(r, &s, rights, view) {
                Ok((key, created)) => {
                    let rid = state.resource_table.add(RegistryKeyResource {
                        inner: Arc::new(Mutex::new(Some(key))),
                    });
                    Win32Outcome(Ok(Win32Payload::CreateKey { rid, created }))
                }
                Err(e) => {
                    release_reg_key_slot(state);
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
    #[scoped] opts: Win32Input<OpenKeyOptsArg>,
) -> Win32Outcome {
    match (root.into_result(), subkey.into_result(), opts.into_result()) {
        (Ok(RootKeyArg(r)), Ok(StrArg(s)), Ok(OpenKeyOptsArg { rights, view })) => {
            if let Err(e) = acquire_reg_key_slot(&mut state.borrow_mut()) {
                return Win32Outcome(Err(e));
            }
            let handle = match spawn_blocking_win32(&state, move || {
                registry::create_key(r, &s, rights, view)
            }) {
                Ok(h) => h,
                Err(e) => {
                    release_reg_key_slot(&mut state.borrow_mut());
                    return Win32Outcome(Err(e));
                }
            };
            match handle.await {
                Ok(Ok((key, created))) => {
                    let rid = state.borrow_mut().resource_table.add(RegistryKeyResource {
                        inner: Arc::new(Mutex::new(Some(key))),
                    });
                    Win32Outcome(Ok(Win32Payload::CreateKey { rid, created }))
                }
                Ok(Err(e)) => {
                    release_reg_key_slot(&mut state.borrow_mut());
                    Win32Outcome(Err(e.into()))
                }
                Err(join_err) => {
                    release_reg_key_slot(&mut state.borrow_mut());
                    Win32Outcome(Err(Win32BindingError::Win32(Win32Error::System {
                        code: 0,
                        message: format!("worker panicked: {join_err}"),
                    })))
                }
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

// ---------- vael:win32/pe ----------

#[op2]
#[scoped]
fn op_vael_win32_pe_parse(#[scoped] bytes: Win32Input<PeBytesArg>) -> Win32Outcome {
    match bytes.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(PeBytesArg(b)) => {
            Win32Outcome::from_res(pe::parse_pe_version(&b), Win32Payload::PeVersion)
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_pe_read_sync(#[scoped] path: Win32Input<StrArg>) -> Win32Outcome {
    match path.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(p)) => Win32Outcome::from_res(
            pe::read_version_info(PathBuf::from(p).as_path()),
            Win32Payload::PeVersion,
        ),
    }
}

#[op2]
async fn op_vael_win32_pe_read(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: Win32Input<StrArg>,
) -> Win32Outcome {
    match path.into_result() {
        Err(e) => Win32Outcome(Err(e)),
        Ok(StrArg(p)) => {
            run_blocking(
                state,
                move || pe::read_version_info(PathBuf::from(p).as_path()),
                Win32Payload::PeVersion,
            )
            .await
        }
    }
}

#[op2]
#[scoped]
fn op_vael_win32_pe_verify_sync(
    #[scoped] path: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<VerifySigOptsArg>,
) -> Win32Outcome {
    match (path.into_result(), opts.into_result()) {
        (Ok(StrArg(p)), Ok(VerifySigOptsArg(o))) => Win32Outcome::from_res(
            pe::verify_signature(PathBuf::from(p).as_path(), o),
            Win32Payload::Signature,
        ),
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_pe_verify(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<VerifySigOptsArg>,
) -> Win32Outcome {
    match (path.into_result(), opts.into_result()) {
        (Ok(StrArg(p)), Ok(VerifySigOptsArg(o))) => {
            run_blocking(
                state,
                move || pe::verify_signature(PathBuf::from(p).as_path(), o),
                Win32Payload::Signature,
            )
            .await
        }
        (Err(e), _) | (_, Err(e)) => Win32Outcome(Err(e)),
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
            run_blocking(
                state,
                move || service::restart(&n, ms),
                Win32Payload::ServiceStatus,
            )
            .await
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
            run_blocking(
                state,
                move || service::wait_for_state(&n, st, ms),
                Win32Payload::ServiceStatus,
            )
            .await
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
        op_vael_win32_pe_is_available,
        op_vael_win32_pe_parse,
        op_vael_win32_pe_read,
        op_vael_win32_pe_read_sync,
        op_vael_win32_pe_verify,
        op_vael_win32_pe_verify_sync,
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
