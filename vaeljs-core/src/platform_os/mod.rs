//! Shared V8 binding helpers and submodule registry for Wave 4 platform OS
//! extensions (`vael:unix/*`, `vael:linux/*`, `vael:darwin/*`,
//! `vael:freebsd/*`, `vael:os/keyring`, `vael:os/service`).
//!
//! All pure-Rust parsing, validation, and host integrations live in
//! [`vaeljs_std`]. This module strictly validates V8 inputs (rejecting
//! `Proxy`, `Function`, `Array`, non-plain prototypes, accessors, symbol keys,
//! and detached/`SharedArrayBuffer` views), dispatches async operations onto
//! `tokio::task::spawn_blocking`, and converts results cleanly to JS outcomes.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::rc::Rc;

use deno_core::{FromV8, OpState, ToV8, v8};
use deno_error::JsErrorBox;

#[cfg(feature = "vael-darwin")]
pub(crate) mod darwin;
#[cfg(feature = "vael-freebsd")]
pub(crate) mod freebsd;
#[cfg(feature = "vael-linux")]
pub(crate) mod linux;
#[cfg(feature = "vael-os-facades")]
pub(crate) mod os_facades;
#[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
pub(crate) mod unix;

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd"
))]
pub(crate) const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
pub(crate) const MAX_STRING_ARG_BYTES: usize = 2 * 1024 * 1024;
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) const MAX_SECRET_ARG_BYTES: usize = 1024 * 1024;

pub(crate) struct PlatformOsState {
    pub(crate) driver: Option<tokio::runtime::Handle>,
}

impl PlatformOsState {
    pub(crate) fn capture() -> Self {
        Self {
            driver: tokio::runtime::Handle::try_current().ok(),
        }
    }
}

#[derive(Debug)]
pub(crate) enum BindingError {
    Type(&'static str),
    Range(&'static str),
    Coded { code: &'static str, message: String },
}

impl BindingError {
    pub(crate) fn coded(code: &'static str, message: impl Into<String>) -> Self {
        Self::Coded {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn error_parts(&self) -> (&'static str, Option<&'static str>, String) {
        match self {
            Self::Type(msg) => ("TypeError", None, (*msg).to_owned()),
            Self::Range(msg) => ("RangeError", None, (*msg).to_owned()),
            Self::Coded { code, message } => ("Error", Some(*code), message.clone()),
        }
    }
}

#[cfg(feature = "vael-unix")]
impl From<vaeljs_std::unix::UnixError> for BindingError {
    fn from(err: vaeljs_std::unix::UnixError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "vael-linux")]
impl From<vaeljs_std::linux::LinuxError> for BindingError {
    fn from(err: vaeljs_std::linux::LinuxError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "vael-darwin")]
impl From<vaeljs_std::darwin::DarwinError> for BindingError {
    fn from(err: vaeljs_std::darwin::DarwinError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "vael-freebsd")]
impl From<vaeljs_std::freebsd::FreeBsdError> for BindingError {
    fn from(err: vaeljs_std::freebsd::FreeBsdError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "vael-os-facades")]
impl From<vaeljs_std::os_facades::keyring::KeyringError> for BindingError {
    fn from(err: vaeljs_std::os_facades::keyring::KeyringError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "vael-os-facades")]
impl From<vaeljs_std::os_facades::service::ServiceError> for BindingError {
    fn from(err: vaeljs_std::os_facades::service::ServiceError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

pub(crate) async fn run_blocking<F, T, E>(
    state: Rc<RefCell<OpState>>,
    system_code: &'static str,
    work: F,
) -> JsOutcome<T>
where
    F: FnOnce() -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: Into<BindingError> + Send + 'static,
{
    let handle = if tokio::runtime::Handle::try_current().is_ok() {
        tokio::task::spawn_blocking(work)
    } else {
        let driver = state
            .borrow()
            .try_borrow::<PlatformOsState>()
            .and_then(|s| s.driver.clone());
        match driver {
            Some(driver) => driver.spawn_blocking(work),
            None => {
                return JsOutcome(Err(BindingError::coded(
                    system_code,
                    "async OS operation requires a Tokio runtime",
                )));
            }
        }
    };
    match handle.await {
        Ok(res) => JsOutcome(res.map_err(Into::into)),
        Err(join_err) => JsOutcome(Err(BindingError::coded(
            system_code,
            format!("worker panicked: {join_err}"),
        ))),
    }
}

pub(crate) trait ToV8Payload {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError>;
}

pub(crate) struct JsOutcome<T>(pub(crate) Result<T, BindingError>);

impl<T> JsOutcome<T> {
    pub(crate) fn from_res<E: Into<BindingError>>(res: Result<T, E>) -> Self {
        Self(res.map_err(Into::into))
    }
}

impl<'a, T: ToV8Payload> ToV8<'a> for JsOutcome<T> {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let out = null_obj(scope);
        match self.0 {
            Ok(payload) => match payload.to_v8_payload(scope) {
                Ok(val) => {
                    set_bool(scope, out, "ok", true);
                    set_prop(scope, out, "value", val);
                    Ok(out.into())
                }
                Err(err) => {
                    let (name, code, msg) = err.error_parts();
                    set_bool(scope, out, "ok", false);
                    set_str(scope, out, "name", name);
                    if let Some(code) = code {
                        set_str(scope, out, "code", code);
                    }
                    set_str(scope, out, "message", &msg);
                    Ok(out.into())
                }
            },
            Err(err) => {
                let (name, code, msg) = err.error_parts();
                set_bool(scope, out, "ok", false);
                set_str(scope, out, "name", name);
                if let Some(code) = code {
                    set_str(scope, out, "code", code);
                }
                set_str(scope, out, "message", &msg);
                Ok(out.into())
            }
        }
    }
}

impl ToV8Payload for () {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(v8::undefined(scope).into())
    }
}

impl ToV8Payload for bool {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(v8::Boolean::new(scope, self).into())
    }
}

#[cfg(any(feature = "vael-unix", feature = "vael-freebsd"))]
impl ToV8Payload for i32 {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(v8::Number::new(scope, f64::from(self)).into())
    }
}

#[cfg(feature = "vael-unix")]
impl ToV8Payload for u32 {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(v8::Number::new(scope, f64::from(self)).into())
    }
}

#[cfg(feature = "vael-unix")]
impl ToV8Payload for Vec<u32> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<v8::Local<'a, v8::Value>> = self
            .into_iter()
            .map(|n| v8::Number::new(scope, f64::from(n)).into())
            .collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

#[cfg(feature = "vael-linux")]
impl ToV8Payload for Option<u64> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            Some(v) => v8::Number::new(scope, v as f64).into(),
            None => v8::null(scope).into(),
        })
    }
}

