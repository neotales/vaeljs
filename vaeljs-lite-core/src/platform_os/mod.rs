//! Shared QuickJS helpers and Wave 4 platform OS bindings (`vael:unix/*`,
//! `vael:linux/*`, `vael:darwin/*`, `vael:freebsd/*`, `vael:os/keyring`,
//! `vael:os/service`).
//!
//! `vael:darwin/plist` codecs are compiled under `vael-darwin-plist` or
//! `vael-darwin`, are 100% `#![forbid(unsafe_code)]`, and run identically on all
//! native OSes, `virtual-fs`, and `wasm32`. All other 13 host OS modules are
//! compiled strictly under `not(target_arch = "wasm32")` and excluded from
//! `virtual-fs` mode.

#![forbid(unsafe_code)]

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
#[cfg(not(target_arch = "wasm32"))]
use crate::native::make_coded_error;
#[cfg(all(feature = "vael-darwin", not(target_arch = "wasm32")))]
use crate::native::parse_options;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-os-facades"
    )
))]
use crate::native::with_uint8_array_bytes_non_shared;
use crate::native::{set_null_proto, throw_coded_error};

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
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    Ok(obj)
}

pub(super) fn freeze_obj<'js>(ctx: &Ctx<'js>, obj: Object<'js>) -> Result<Value<'js>> {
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

pub(super) fn read_strict_str<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    type_msg: &str,
    max_bytes: usize,
    limit_code: &str,
) -> Result<String> {
    if !val.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let s = JsString::from_value(val.clone())
        .and_then(|js| js.to_string())
        .map_err(|_| Exception::throw_type(ctx, type_msg))?;
    if s.len() > max_bytes {
        return Err(throw_coded_error(
            ctx,
            None,
            limit_code,
            "string argument exceeds maximum byte limit",
        ));
    }
    Ok(s)
}

#[cfg(any(
    all(feature = "vael-linux", not(target_arch = "wasm32")),
    all(feature = "vael-darwin", not(target_arch = "wasm32")),
    all(feature = "vael-os-facades", not(target_arch = "wasm32"))
))]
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
pub(super) fn read_secret_bytes<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    limit_code: &str,
) -> Result<Zeroizing<Vec<u8>>> {
    if val.is_string() {
        let s = read_strict_str(
            ctx,
            val,
            "secret must be a string or Uint8Array",
            MAX_SECRET_ARG_BYTES,
            limit_code,
        )?;
        return Ok(Zeroizing::new(s.into_bytes()));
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

#[cfg(not(target_arch = "wasm32"))]
pub(super) trait IntoCodedError: Send + 'static {
    fn error_code(&self) -> &'static str;
    fn error_message(&self) -> String;
}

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

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn run_async<'js, F, T, E>(
    ctx: &Ctx<'js>,
    system_code: &'static str,
    work: F,
    convert: impl for<'c> FnOnce(&Ctx<'c>, T) -> Result<Value<'c>> + Send + 'static,
) -> Result<Value<'js>>
where
    F: FnOnce() -> std::result::Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: IntoCodedError,
{
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut reactor = state.reactor.borrow_mut();
    let completions = reactor.completions_handle();
    let (op_id, promise) = reactor.create_promise(ctx, false, None)?;
    let job = Box::new(move || {
        let res = work();
        completions.push_resolve(
            op_id,
            Box::new(move |ctx| match res {
                Ok(val) => Ok(crate::reactor::JsOutcome::Resolve(convert(ctx, val)?)),
                Err(err) => Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                    ctx,
                    None,
                    err.error_code(),
                    &err.error_message(),
                )?)),
            }),
        );
    });
    if let Err(err) = reactor.spawn_worker(job) {
        let _ = reactor.cancel_op(op_id);
        let msg = match err {
            crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
            crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
        };
        return Err(throw_coded_error(ctx, None, system_code, msg));
    }
    Ok(promise.into_value())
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
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let Some(obj) = state.$field.as_ref() else {
                    return Err(crate::native::throw_coded_error(
                        ctx,
                        None,
                        "VAEL_UNSUPPORTED_PLATFORM",
                        concat!(
                            "module ",
                            stringify!($spec),
                            " is unavailable in this sandbox"
                        ),
                    ));
                };
                let object = obj.clone().restore(ctx)?;
                for name in $exports {
                    let val: rquickjs::Value<'js> = object.get(*name)?;
                    exports.export(*name, val)?;
                }
                Ok(())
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
