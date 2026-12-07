//! Host ops for `vael:os/release`, `vael:os/user`, and `vael:os/dirs` on V8.
//!
//! All operating-system release parsing, user/group introspection, and standard
//! directory resolution live in the engine-neutral [`vaeljs_std::os`] crate.
//! This module translates those results into null-prototype frozen V8 objects
//! and arrays.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use deno_core::op2;
use deno_core::v8;

const MAX_PARSER_INPUT_BYTES: usize = 1024 * 1024;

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

fn set_opt_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: Option<&str>,
) {
    match value {
        Some(s) => set_string(scope, object, name, s),
        None => {
            let null = v8::null(scope);
            set(scope, object, name, null.into());
        }
    }
}

fn set_opt_u32<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: Option<u32>,
) {
    match value {
        Some(n) => {
            let v = v8::Number::new(scope, f64::from(n));
            set(scope, object, name, v.into());
        }
        None => {
            let null = v8::null(scope);
            set(scope, object, name, null.into());
        }
    }
}

fn ok_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let out = response(scope);
    let ok = v8::Boolean::new(scope, true);
    set(scope, out, "ok", ok.into());
    set(scope, out, "value", value);
    out.into()
}

fn err_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    err_name: &str,
    message: &str,
) -> v8::Local<'s, v8::Value> {
    let out = response(scope);
    let ok = v8::Boolean::new(scope, false);
    set(scope, out, "ok", ok.into());
    set_string(scope, out, "name", err_name);
    set_string(scope, out, "message", message);
    out.into()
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

fn string_list_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    items: &[String],
) -> v8::Local<'s, v8::Value> {
    let mut elements = Vec::with_capacity(items.len());
    for item in items {
        let val = v8::String::new(scope, item)
            .map(Into::into)
            .unwrap_or_else(|| v8::String::empty(scope).into());
        elements.push(val);
    }
    let arr = v8::Array::new_with_elements(scope, &elements);
    let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    arr.into()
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

fn os_release_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    rel: &vaeljs_std::os::OsRelease,
) -> v8::Local<'s, v8::Value> {
    let obj = response(scope);
    set_string(scope, obj, "id", &rel.id);
    let id_like = string_list_to_v8(scope, &rel.id_like);
    set(scope, obj, "idLike", id_like);
    set_string(scope, obj, "name", &rel.name);
    set_string(scope, obj, "prettyName", &rel.pretty_name);
    set_string(scope, obj, "version", &rel.version);
    set_string(scope, obj, "versionId", &rel.version_id);
    set_string(scope, obj, "displayVersion", &rel.display_version);
    set_string(scope, obj, "codename", &rel.codename);
    set_string(scope, obj, "build", &rel.build);
    set_string(scope, obj, "ubr", &rel.ubr);
    set_string(scope, obj, "edition", &rel.edition);
    set_string(scope, obj, "variant", rel.variant.as_str());
    set_string(scope, obj, "kernelVersion", &rel.kernel_version);
    set_string(scope, obj, "architecture", &rel.architecture);
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

fn os_group_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    grp: &vaeljs_std::os::OsGroup,
) -> v8::Local<'s, v8::Value> {
    let obj = response(scope);
    set_string(scope, obj, "name", &grp.name);
    set_opt_u32(scope, obj, "gid", grp.gid);
    set_opt_string(scope, obj, "sid", grp.sid.as_deref());
    set_opt_string(scope, obj, "domain", grp.domain.as_deref());
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

fn os_user_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    user: &vaeljs_std::os::OsUser,
) -> v8::Local<'s, v8::Value> {
    let obj = response(scope);
    set_string(scope, obj, "username", &user.username);
    set_opt_u32(scope, obj, "uid", user.uid);
    set_opt_u32(scope, obj, "gid", user.gid);
    set_opt_string(scope, obj, "sid", user.sid.as_deref());
    set_opt_string(scope, obj, "domain", user.domain.as_deref());
    set_opt_string(scope, obj, "fullName", user.full_name.as_deref());
    set_opt_string(scope, obj, "homeDir", user.home_dir.as_deref());
    set_opt_string(scope, obj, "shell", user.shell.as_deref());
    let primary_group = match user.primary_group.as_ref() {
        Some(pg) => os_group_to_v8(scope, pg),
        None => v8::null(scope).into(),
    };
    set(scope, obj, "primaryGroup", primary_group);
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

