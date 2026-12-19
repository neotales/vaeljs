//! Native `vael:os`, `vael:os/dirs`, `vael:os/release`, and `vael:os/user`
//! bindings for the QuickJS runtime.
//!
//! Build-target constants (`vael:os`) come from `vaeljs_builtins::os`, while
//! standard / XDG / `.NET SpecialFolder` directory resolution (`vael:os/dirs`),
//! OS release metadata & parsers (`vael:os/release`), and OS user/group/elevation
//! queries (`vael:os/user`) come from `vaeljs_std::os`.
//!
//! `vael:os/release` and `vael:os/user` are native-only and are never compiled
//! or registered on `wasm32` or in `virtual-fs` mode.

use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::rc::Rc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use rquickjs::Persistent;
use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, String as JsString, Value, function::Rest,
    module::ModuleDef, object::Property,
};
use vaeljs_builtins::os as logic;
use vaeljs_std::os as os_core;

#[cfg(not(target_arch = "wasm32"))]
use crate::native::{catch_to_rejected_promise, make_coded_error, parse_options};
use crate::native::{freeze_native, set_null_proto};

#[cfg(not(target_arch = "wasm32"))]
const MAX_PARSER_INPUT_BYTES: usize = 1024 * 1024;

/// Canonical module specifier for `vael:os`.
pub(super) const SPECIFIER: &str = logic::SPECIFIER;

/// Exact named exports of `vael:os`.
pub(super) const EXPORTS: &[&str] = logic::EXPORTS;

/// Canonical module specifier for `vael:os/dirs`.
pub(super) const DIRS_SPECIFIER: &str = "vael:os/dirs";

/// Exact sorted named exports of `vael:os/dirs`.
pub(super) const DIRS_EXPORTS: &[&str] = &[
    "cacheDir",
    "configDir",
    "dataDir",
    "desktopDir",
    "documentsDir",
    "downloadsDir",
    "homeDir",
    "localDataDir",
    "picturesDir",
    "runtimeDir",
    "specialFolder",
    "stateDir",
    "tempDir",
    "xdgDirs",
];

/// Canonical module specifier for `vael:os/release`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const RELEASE_SPECIFIER: &str = "vael:os/release";

/// Exact named exports of `vael:os/release`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const RELEASE_EXPORTS: &[&str] =
    &["release", "parseOsRelease", "parseSystemVersionPlist"];

/// Canonical module specifier for `vael:os/user`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const USER_SPECIFIER: &str = "vael:os/user";

/// Exact named exports of `vael:os/user`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const USER_EXPORTS: &[&str] = &[
    "current",
    "currentAsync",
    "lookup",
    "lookupAsync",
    "lookupGroup",
    "lookupGroupAsync",
    "groups",
    "groupsAsync",
    "isElevated",
];

/// Canonical module specifier for `vael:os/signals`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const SIGNALS_SPECIFIER: &str = "vael:os/signals";

/// Exact named exports of `vael:os/signals`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const SIGNALS_EXPORTS: &[&str] =
    &["SIGNALS", "off", "on", "once", "raise", "send", "waitFor"];

/// Canonical module specifier for `vael:os/sysinfo`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const SYSINFO_SPECIFIER: &str = "vael:os/sysinfo";

/// Exact named exports of `vael:os/sysinfo`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const SYSINFO_EXPORTS: &[&str] = &[
    "cpus",
    "diskUsage",
    "hostname",
    "loadavg",
    "memory",
    "networkInterfaces",
    "uptime",
];

/// Canonical module specifier for `vael:os/proc`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const PROC_SPECIFIER: &str = "vael:os/proc";

/// Exact named exports of `vael:os/proc`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) const PROC_EXPORTS: &[&str] = &["current", "findByName", "get", "isRunning", "list"];

/// Per-context tracked signal subscription for `off()` and `Runtime::drop`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct SignalListenerEntry {
    pub(super) id: u64,
    pub(super) op_id: crate::reactor::OpId,
    pub(super) signal: os_core::Signal,
    pub(super) handler: Persistent<Function<'static>>,
    pub(super) disposed: Arc<AtomicBool>,
    pub(super) once: bool,
}

fn define_prop<'js>(
    object: &Object<'js>,
    key: &str,
    value: impl rquickjs::IntoJs<'js>,
) -> Result<()> {
    object.prop(
        key,
        Property::from(value).writable().enumerable().configurable(),
    )
}

fn define_method<'js>(
    object: &Object<'js>,
    name: &str,
    func: Function<'js>,
    length: usize,
) -> Result<()> {
    let func = func.with_name(name)?.with_length(length)?;
    define_prop(object, name, func)
}

fn path_to_string(path: PathBuf) -> String {
    match path.into_os_string().into_string() {
        Ok(text) => text,
        Err(os) => os.to_string_lossy().into_owned(),
    }
}

fn opt_path_to_js<'js>(ctx: &Ctx<'js>, path: Option<PathBuf>) -> Result<Value<'js>> {
    match path {
        Some(path) => Ok(JsString::from_str(ctx.clone(), &path_to_string(path))?.into_value()),
        None => Ok(Value::new_null(ctx.clone())),
    }
}

fn paths_to_frozen_array<'js>(ctx: &Ctx<'js>, paths: Vec<PathBuf>) -> Result<Array<'js>> {
    let array = Array::new(ctx.clone())?;
    for (idx, path) in paths.into_iter().enumerate() {
        let text = path_to_string(path);
        array.as_object().prop(
            idx as u32,
            Property::from(text.as_str())
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    freeze_native(ctx, array.as_object())?;
    Ok(array)
}

#[cfg(not(target_arch = "wasm32"))]
fn strings_to_frozen_array<'js>(ctx: &Ctx<'js>, items: &[String]) -> Result<Array<'js>> {
    let array = Array::new(ctx.clone())?;
    for (idx, item) in items.iter().enumerate() {
        array.as_object().prop(
            idx as u32,
            Property::from(item.as_str())
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    freeze_native(ctx, array.as_object())?;
    Ok(array)
}

#[cfg(not(target_arch = "wasm32"))]
fn opt_str_to_js<'js>(ctx: &Ctx<'js>, val: Option<&str>) -> Result<Value<'js>> {
    match val {
        Some(s) => Ok(JsString::from_str(ctx.clone(), s)?.into_value()),
        None => Ok(Value::new_null(ctx.clone())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn opt_u32_to_js<'js>(ctx: &Ctx<'js>, val: Option<u32>) -> Value<'js> {
    match val {
        Some(n) => Value::new_number(ctx.clone(), f64::from(n)),
        None => Value::new_null(ctx.clone()),
    }
}

fn is_virtual_fs(ctx: &Ctx<'_>) -> bool {
    ctx.userdata::<super::vael::VaelState>()
        .is_some_and(|s| s.in_virtual_fs)
}

#[cfg(not(target_arch = "wasm32"))]
fn os_release_to_js<'js>(ctx: &Ctx<'js>, info: &os_core::OsRelease) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "id", info.id.as_str())?;
    define_prop(&obj, "idLike", strings_to_frozen_array(ctx, &info.id_like)?)?;
    define_prop(&obj, "name", info.name.as_str())?;
    define_prop(&obj, "prettyName", info.pretty_name.as_str())?;
    define_prop(&obj, "version", info.version.as_str())?;
    define_prop(&obj, "versionId", info.version_id.as_str())?;
    define_prop(&obj, "displayVersion", info.display_version.as_str())?;
    define_prop(&obj, "codename", info.codename.as_str())?;
    define_prop(&obj, "build", info.build.as_str())?;
    define_prop(&obj, "ubr", info.ubr.as_str())?;
    define_prop(&obj, "edition", info.edition.as_str())?;
    define_prop(&obj, "variant", info.variant.as_str())?;
    define_prop(&obj, "kernelVersion", info.kernel_version.as_str())?;
    define_prop(&obj, "architecture", info.architecture.as_str())?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

