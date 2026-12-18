//! Portable Engine (PE) `VS_VERSIONINFO` parsing ops for
//! `vael:win32/pe` (split from `win32.rs` so the pure-Rust parser is
//! available under the `vael-win32-pe` feature without the native
//! Windows host bindings; see WIN32-14).

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use deno_core::{FromV8, OpState, ToV8, op2, v8};
use deno_error::JsErrorBox;
use vaeljs_std::win32::Win32Error;
use vaeljs_std::win32::pe::{self, PeError, PeVersionInfo, SignatureInfo, VerifySignatureOptions};

const MAX_STRING_ARG_BYTES: usize = 2 * 1024 * 1024;
/// Cumulative options-key byte budget, checked BEFORE any key copy.
const MAX_OPTIONS_KEY_BYTES: usize = 2 * 1024 * 1024;

pub(crate) struct Win32PeState {
    driver: Option<tokio::runtime::Handle>,
}

impl Win32PeState {
    pub(crate) fn capture() -> Self {
        Self {
            driver: tokio::runtime::Handle::try_current().ok(),
        }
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
        .try_borrow::<Win32PeState>()
        .and_then(|s| s.driver.clone());
    if let Some(driver) = driver {
        return Ok(driver.spawn_blocking(work));
    }
    Err(Win32BindingError::Win32(Win32Error::System {
        code: 0,
        message: "async Win32 operation requires a Tokio runtime".to_owned(),
    }))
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
            &["revocationCheck", "disableWeakHashes"],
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

fn pe_version_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    info: &PeVersionInfo,
) -> Result<v8::Local<'s, v8::Value>, Win32BindingError> {
    let obj = null_obj(scope);
    set_u64_num(scope, obj, "machine", u64::from(info.machine))?;
    set_str(scope, obj, "machineArch", info.machine_arch)?;
    set_u64_num(scope, obj, "subsystem", u64::from(info.subsystem))?;
    match &info.fixed {
        Some(f) => {
            let fixed = null_obj(scope);
            set_str(scope, fixed, "fileVersion", &f.file_version_string())?;
            set_str(scope, fixed, "productVersion", &f.product_version_string())?;
            set_u64_num(scope, fixed, "fileFlags", u64::from(f.file_flags))?;
            set_u64_num(scope, fixed, "fileOs", u64::from(f.file_os))?;
            set_u64_num(scope, fixed, "fileType", u64::from(f.file_type))?;
            set_u64_num(scope, fixed, "fileSubtype", u64::from(f.file_subtype))?;
            let fval = freeze_val(scope, fixed)?;
            set_prop(scope, obj, "fixed", fval)?;
        }
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, "fixed", null)?;
        }
    }
    let strings = null_obj(scope);
    for (k, v) in &info.strings {
        set_str(scope, strings, k, v)?;
    }
    let strings_val = freeze_val(scope, strings)?;
    set_prop(scope, obj, "strings", strings_val)?;
    let mut tables = Vec::with_capacity(info.string_tables.len());
    for tbl in &info.string_tables {
        let tobj = null_obj(scope);
        set_str(scope, tobj, "languageCodepage", &tbl.language_codepage)?;
        let entries = null_obj(scope);
        for (k, v) in &tbl.entries {
            set_str(scope, entries, k, v)?;
        }
        let entries_val = freeze_val(scope, entries)?;
        set_prop(scope, tobj, "entries", entries_val)?;
        tables.push(freeze_val(scope, tobj)?);
    }
    let tables_arr = v8::Array::new_with_elements(scope, &tables);
    shield_then(scope, tables_arr.into());
    if tables_arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
        return Err(Win32BindingError::Win32(Win32Error::System {
            code: 0,
            message: "failed to freeze array".to_owned(),
        }));
    }
    set_prop(scope, obj, "stringTables", tables_arr.into())?;
    freeze_val(scope, obj)
}

enum PePayload {
    PeVersion(PeVersionInfo),
    // Constructed only in full `vael-win32` builds (signature
    // verification needs the std `win32` feature).
    #[allow(dead_code)]
    Signature(SignatureInfo),
}

struct PeOutcome(Result<PePayload, Win32BindingError>);

impl PeOutcome {
    fn from_res<T, E: Into<Win32BindingError>>(
        res: Result<T, E>,
        map_ok: impl FnOnce(T) -> PePayload,
    ) -> Self {
        Self(res.map(map_ok).map_err(Into::into))
    }
}

impl<'a> ToV8<'a> for PeOutcome {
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
        let val_res: Result<v8::Local<'a, v8::Value>, Win32BindingError> = (|| match payload {
            PePayload::PeVersion(info) => pe_version_to_v8(scope, &info),
            PePayload::Signature(sig) => {
                let obj = null_obj(scope);
                set_bool(scope, obj, "valid", sig.valid)?;
                set_prop(
                    scope,
                    obj,
                    "statusCode",
                    v8::Number::new(scope, f64::from(sig.status_code)).into(),
                )?;
                set_opt_str(scope, obj, "subject", sig.subject.as_deref())?;
                set_opt_str(scope, obj, "issuer", sig.issuer.as_deref())?;
                set_opt_str(scope, obj, "thumbprintSha1", sig.thumbprint_sha1.as_deref())?;
                freeze_val(scope, obj)
            }
        })();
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
        Ok(out.into())
    }
}