#[cfg(feature = "vael-darwin")]
impl ToV8Payload for String {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(v8::String::new(scope, &self)
            .map(Into::into)
            .unwrap_or_else(|| v8::String::empty(scope).into()))
    }
}

#[cfg(any(feature = "vael-freebsd", feature = "vael-unix"))]
impl ToV8Payload for Option<String> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            Some(s) => v8::String::new(scope, &s)
                .map(Into::into)
                .unwrap_or_else(|| v8::String::empty(scope).into()),
            None => v8::null(scope).into(),
        })
    }
}

impl ToV8Payload for Vec<String> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(freeze_str_array(scope, &self))
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
impl ToV8Payload for Option<zeroize::Zeroizing<Vec<u8>>> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        match self {
            None => Ok(v8::null(scope).into()),
            Some(mut bytes) => {
                let raw = std::mem::take(&mut *bytes);
                bytes_to_v8(scope, raw)
            }
        }
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
impl ToV8Payload for Option<zeroize::Zeroizing<String>> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            None => v8::null(scope).into(),
            Some(s) => v8::String::new(scope, &s)
                .map(Into::into)
                .unwrap_or_else(|| v8::String::empty(scope).into()),
        })
    }
}

pub(crate) trait ParseV8Input: Sized {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError>;
}

pub(crate) struct JsInput<T>(pub(crate) Result<T, BindingError>);

impl<T> JsInput<T> {
    pub(crate) fn into_result(self) -> Result<T, BindingError> {
        self.0
    }
}

impl<'a, T: ParseV8Input> FromV8<'a> for JsInput<T> {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(T::parse_v8(scope, value)))
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
#[allow(dead_code)]
pub(crate) struct StrArg(pub(crate) String);
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
impl ParseV8Input for StrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        read_str(
            scope,
            val,
            "argument must be a string",
            MAX_STRING_ARG_BYTES,
        )
        .map(Self)
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) struct OptStrArg(pub(crate) Option<String>);
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
impl ParseV8Input for OptStrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        read_opt_str(
            scope,
            val,
            "argument must be a string",
            MAX_STRING_ARG_BYTES,
        )
        .map(Self)
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) struct SecretBytesArg(pub(crate) zeroize::Zeroizing<Vec<u8>>);
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
impl ParseV8Input for SecretBytesArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_string() {
            let s = read_str(
                scope,
                val,
                "secret must be a string or Uint8Array",
                MAX_SECRET_ARG_BYTES,
            )?;
            return Ok(Self(zeroize::Zeroizing::new(s.into_bytes())));
        }
        read_uint8_array(
            scope,
            val,
            "secret must be a string or Uint8Array",
            MAX_SECRET_ARG_BYTES,
        )
        .map(|b| Self(zeroize::Zeroizing::new(b)))
    }
}