#[cfg(not(target_arch = "wasm32"))]
fn os_group_to_js<'js>(ctx: &Ctx<'js>, grp: &os_core::OsGroup) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "name", grp.name.as_str())?;
    define_prop(&obj, "gid", opt_u32_to_js(ctx, grp.gid))?;
    define_prop(&obj, "sid", opt_str_to_js(ctx, grp.sid.as_deref())?)?;
    define_prop(&obj, "domain", opt_str_to_js(ctx, grp.domain.as_deref())?)?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

#[cfg(not(target_arch = "wasm32"))]
fn os_user_to_js<'js>(ctx: &Ctx<'js>, user: &os_core::OsUser) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "username", user.username.as_str())?;
    define_prop(&obj, "uid", opt_u32_to_js(ctx, user.uid))?;
    define_prop(&obj, "gid", opt_u32_to_js(ctx, user.gid))?;
    define_prop(&obj, "sid", opt_str_to_js(ctx, user.sid.as_deref())?)?;
    define_prop(&obj, "domain", opt_str_to_js(ctx, user.domain.as_deref())?)?;
    define_prop(
        &obj,
        "fullName",
        opt_str_to_js(ctx, user.full_name.as_deref())?,
    )?;
    define_prop(
        &obj,
        "homeDir",
        opt_str_to_js(ctx, user.home_dir.as_deref())?,
    )?;
    define_prop(&obj, "shell", opt_str_to_js(ctx, user.shell.as_deref())?)?;
    let primary_group = match user.primary_group.as_ref() {
        Some(pg) => os_group_to_js(ctx, pg)?.into_value(),
        None => Value::new_null(ctx.clone()),
    };
    define_prop(&obj, "primaryGroup", primary_group)?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_strict_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    max_bytes: usize,
) -> Result<String> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let js_str =
        JsString::from_value(value.clone()).map_err(|_| Exception::throw_type(ctx, type_msg))?;
    // UTF-16 code units are a lower bound on the UTF-8 byte length, so reject
    // oversized strings before the full conversion.
    let cstr = js_str
        .to_cstring()
        .map_err(|_| Exception::throw_type(ctx, type_msg))?;
    if cstr.len() > max_bytes {
        return Err(Exception::throw_range(
            ctx,
            "input exceeds maximum byte length",
        ));
    }
    let text = cstr
        .validate()
        .map_err(|_| Exception::throw_type(ctx, "string contains an unpaired UTF-16 surrogate"))?
        .as_str()
        .to_owned();
    if text.len() > max_bytes {
        return Err(Exception::throw_range(
            ctx,
            "input exceeds maximum byte length",
        ));
    }
    Ok(text)
}

