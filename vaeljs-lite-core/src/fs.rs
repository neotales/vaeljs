//! Native `vael:fs` bindings for QuickJS.
//!
//! All core filesystem operations live in the engine-neutral [`vaeljs_std::fs`]
//! crate. This module builds one frozen `FsObject` per context with the 14
//! exports in [`vaeljs_std::fs::EXPORTS`] and shares those exact function objects
//! across `Vael.getBuiltInModule("vael:fs")` and `import ... from "vael:fs"`.

use std::path::PathBuf;

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, String as JsString, TypedArray, Value,
    function::Rest, module::ModuleDef, object::Property,
};
use vaeljs_std::fs::{
    AtomicWriteOptions, CopyOptions, DirEntry, FileInfo, FsError, MkdirOptions, ReadOptions,
    RemoveOptions, WriteOptions,
};

use crate::native::{freeze_native, parse_options, throw_coded_error, with_uint8_array_bytes};

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

/// Creates the frozen public registry object for `vael:fs`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set(
        "readFile",
        Function::new(ctx.clone(), read_file)?
            .with_name("readFile")?
            .with_length(2)?,
    )?;
    object.set(
        "readTextFile",
        Function::new(ctx.clone(), read_text_file)?
            .with_name("readTextFile")?
            .with_length(2)?,
    )?;
    object.set(
        "writeFile",
        Function::new(ctx.clone(), write_file)?
            .with_name("writeFile")?
            .with_length(3)?,
    )?;
    object.set(
        "writeTextFile",
        Function::new(ctx.clone(), write_text_file)?
            .with_name("writeTextFile")?
            .with_length(3)?,
    )?;
    object.set(
        "writeFileAtomic",
        Function::new(ctx.clone(), write_file_atomic)?
            .with_name("writeFileAtomic")?
            .with_length(3)?,
    )?;
    object.set(
        "exists",
        Function::new(ctx.clone(), exists)?
            .with_name("exists")?
            .with_length(1)?,
    )?;
    object.set(
        "stat",
        Function::new(ctx.clone(), stat)?
            .with_name("stat")?
            .with_length(1)?,
    )?;
    object.set(
        "lstat",
        Function::new(ctx.clone(), lstat)?
            .with_name("lstat")?
            .with_length(1)?,
    )?;
    object.set(
        "readDir",
        Function::new(ctx.clone(), read_dir)?
            .with_name("readDir")?
            .with_length(1)?,
    )?;
    object.set(
        "mkdir",
        Function::new(ctx.clone(), mkdir)?
            .with_name("mkdir")?
            .with_length(2)?,
    )?;
    object.set(
        "remove",
        Function::new(ctx.clone(), remove)?
            .with_name("remove")?
            .with_length(2)?,
    )?;
    object.set(
        "rename",
        Function::new(ctx.clone(), rename)?
            .with_name("rename")?
            .with_length(2)?,
    )?;
    object.set(
        "copyFile",
        Function::new(ctx.clone(), copy_file)?
            .with_name("copyFile")?
            .with_length(3)?,
    )?;
    object.set(
        "realpath",
        Function::new(ctx.clone(), realpath)?
            .with_name("realpath")?
            .with_length(1)?,
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

fn throw_fs_error<'js>(ctx: &Ctx<'js>, error: FsError) -> rquickjs::Error {
    throw_coded_error(ctx, None, error.code().as_str(), &error.to_string())
}

fn read_strict_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    surrogate_err: fn() -> FsError,
) -> Result<String> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let js_str =
        JsString::from_value(value.clone()).map_err(|_| Exception::throw_type(ctx, type_msg))?;
    match js_str.to_string() {
        Ok(text) => Ok(text),
        Err(rquickjs::Error::FromJs { .. } | rquickjs::Error::Utf8(_)) => {
            Err(throw_fs_error(ctx, surrogate_err()))
        }
        Err(other) => Err(other),
    }
}

fn read_path<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> Result<String> {
    read_strict_string(ctx, value, type_msg, || FsError::InvalidPath {
        reason: "path contains an unpaired UTF-16 surrogate",
        source: None,
    })
}

fn read_text<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> Result<String> {
    read_strict_string(ctx, value, type_msg, || FsError::InvalidUtf8 {
        reason: "text contains an unpaired UTF-16 surrogate",
    })
}

fn read_uint8_array<'js>(ctx: &Ctx<'js>, value: &Value<'js>, type_msg: &str) -> Result<Vec<u8>> {
    with_uint8_array_bytes(ctx, value, type_msg, |slice| {
        let mut out = Vec::new();
        out.try_reserve_exact(slice.len()).map_err(|_| {
            throw_fs_error(
                ctx,
                FsError::Io {
                    reason: "failed to allocate byte buffer".to_owned(),
                    source: None,
                },
            )
        })?;
        out.extend_from_slice(slice);
        Ok(out)
    })
}

fn parse_fs_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    on_field: impl FnMut(&Ctx<'js>, &str, &Value<'js>) -> Result<()>,
) -> Result<()> {
    parse_options(ctx, value, "options must be a plain object", on_field)
}

