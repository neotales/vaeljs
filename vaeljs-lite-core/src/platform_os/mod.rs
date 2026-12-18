//! Shared QuickJS helpers and Wave 4 platform OS bindings (`vael:unix/*`,
//! `vael:linux/*`, `vael:darwin/*`, `vael:freebsd/*`, `vael:os/keyring`,
//! `vael:os/service`).
//!
//! `vael:darwin/plist` codecs are compiled under `vael-darwin-plist` or
//! `vael-darwin`, are 100% `#![forbid(unsafe_code)]`, and run identically on all
//! native OSes, `virtual-fs`, and `wasm32`. All other 13 host OS modules are
//! compiled strictly under `not(target_arch = "wasm32")` and excluded from
//! `virtual-fs` mode.

// `deny` (not `forbid`) so `shield_then_obj`'s own-property
// check can apply at its single site;
// the other submodule files keep their own `#![forbid(unsafe_code)]`.
#![deny(unsafe_code)]

use rquickjs::{
    Ctx, Exception, Function, Object, Result, String as JsString, Value, object::Property,
};

#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        feature = "vael-unix",
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-freebsd",
        feature = "vael-os-facades"
    )
))]
use rquickjs::Array;

#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-os-facades"
    )
))]
use zeroize::Zeroizing;

use crate::native::freeze_native;
use crate::native::throw_coded_error;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-os-facades"
    )
))]
use crate::native::with_uint8_array_bytes_non_shared;
#[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
use crate::native::{parse_options, parse_options_with_key_limit};

#[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
pub(super) mod darwin;
#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
pub(super) mod darwin_plist;
#[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
pub(super) mod freebsd;
#[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
pub(super) mod linux;
#[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
pub(super) mod os_facades;
#[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
pub(super) mod unix;

#[cfg(any(
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    all(
        not(target_arch = "wasm32"),
        any(
            feature = "vael-unix",
            feature = "vael-linux",
            feature = "vael-freebsd"
        )
    )
))]
pub(super) const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
#[cfg(any(
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-os-facades", not(target_arch = "wasm32"))
))]
pub(super) const MAX_STRING_ARG_BYTES: usize = 2 * 1024 * 1024;
#[cfg(any(
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-darwin", not(target_arch = "wasm32")),
    all(feature = "vael-os-facades", not(target_arch = "wasm32"))
))]
pub(super) const MAX_SECRET_ARG_BYTES: usize = 1024 * 1024;

pub(super) fn define_prop<'js>(
    object: &Object<'js>,
    key: &str,
    value: impl rquickjs::IntoJs<'js>,
) -> Result<()> {
    object.prop(
        key,
        Property::from(value).writable().enumerable().configurable(),
    )
}

pub(super) fn define_method<'js>(
    object: &Object<'js>,
    name: &str,
    func: Function<'js>,
    length: usize,
) -> Result<()> {
    let func = func.with_name(name)?.with_length(length)?;
    define_prop(object, name, func)
}

pub(super) fn new_null_obj<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    crate::native::new_null_proto_object(ctx)
}