#[cfg(not(target_arch = "wasm32"))]
fn release_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "release takes no arguments"));
    }
    let info = os_core::release();
    os_release_to_js(&ctx, &info)
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_os_release_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "parseOsRelease takes 1 or 2 arguments",
        ));
    }
    let content = read_strict_string(
        &ctx,
        &args.0[0],
        "content must be a string",
        MAX_PARSER_INPUT_BYTES,
    )?;
    let kernel_release = match args.0.get(1) {
        Some(v) if !v.is_undefined() => Some(read_strict_string(
            &ctx,
            v,
            "kernelRelease must be a string",
            4096,
        )?),
        _ => None,
    };
    let parsed = os_core::parse_linux_os_release(&content, kernel_release.as_deref());
    os_release_to_js(&ctx, &parsed)
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_system_version_plist_fn<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
) -> Result<Object<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "parseSystemVersionPlist takes exactly one argument",
        ));
    }
    let val = &args.0[0];
    let parsed = if val.is_string() {
        let text = read_strict_string(
            &ctx,
            val,
            "content must be a string or Uint8Array",
            MAX_PARSER_INPUT_BYTES,
        )?;
        os_core::parse_macos_system_version_plist_bytes(text.as_bytes(), false)
    } else {
        // Pure-Rust marker inside the callback; the JS RangeError is
        // built only after `with_uint8_array_bytes` returns and the
        // `&[u8]` borrow has ended.
        enum InputTooLarge {
            TooLarge,
        }
        let copied = crate::native::with_uint8_array_bytes(
            &ctx,
            val,
            "content must be a string or Uint8Array",
            |bytes| {
                if bytes.len() > MAX_PARSER_INPUT_BYTES {
                    return Ok(Err(InputTooLarge::TooLarge));
                }
                Ok(Ok(os_core::parse_macos_system_version_plist_bytes(
                    bytes, false,
                )))
            },
        )?;
        match copied {
            Ok(parsed) => parsed,
            Err(InputTooLarge::TooLarge) => {
                return Err(Exception::throw_range(
                    &ctx,
                    "input exceeds maximum byte length",
                ));
            }
        }
    };
    match parsed {
        Ok(rel) => os_release_to_js(&ctx, &rel),
        Err(err) => Err(Exception::throw_message(&ctx, &err.to_string())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum OwnedLookupKey {
    Name(String),
    Id(u32),
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_lookup_key<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<OwnedLookupKey> {
    if value.is_string() {
        let s = read_strict_string(ctx, value, "nameOrId must be a string or number", 64)?;
        if s.is_empty() {
            return Err(Exception::throw_type(
                ctx,
                "name must be a non-empty string",
            ));
        }
        if s.len() > 64 {
            return Err(Exception::throw_type(ctx, "name exceeds 64 bytes"));
        }
        Ok(OwnedLookupKey::Name(s))
    } else if value.is_number() {
        let num = value
            .as_number()
            .ok_or_else(|| Exception::throw_type(ctx, "nameOrId must be a string or number"))?;
        if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > f64::from(u32::MAX) {
            return Err(Exception::throw_range(
                ctx,
                "numeric ID must be a non-negative 32-bit integer",
            ));
        }
        Ok(OwnedLookupKey::Id(num as u32))
    } else {
        Err(Exception::throw_type(
            ctx,
            "nameOrId must be a string or number",
        ))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn user_current_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "current takes no arguments"));
    }
    match os_core::current_user() {
        Ok(user) => os_user_to_js(&ctx, &user),
        Err(err) => Err(Exception::throw_message(&ctx, &err.to_string())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn user_lookup_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "lookup takes exactly one argument",
        ));
    }
    let key_owned = parse_lookup_key(&ctx, &args.0[0])?;
    let key = match &key_owned {
        OwnedLookupKey::Name(name) => os_core::LookupKey::Name(name),
        OwnedLookupKey::Id(id) => os_core::LookupKey::Id(*id),
    };
    match os_core::lookup_user(key) {
        Ok(Some(user)) => Ok(os_user_to_js(&ctx, &user)?.into_value()),
        Ok(None) => Ok(Value::new_null(ctx)),
        Err(os_core::UserError::InvalidInput(msg)) => Err(Exception::throw_type(&ctx, msg)),
        Err(err) => Err(Exception::throw_message(&ctx, &err.to_string())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn user_lookup_group_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "lookupGroup takes exactly one argument",
        ));
    }
    let key_owned = parse_lookup_key(&ctx, &args.0[0])?;
    let key = match &key_owned {
        OwnedLookupKey::Name(name) => os_core::LookupKey::Name(name),
        OwnedLookupKey::Id(id) => os_core::LookupKey::Id(*id),
    };
    match os_core::lookup_group(key) {
        Ok(Some(grp)) => Ok(os_group_to_js(&ctx, &grp)?.into_value()),
        Ok(None) => Ok(Value::new_null(ctx)),
        Err(os_core::UserError::InvalidInput(msg)) => Err(Exception::throw_type(&ctx, msg)),
        Err(err) => Err(Exception::throw_message(&ctx, &err.to_string())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn user_groups_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Array<'js>> {
    if args.0.len() > 1 {
        return Err(Exception::throw_type(
            &ctx,
            "groups takes at most one argument",
        ));
    }
    let username = match args.0.first() {
        Some(v) if !v.is_undefined() => Some(read_strict_string(
            &ctx,
            v,
            "username must be a string",
            64,
        )?),
        _ => None,
    };
    match os_core::user_groups(username.as_deref()) {
        Ok(list) => {
            let array = Array::new(ctx.clone())?;
            for (idx, grp) in list.iter().enumerate() {
                let obj = os_group_to_js(&ctx, grp)?;
                array.as_object().prop(
                    idx as u32,
                    Property::from(obj).writable().enumerable().configurable(),
                )?;
            }
            freeze_native(&ctx, array.as_object())?;
            Ok(array)
        }
        Err(os_core::UserError::InvalidInput(msg)) => Err(Exception::throw_type(&ctx, msg)),
        Err(err) => Err(Exception::throw_message(&ctx, &err.to_string())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(not(target_arch = "wasm32"))]
struct UserAsyncError(String);

#[cfg(not(target_arch = "wasm32"))]
impl crate::coded_job::IntoCodedError for UserAsyncError {
    fn error_code(&self) -> &'static str {
        "VAEL_OS_SYSTEM"
    }
    fn error_message(&self) -> String {
        self.0.clone()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn user_async<'js, T, F, C>(ctx: &Ctx<'js>, work: F, convert: C) -> Result<Value<'js>>
where
    T: Send + 'static,
    F: FnOnce() -> std::result::Result<T, os_core::UserError> + Send + 'static,
    C: for<'c> FnOnce(&Ctx<'c>, T) -> Result<Value<'c>> + Send + 'static,
{
    if !crate::nss_limit::try_acquire_nss() {
        return Err(crate::native::throw_coded_error(
            ctx,
            None,
            "VAEL_OS_BUSY",
            "too many concurrent user lookups",
        ));
    }
    let permit = crate::nss_limit::NssPermit;
    crate::coded_job::run_async(
        ctx,
        "VAEL_OS_NO_RUNTIME",
        move || {
            let _permit = permit;
            work().map_err(|err| UserAsyncError(err.to_string()))
        },
        convert,
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn user_current_async_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(
            &ctx,
            "currentAsync takes no arguments",
        ));
    }
    user_async(&ctx, os_core::current_user, |ctx, user| {
        Ok(os_user_to_js(ctx, &user)?.into_value())
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn user_lookup_async_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "lookupAsync takes exactly one argument",
        ));
    }
    let key = parse_lookup_key(&ctx, &args.0[0])?;
    user_async(
        &ctx,
        move || {
            let borrowed = match &key {
                OwnedLookupKey::Name(name) => os_core::LookupKey::Name(name),
                OwnedLookupKey::Id(id) => os_core::LookupKey::Id(*id),
            };
            os_core::lookup_user(borrowed)
        },
        |ctx, user| match user {
            Some(user) => Ok(os_user_to_js(ctx, &user)?.into_value()),
            None => Ok(Value::new_null(ctx.clone())),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn user_lookup_group_async_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "lookupGroupAsync takes exactly one argument",
        ));
    }
    let key = parse_lookup_key(&ctx, &args.0[0])?;
    user_async(
        &ctx,
        move || {
            let borrowed = match &key {
                OwnedLookupKey::Name(name) => os_core::LookupKey::Name(name),
                OwnedLookupKey::Id(id) => os_core::LookupKey::Id(*id),
            };
            os_core::lookup_group(borrowed)
        },
        |ctx, group| match group {
            Some(group) => Ok(os_group_to_js(ctx, &group)?.into_value()),
            None => Ok(Value::new_null(ctx.clone())),
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn user_groups_async_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() > 1 {
        return Err(Exception::throw_type(
            &ctx,
            "groupsAsync takes at most one argument",
        ));
    }
    let username = if args.0.is_empty() || args.0[0].is_undefined() {
        None
    } else {
        Some(read_strict_string(
            &ctx,
            &args.0[0],
            "username must be a string",
            64,
        )?)
    };
    user_async(
        &ctx,
        move || os_core::user_groups(username.as_deref()),
        |ctx, groups| {
            let array = Array::new(ctx.clone())?;
            for (idx, group) in groups.iter().enumerate() {
                let obj = os_group_to_js(ctx, group)?;
                array.as_object().prop(
                    idx as u32,
                    Property::from(obj).writable().enumerable().configurable(),
                )?;
            }
            freeze_native(ctx, array.as_object())?;
            Ok(array.into_value())
        },
    )
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn user_is_elevated_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<bool> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "isElevated takes no arguments"));
    }
    os_core::is_elevated().map_err(|err| Exception::throw_message(&ctx, &err.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
fn read_strict_pid<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<u32> {
    if !value.is_number() {
        return Err(Exception::throw_type(ctx, "pid must be a number"));
    }
    let num = value
        .as_number()
        .ok_or_else(|| Exception::throw_type(ctx, "pid must be a number"))?;
    if !num.is_finite() || num.fract() != 0.0 || num < 1.0 || num > 9_007_199_254_740_991.0 {
        return Err(Exception::throw_range(
            ctx,
            "pid must be a positive safe integer",
        ));
    }
    let max_pid = if cfg!(windows) {
        f64::from(u32::MAX)
    } else {
        f64::from(i32::MAX)
    };
    if num > max_pid {
        return Err(Exception::throw_range(ctx, "pid exceeds platform range"));
    }
    Ok(num as u32)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_catchable_signal<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<os_core::Signal> {
    let text = read_strict_string(ctx, value, "signal must be a string", 64)?;
    let Some(sig) = os_core::Signal::from_name(&text) else {
        return Err(Exception::throw_type(
            ctx,
            &format!("unsupported signal: {text}"),
        ));
    };
    if sig.number().is_none() {
        return Err(Exception::throw_type(
            ctx,
            &format!("unsupported signal: {text}"),
        ));
    }
    if !sig.is_catchable() {
        return Err(Exception::throw_range(
            ctx,
            &format!("signal {} cannot be caught", sig.as_str()),
        ));
    }
    Ok(sig)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_wait_options<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Option<Duration>> {
    let mut timeout: Option<Duration> = None;
    parse_options(
        ctx,
        Some(value),
        "options must be an object",
        |ctx, key, val| {
            if key == "timeout" && !val.is_undefined() {
                let num = val.as_number().ok_or_else(|| {
                    Exception::throw_type(ctx, "options.timeout must be a number")
                })?;
                if !num.is_finite()
                    || num.fract() != 0.0
                    || num < 1.0
                    || num > (os_core::MAX_WAIT_TIMEOUT_MS as f64)
                {
                    return Err(Exception::throw_range(
                        ctx,
                        "options.timeout must be a safe integer between 1 and 86400000",
                    ));
                }
                timeout = Some(Duration::from_millis(num as u64));
            }
            Ok(())
        },
    )?;
    Ok(timeout)
}

#[cfg(not(target_arch = "wasm32"))]
fn throw_signal_error(ctx: &Ctx<'_>, err: &os_core::SignalError) -> rquickjs::Error {
    match err {
        os_core::SignalError::InvalidInput(msg) => Exception::throw_type(ctx, msg),
        os_core::SignalError::OutOfRange(msg) => Exception::throw_range(ctx, msg),
        os_core::SignalError::UnsupportedSignal(_) => Exception::throw_type(ctx, &err.to_string()),
        os_core::SignalError::UncatchableSignal(_) => Exception::throw_range(ctx, &err.to_string()),
        os_core::SignalError::Timeout(_) => {
            match make_coded_error(ctx, None, "VAEL_OS_SIGNAL_TIMEOUT", &err.to_string()) {
                Ok(val) => ctx.throw(val),
                Err(e) => e,
            }
        }
        os_core::SignalError::ListenerCap => {
            match make_coded_error(ctx, None, "VAEL_OS_SIGNAL_LISTENER_CAP", &err.to_string()) {
                Ok(val) => ctx.throw(val),
                Err(e) => e,
            }
        }
        os_core::SignalError::System(_) | os_core::SignalError::Unsupported => {
            Exception::throw_message(ctx, &err.to_string())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn symbol_dispose<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    super::vael::symbol_dispose(ctx)
}

#[cfg(not(target_arch = "wasm32"))]
unsafe extern "C" fn rethrow_signal_exc_job(
    ctx: *mut rquickjs::qjs::JSContext,
    argc: std::ffi::c_int,
    argv: *mut rquickjs::qjs::JSValue,
) -> rquickjs::qjs::JSValue {
    if argc >= 1 && !argv.is_null() {
        // SAFETY: `JS_EnqueueJob` retains a live reference in `argv[0]`;
        // `JS_Throw` consumes one reference so duplicate before throwing.
        unsafe {
            let dup = rquickjs::qjs::JS_DupValue(ctx, *argv);
            rquickjs::qjs::JS_Throw(ctx, dup)
        }
    } else {
        rquickjs::qjs::JS_UNDEFINED
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn worker_host_denied(ctx: &Ctx<'_>, message: &str) -> Option<rquickjs::Error> {
    if ctx
        .userdata::<crate::vael::VaelState>()
        .is_some_and(|state| state.is_worker)
    {
        Some(
            match make_coded_error(ctx, None, "VAEL_OS_PERMISSION_DENIED", message) {
                Ok(val) => ctx.throw(val),
                Err(err) => err,
            },
        )
    } else {
        None
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn register_signal_listener<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
    is_once: bool,
) -> Result<Object<'js>> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/signals is unavailable in virtual-fs mode",
        ));
    }
    if let Some(err) = worker_host_denied(&ctx, "workers cannot subscribe to process signals") {
        return Err(err);
    }
    let fn_name = if is_once { "once" } else { "on" };
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            &format!("{fn_name} takes exactly two arguments"),
        ));
    }
    let sig = read_catchable_signal(&ctx, &args.0[0])?;
    let Some(handler) = args.0[1].clone().into_function() else {
        return Err(Exception::throw_type(
            &ctx,
            "signal handler must be a function",
        ));
    };

    let (reactor, listener_id) = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let id = state.os_signal_next_id.fetch_add(1, Ordering::Relaxed);
        (Rc::clone(&state.reactor), id)
    };

    let disposed = Arc::new(AtomicBool::new(false));
    let existing_op = ctx.userdata::<super::vael::VaelState>().and_then(|state| {
        let listeners = state.os_signal_listeners.borrow();
        let active = listeners
            .iter()
            .filter(|entry| entry.signal == sig && !entry.disposed.load(Ordering::Acquire))
            .count();
        if active >= 1024 {
            return Some(Err(()));
        }
        listeners
            .iter()
            .find(|entry| entry.signal == sig && !entry.disposed.load(Ordering::Acquire))
            .map(|entry| Ok(entry.op_id))
    });
    if matches!(existing_op, Some(Err(()))) {
        return Err(throw_signal_error(&ctx, &os_core::SignalError::ListenerCap));
    }
    let op_id = if let Some(Ok(shared)) = existing_op {
        shared
    } else {
        let op_id = reactor
            .borrow_mut()
            .create_stream_op(&ctx, false, None, handler.clone())?;
        let completions = reactor.borrow().completions_handle();
        let subscription = match os_core::subscribe_signal(
            sig,
            Arc::new(move |delivered_sig| {
                let sig_name = delivered_sig.as_str();
                let _ = completions.push_stream(
                    op_id,
                    Box::new(move |ctx, _cb| {
                        let Some(state) = ctx.userdata::<super::vael::VaelState>() else {
                            return Ok(false);
                        };
                        let snapshot: Vec<(
                            u64,
                            bool,
                            Persistent<Function<'static>>,
                            Arc<AtomicBool>,
                        )> = state
                            .os_signal_listeners
                            .borrow()
                            .iter()
                            .filter(|entry| {
                                entry.signal == delivered_sig
                                    && !entry.disposed.load(Ordering::Acquire)
                            })
                            .map(|entry| {
                                (
                                    entry.id,
                                    entry.once,
                                    entry.handler.clone(),
                                    Arc::clone(&entry.disposed),
                                )
                            })
                            .collect();
                        for (id, once, saved, flag) in snapshot {
                            if flag.load(Ordering::Acquire) {
                                continue;
                            }
                            if once {
                                flag.store(true, Ordering::Release);
                                state
                                    .os_signal_listeners
                                    .borrow_mut()
                                    .retain(|entry| entry.id != id);
                            }
                            let handler = saved.restore(ctx)?;
                            if let Err(err) = handler.call::<_, Value<'_>>((sig_name,)) {
                                if matches!(err, rquickjs::Error::Exception) && ctx.has_exception()
                                {
                                    let exc = ctx.catch();
                                    // SAFETY: `ctx` is active and `JS_EnqueueJob` duplicates `exc`.
                                    let rc = unsafe {
                                        rquickjs::qjs::JS_EnqueueJob(
                                            ctx.as_raw().as_ptr(),
                                            Some(rethrow_signal_exc_job),
                                            1,
                                            &mut exc.as_raw(),
                                        )
                                    };
                                    if rc < 0 {
                                        return Err(if ctx.has_exception() {
                                            rquickjs::Error::Exception
                                        } else {
                                            rquickjs::Error::Unknown
                                        });
                                    }
                                } else {
                                    return Err(err);
                                }
                            }
                        }
                        let still = state.os_signal_listeners.borrow().iter().any(|entry| {
                            entry.op_id == op_id && !entry.disposed.load(Ordering::Acquire)
                        });
                        Ok(still)
                    }),
                );
            }),
        ) {
            Ok(sub) => sub,
            Err(err) => {
                let _ = reactor.borrow_mut().cancel_op(op_id);
                return Err(throw_signal_error(&ctx, &err));
            }
        };
        let sub_slot = std::sync::Mutex::new(Some(subscription));
        reactor.borrow_mut().attach_cancel(
            op_id,
            crate::reactor::CancelHandle::Custom(Box::new(move || {
                if let Ok(mut guard) = sub_slot.lock()
                    && let Some(mut sub) = guard.take()
                {
                    sub.dispose();
                }
            })),
        );
        op_id
    };

    if let Some(state) = ctx.userdata::<super::vael::VaelState>() {
        state
            .os_signal_listeners
            .borrow_mut()
            .push(SignalListenerEntry {
                id: listener_id,
                op_id,
                signal: sig,
                handler: Persistent::save(&ctx, handler),
                disposed: Arc::clone(&disposed),
                once: is_once,
            });
    }

    let dispose_flag = Arc::clone(&disposed);
    let dispose_fn = Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> Result<()> {
        if dispose_flag.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        if let Some(state) = ctx.userdata::<super::vael::VaelState>() {
            state
                .os_signal_listeners
                .borrow_mut()
                .retain(|entry| entry.id != listener_id);
            let still = state
                .os_signal_listeners
                .borrow()
                .iter()
                .any(|entry| entry.op_id == op_id && !entry.disposed.load(Ordering::Acquire));
            if !still {
                let _ = state.reactor.borrow_mut().cancel_op(op_id);
            }
        }
        Ok(())
    })?
    .with_length(0)?;

    let sub_obj = Object::new(ctx.clone())?;
    set_null_proto(&ctx, &sub_obj)?;
    define_prop(&sub_obj, "signal", sig.as_str())?;
    define_prop(&sub_obj, "dispose", dispose_fn.clone())?;
    let dispose_sym = symbol_dispose(&ctx)?;
    let atom = rquickjs::Atom::from_value(ctx.clone(), &dispose_sym)?;
    sub_obj.prop(atom, Property::from(dispose_fn))?;
    freeze_native(&ctx, &sub_obj)?;
    Ok(sub_obj)
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(not(target_arch = "wasm32"))]
fn signals_raise_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if let Some(err) = worker_host_denied(&ctx, "workers cannot raise process signals") {
        return Err(err);
    }
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "raise takes exactly one argument",
        ));
    }
    let signal = &args.0[0];
    if signal.is_number() {
        let num = signal
            .as_number()
            .ok_or_else(|| Exception::throw_type(&ctx, "signal must be a string or number"))?;
        if !num.is_finite() || num.fract() != 0.0 || !(0.0..=64.0).contains(&num) {
            return Err(Exception::throw_range(
                &ctx,
                "signal number must be an integer in 0..=64",
            ));
        }
        os_core::send_signal(
            std::process::id(),
            os_core::SignalSendTarget::Number(num as i32),
        )
        .map_err(|err| throw_signal_error(&ctx, &err))?;
        return Ok(Value::new_undefined(ctx));
    }
    let text = read_strict_string(&ctx, signal, "signal must be a string or number", 64)?;
    let Some(sig) = os_core::Signal::from_name(&text) else {
        return Err(Exception::throw_type(
            &ctx,
            &format!("unsupported signal: {text}"),
        ));
    };
    os_core::raise_signal(sig).map_err(|err| throw_signal_error(&ctx, &err))?;
    Ok(Value::new_undefined(ctx))
}