fn opt_bool<'js>(ctx: &Ctx<'js>, val: &Value<'js>, target: &mut bool, msg: &str) -> Result<()> {
    if val.is_undefined() {
        return Ok(());
    }
    let Some(b) = val.as_bool() else {
        return Err(Exception::throw_type(ctx, msg));
    };
    *target = b;
    Ok(())
}

fn read_options<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<ReadOptions> {
    let mut opts = ReadOptions::default();
    parse_fs_options(ctx, value, |ctx, key, val| match key {
        "maxBytes" => {
            if val.is_undefined() {
                return Ok(());
            }
            if !val.is_number() {
                return Err(Exception::throw_type(
                    ctx,
                    "options.maxBytes must be a number",
                ));
            }
            let Some(num) = val.as_number() else {
                return Err(Exception::throw_type(
                    ctx,
                    "options.maxBytes must be a number",
                ));
            };
            if !num.is_finite() || num.trunc() != num || num < 0.0 || num > MAX_SAFE_INTEGER_F64 {
                return Err(Exception::throw_range(
                    ctx,
                    "options.maxBytes must be a non-negative safe integer",
                ));
            }
            opts.max_bytes = Some(num as u64);
            Ok(())
        }
        _ => Err(Exception::throw_type(ctx, "unknown option key")),
    })?;
    Ok(opts)
}

fn write_options<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<WriteOptions> {
    let mut opts = WriteOptions::default();
    parse_fs_options(ctx, value, |ctx, key, val| match key {
        "create" => opt_bool(
            ctx,
            val,
            &mut opts.create,
            "options.create must be a boolean",
        ),
        "createNew" => opt_bool(
            ctx,
            val,
            &mut opts.create_new,
            "options.createNew must be a boolean",
        ),
        "append" => opt_bool(
            ctx,
            val,
            &mut opts.append,
            "options.append must be a boolean",
        ),
        _ => Err(Exception::throw_type(ctx, "unknown option key")),
    })?;
    Ok(opts)
}

fn atomic_write_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
) -> Result<AtomicWriteOptions> {
    let mut opts = AtomicWriteOptions::default();
    parse_fs_options(ctx, value, |ctx, key, val| match key {
        "sync" => opt_bool(ctx, val, &mut opts.sync, "options.sync must be a boolean"),
        "overwrite" => opt_bool(
            ctx,
            val,
            &mut opts.overwrite,
            "options.overwrite must be a boolean",
        ),
        _ => Err(Exception::throw_type(ctx, "unknown option key")),
    })?;
    Ok(opts)
}

fn recursive_option<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<bool> {
    let mut recursive = false;
    parse_fs_options(ctx, value, |ctx, key, val| match key {
        "recursive" => opt_bool(
            ctx,
            val,
            &mut recursive,
            "options.recursive must be a boolean",
        ),
        _ => Err(Exception::throw_type(ctx, "unknown option key")),
    })?;
    Ok(recursive)
}

fn copy_options<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<CopyOptions> {
    let mut opts = CopyOptions::default();
    parse_fs_options(ctx, value, |ctx, key, val| match key {
        "overwrite" => opt_bool(
            ctx,
            val,
            &mut opts.overwrite,
            "options.overwrite must be a boolean",
        ),
        _ => Err(Exception::throw_type(ctx, "unknown option key")),
    })?;
    Ok(opts)
}