/// Shields a resolved value from inherited `then` assimilation:
/// defines an own non-enumerable `then: undefined` (rquickjs
/// `Property::from` with no attribute flags is non-enumerable,
/// non-writable, non-configurable) so Promise resolution reads the
/// own property and never an attacker-installed
/// `Object.prototype.then`. Must be called BEFORE freezing.
///
/// A REAL own `then` property (e.g. a data key named `"then"` in
/// a jail `raw` / systemd `properties` null-prototype map) is
/// never overwritten: those maps cannot inherit
/// `Object.prototype.then`, and shielding applies only when no
/// own `then` exists (matching V8 `shield_then`).
#[allow(unsafe_code)]
pub(super) fn shield_then_obj<'js>(ctx: &Ctx<'js>, obj: &Object<'js>) -> Result<()> {
    // Own-property presence via `JS_GetOwnProperty` with a null
    // descriptor out-param: reports existence without invoking
    // any getter/setter and without taking descriptor ownership.
    // SAFETY: `obj` is a fresh object built by these bindings
    // (never a Proxy); the atom is created and freed exactly once.
    let has_own_then = unsafe {
        let raw = ctx.as_raw().as_ptr();
        let atom = rquickjs::qjs::JS_NewAtom(raw, c"then".as_ptr());
        if atom == rquickjs::qjs::JS_ATOM_NULL {
            return Err(rquickjs::Error::Unknown);
        }
        let status =
            rquickjs::qjs::JS_GetOwnProperty(raw, std::ptr::null_mut(), obj.as_raw(), atom);
        rquickjs::qjs::JS_FreeAtom(raw, atom);
        status > 0
    };
    if has_own_then {
        return Ok(());
    }
    obj.prop("then", Property::from(Value::new_undefined(ctx.clone())))
}

/// [`shield_then_obj`] for values (e.g. `Uint8Array` results).
#[allow(dead_code)] // unused in freebsd/unix-only builds
pub(super) fn shield_then_value<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<()> {
    if let Ok(obj) = Object::from_value(val.clone()) {
        shield_then_obj(ctx, &obj)?;
    }
    Ok(())
}

pub(super) fn freeze_obj<'js>(ctx: &Ctx<'js>, obj: Object<'js>) -> Result<Value<'js>> {
    shield_then_obj(ctx, &obj)?;
    freeze_native(ctx, &obj)?;
    Ok(obj.into_value())
}

#[cfg(any(
    all(feature = "vael-unix", not(target_arch = "wasm32")),
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-darwin", not(target_arch = "wasm32")),
    all(feature = "vael-freebsd", not(target_arch = "wasm32")),
    all(feature = "vael-os-facades", not(target_arch = "wasm32"))
))]
pub(super) fn set_opt_str<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    key: &str,
    val: Option<&str>,
) -> Result<()> {
    match val {
        Some(s) => define_prop(obj, key, s),
        None => define_prop(obj, key, Value::new_null(ctx.clone())),
    }
}

#[cfg(any(
    all(feature = "vael-unix", not(target_arch = "wasm32")),
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-os-facades", not(target_arch = "wasm32"))
))]
pub(super) fn set_opt_u64<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    key: &str,
    val: Option<u64>,
) -> Result<()> {
    match val {
        Some(n) => define_prop(obj, key, n as f64),
        None => define_prop(obj, key, Value::new_null(ctx.clone())),
    }
}

#[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
pub(super) fn set_opt_i64<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    key: &str,
    val: Option<i64>,
) -> Result<()> {
    match val {
        Some(n) => define_prop(obj, key, n as f64),
        None => define_prop(obj, key, Value::new_null(ctx.clone())),
    }
}

#[cfg(any(
    all(feature = "vael-unix", not(target_arch = "wasm32")),
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-darwin", not(target_arch = "wasm32")),
    all(feature = "vael-freebsd", not(target_arch = "wasm32")),
    all(feature = "vael-os-facades", not(target_arch = "wasm32"))
))]
pub(super) fn strings_to_frozen_array<'js>(ctx: &Ctx<'js>, items: &[String]) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, item) in items.iter().enumerate() {
        arr.as_object().prop(
            idx as u32,
            Property::from(item.as_str())
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    shield_then_obj(ctx, arr.as_object())?;
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

#[cfg(any(
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-darwin", not(target_arch = "wasm32")),
    all(feature = "vael-freebsd", not(target_arch = "wasm32"))
))]
pub(super) fn str_map_to_frozen_obj<'js>(
    ctx: &Ctx<'js>,
    map: &std::collections::BTreeMap<String, String>,
) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    for (k, v) in map {
        define_prop(&obj, k, v.as_str())?;
    }
    freeze_obj(ctx, obj)
}