#[cfg(not(target_arch = "wasm32"))]
fn signals_on_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    register_signal_listener(ctx, args, false)
}

#[cfg(not(target_arch = "wasm32"))]
fn signals_once_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    register_signal_listener(ctx, args, true)
}

#[cfg(not(target_arch = "wasm32"))]
fn signals_off_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<bool> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/signals is unavailable in virtual-fs mode",
        ));
    }
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "off takes exactly two arguments",
        ));
    }
    let sig_name = read_strict_string(&ctx, &args.0[0], "signal must be a string", 64)?;
    let Some(sig) = os_core::Signal::from_name(&sig_name) else {
        return Err(Exception::throw_type(
            &ctx,
            &format!("unsupported signal: {sig_name}"),
        ));
    };
    if sig.number().is_none() {
        return Err(Exception::throw_type(
            &ctx,
            &format!("unsupported signal: {sig_name}"),
        ));
    }
    let Some(handler) = args.0[1].clone().into_function() else {
        return Err(Exception::throw_type(
            &ctx,
            "signal handler must be a function",
        ));
    };

    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let target_raw = handler.as_value().clone();
    let mut matched_op: Option<crate::reactor::OpId> = None;
    {
        let mut listeners = state.os_signal_listeners.borrow_mut();
        let mut match_idx: Option<usize> = None;
        for (idx, entry) in listeners.iter().enumerate() {
            if entry.signal == sig && !entry.disposed.load(Ordering::Acquire) {
                let stored = entry.handler.clone().restore(&ctx)?;
                if stored.as_value() == &target_raw {
                    match_idx = Some(idx);
                    break;
                }
            }
        }
        if let Some(idx) = match_idx {
            let entry = listeners.remove(idx);
            entry.disposed.store(true, Ordering::Release);
            let still = listeners
                .iter()
                .any(|other| other.op_id == entry.op_id && !other.disposed.load(Ordering::Acquire));
            if !still {
                matched_op = Some(entry.op_id);
            }
            if let Some(op_id) = matched_op {
                let _ = state.reactor.borrow_mut().cancel_op(op_id);
            }
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(not(target_arch = "wasm32"))]
fn signals_wait_for_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        if is_virtual_fs(ctx) {
            return Err(Exception::throw_message(
                ctx,
                "vael:os/signals is unavailable in virtual-fs mode",
            ));
        }
        if let Some(err) = worker_host_denied(ctx, "workers cannot wait for process signals") {
            return Err(err);
        }
        if args.0.is_empty() || args.0.len() > 2 {
            return Err(Exception::throw_type(ctx, "waitFor takes 1 or 2 arguments"));
        }
        let sig = read_catchable_signal(ctx, &args.0[0])?;
        let timeout = match args.0.get(1) {
            Some(v) => read_wait_options(ctx, v)?,
            None => None,
        };
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let reactor = Rc::clone(&state.reactor);
        let (op_id, promise) = reactor.borrow_mut().create_promise(ctx, false, None)?;
        let completions = reactor.borrow().completions_handle();
        let wait_handle = match os_core::wait_for_signal(
            sig,
            timeout,
            Box::new(move |res| {
                completions.push_resolve(
                    op_id,
                    Box::new(move |ctx| match res {
                        Ok(delivered) => Ok(crate::reactor::JsOutcome::Resolve(
                            JsString::from_str(ctx.clone(), delivered.as_str())?.into_value(),
                        )),
                        Err(os_core::SignalError::Timeout(sig_name)) => {
                            let err = make_coded_error(
                                ctx,
                                None,
                                "VAEL_OS_SIGNAL_TIMEOUT",
                                &format!("timed out waiting for signal {sig_name}"),
                            )?;
                            Ok(crate::reactor::JsOutcome::Reject(err))
                        }
                        Err(err) => {
                            let msg = err.to_string();
                            let raw = unsafe { rquickjs::qjs::JS_NewError(ctx.as_raw().as_ptr()) };
                            let err_val = unsafe { Value::from_raw(ctx.clone(), raw) };
                            if let Some(obj) = err_val.as_object() {
                                let _ = obj.prop(
                                    "message",
                                    Property::from(msg.as_str()).writable().configurable(),
                                );
                            }
                            Ok(crate::reactor::JsOutcome::Reject(err_val))
                        }
                    }),
                );
            }),
        ) {
            Ok(h) => h,
            Err(err) => {
                let _ = reactor.borrow_mut().cancel_op(op_id);
                return Err(throw_signal_error(ctx, &err));
            }
        };
        let handle_slot = std::sync::Mutex::new(Some(wait_handle));
        reactor.borrow_mut().attach_cancel(
            op_id,
            crate::reactor::CancelHandle::Custom(Box::new(move || {
                if let Ok(mut guard) = handle_slot.lock()
                    && let Some(mut handle) = guard.take()
                {
                    handle.cancel();
                }
            })),
        );
        Ok(promise.into_value())
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn signals_send_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<()> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/signals is unavailable in virtual-fs mode",
        ));
    }
    if let Some(err) = worker_host_denied(&ctx, "workers cannot signal other processes") {
        return Err(err);
    }
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(&ctx, "send takes 1 or 2 arguments"));
    }
    let pid = read_strict_pid(&ctx, &args.0[0])?;
    let target = match args.0.get(1) {
        None => os_core::SignalSendTarget::Signal(os_core::Signal::SigTerm),
        Some(v) if v.is_undefined() => os_core::SignalSendTarget::Signal(os_core::Signal::SigTerm),
        Some(v) if v.is_string() => {
            let text = read_strict_string(&ctx, v, "signal must be a string or number", 64)?;
            let Some(sig) = os_core::Signal::from_name(&text) else {
                return Err(Exception::throw_type(
                    &ctx,
                    &format!("unsupported signal: {text}"),
                ));
            };
            os_core::SignalSendTarget::Signal(sig)
        }
        Some(v) if v.is_number() => {
            let num = v
                .as_number()
                .ok_or_else(|| Exception::throw_type(&ctx, "signal must be a string or number"))?;
            if !num.is_finite() || num.fract() != 0.0 || !(0.0..=64.0).contains(&num) {
                return Err(Exception::throw_range(
                    &ctx,
                    "signal number must be an integer in 0..=64",
                ));
            }
            os_core::SignalSendTarget::Number(num as i32)
        }
        Some(_) => {
            return Err(Exception::throw_type(
                &ctx,
                "signal must be a string or number",
            ));
        }
    };
    os_core::send_signal(pid, target).map_err(|err| throw_signal_error(&ctx, &err))
}

