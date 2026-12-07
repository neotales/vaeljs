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

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, String as JsString, Value, function::Rest,
    module::ModuleDef, object::Property,
};
use vaeljs_builtins::os as logic;
use vaeljs_std::os as os_core;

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
pub(super) const USER_EXPORTS: &[&str] =
    &["current", "lookup", "lookupGroup", "groups", "isElevated"];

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
    let text = js_str
        .to_string()
        .map_err(|_| Exception::throw_type(ctx, "string contains an unpaired UTF-16 surrogate"))?;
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
        crate::native::with_uint8_array_bytes(
            &ctx,
            val,
            "content must be a string or Uint8Array",
            |bytes| {
                if bytes.len() > MAX_PARSER_INPUT_BYTES {
                    return Err(Exception::throw_range(
                        &ctx,
                        "input exceeds maximum byte length",
                    ));
                }
                Ok(os_core::parse_macos_system_version_plist_bytes(
                    bytes, false,
                ))
            },
        )?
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
        let s = read_strict_string(ctx, value, "nameOrId must be a string or number", 4096)?;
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
            4096,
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
fn user_is_elevated_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<bool> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "isElevated takes no arguments"));
    }
    os_core::is_elevated().map_err(|err| Exception::throw_message(&ctx, &err.to_string()))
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

fn temp_dir_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<String> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "tempDir takes no arguments"));
    }
    if is_virtual_fs(&ctx) {
        return Ok("/tmp".to_owned());
    }
    Ok(path_to_string(os_core::temp_dir()))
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
        1,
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
        0,
    )?;
    define_method(
        &object,
        "isElevated",
        Function::new(ctx.clone(), user_is_elevated_fn)?,
        0,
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
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(os) = state.os.as_ref() else {
            return Err(rquickjs::Error::Unknown);
        };
        let object = os.clone().restore(ctx)?;
        for name in EXPORTS {
            let value: Value<'js> = object.get(*name)?;
            exports.export(*name, value)?;
        }
        Ok(())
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
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(os_dirs) = state.os_dirs.as_ref() else {
            return Err(rquickjs::Error::Unknown);
        };
        let object = os_dirs.clone().restore(ctx)?;
        for name in DIRS_EXPORTS {
            let value: Value<'js> = object.get(*name)?;
            exports.export(*name, value)?;
        }
        Ok(())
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
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(os_release) = state.os_release.as_ref() else {
            return Err(rquickjs::Error::Unknown);
        };
        let object = os_release.clone().restore(ctx)?;
        for name in RELEASE_EXPORTS {
            let value: Value<'js> = object.get(*name)?;
            exports.export(*name, value)?;
        }
        Ok(())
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
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(os_user) = state.os_user.as_ref() else {
            return Err(rquickjs::Error::Unknown);
        };
        let object = os_user.clone().restore(ctx)?;
        for name in USER_EXPORTS {
            let value: Value<'js> = object.get(*name)?;
            exports.export(*name, value)?;
        }
        Ok(())
    }
}