#[allow(dead_code)] // unused in linux/freebsd-only builds (coded variants used)
pub(super) fn read_strict_str<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    type_msg: &str,
    max_bytes: usize,
    limit_code: &str,
) -> Result<String> {
    read_strict_str_with_invalid_code(
        ctx,
        val,
        type_msg,
        max_bytes,
        limit_code,
        "VAEL_INVALID_ARGUMENT",
    )
}

/// Like [`read_strict_str`] but unpaired UTF-16 surrogates throw the
/// exact coded `invalid_code` error (e.g. `VAEL_LINUX_INVALID_INPUT` /
/// `VAEL_FREEBSD_INVALID_INPUT`), matching the V8 bindings instead of
/// an uncoded `TypeError`.
pub(super) fn read_strict_str_with_invalid_code<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    type_msg: &str,
    max_bytes: usize,
    limit_code: &str,
    invalid_code: &str,
) -> Result<String> {
    if !val.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    // O(1) UTF-16 length pre-check BEFORE any transcoding/copy: an
    // oversized string (e.g. 100 MiB) is rejected without allocating a
    // full-size Rust `String`/`CString` first. Every UTF-16 code unit
    // contributes at least one WTF-8 byte, so `utf16_len > max_bytes`
    // proves the byte length exceeds the cap (no false rejects).
    if let Some(utf16_len) = crate::native::js_string_utf16_len(ctx, val)
        && utf16_len > max_bytes
    {
        return Err(throw_coded_error(
            ctx,
            None,
            limit_code,
            "string argument exceeds maximum byte limit",
        ));
    }
    let js = JsString::from_value(val.clone()).map_err(|_| Exception::throw_type(ctx, type_msg))?;
    let cstr = js
        .to_cstring()
        .map_err(|_| Exception::throw_type(ctx, type_msg))?;
    if cstr.len() > max_bytes {
        return Err(throw_coded_error(
            ctx,
            None,
            limit_code,
            "string argument exceeds maximum byte limit",
        ));
    }
    let validated = cstr.validate().map_err(|_| {
        throw_coded_error(
            ctx,
            None,
            invalid_code,
            "string contains an unpaired UTF-16 surrogate",
        )
    })?;
    Ok(validated.as_str().to_owned())
}

#[cfg(any(
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-darwin", not(target_arch = "wasm32")),
    all(feature = "vael-os-facades", not(target_arch = "wasm32"))
))]
#[allow(dead_code)]
pub(super) fn read_opt_str<'js>(
    ctx: &Ctx<'js>,
    val: Option<&Value<'js>>,
    type_msg: &str,
    max_bytes: usize,
    limit_code: &str,
) -> Result<Option<String>> {
    match val {
        None => Ok(None),
        Some(v) if v.is_undefined() || v.is_null() => Ok(None),
        Some(v) => read_strict_str(ctx, v, type_msg, max_bytes, limit_code).map(Some),
    }
}

/// [`read_opt_str`] with an explicit coded error for unpaired surrogates.
#[cfg(all(
    any(feature = "vael-linux", feature = "vael-darwin"),
    not(target_arch = "wasm32")
))]
pub(super) fn read_opt_str_with_invalid_code<'js>(
    ctx: &Ctx<'js>,
    val: Option<&Value<'js>>,
    type_msg: &str,
    max_bytes: usize,
    limit_code: &str,
    invalid_code: &str,
) -> Result<Option<String>> {
    match val {
        None => Ok(None),
        Some(v) if v.is_undefined() || v.is_null() => Ok(None),
        Some(v) => {
            read_strict_str_with_invalid_code(ctx, v, type_msg, max_bytes, limit_code, invalid_code)
                .map(Some)
        }
    }
}

#[cfg(any(
    all(feature = "vael-unix", not(target_arch = "wasm32")),
    all(feature = "vael-darwin", not(target_arch = "wasm32"))
))]
pub(super) fn read_strict_bool<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    type_msg: &str,
) -> Result<bool> {
    val.as_bool()
        .ok_or_else(|| Exception::throw_type(ctx, type_msg))
}