#[cfg(not(target_arch = "wasm32"))]
fn sysinfo_hostname_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<String> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/sysinfo is unavailable in virtual-fs mode",
        ));
    }
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "hostname takes no arguments"));
    }
    os_core::hostname().map_err(|err| Exception::throw_message(&ctx, &err.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
fn sysinfo_uptime_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<f64> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/sysinfo is unavailable in virtual-fs mode",
        ));
    }
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "uptime takes no arguments"));
    }
    os_core::uptime().map_err(|err| Exception::throw_message(&ctx, &err.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
fn sysinfo_cpus_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Array<'js>> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/sysinfo is unavailable in virtual-fs mode",
        ));
    }
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "cpus takes no arguments"));
    }
    let list = os_core::cpus().map_err(|err| Exception::throw_message(&ctx, &err.to_string()))?;
    let array = Array::new(ctx.clone())?;
    for (idx, cpu) in list.iter().enumerate() {
        let obj = Object::new(ctx.clone())?;
        set_null_proto(&ctx, &obj)?;
        define_prop(&obj, "model", cpu.model.as_str())?;
        define_prop(&obj, "speedMHz", cpu.speed_mhz)?;
        define_prop(&obj, "logicalIndex", f64::from(cpu.logical_index))?;
        freeze_native(&ctx, &obj)?;
        array.as_object().prop(
            idx as u32,
            Property::from(obj).writable().enumerable().configurable(),
        )?;
    }
    freeze_native(&ctx, array.as_object())?;
    Ok(array)
}