fn read_strict_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<String, (&'static str, &'static str)> {
    if !value.is_string() {
        return Err(("TypeError", type_msg));
    }
    let Ok(js_str) = v8::Local::<v8::String>::try_from(value) else {
        return Err(("TypeError", type_msg));
    };
    let utf8_len = js_str.utf8_length(scope);
    if utf8_len > max_bytes {
        return Err(("RangeError", "input exceeds maximum byte length"));
    }
    let capacity = utf8_len.saturating_add(4);
    let mut buffer = vec![0u8; capacity];
    let written = js_str.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    buffer.truncate(written);
    String::from_utf8(buffer)
        .map_err(|_| ("TypeError", "string contains an unpaired UTF-16 surrogate"))
}

fn read_uint8_array_bounded(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max_bytes: usize,
) -> Result<Vec<u8>, (&'static str, &'static str)> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(("TypeError", "content must be a string or Uint8Array"));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(("TypeError", "Uint8Array buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(("TypeError", "Uint8Array buffer is detached"));
    }
    let length = view.byte_length();
    if length > max_bytes {
        return Err(("RangeError", "input exceeds maximum byte length"));
    }
    let mut bytes = vec![0u8; length];
    if view.copy_contents(&mut bytes) != length {
        return Err((
            "TypeError",
            "Uint8Array buffer is detached or out of bounds",
        ));
    }
    Ok(bytes)
}

#[op2]
fn op_vael_os_release<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    let rel = vaeljs_std::os::release();
    os_release_to_v8(scope, &rel)
}

#[op2]
fn op_vael_os_parse_os_release<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    content: v8::Local<'s, v8::Value>,
    kernel_release: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let text = match read_strict_string(
        scope,
        content,
        "content must be a string",
        MAX_PARSER_INPUT_BYTES,
    ) {
        Ok(s) => s,
        Err((name, msg)) => return err_outcome(scope, name, msg),
    };
    let kernel = if kernel_release.is_undefined() {
        None
    } else {
        match read_strict_string(
            scope,
            kernel_release,
            "kernelRelease must be a string",
            4096,
        ) {
            Ok(s) => Some(s),
            Err((name, msg)) => return err_outcome(scope, name, msg),
        }
    };
    let parsed = vaeljs_std::os::parse_linux_os_release(&text, kernel.as_deref());
    let val = os_release_to_v8(scope, &parsed);
    ok_outcome(scope, val)
}