#[cfg(any(
    all(feature = "vael-unix", not(target_arch = "wasm32")),
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-freebsd", not(target_arch = "wasm32"))
))]
pub(super) fn read_int_range<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    min: i64,
    max: i64,
    type_msg: &str,
    range_msg: &str,
) -> Result<i64> {
    let Some(num) = val.as_number() else {
        return Err(Exception::throw_type(ctx, type_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || num.abs() > MAX_SAFE_INTEGER_F64 {
        return Err(Exception::throw_range(ctx, range_msg));
    }
    let int_val = num as i64;
    if int_val < min || int_val > max {
        return Err(Exception::throw_range(ctx, range_msg));
    }
    Ok(int_val)
}

#[cfg(any(
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-darwin", not(target_arch = "wasm32")),
    all(feature = "vael-os-facades", not(target_arch = "wasm32"))
))]
#[allow(dead_code)]
pub(super) fn read_secret_bytes<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    limit_code: &str,
) -> Result<Zeroizing<Vec<u8>>> {
    read_secret_bytes_with_invalid_code(ctx, val, limit_code, "VAEL_INVALID_ARGUMENT")
}

/// [`read_secret_bytes`] with an explicit coded error for unpaired
/// UTF-16 surrogates in string secrets.
#[cfg(any(
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-darwin", not(target_arch = "wasm32")),
    all(feature = "vael-os-facades", not(target_arch = "wasm32"))
))]
pub(super) fn read_secret_bytes_with_invalid_code<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    limit_code: &str,
    invalid_code: &str,
) -> Result<Zeroizing<Vec<u8>>> {
    if val.is_string() {
        // Secret extraction never goes through `js.to_cstring()`
        // (an unwiped QuickJS UTF-8 buffer on non-ASCII strings):
        // transcode UTF-16 -> Zeroizing<String> directly, wiped on
        // drop on every path including the surrogate/size errors.
        let s = crate::native::js_string_to_zeroizing_utf8(ctx, val, MAX_SECRET_ARG_BYTES)
            .map_err(|err| match err {
                crate::native::SecretStringError::TooLarge => {
                    throw_coded_error(ctx, None, limit_code, "secret payload exceeds 1 MiB")
                }
                crate::native::SecretStringError::InvalidSurrogate => throw_coded_error(
                    ctx,
                    None,
                    invalid_code,
                    "string contains an unpaired UTF-16 surrogate",
                ),
                crate::native::SecretStringError::NotString
                | crate::native::SecretStringError::Engine => {
                    Exception::throw_type(ctx, "secret must be a string or Uint8Array")
                }
            })?;
        return Ok(Zeroizing::new(s.as_bytes().to_vec()));
    }
    with_uint8_array_bytes_non_shared(ctx, val, "secret must be a string or Uint8Array", |bytes| {
        if bytes.len() > MAX_SECRET_ARG_BYTES {
            return Err(throw_coded_error(
                ctx,
                None,
                limit_code,
                "secret payload exceeds 1 MiB",
            ));
        }
        Ok(Zeroizing::new(bytes.to_vec()))
    })
}

#[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
#[allow(dead_code)] // superseded by the keys variant for fixed-shape specs
pub(super) fn parse_required_options<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    type_msg: &str,
    on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> Result<()>,
) -> Result<()> {
    if val.is_undefined() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    parse_options(ctx, Some(val), type_msg, on_field)
}

/// [`parse_required_options`] with an allowed-keys list: unknown
/// keys are rejected even when their value is `undefined`.
#[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
pub(super) fn parse_required_options_with_keys<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    type_msg: &str,
    allowed_keys: &[&str],
    on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> Result<()>,
) -> Result<()> {
    if val.is_undefined() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    crate::native::parse_options_with_keys(ctx, Some(val), type_msg, allowed_keys, on_field)
}