#[cfg(not(target_arch = "wasm32"))]
fn sysinfo_memory_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/sysinfo is unavailable in virtual-fs mode",
        ));
    }
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "memory takes no arguments"));
    }
    let mem = os_core::memory().map_err(|err| Exception::throw_message(&ctx, &err.to_string()))?;
    let obj = Object::new(ctx.clone())?;
    set_null_proto(&ctx, &obj)?;
    define_prop(&obj, "totalBytes", mem.total_bytes as f64)?;
    define_prop(&obj, "freeBytes", mem.free_bytes as f64)?;
    define_prop(&obj, "availableBytes", mem.available_bytes as f64)?;
    define_prop(&obj, "usedBytes", mem.used_bytes as f64)?;
    define_prop(&obj, "swapTotalBytes", mem.swap_total_bytes as f64)?;
    define_prop(&obj, "swapFreeBytes", mem.swap_free_bytes as f64)?;
    freeze_native(&ctx, &obj)?;
    Ok(obj)
}

#[cfg(not(target_arch = "wasm32"))]
fn sysinfo_disk_usage_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/sysinfo is unavailable in virtual-fs mode",
        ));
    }
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "diskUsage takes exactly one argument",
        ));
    }
    let path = read_strict_string(&ctx, &args.0[0], "path must be a string", 16_384)?;
    let usage = match os_core::disk_usage(&path) {
        Ok(u) => u,
        Err(os_core::SysInfoError::InvalidInput(msg)) => {
            return Err(Exception::throw_type(&ctx, msg));
        }
        Err(err) => return Err(Exception::throw_message(&ctx, &err.to_string())),
    };
    let obj = Object::new(ctx.clone())?;
    set_null_proto(&ctx, &obj)?;
    define_prop(&obj, "path", usage.path.as_str())?;
    define_prop(&obj, "totalBytes", usage.total_bytes as f64)?;
    define_prop(&obj, "freeBytes", usage.free_bytes as f64)?;
    define_prop(&obj, "availableBytes", usage.available_bytes as f64)?;
    define_prop(&obj, "usedBytes", usage.used_bytes as f64)?;
    freeze_native(&ctx, &obj)?;
    Ok(obj)
}

#[cfg(not(target_arch = "wasm32"))]
fn sysinfo_loadavg_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Array<'js>> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/sysinfo is unavailable in virtual-fs mode",
        ));
    }
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "loadavg takes no arguments"));
    }
    let loads =
        os_core::loadavg().map_err(|err| Exception::throw_message(&ctx, &err.to_string()))?;
    let array = Array::new(ctx.clone())?;
    for (idx, val) in loads.into_iter().enumerate() {
        array.as_object().prop(
            idx as u32,
            Property::from(val).writable().enumerable().configurable(),
        )?;
    }
    freeze_native(&ctx, array.as_object())?;
    Ok(array)
}

#[cfg(not(target_arch = "wasm32"))]
fn sysinfo_network_interfaces_fn<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
) -> Result<Object<'js>> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/sysinfo is unavailable in virtual-fs mode",
        ));
    }
    if !args.0.is_empty() {
        return Err(Exception::throw_type(
            &ctx,
            "networkInterfaces takes no arguments",
        ));
    }
    let map = os_core::network_interfaces()
        .map_err(|err| Exception::throw_message(&ctx, &err.to_string()))?;
    let root = Object::new(ctx.clone())?;
    set_null_proto(&ctx, &root)?;
    for (iface_name, entries) in &map {
        let array = Array::new(ctx.clone())?;
        for (idx, info) in entries.iter().enumerate() {
            let obj = Object::new(ctx.clone())?;
            set_null_proto(&ctx, &obj)?;
            define_prop(&obj, "address", info.address.as_str())?;
            define_prop(&obj, "netmask", info.netmask.as_str())?;
            define_prop(&obj, "family", info.family.as_str())?;
            define_prop(&obj, "mac", info.mac.as_str())?;
            define_prop(&obj, "internal", info.internal)?;
            define_prop(&obj, "cidr", opt_str_to_js(&ctx, info.cidr.as_deref())?)?;
            if let Some(scope_id) = info.scope_id {
                define_prop(&obj, "scopeId", f64::from(scope_id))?;
            }
            freeze_native(&ctx, &obj)?;
            array.as_object().prop(
                idx as u32,
                Property::from(obj).writable().enumerable().configurable(),
            )?;
        }
        freeze_native(&ctx, array.as_object())?;
        define_prop(&root, iface_name, array)?;
    }
    freeze_native(&ctx, &root)?;
    Ok(root)
}

#[cfg(not(target_arch = "wasm32"))]
fn process_info_to_js<'js>(ctx: &Ctx<'js>, info: &os_core::ProcessInfo) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    define_prop(&obj, "pid", f64::from(info.pid))?;
    define_prop(&obj, "ppid", opt_u32_to_js(ctx, info.ppid))?;
    define_prop(&obj, "name", info.name.as_str())?;
    define_prop(&obj, "exe", opt_str_to_js(ctx, info.exe.as_deref())?)?;
    define_prop(
        &obj,
        "cmdline",
        strings_to_frozen_array(ctx, &info.cmdline)?,
    )?;
    define_prop(&obj, "uid", opt_u32_to_js(ctx, info.uid))?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_proc_query<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    allow_case: bool,
) -> Result<(os_core::ProcQuery, bool)> {
    let mut query = os_core::ProcQuery::default();
    let mut case_sensitive = !cfg!(target_os = "windows");
    parse_options(ctx, value, "options must be an object", |ctx, key, val| {
        if key == "maxProcesses" && !val.is_undefined() {
            let num = val.as_number().ok_or_else(|| {
                Exception::throw_type(ctx, "options.maxProcesses must be a number")
            })?;
            if !num.is_finite()
                || num.fract() != 0.0
                || num < 1.0
                || num > (os_core::MAX_PROCESS_COUNT as f64)
            {
                return Err(Exception::throw_range(
                    ctx,
                    "options.maxProcesses must be a safe integer between 1 and 65536",
                ));
            }
            query.max_processes = num as usize;
        } else if key == "includeCmdline" && !val.is_undefined() {
            query.include_cmdline = val.as_bool().ok_or_else(|| {
                Exception::throw_type(ctx, "options.includeCmdline must be a boolean")
            })?;
        } else if allow_case && key == "caseSensitive" && !val.is_undefined() {
            case_sensitive = val.as_bool().ok_or_else(|| {
                Exception::throw_type(ctx, "options.caseSensitive must be a boolean")
            })?;
        }
        Ok(())
    })?;
    Ok((query, case_sensitive))
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn throw_proc_error(ctx: &Ctx<'_>, err: &os_core::ProcError) -> rquickjs::Error {
    match err {
        os_core::ProcError::InvalidInput(msg) => Exception::throw_type(ctx, msg),
        os_core::ProcError::OutOfRange(msg) => Exception::throw_range(ctx, msg),
        os_core::ProcError::System(_) | os_core::ProcError::Unsupported => {
            Exception::throw_message(ctx, &err.to_string())
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn proc_current_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/proc is unavailable in virtual-fs mode",
        ));
    }
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "current takes no arguments"));
    }
    match os_core::current_process() {
        Ok(mut info) => {
            if let Some(argv) = ctx.userdata::<crate::runtime::ScriptArgv>() {
                info.cmdline.clone_from(&argv.0);
            }
            process_info_to_js(&ctx, &info)
        }
        Err(err) => Err(throw_proc_error(&ctx, &err)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn proc_list_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Array<'js>> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/proc is unavailable in virtual-fs mode",
        ));
    }
    if let Some(err) = worker_host_denied(&ctx, "workers cannot inspect other processes") {
        return Err(err);
    }
    if args.0.len() > 1 {
        return Err(Exception::throw_type(
            &ctx,
            "list takes at most one argument",
        ));
    }
    let query = read_proc_query(&ctx, args.0.first(), false)?.0;
    let list = os_core::list_processes_with(query).map_err(|err| throw_proc_error(&ctx, &err))?;
    let array = Array::new(ctx.clone())?;
    for (idx, info) in list.iter().enumerate() {
        let obj = process_info_to_js(&ctx, info)?;
        array.as_object().prop(
            idx as u32,
            Property::from(obj).writable().enumerable().configurable(),
        )?;
    }
    freeze_native(&ctx, array.as_object())?;
    Ok(array)
}