async fn run_blocking<F, T, E>(
    state: Rc<RefCell<OpState>>,
    work: F,
    map_ok: impl FnOnce(T) -> PePayload,
) -> PeOutcome
where
    F: FnOnce() -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: Into<Win32BindingError> + Send + 'static,
{
    match spawn_blocking_win32(&state, work) {
        Err(err) => PeOutcome(Err(err)),
        Ok(handle) => match handle.await {
            Ok(res) => PeOutcome::from_res(res, map_ok),
            Err(join_err) => PeOutcome(Err(Win32BindingError::Win32(Win32Error::System {
                code: 0,
                message: format!("worker panicked: {join_err}"),
            }))),
        },
    }
}

// ---------- vael:win32/pe ----------

#[op2(fast)]
fn op_vael_win32_pe_is_available() -> bool {
    #[cfg(feature = "vael-win32")]
    {
        pe::is_available()
    }
    #[cfg(not(feature = "vael-win32"))]
    {
        false
    }
}

#[op2(fast)]
fn op_vael_win32_pe_can_verify_signature() -> bool {
    #[cfg(feature = "vael-win32")]
    {
        pe::can_verify_signature()
    }
    #[cfg(not(feature = "vael-win32"))]
    {
        false
    }
}

#[op2]
#[scoped]
fn op_vael_win32_pe_parse(#[scoped] bytes: Win32Input<PeBytesArg>) -> PeOutcome {
    match bytes.into_result() {
        Err(e) => PeOutcome(Err(e)),
        Ok(PeBytesArg(b)) => PeOutcome::from_res(pe::parse_pe_version(&b), PePayload::PeVersion),
    }
}

#[op2]
#[scoped]
fn op_vael_win32_pe_read_sync(#[scoped] path: Win32Input<StrArg>) -> PeOutcome {
    match path.into_result() {
        Err(e) => PeOutcome(Err(e)),
        Ok(StrArg(p)) => PeOutcome::from_res(
            pe::read_version_info(PathBuf::from(p).as_path()),
            PePayload::PeVersion,
        ),
    }
}

#[op2]
async fn op_vael_win32_pe_read(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: Win32Input<StrArg>,
) -> PeOutcome {
    match path.into_result() {
        Err(e) => PeOutcome(Err(e)),
        Ok(StrArg(p)) => {
            run_blocking(
                state,
                move || pe::read_version_info(PathBuf::from(p).as_path()),
                PePayload::PeVersion,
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
) -> PeOutcome {
    match (path.into_result(), opts.into_result()) {
        (Ok(StrArg(p)), Ok(VerifySigOptsArg(o))) => {
            #[cfg(feature = "vael-win32")]
            {
                PeOutcome::from_res(
                    pe::verify_signature(PathBuf::from(p).as_path(), o),
                    PePayload::Signature,
                )
            }
            #[cfg(not(feature = "vael-win32"))]
            {
                let _ = (p, o);
                PeOutcome(Err(Win32BindingError::Win32(
                    Win32Error::UnsupportedPlatform,
                )))
            }
        }
        (Err(e), _) | (_, Err(e)) => PeOutcome(Err(e)),
    }
}

#[op2]
async fn op_vael_win32_pe_verify(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: Win32Input<StrArg>,
    #[scoped] opts: Win32Input<VerifySigOptsArg>,
) -> PeOutcome {
    match (path.into_result(), opts.into_result()) {
        (Ok(StrArg(p)), Ok(VerifySigOptsArg(o))) => {
            #[cfg(feature = "vael-win32")]
            {
                run_blocking(
                    state,
                    move || pe::verify_signature(PathBuf::from(p).as_path(), o),
                    PePayload::Signature,
                )
                .await
            }
            #[cfg(not(feature = "vael-win32"))]
            {
                let _ = (state, p, o);
                PeOutcome(Err(Win32BindingError::Win32(
                    Win32Error::UnsupportedPlatform,
                )))
            }
        }
        (Err(e), _) | (_, Err(e)) => PeOutcome(Err(e)),
    }
}

deno_core::extension!(
    vaeljs_win32_pe,
    ops = [
        op_vael_win32_pe_is_available,
        op_vael_win32_pe_can_verify_signature,
        op_vael_win32_pe_parse,
        op_vael_win32_pe_read_sync,
        op_vael_win32_pe_read,
        op_vael_win32_pe_verify_sync,
        op_vael_win32_pe_verify,
    ],
    state = |state| {
        state.put(Win32PeState::capture());
    },
    docs = "Portable PE parsers behind `vael:win32/pe`."
);