pub(crate) fn null_obj<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let proto = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, proto.into(), &[], &[])
}

pub(crate) fn set_prop<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: v8::Local<'s, v8::Value>,
) {
    if let Some(k) = v8::String::new(scope, key) {
        obj.create_data_property(scope, k.into(), val);
    }
}

pub(crate) fn set_str<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: &str,
) {
    if let Some(v) = v8::String::new(scope, val) {
        set_prop(scope, obj, key, v.into());
    }
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
pub(crate) fn set_opt_str<'s>(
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

pub(crate) fn set_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: bool,
) {
    let v = v8::Boolean::new(scope, val).into();
    set_prop(scope, obj, key, v);
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
pub(crate) fn set_u64_num<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: u64,
) {
    let v = v8::Number::new(scope, val as f64).into();
    set_prop(scope, obj, key, v);
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-os-facades"
))]
pub(crate) fn set_opt_u64_num<'s>(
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

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd"
))]
pub(crate) fn set_i64_num<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: i64,
) {
    let v = v8::Number::new(scope, val as f64).into();
    set_prop(scope, obj, key, v);
}

#[cfg(feature = "vael-darwin")]
pub(crate) fn set_opt_i64_num<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<i64>,
) {
    match val {
        Some(n) => set_i64_num(scope, obj, key, n),
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, key, null);
        }
    }
}

#[cfg(feature = "vael-os-facades")]
pub(crate) fn set_opt_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<bool>,
) {
    match val {
        Some(b) => set_bool(scope, obj, key, b),
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, key, null);
        }
    }
}