#[cfg(not(target_arch = "wasm32"))]
fn proc_get_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/proc is unavailable in virtual-fs mode",
        ));
    }
    if let Some(err) = worker_host_denied(&ctx, "workers cannot inspect other processes") {
        return Err(err);
    }
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(&ctx, "get takes 1 or 2 arguments"));
    }
    let pid = read_strict_pid(&ctx, &args.0[0])?;
    let query = read_proc_query(&ctx, args.0.get(1), false)?.0;
    match os_core::get_process_with(pid, query) {
        Ok(Some(info)) => Ok(process_info_to_js(&ctx, &info)?.into_value()),
        Ok(None) => Ok(Value::new_null(ctx)),
        Err(err) => Err(throw_proc_error(&ctx, &err)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn proc_find_by_name_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Array<'js>> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/proc is unavailable in virtual-fs mode",
        ));
    }
    if let Some(err) = worker_host_denied(&ctx, "workers cannot inspect other processes") {
        return Err(err);
    }
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "findByName takes 1 or 2 arguments",
        ));
    }
    let name = read_strict_string(&ctx, &args.0[0], "name must be a string", 4096)?;
    let (query, case_sensitive) = read_proc_query(&ctx, args.0.get(1), true)?;
    let list = os_core::find_processes_by_name_with(&name, case_sensitive, query)
        .map_err(|err| throw_proc_error(&ctx, &err))?;
    let array = Array::new(ctx.clone())?;
    for (idx, info) in list.iter().enumerate() {
        let obj = process_info_to_js(&ctx, info)?;
        array.as_object().prop(
            idx as u32,
            Property::from(obj).writable().enumerable().configurable(),
        )?;
    }
    freeze_native(&ctx, array.as_object())?;
    Ok(array)
}

#[cfg(not(target_arch = "wasm32"))]
fn proc_is_running_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<bool> {
    if is_virtual_fs(&ctx) {
        return Err(Exception::throw_message(
            &ctx,
            "vael:os/proc is unavailable in virtual-fs mode",
        ));
    }
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "isRunning takes exactly one argument",
        ));
    }
    let pid = read_strict_pid(&ctx, &args.0[0])?;
    os_core::is_process_running(pid).map_err(|err| throw_proc_error(&ctx, &err))
}

fn zero_arg_opt_dir<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
    name: &str,
    resolver: fn() -> Option<PathBuf>,
) -> Result<Value<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(
            &ctx,
            &format!("{name} takes no arguments"),
        ));
    }
    if is_virtual_fs(&ctx) {
        return Ok(Value::new_null(ctx));
    }
    opt_path_to_js(&ctx, resolver())
}

fn temp_dir_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "tempDir takes no arguments"));
    }
    if is_virtual_fs(&ctx) {
        // `tempDir()` is a pure path query declared `(): string` (unlike the
        // nullable dirs): return synthetic `"/tmp"`, never the host temp
        // directory. This matches `vael:fs` lazy `/tmp` creation on
        // `mktemp`/`mkdtemp` (so `/tmp` never consumes a directory quota
        // slot upfront), consistent with `std::env::temp_dir()`.
        return Ok(JsString::from_str(ctx.clone(), "/tmp")?.into_value());
    }
    opt_path_to_js(&ctx, Some(os_core::temp_dir()))
}

fn special_folder_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "specialFolder takes exactly one argument",
        ));
    }
    let val = &args.0[0];
    if !val.is_string() {
        return Err(Exception::throw_type(&ctx, "folder must be a string"));
    }
    let js_str = JsString::from_value(val.clone())
        .map_err(|_| Exception::throw_type(&ctx, "folder must be a string"))?;
    if js_str
        .clone()
        .to_cstring()
        .map(|cstr| cstr.len() > 128)
        .unwrap_or(true)
    {
        return Err(Exception::throw_range(
            &ctx,
            "input exceeds maximum byte length",
        ));
    }
    let name = js_str
        .to_string()
        .map_err(|_| Exception::throw_type(&ctx, "folder must be a valid string"))?;
    let Some(folder) = os_core::SpecialFolder::parse(&name) else {
        return Err(Exception::throw_type(&ctx, "unknown special folder name"));
    };
    if is_virtual_fs(&ctx) {
        return Ok(Value::new_null(ctx));
    }
    opt_path_to_js(&ctx, os_core::special_folder(folder))
}

fn xdg_dirs_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "xdgDirs takes no arguments"));
    }
    let dirs = if is_virtual_fs(&ctx) {
        os_core::XdgDirs::default()
    } else {
        os_core::xdg_dirs()
    };
    let obj = Object::new(ctx.clone())?;
    set_null_proto(&ctx, &obj)?;
    define_prop(&obj, "configHome", opt_path_to_js(&ctx, dirs.config_home)?)?;
    define_prop(&obj, "dataHome", opt_path_to_js(&ctx, dirs.data_home)?)?;
    define_prop(&obj, "cacheHome", opt_path_to_js(&ctx, dirs.cache_home)?)?;
    define_prop(&obj, "stateHome", opt_path_to_js(&ctx, dirs.state_home)?)?;
    define_prop(&obj, "runtimeDir", opt_path_to_js(&ctx, dirs.runtime_dir)?)?;
    define_prop(
        &obj,
        "dataDirs",
        paths_to_frozen_array(&ctx, dirs.data_dirs)?,
    )?;
    define_prop(
        &obj,
        "configDirs",
        paths_to_frozen_array(&ctx, dirs.config_dirs)?,
    )?;
    freeze_native(&ctx, &obj)?;
    Ok(obj)
}

/// Creates the frozen public module object for `vael:os`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    define_prop(&object, "platform", logic::platform())?;
    define_prop(&object, "arch", logic::arch())?;
    define_prop(&object, "WINDOWS", logic::WINDOWS)?;
    define_prop(&object, "LINUX", logic::LINUX)?;
    define_prop(&object, "DARWIN", logic::DARWIN)?;
    define_prop(&object, "FREEBSD", logic::FREEBSD)?;
    define_prop(&object, "UNIX", logic::UNIX)?;
    define_prop(&object, "EOL", logic::EOL)?;
    define_prop(&object, "PATH_SEP", logic::PATH_SEP)?;
    define_prop(&object, "DIR_SEP", logic::DIR_SEP)?;
    define_prop(&object, "DEV_NULL", logic::DEV_NULL)?;
    define_prop(&object, "EXE_EXT", logic::EXE_EXT)?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

