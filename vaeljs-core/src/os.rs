//! Host ops for `vael:os` (`release()`) and `vael:os/dirs` on V8.
//!
//! All operating-system release parsing and standard directory resolution live
//! in the engine-neutral [`vaeljs_os_core`] crate. This module translates those
//! results into null-prototype frozen V8 objects and arrays.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use deno_core::op2;
use deno_core::v8;

fn response<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let prototype = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[])
}

fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) {
    let Some(key) = v8::String::new(scope, name) else {
        return;
    };
    object.create_data_property(scope, key.into(), value);
}

fn set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: &str,
) {
    let Some(value) = v8::String::new(scope, value) else {
        return;
    };
    set(scope, object, name, value.into());
}

fn path_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    path: Option<PathBuf>,
) -> v8::Local<'s, v8::Value> {
    match path {
        Some(p) => {
            let s = p.to_string_lossy();
            v8::String::new(scope, &s)
                .map(Into::into)
                .unwrap_or_else(|| v8::null(scope).into())
        }
        None => v8::null(scope).into(),
    }
}

fn path_list_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    paths: &[PathBuf],
) -> v8::Local<'s, v8::Value> {
    let mut elements = Vec::with_capacity(paths.len());
    for p in paths {
        let s = p.to_string_lossy();
        let val = v8::String::new(scope, &s)
            .map(Into::into)
            .unwrap_or_else(|| v8::String::empty(scope).into());
        elements.push(val);
    }
    let arr = v8::Array::new_with_elements(scope, &elements);
    let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    arr.into()
}

#[op2]
fn op_vael_os_release<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    let rel = vaeljs_os_core::release();
    let obj = response(scope);
    set_string(scope, obj, "id", &rel.id);
    set_string(scope, obj, "name", &rel.name);
    set_string(scope, obj, "prettyName", &rel.pretty_name);
    set_string(scope, obj, "version", &rel.version);
    set_string(scope, obj, "versionId", &rel.version_id);
    set_string(scope, obj, "codename", &rel.codename);
    set_string(scope, obj, "build", &rel.build);
    set_string(scope, obj, "edition", &rel.edition);
    set_string(scope, obj, "variant", rel.variant.as_str());
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

#[op2]
fn op_vael_os_dirs_home<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::home_dir())
}

#[op2]
fn op_vael_os_dirs_config<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::config_dir())
}

#[op2]
fn op_vael_os_dirs_data<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::data_dir())
}

#[op2]
fn op_vael_os_dirs_local_data<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::local_data_dir())
}

#[op2]
fn op_vael_os_dirs_cache<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::cache_dir())
}

#[op2]
fn op_vael_os_dirs_state<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::state_dir())
}

#[op2]
fn op_vael_os_dirs_runtime<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::runtime_dir())
}

#[op2]
fn op_vael_os_dirs_temp<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    let path = vaeljs_os_core::temp_dir();
    let s = path.to_string_lossy();
    v8::String::new(scope, &s)
        .map(Into::into)
        .unwrap_or_else(|| v8::String::empty(scope).into())
}

#[op2]
fn op_vael_os_dirs_desktop<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::desktop_dir())
}

#[op2]
fn op_vael_os_dirs_documents<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::documents_dir())
}

#[op2]
fn op_vael_os_dirs_downloads<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::downloads_dir())
}

#[op2]
fn op_vael_os_dirs_pictures<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_os_core::pictures_dir())
}

#[op2]
fn op_vael_os_dirs_special_folder<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    folder: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = response(scope);
    if !folder.is_string() {
        set(scope, result, "ok", v8::Boolean::new(scope, false).into());
        set_string(scope, result, "message", "folder must be a string");
        return result.into();
    }
    let Ok(string) = v8::Local::<v8::String>::try_from(folder) else {
        set(scope, result, "ok", v8::Boolean::new(scope, false).into());
        set_string(scope, result, "message", "folder must be a string");
        return result.into();
    };
    if string.utf8_length(scope) > 128 {
        set(scope, result, "ok", v8::Boolean::new(scope, false).into());
        set_string(scope, result, "message", "unknown special folder");
        return result.into();
    }
    let name = string.to_rust_string_lossy(scope);
    let Some(sf) = vaeljs_os_core::SpecialFolder::parse(&name) else {
        set(scope, result, "ok", v8::Boolean::new(scope, false).into());
        set_string(scope, result, "message", "unknown special folder");
        return result.into();
    };
    let value = path_to_v8(scope, vaeljs_os_core::special_folder(sf));
    set(scope, result, "ok", v8::Boolean::new(scope, true).into());
    set(scope, result, "value", value);
    result.into()
}

#[op2]
fn op_vael_os_dirs_xdg<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    let xdg = vaeljs_os_core::xdg_dirs();
    let obj = response(scope);
    let config_home = path_to_v8(scope, xdg.config_home);
    set(scope, obj, "configHome", config_home);
    let data_home = path_to_v8(scope, xdg.data_home);
    set(scope, obj, "dataHome", data_home);
    let cache_home = path_to_v8(scope, xdg.cache_home);
    set(scope, obj, "cacheHome", cache_home);
    let state_home = path_to_v8(scope, xdg.state_home);
    set(scope, obj, "stateHome", state_home);
    let runtime_dir = path_to_v8(scope, xdg.runtime_dir);
    set(scope, obj, "runtimeDir", runtime_dir);

    let data_dirs = path_list_to_v8(scope, &xdg.data_dirs);
    set(scope, obj, "dataDirs", data_dirs);
    let config_dirs = path_list_to_v8(scope, &xdg.config_dirs);
    set(scope, obj, "configDirs", config_dirs);
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

deno_core::extension!(
    vaeljs_os,
    ops = [
        op_vael_os_release,
        op_vael_os_dirs_home,
        op_vael_os_dirs_config,
        op_vael_os_dirs_data,
        op_vael_os_dirs_local_data,
        op_vael_os_dirs_cache,
        op_vael_os_dirs_state,
        op_vael_os_dirs_runtime,
        op_vael_os_dirs_temp,
        op_vael_os_dirs_desktop,
        op_vael_os_dirs_documents,
        op_vael_os_dirs_downloads,
        op_vael_os_dirs_pictures,
        op_vael_os_dirs_special_folder,
        op_vael_os_dirs_xdg,
    ],
    docs = "OS release and standard directory ops behind `Vael.getBuiltInModule(\"vael:os\")` and `Vael.getBuiltInModule(\"vael:os/dirs\")`."
);