pub(crate) fn freeze_val<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Value> {
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

pub(crate) fn freeze_str_array<'s>(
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

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd"
))]
pub(crate) fn freeze_str_map<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    map: &std::collections::BTreeMap<String, String>,
) -> v8::Local<'s, v8::Value> {
    let obj = null_obj(scope);
    for (k, v) in map {
        set_str(scope, obj, k, v);
    }
    freeze_val(scope, obj)
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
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
        .ok_or_else(|| BindingError::coded("VAEL_SYSTEM", "failed to allocate Uint8Array"))
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let obj = v8::Object::new(scope);
    obj.get_prototype(scope)
        .ok_or(BindingError::Type("options must be a plain object"))
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) fn own_descriptor_bool(
    scope: &v8::PinScope<'_, '_>,
    desc: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, BindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(BindingError::Type("options must be a plain object"));
    };
    if !desc.has_own_property(scope, key.into()).unwrap_or(false) {
        return Ok(false);
    }
    let Some(val) = desc.get(scope, key.into()) else {
        return Err(BindingError::Type("options must be a plain object"));
    };
    Ok(val.boolean_value(scope))
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    desc: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, BindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(BindingError::Type("options must be a plain object"));
    };
    if !desc.has_own_property(scope, key.into()).unwrap_or(false) {
        return Ok(None);
    }
    desc.get(scope, key.into())
        .map(Some)
        .ok_or(BindingError::Type("options must be a plain object"))
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) fn parse_options_v8<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    allow_undefined: bool,
    type_msg: &'static str,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingError>,
) -> Result<(), BindingError> {
    if value.is_undefined() {
        return if allow_undefined {
            Ok(())
        } else {
            Err(BindingError::Type(type_msg))
        };
    }
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(BindingError::Type(type_msg));
    }
    let Ok(obj) = v8::Local::<v8::Object>::try_from(value) else {
        return Err(BindingError::Type(type_msg));
    };
    let Some(proto) = obj.get_prototype(scope) else {
        return Err(BindingError::Type(type_msg));
    };
    if !proto.is_null() && proto != plain_object_prototype(scope)? {
        return Err(BindingError::Type(type_msg));
    }
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = obj.get_own_property_names(scope, args) else {
        return Err(BindingError::Type(type_msg));
    };
    for i in 0..names.length() {
        let Some(name_val) = names.get_index(scope, i) else {
            return Err(BindingError::Type(type_msg));
        };
        if name_val.is_symbol() {
            return Err(BindingError::Type(
                "options must not contain symbol properties",
            ));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_val) else {
            return Err(BindingError::Type(type_msg));
        };
        let Some(desc_val) = obj.get_own_property_descriptor(scope, name) else {
            return Err(BindingError::Type(type_msg));
        };
        let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
            return Err(BindingError::Type(type_msg));
        };
        if !own_descriptor_bool(scope, desc, "enumerable")? {
            return Err(BindingError::Type(
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, desc, "get")?.is_some()
            || own_descriptor_field(scope, desc, "set")?.is_some()
        {
            return Err(BindingError::Type(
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

pub(crate) fn read_str_with_code(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
    limit_code: &'static str,
    invalid_code: &'static str,
) -> Result<String, BindingError> {
    if !val.is_string() {
        return Err(BindingError::Type(type_msg));
    }
    let s = v8::Local::<v8::String>::try_from(val).map_err(|_| BindingError::Type(type_msg))?;
    let len = s.utf8_length(scope);
    if len > max_bytes {
        return Err(BindingError::coded(
            limit_code,
            "string argument exceeds maximum byte limit",
        ));
    }
    let cap = len
        .checked_add(4)
        .ok_or(BindingError::Range("string length overflow"))?;
    let mut buf = Vec::new();
    buf.try_reserve_exact(cap)
        .map_err(|_| BindingError::Range("string buffer allocation failed"))?;
    buf.resize(cap, 0);
    let written = s.write_utf8_v2(scope, &mut buf, v8::WriteFlags::default(), None);
    buf.truncate(written);
    String::from_utf8(buf).map_err(|_| {
        BindingError::coded(invalid_code, "string contains an unpaired UTF-16 surrogate")
    })
}

pub(crate) fn read_str(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<String, BindingError> {
    read_str_with_code(
        scope,
        val,
        type_msg,
        max_bytes,
        "VAEL_LIMIT_EXCEEDED",
        "VAEL_INVALID_ARGUMENT",
    )
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) fn read_opt_str(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<Option<String>, BindingError> {
    if val.is_undefined() || val.is_null() {
        Ok(None)
    } else {
        read_str(scope, val, type_msg, max_bytes).map(Some)
    }
}

#[cfg(any(feature = "vael-unix", feature = "vael-darwin"))]
pub(crate) fn read_bool(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<bool, BindingError> {
    if !val.is_boolean() {
        return Err(BindingError::Type(type_msg));
    }
    Ok(val.boolean_value(scope))
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-freebsd"
))]
pub(crate) fn read_int_range(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    min: i64,
    max: i64,
    type_msg: &'static str,
    range_msg: &'static str,
) -> Result<i64, BindingError> {
    if !val.is_number() {
        return Err(BindingError::Type(type_msg));
    }
    let Some(num) = val.number_value(scope) else {
        return Err(BindingError::Type(type_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || num.abs() > MAX_SAFE_INTEGER_F64 {
        return Err(BindingError::Range(range_msg));
    }
    let int_val = num as i64;
    if int_val < min || int_val > max {
        return Err(BindingError::Range(range_msg));
    }
    Ok(int_val)
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) fn read_uint8_array_with_code(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
    limit_code: &'static str,
) -> Result<Vec<u8>, BindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(val) else {
        return Err(BindingError::Type(type_msg));
    };
    let Some(buf) = view.buffer(scope) else {
        return Err(BindingError::Type("Uint8Array buffer is detached"));
    };
    if buf.was_detached() {
        return Err(BindingError::Type("Uint8Array buffer is detached"));
    }
    let store = buf.get_backing_store();
    if store.is_shared() {
        return Err(BindingError::Type(
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    if store.is_resizable_by_user_javascript() {
        return Err(BindingError::Type(
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    let len = view.byte_length();
    if len > max_bytes {
        return Err(BindingError::coded(
            limit_code,
            "byte buffer exceeds maximum allowed size",
        ));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| BindingError::Range("failed to allocate byte buffer"))?;
    bytes.resize(len, 0);
    if len > 0 && view.copy_contents(&mut bytes) != len {
        return Err(BindingError::Type(
            "Uint8Array buffer is detached or out of bounds",
        ));
    }
    Ok(bytes)
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) fn read_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<Vec<u8>, BindingError> {
    read_uint8_array_with_code(scope, val, type_msg, max_bytes, "VAEL_LIMIT_EXCEEDED")
}