/// Creates the frozen public module object for `vael:os/dirs`.
pub(super) fn dirs_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;

    type OptDirResolver = (&'static str, fn() -> Option<PathBuf>);
    let opt_dirs: &[OptDirResolver] = &[
        ("homeDir", os_core::home_dir),
        ("configDir", os_core::config_dir),
        ("dataDir", os_core::data_dir),
        ("localDataDir", os_core::local_data_dir),
        ("cacheDir", os_core::cache_dir),
        ("stateDir", os_core::state_dir),
        ("runtimeDir", os_core::runtime_dir),
        ("desktopDir", os_core::desktop_dir),
        ("documentsDir", os_core::documents_dir),
        ("downloadsDir", os_core::downloads_dir),
        ("picturesDir", os_core::pictures_dir),
    ];

    for &(name, resolver) in opt_dirs {
        define_method(
            &object,
            name,
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
                zero_arg_opt_dir(ctx, args, name, resolver)
            })?,
            0,
        )?;
    }

    define_method(
        &object,
        "tempDir",
        Function::new(ctx.clone(), temp_dir_fn)?,
        0,
    )?;
    define_method(
        &object,
        "specialFolder",
        Function::new(ctx.clone(), special_folder_fn)?,
        1,
    )?;
    define_method(
        &object,
        "xdgDirs",
        Function::new(ctx.clone(), xdg_dirs_fn)?,
        0,
    )?;

    freeze_native(ctx, &object)?;
    Ok(object)
}

/// Creates the frozen public module object for `vael:os/release`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn release_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    define_method(
        &object,
        "release",
        Function::new(ctx.clone(), release_fn)?,
        0,
    )?;
    define_method(
        &object,
        "parseOsRelease",
        Function::new(ctx.clone(), parse_os_release_fn)?,
        2,
    )?;
    define_method(
        &object,
        "parseSystemVersionPlist",
        Function::new(ctx.clone(), parse_system_version_plist_fn)?,
        1,
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

/// Creates the frozen public module object for `vael:os/user`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn user_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    define_method(
        &object,
        "current",
        Function::new(ctx.clone(), user_current_fn)?,
        0,
    )?;
    define_method(
        &object,
        "lookup",
        Function::new(ctx.clone(), user_lookup_fn)?,
        1,
    )?;
    define_method(
        &object,
        "lookupGroup",
        Function::new(ctx.clone(), user_lookup_group_fn)?,
        1,
    )?;
    define_method(
        &object,
        "groups",
        Function::new(ctx.clone(), user_groups_fn)?,
        1,
    )?;
    define_method(
        &object,
        "isElevated",
        Function::new(ctx.clone(), user_is_elevated_fn)?,
        0,
    )?;
    define_method(
        &object,
        "currentAsync",
        Function::new(ctx.clone(), user_current_async_fn)?,
        0,
    )?;
    define_method(
        &object,
        "lookupAsync",
        Function::new(ctx.clone(), user_lookup_async_fn)?,
        1,
    )?;
    define_method(
        &object,
        "lookupGroupAsync",
        Function::new(ctx.clone(), user_lookup_group_async_fn)?,
        1,
    )?;
    define_method(
        &object,
        "groupsAsync",
        Function::new(ctx.clone(), user_groups_async_fn)?,
        1,
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

/// Creates the frozen public module object for `vael:os/signals`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn signals_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    let signals_map = Object::new(ctx.clone())?;
    set_null_proto(ctx, &signals_map)?;
    for (name, num) in os_core::supported_signals() {
        define_prop(&signals_map, name, num)?;
    }
    freeze_native(ctx, &signals_map)?;
    define_prop(&object, "SIGNALS", signals_map)?;
    define_method(&object, "on", Function::new(ctx.clone(), signals_on_fn)?, 2)?;
    define_method(
        &object,
        "once",
        Function::new(ctx.clone(), signals_once_fn)?,
        2,
    )?;
    define_method(
        &object,
        "off",
        Function::new(ctx.clone(), signals_off_fn)?,
        2,
    )?;
    define_method(
        &object,
        "waitFor",
        Function::new(ctx.clone(), signals_wait_for_fn)?,
        2,
    )?;
    define_method(
        &object,
        "send",
        Function::new(ctx.clone(), signals_send_fn)?,
        2,
    )?;
    define_method(
        &object,
        "raise",
        Function::new(ctx.clone(), signals_raise_fn)?,
        1,
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

/// Creates the frozen public module object for `vael:os/sysinfo`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn sysinfo_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    define_method(
        &object,
        "hostname",
        Function::new(ctx.clone(), sysinfo_hostname_fn)?,
        0,
    )?;
    define_method(
        &object,
        "uptime",
        Function::new(ctx.clone(), sysinfo_uptime_fn)?,
        0,
    )?;
    define_method(
        &object,
        "cpus",
        Function::new(ctx.clone(), sysinfo_cpus_fn)?,
        0,
    )?;
    define_method(
        &object,
        "memory",
        Function::new(ctx.clone(), sysinfo_memory_fn)?,
        0,
    )?;
    define_method(
        &object,
        "diskUsage",
        Function::new(ctx.clone(), sysinfo_disk_usage_fn)?,
        1,
    )?;
    define_method(
        &object,
        "loadavg",
        Function::new(ctx.clone(), sysinfo_loadavg_fn)?,
        0,
    )?;
    define_method(
        &object,
        "networkInterfaces",
        Function::new(ctx.clone(), sysinfo_network_interfaces_fn)?,
        0,
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

/// Creates the frozen public module object for `vael:os/proc`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn proc_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    define_method(
        &object,
        "current",
        Function::new(ctx.clone(), proc_current_fn)?,
        0,
    )?;
    define_method(
        &object,
        "list",
        Function::new(ctx.clone(), proc_list_fn)?,
        0,
    )?;
    define_method(&object, "get", Function::new(ctx.clone(), proc_get_fn)?, 1)?;
    define_method(
        &object,
        "findByName",
        Function::new(ctx.clone(), proc_find_by_name_fn)?,
        2,
    )?;
    define_method(
        &object,
        "isRunning",
        Function::new(ctx.clone(), proc_is_running_fn)?,
        1,
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

/// The native QuickJS module served for `vael:os`.
pub(super) struct OsModule;

impl ModuleDef for OsModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, SPECIFIER, EXPORTS, false)
    }
}

/// The native QuickJS module served for `vael:os/dirs`.
pub(super) struct OsDirsModule;

impl ModuleDef for OsDirsModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in DIRS_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, DIRS_SPECIFIER, DIRS_EXPORTS, false)
    }
}

/// The native QuickJS module served for `vael:os/release`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct OsReleaseModule;

#[cfg(not(target_arch = "wasm32"))]
impl ModuleDef for OsReleaseModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in RELEASE_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, RELEASE_SPECIFIER, RELEASE_EXPORTS, false)
    }
}

/// The native QuickJS module served for `vael:os/user`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct OsUserModule;

#[cfg(not(target_arch = "wasm32"))]
impl ModuleDef for OsUserModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in USER_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, USER_SPECIFIER, USER_EXPORTS, false)
    }
}

/// The native QuickJS module served for `vael:os/signals`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct OsSignalsModule;

#[cfg(not(target_arch = "wasm32"))]
impl ModuleDef for OsSignalsModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in SIGNALS_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, SIGNALS_SPECIFIER, SIGNALS_EXPORTS, false)
    }
}

/// The native QuickJS module served for `vael:os/sysinfo`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct OsSysinfoModule;

#[cfg(not(target_arch = "wasm32"))]
impl ModuleDef for OsSysinfoModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in SYSINFO_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, SYSINFO_SPECIFIER, SYSINFO_EXPORTS, false)
    }
}

/// The native QuickJS module served for `vael:os/proc`.
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct OsProcModule;

#[cfg(not(target_arch = "wasm32"))]
impl ModuleDef for OsProcModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in PROC_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, PROC_SPECIFIER, PROC_EXPORTS, false)
    }
}