fn file_info_to_js<'js>(ctx: &Ctx<'js>, info: FileInfo) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    object.prop(
        "isFile",
        Property::from(info.is_file)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    object.prop(
        "isDirectory",
        Property::from(info.is_directory)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    object.prop(
        "isSymlink",
        Property::from(info.is_symlink)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    object.prop(
        "size",
        Property::from(info.size as f64)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    let modified = match info.modified_ms {
        Some(ms) => Value::new_number(ctx.clone(), ms as f64),
        None => Value::new_null(ctx.clone()),
    };
    object.prop(
        "modifiedMs",
        Property::from(modified)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    object.prop(
        "readonly",
        Property::from(info.readonly)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

fn dir_entries_to_js<'js>(ctx: &Ctx<'js>, entries: Vec<DirEntry>) -> Result<Array<'js>> {
    let array = Array::new(ctx.clone())?;
    for (index, entry) in entries.into_iter().enumerate() {
        let item = Object::new(ctx.clone())?;
        item.prop(
            "name",
            Property::from(entry.name.as_str())
                .writable()
                .enumerable()
                .configurable(),
        )?;
        item.prop(
            "isFile",
            Property::from(entry.is_file)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        item.prop(
            "isDirectory",
            Property::from(entry.is_directory)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        item.prop(
            "isSymlink",
            Property::from(entry.is_symlink)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        freeze_native(ctx, &item)?;
        array.as_object().prop(
            index as u32,
            Property::from(item).writable().enumerable().configurable(),
        )?;
    }
    Ok(array)
}

fn path_to_string(ctx: &Ctx<'_>, path: PathBuf) -> Result<String> {
    path.into_os_string().into_string().map_err(|_| {
        throw_fs_error(
            ctx,
            FsError::InvalidUtf8 {
                reason: "resolved path is not valid UTF-8",
            },
        )
    })
}

fn read_file<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<TypedArray<'js, u8>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "readFile takes one or two arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let options = read_options(&ctx, args.0.get(1))?;
    let bytes = vaeljs_std::fs::read_file(path, options).map_err(|e| throw_fs_error(&ctx, e))?;
    TypedArray::<u8>::new(ctx, bytes)
}

fn read_text_file<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<String> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "readTextFile takes one or two arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let options = read_options(&ctx, args.0.get(1))?;
    vaeljs_std::fs::read_text_file(path, options).map_err(|e| throw_fs_error(&ctx, e))
}

fn write_file<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "writeFile takes two or three arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let bytes = read_uint8_array(&ctx, &args.0[1], "data must be a Uint8Array")?;
    let options = write_options(&ctx, args.0.get(2))?;
    vaeljs_std::fs::write_file(path, bytes, options).map_err(|e| throw_fs_error(&ctx, e))
}

fn write_text_file<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "writeTextFile takes two or three arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let text = read_text(&ctx, &args.0[1], "text must be a string")?;
    let options = write_options(&ctx, args.0.get(2))?;
    vaeljs_std::fs::write_text_file(path, text, options).map_err(|e| throw_fs_error(&ctx, e))
}

fn write_file_atomic<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "writeFileAtomic takes two or three arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let bytes = if args.0[1].is_string() {
        read_text(&ctx, &args.0[1], "data must be a Uint8Array or string")?.into_bytes()
    } else {
        read_uint8_array(&ctx, &args.0[1], "data must be a Uint8Array or string")?
    };
    let options = atomic_write_options(&ctx, args.0.get(2))?;
    vaeljs_std::fs::write_file_atomic(path, bytes, options).map_err(|e| throw_fs_error(&ctx, e))
}

fn exists<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<bool> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "exists takes exactly one argument",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    vaeljs_std::fs::exists(path).map_err(|e| throw_fs_error(&ctx, e))
}

fn stat<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "stat takes exactly one argument",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let info = vaeljs_std::fs::stat(path).map_err(|e| throw_fs_error(&ctx, e))?;
    file_info_to_js(&ctx, info)
}

fn lstat<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "lstat takes exactly one argument",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let info = vaeljs_std::fs::lstat(path).map_err(|e| throw_fs_error(&ctx, e))?;
    file_info_to_js(&ctx, info)
}

fn read_dir<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Array<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "readDir takes exactly one argument",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let entries = vaeljs_std::fs::read_dir(path).map_err(|e| throw_fs_error(&ctx, e))?;
    dir_entries_to_js(&ctx, entries)
}

fn mkdir<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "mkdir takes one or two arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let recursive = recursive_option(&ctx, args.0.get(1))?;
    vaeljs_std::fs::mkdir(path, MkdirOptions { recursive }).map_err(|e| throw_fs_error(&ctx, e))
}

fn remove<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "remove takes one or two arguments",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let recursive = recursive_option(&ctx, args.0.get(1))?;
    vaeljs_std::fs::remove(path, RemoveOptions { recursive }).map_err(|e| throw_fs_error(&ctx, e))
}

fn rename<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "rename takes exactly two arguments",
        ));
    }
    let from = read_path(&ctx, &args.0[0], "from must be a string")?;
    let to = read_path(&ctx, &args.0[1], "to must be a string")?;
    vaeljs_std::fs::rename(from, to).map_err(|e| throw_fs_error(&ctx, e))
}

fn copy_file<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<()> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "copyFile takes two or three arguments",
        ));
    }
    let from = read_path(&ctx, &args.0[0], "from must be a string")?;
    let to = read_path(&ctx, &args.0[1], "to must be a string")?;
    let options = copy_options(&ctx, args.0.get(2))?;
    vaeljs_std::fs::copy_file(from, to, options).map_err(|e| throw_fs_error(&ctx, e))
}

fn realpath<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<String> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "realpath takes exactly one argument",
        ));
    }
    let path = read_path(&ctx, &args.0[0], "path must be a string")?;
    let resolved = vaeljs_std::fs::realpath(path).map_err(|e| throw_fs_error(&ctx, e))?;
    path_to_string(&ctx, resolved)
}

/// The native QuickJS module served for `vael:fs`.
pub(super) struct FsModule;

impl ModuleDef for FsModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in vaeljs_std::fs::EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(fs) = state.fs.as_ref() else {
            return Err(rquickjs::Error::Unknown);
        };
        let object = fs.clone().restore(ctx)?;
        for name in vaeljs_std::fs::EXPORTS {
            let value: Value<'js> = object.get(*name)?;
            exports.export(*name, value)?;
        }
        Ok(())
    }
}
