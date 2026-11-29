//! Native `vael:os` v2 and `vael:os/dirs` bindings for the QuickJS runtime.
//!
//! Build-target constants (`platform`, `arch`) come from `vaeljs_builtins::os`,
//! while host OS release metadata (`release()`) and standard / XDG / `.NET SpecialFolder`
//! directory resolution (`vael:os/dirs`) come from `vaeljs_os_core`. Both
//! modules expose frozen objects and share exact function identity between
//! `Vael.getBuiltInModule(...)` and `import ... from ...`.

use std::path::PathBuf;

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, String as JsString, Value, function::Rest,
    module::ModuleDef, object::Property,
};
use vaeljs_builtins::os as logic;
use vaeljs_os_core as os_core;

use crate::native::{freeze_native, set_null_proto};

/// Canonical module specifier for `vael:os`.
pub(super) const SPECIFIER: &str = logic::SPECIFIER;

/// Exact named exports of `vael:os`.
pub(super) const EXPORTS: &[&str] = &["platform", "arch", "release"];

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

fn is_virtual_fs(ctx: &Ctx<'_>) -> bool {
    ctx.userdata::<super::vael::VaelState>()
        .is_some_and(|s| s.in_virtual_fs)
}

fn release_fn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(&ctx, "release takes no arguments"));
    }
    let info = if is_virtual_fs(&ctx) {
        os_core::OsRelease {
            variant: os_core::OsVariant::Unknown,
            ..os_core::OsRelease::default()
        }
    } else {
        os_core::release()
    };
    let obj = Object::new(ctx.clone())?;
    set_null_proto(&ctx, &obj)?;
    define_prop(&obj, "id", info.id.as_str())?;
    define_prop(&obj, "name", info.name.as_str())?;
    define_prop(&obj, "prettyName", info.pretty_name.as_str())?;
    define_prop(&obj, "version", info.version.as_str())?;
    define_prop(&obj, "versionId", info.version_id.as_str())?;
    define_prop(&obj, "codename", info.codename.as_str())?;
    define_prop(&obj, "build", info.build.as_str())?;
    define_prop(&obj, "edition", info.edition.as_str())?;
    define_prop(&obj, "variant", info.variant.as_str())?;
    freeze_native(&ctx, &obj)?;
    Ok(obj)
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
    define_method(
        &object,
        "release",
        Function::new(ctx.clone(), release_fn)?,
        0,
    )?;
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