/// [`parse_required_options`] with each key length-checked against
/// the LIVE remaining launchd byte budget (`remaining_key_bytes`,
/// evaluated per key) BEFORE the key is converted to a Rust
/// `String`.
#[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
pub(super) fn parse_required_options_with_key_limit<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    type_msg: &str,
    remaining_key_bytes: impl FnMut() -> usize,
    limit_code: &'static str,
    on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> Result<()>,
) -> Result<()> {
    if val.is_undefined() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    parse_options_with_key_limit(
        ctx,
        Some(val),
        type_msg,
        remaining_key_bytes,
        limit_code,
        on_field,
    )
}

#[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
pub(crate) use crate::coded_job::run_async_gated;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        feature = "vael-os",
        feature = "vael-unix",
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-darwin-plist",
        feature = "vael-freebsd",
        feature = "vael-os-facades",
        feature = "vael-darwin-plist"
    )
))]
#[allow(unused_imports)] // `run_async` unused in freebsd-only builds (own FIFO gate)
pub(crate) use crate::coded_job::{IntoCodedError, run_async};

#[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
impl IntoCodedError for vaeljs_std::unix::UnixError {
    fn error_code(&self) -> &'static str {
        self.code().as_str()
    }
    fn error_message(&self) -> String {
        self.to_string()
    }
}

#[cfg(all(feature = "vael-linux", not(target_arch = "wasm32")))]
impl IntoCodedError for vaeljs_std::linux::LinuxError {
    fn error_code(&self) -> &'static str {
        self.code().as_str()
    }
    fn error_message(&self) -> String {
        self.to_string()
    }
}

#[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
impl IntoCodedError for vaeljs_std::darwin::DarwinError {
    fn error_code(&self) -> &'static str {
        self.code().as_str()
    }
    fn error_message(&self) -> String {
        self.to_string()
    }
}

#[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
impl IntoCodedError for vaeljs_std::freebsd::FreeBsdError {
    fn error_code(&self) -> &'static str {
        self.code().as_str()
    }
    fn error_message(&self) -> String {
        self.to_string()
    }
}

#[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
impl IntoCodedError for vaeljs_std::os_facades::keyring::KeyringError {
    fn error_code(&self) -> &'static str {
        self.code().as_str()
    }
    fn error_message(&self) -> String {
        self.to_string()
    }
}

#[cfg(all(feature = "vael-os-facades", not(target_arch = "wasm32")))]
impl IntoCodedError for vaeljs_std::os_facades::service::ServiceError {
    fn error_code(&self) -> &'static str {
        self.code().as_str()
    }
    fn error_message(&self) -> String {
        self.to_string()
    }
}

#[cfg(all(not(target_arch = "wasm32"), feature = "vael-unix"))]
pub(crate) use crate::nss_limit::{NssPermit, try_acquire_nss};

#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        feature = "vael-unix",
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-freebsd",
        feature = "vael-os-facades"
    )
))]
macro_rules! platform_module_def {
    ($name:ident, $spec:ident, $exports:ident, $field:ident) => {
        pub(crate) struct $name;

        impl rquickjs::module::ModuleDef for $name {
            fn declare<'js>(decl: &rquickjs::module::Declarations<'js>) -> rquickjs::Result<()> {
                for name in $exports {
                    decl.declare(*name)?;
                }
                Ok(())
            }

            fn evaluate<'js>(
                ctx: &rquickjs::Ctx<'js>,
                exports: &rquickjs::module::Exports<'js>,
            ) -> rquickjs::Result<()> {
                let _ = |s: &crate::vael::VaelState| {
                    let _ = &s.$field;
                };
                crate::vael::export_platform_builtin(ctx, exports, $spec, $exports)
            }
        }
    };
}

#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        feature = "vael-unix",
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-freebsd",
        feature = "vael-os-facades"
    )
))]
pub(super) use platform_module_def;