#[op2]
fn op_vael_os_parse_system_version_plist<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    content: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let bytes = if content.is_string() {
        match read_strict_string(
            scope,
            content,
            "content must be a string or Uint8Array",
            MAX_PARSER_INPUT_BYTES,
        ) {
            Ok(s) => s.into_bytes(),
            Err((name, msg)) => return err_outcome(scope, name, msg),
        }
    } else if content.is_uint8_array() {
        match read_uint8_array_bounded(scope, content, MAX_PARSER_INPUT_BYTES) {
            Ok(b) => b,
            Err((name, msg)) => return err_outcome(scope, name, msg),
        }
    } else {
        return err_outcome(scope, "TypeError", "content must be a string or Uint8Array");
    };

    match vaeljs_std::os::parse_macos_system_version_plist_bytes(&bytes, false) {
        Ok(rel) => {
            let val = os_release_to_v8(scope, &rel);
            ok_outcome(scope, val)
        }
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_user_current<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    match vaeljs_std::os::current_user() {
        Ok(user) => {
            let val = os_user_to_v8(scope, &user);
            ok_outcome(scope, val)
        }
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

fn parse_lookup_key_v8(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Result<String, u32>, (&'static str, &'static str)> {
    if value.is_string() {
        let s = read_strict_string(scope, value, "nameOrId must be a string or number", 4096)?;
        Ok(Ok(s))
    } else if value.is_number() {
        let num = value
            .number_value(scope)
            .ok_or(("TypeError", "nameOrId must be a string or number"))?;
        if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > f64::from(u32::MAX) {
            return Err((
                "RangeError",
                "numeric ID must be a non-negative 32-bit integer",
            ));
        }
        Ok(Err(num as u32))
    } else {
        Err(("TypeError", "nameOrId must be a string or number"))
    }
}

#[op2]
fn op_vael_os_user_lookup<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    name_or_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let key_owned = match parse_lookup_key_v8(scope, name_or_id) {
        Ok(k) => k,
        Err((name, msg)) => return err_outcome(scope, name, msg),
    };
    let key = match &key_owned {
        Ok(name) => vaeljs_std::os::LookupKey::Name(name),
        Err(id) => vaeljs_std::os::LookupKey::Id(*id),
    };
    match vaeljs_std::os::lookup_user(key) {
        Ok(Some(user)) => {
            let val = os_user_to_v8(scope, &user);
            ok_outcome(scope, val)
        }
        Ok(None) => {
            let null = v8::null(scope);
            ok_outcome(scope, null.into())
        }
        Err(vaeljs_std::os::UserError::InvalidInput(msg)) => err_outcome(scope, "TypeError", msg),
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_user_lookup_group<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    name_or_id: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let key_owned = match parse_lookup_key_v8(scope, name_or_id) {
        Ok(k) => k,
        Err((name, msg)) => return err_outcome(scope, name, msg),
    };
    let key = match &key_owned {
        Ok(name) => vaeljs_std::os::LookupKey::Name(name),
        Err(id) => vaeljs_std::os::LookupKey::Id(*id),
    };
    match vaeljs_std::os::lookup_group(key) {
        Ok(Some(grp)) => {
            let val = os_group_to_v8(scope, &grp);
            ok_outcome(scope, val)
        }
        Ok(None) => {
            let null = v8::null(scope);
            ok_outcome(scope, null.into())
        }
        Err(vaeljs_std::os::UserError::InvalidInput(msg)) => err_outcome(scope, "TypeError", msg),
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_user_groups<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    username: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let name = if username.is_undefined() {
        None
    } else {
        match read_strict_string(scope, username, "username must be a string", 4096) {
            Ok(s) => Some(s),
            Err((name, msg)) => return err_outcome(scope, name, msg),
        }
    };
    match vaeljs_std::os::user_groups(name.as_deref()) {
        Ok(list) => {
            let mut elements = Vec::with_capacity(list.len());
            for grp in &list {
                elements.push(os_group_to_v8(scope, grp));
            }
            let arr = v8::Array::new_with_elements(scope, &elements);
            let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
            ok_outcome(scope, arr.into())
        }
        Err(vaeljs_std::os::UserError::InvalidInput(msg)) => err_outcome(scope, "TypeError", msg),
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_user_is_elevated<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> v8::Local<'s, v8::Value> {
    match vaeljs_std::os::is_elevated() {
        Ok(elevated) => {
            let val = v8::Boolean::new(scope, elevated);
            ok_outcome(scope, val.into())
        }
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_dirs_home<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::home_dir())
}

#[op2]
fn op_vael_os_dirs_config<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::config_dir())
}

#[op2]
fn op_vael_os_dirs_data<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::data_dir())
}

#[op2]
fn op_vael_os_dirs_local_data<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::local_data_dir())
}

#[op2]
fn op_vael_os_dirs_cache<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::cache_dir())
}

#[op2]
fn op_vael_os_dirs_state<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::state_dir())
}

#[op2]
fn op_vael_os_dirs_runtime<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::runtime_dir())
}

#[op2]
fn op_vael_os_dirs_temp<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    let path = vaeljs_std::os::temp_dir();
    let s = path.to_string_lossy();
    v8::String::new(scope, &s)
        .map(Into::into)
        .unwrap_or_else(|| v8::String::empty(scope).into())
}

#[op2]
fn op_vael_os_dirs_desktop<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::desktop_dir())
}

#[op2]
fn op_vael_os_dirs_documents<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::documents_dir())
}

#[op2]
fn op_vael_os_dirs_downloads<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::downloads_dir())
}

#[op2]
fn op_vael_os_dirs_pictures<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    path_to_v8(scope, vaeljs_std::os::pictures_dir())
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
    let Some(sf) = vaeljs_std::os::SpecialFolder::parse(&name) else {
        set(scope, result, "ok", v8::Boolean::new(scope, false).into());
        set_string(scope, result, "message", "unknown special folder");
        return result.into();
    };
    let value = path_to_v8(scope, vaeljs_std::os::special_folder(sf));
    set(scope, result, "ok", v8::Boolean::new(scope, true).into());
    set(scope, result, "value", value);
    result.into()
}

#[op2]
fn op_vael_os_dirs_xdg<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    let xdg = vaeljs_std::os::xdg_dirs();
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
        op_vael_os_parse_os_release,
        op_vael_os_parse_system_version_plist,
        op_vael_os_user_current,
        op_vael_os_user_lookup,
        op_vael_os_user_lookup_group,
        op_vael_os_user_groups,
        op_vael_os_user_is_elevated,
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
    docs = "OS release, user/group, and standard directory ops behind `vael:os/release`, `vael:os/user`, and `vael:os/dirs`."
);
