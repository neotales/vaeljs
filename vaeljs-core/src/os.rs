//! Host ops for `vael:os/release`, `vael:os/user`, and `vael:os/dirs` on V8.
//!
//! All operating-system release parsing, user/group introspection, and standard
//! directory resolution live in the engine-neutral [`vaeljs_std::os`] crate.
//! This module translates those results into null-prototype frozen V8 objects
//! and arrays.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use deno_core::v8;
use deno_core::{FromV8, OpState, ResourceId, op2};
use deno_error::JsErrorBox;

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

fn err_outcome_with_code<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    err_name: &str,
    code: &str,
    message: &str,
) -> v8::Local<'s, v8::Value> {
    let out = response(scope);
    let ok = v8::Boolean::new(scope, false);
    set(scope, out, "ok", ok.into());
    set_string(scope, out, "name", err_name);
    set_string(scope, out, "code", code);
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
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Err((
            "TypeError",
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    if store.is_resizable_by_user_javascript() {
        return Err((
            "TypeError",
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        ));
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

async fn spawn_user<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, vaeljs_std::os::UserError> + Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_err() {
        return Err("async OS operation requires a Tokio runtime".to_owned());
    }
    let permit = crate::nss_limit::acquire_nss_permit()
        .await
        .map_err(str::to_owned)?;
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(err.to_string()),
        Err(err) => Err(format!("worker panicked: {err}")),
    }
}

const MAX_USER_NAME_BYTES: usize = 64;

/// Copies an OS user or group name only after its UTF-8 length is known.
///
/// `utf8_length` is V8's `Utf8Length` (this binding has no `utf8_length_v2`).
/// Oversized names are rejected before `to_rust_string_lossy` allocates.
fn bounded_os_name(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<String, JsErrorBox> {
    let Ok(v8_str) = v8::Local::<v8::String>::try_from(value) else {
        return Err(JsErrorBox::type_error("name must be a string"));
    };
    if v8_str.utf8_length(scope) > MAX_USER_NAME_BYTES {
        return Err(JsErrorBox::range_error("name exceeds 64 bytes"));
    }
    Ok(v8_str.to_rust_string_lossy(scope))
}

struct BoundedOsNameArg(String);

impl<'a> FromV8<'a> for BoundedOsNameArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(bounded_os_name(scope, value)?))
    }
}

struct OptionalBoundedOsNameArg(Option<String>);

impl<'a> FromV8<'a> for OptionalBoundedOsNameArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        if value.is_undefined() || value.is_null() {
            return Ok(Self(None));
        }
        Ok(Self(Some(bounded_os_name(scope, value)?)))
    }
}

fn validate_user_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("name must be a non-empty string".to_owned());
    }
    if name.len() > MAX_USER_NAME_BYTES {
        return Err("name exceeds 64 bytes".to_owned());
    }
    if name.contains('\0') {
        return Err("name must not contain NUL".to_owned());
    }
    Ok(())
}

fn json_str(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn group_json(group: &vaeljs_std::os::OsGroup) -> String {
    format!(
        "{{\"name\":{},\"gid\":{},\"sid\":{},\"domain\":{}}}",
        json_str(&group.name),
        group
            .gid
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".to_owned()),
        group
            .sid
            .as_deref()
            .map(json_str)
            .unwrap_or_else(|| "null".to_owned()),
        group
            .domain
            .as_deref()
            .map(json_str)
            .unwrap_or_else(|| "null".to_owned()),
    )
}

fn user_json(user: &vaeljs_std::os::OsUser) -> String {
    format!(
        "{{\"username\":{},\"uid\":{},\"gid\":{},\"sid\":{},\"domain\":{},\"fullName\":{},\"homeDir\":{},\"shell\":{},\"primaryGroup\":{}}}",
        json_str(&user.username),
        user.uid
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".to_owned()),
        user.gid
            .map(|n| n.to_string())
            .unwrap_or_else(|| "null".to_owned()),
        user.sid
            .as_deref()
            .map(json_str)
            .unwrap_or_else(|| "null".to_owned()),
        user.domain
            .as_deref()
            .map(json_str)
            .unwrap_or_else(|| "null".to_owned()),
        user.full_name
            .as_deref()
            .map(json_str)
            .unwrap_or_else(|| "null".to_owned()),
        user.home_dir
            .as_deref()
            .map(json_str)
            .unwrap_or_else(|| "null".to_owned()),
        user.shell
            .as_deref()
            .map(json_str)
            .unwrap_or_else(|| "null".to_owned()),
        user.primary_group
            .as_ref()
            .map(group_json)
            .unwrap_or_else(|| "null".to_owned()),
    )
}

#[op2]
#[string]
async fn op_vael_os_user_current_async() -> String {
    match spawn_user(vaeljs_std::os::current_user).await {
        Ok(user) => format!("ok:{}", user_json(&user)),
        Err(msg) => format!("err:{msg}"),
    }
}

#[op2]
#[string]
async fn op_vael_os_user_lookup_async(
    is_id: bool,
    id: u32,
    #[scoped] name: BoundedOsNameArg,
) -> String {
    let name = name.0;
    if is_id {
        match spawn_user(move || vaeljs_std::os::lookup_user(vaeljs_std::os::LookupKey::Id(id)))
            .await
        {
            Ok(Some(user)) => format!("ok:{}", user_json(&user)),
            Ok(None) => "null".to_owned(),
            Err(msg) => format!("err:{msg}"),
        }
    } else {
        if let Err(msg) = validate_user_name(&name) {
            return format!("err:{msg}");
        }
        match spawn_user(move || {
            vaeljs_std::os::lookup_user(vaeljs_std::os::LookupKey::Name(&name))
        })
        .await
        {
            Ok(Some(user)) => format!("ok:{}", user_json(&user)),
            Ok(None) => "null".to_owned(),
            Err(msg) => format!("err:{msg}"),
        }
    }
}

#[op2]
#[string]
async fn op_vael_os_user_lookup_group_async(
    is_id: bool,
    id: u32,
    #[scoped] name: BoundedOsNameArg,
) -> String {
    let name = name.0;
    if is_id {
        return match spawn_user(move || {
            vaeljs_std::os::lookup_group(vaeljs_std::os::LookupKey::Id(id))
        })
        .await
        {
            Ok(Some(group)) => format!("ok:{}", group_json(&group)),
            Ok(None) => "null".to_owned(),
            Err(msg) => format!("err:{msg}"),
        };
    }
    if let Err(msg) = validate_user_name(&name) {
        return format!("err:{msg}");
    }
    match spawn_user(move || vaeljs_std::os::lookup_group(vaeljs_std::os::LookupKey::Name(&name)))
        .await
    {
        Ok(Some(group)) => format!("ok:{}", group_json(&group)),
        Ok(None) => "null".to_owned(),
        Err(msg) => format!("err:{msg}"),
    }
}

#[op2]
#[string]
async fn op_vael_os_user_groups_async(
    has_name: bool,
    #[scoped] username: OptionalBoundedOsNameArg,
) -> String {
    let name = if has_name {
        let Some(username) = username.0 else {
            return "err:name must be a non-empty string".to_owned();
        };
        if let Err(msg) = validate_user_name(&username) {
            return format!("err:{msg}");
        }
        Some(username)
    } else {
        None
    };
    match spawn_user(move || vaeljs_std::os::user_groups(name.as_deref())).await {
        Ok(groups) => {
            let body = groups.iter().map(group_json).collect::<Vec<_>>().join(",");
            format!("ok:[{body}]")
        }
        Err(msg) => format!("err:{msg}"),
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
        let s = read_strict_string(scope, value, "nameOrId must be a string or number", 64)?;
        if s.len() > 64 {
            return Err(("TypeError", "name exceeds 64 bytes"));
        }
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
        match read_strict_string(scope, username, "username must be a string", 64) {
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

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, (&'static str, &'static str)> {
    let object = v8::Object::new(scope);
    object
        .get_prototype(scope)
        .ok_or(("TypeError", "options must be an object"))
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, (&'static str, &'static str)> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(("TypeError", "options must be an object"));
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => object
            .get(scope, key.into())
            .map(Some)
            .ok_or(("TypeError", "options must be an object")),
        Some(false) => Ok(None),
        None => Err(("TypeError", "options must be an object")),
    }
}

fn own_descriptor_boolean(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, (&'static str, &'static str)> {
    let Some(value) = own_descriptor_field(scope, object, name)? else {
        return Err(("TypeError", "options must be an object"));
    };
    if !value.is_boolean() {
        return Err(("TypeError", "options must be an object"));
    }
    Ok(value.boolean_value(scope))
}

fn parse_options_v8<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), (&'static str, &'static str)>,
) -> Result<(), (&'static str, &'static str)> {
    if value.is_undefined() {
        return Ok(());
    }
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(("TypeError", "options must be an object"));
    }
    let Ok(object) = v8::Local::<v8::Object>::try_from(value) else {
        return Err(("TypeError", "options must be an object"));
    };
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(("TypeError", "options must be an object"));
    };
    if !prototype.is_null() && prototype != plain_object_prototype(scope)? {
        return Err(("TypeError", "options must be an object"));
    }

    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(("TypeError", "options must be an object"));
    };
    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(("TypeError", "options must be an object"));
        };
        if name_value.is_symbol() {
            return Err(("TypeError", "options must not contain symbol properties"));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(("TypeError", "options must be an object"));
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(("TypeError", "options must be an object"));
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(("TypeError", "options must be an object"));
        };
        if !own_descriptor_boolean(scope, descriptor, "enumerable")? {
            return Err((
                "TypeError",
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, descriptor, "get")?.is_some()
            || own_descriptor_field(scope, descriptor, "set")?.is_some()
        {
            return Err(("TypeError", "options must not contain accessor properties"));
        }
        let field_value = own_descriptor_field(scope, descriptor, "value")?
            .unwrap_or_else(|| v8::undefined(scope).into());
        let key = name.to_rust_string_lossy(scope);
        on_field(scope, &key, field_value)?;
    }
    Ok(())
}

fn read_strict_pid_v8(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<u32, (&'static str, &'static str)> {
    if !value.is_number() {
        return Err(("TypeError", "pid must be a number"));
    }
    let num = value
        .number_value(scope)
        .ok_or(("TypeError", "pid must be a number"))?;
    if !num.is_finite() || num.fract() != 0.0 || num < 1.0 || num > 9_007_199_254_740_991.0 {
        return Err(("RangeError", "pid must be a positive safe integer"));
    }
    let max_pid = if cfg!(windows) {
        f64::from(u32::MAX)
    } else {
        f64::from(i32::MAX)
    };
    if num > max_pid {
        return Err(("RangeError", "pid exceeds platform range"));
    }
    Ok(num as u32)
}

fn read_catchable_signal_v8(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<vaeljs_std::os::Signal, (&'static str, String)> {
    let text = read_strict_string(scope, value, "signal must be a string", 64)
        .map_err(|(n, m)| (n, m.to_owned()))?;
    let Some(sig) = vaeljs_std::os::Signal::from_name(&text) else {
        return Err(("TypeError", format!("unsupported signal: {text}")));
    };
    if sig.number().is_none() {
        return Err(("TypeError", format!("unsupported signal: {text}")));
    }
    if !sig.is_catchable() {
        return Err((
            "RangeError",
            format!("signal {} cannot be caught", sig.as_str()),
        ));
    }
    Ok(sig)
}

fn read_wait_options_v8<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Option<Duration>, (&'static str, &'static str)> {
    let mut timeout = None;
    parse_options_v8(scope, value, |scope, key, timeout_val| {
        if key != "timeout" || timeout_val.is_undefined() {
            return Ok(());
        }
        if !timeout_val.is_number() {
            return Err(("TypeError", "options.timeout must be a number"));
        }
        let num = timeout_val
            .number_value(scope)
            .ok_or(("TypeError", "options.timeout must be a number"))?;
        if !num.is_finite()
            || num.fract() != 0.0
            || num < 1.0
            || num > (vaeljs_std::os::MAX_WAIT_TIMEOUT_MS as f64)
        {
            return Err((
                "RangeError",
                "options.timeout must be a safe integer between 1 and 86400000",
            ));
        }
        timeout = Some(Duration::from_millis(num as u64));
        Ok(())
    })?;
    Ok(timeout)
}

struct SignalWatcherInner {
    pending: AtomicUsize,
    closed: AtomicBool,
    notify: tokio::sync::Notify,
}

struct SignalWatcherResource {
    inner: Arc<SignalWatcherInner>,
    _subscription: vaeljs_std::os::Subscription,
}

impl deno_core::Resource for SignalWatcherResource {
    fn name(&self) -> std::borrow::Cow<'_, str> {
        "vaelOsSignalWatcher".into()
    }

    fn close(self: Rc<Self>) {
        self.inner.closed.store(true, Ordering::Release);
        self.inner.notify.notify_waiters();
    }
}

struct SignalWaitResource {
    handle: RefCell<Option<vaeljs_std::os::WaitHandle>>,
    rx: tokio::sync::Mutex<
        Option<
            tokio::sync::oneshot::Receiver<
                Result<vaeljs_std::os::Signal, vaeljs_std::os::SignalError>,
            >,
        >,
    >,
}

impl deno_core::Resource for SignalWaitResource {
    fn name(&self) -> std::borrow::Cow<'_, str> {
        "vaelOsSignalWait".into()
    }

    fn close(self: Rc<Self>) {
        if let Some(mut handle) = self.handle.borrow_mut().take() {
            handle.cancel();
        }
    }
}

fn signal_error_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    err: &vaeljs_std::os::SignalError,
) -> v8::Local<'s, v8::Value> {
    match err {
        vaeljs_std::os::SignalError::InvalidInput(msg) => err_outcome(scope, "TypeError", msg),
        vaeljs_std::os::SignalError::OutOfRange(msg) => err_outcome(scope, "RangeError", msg),
        vaeljs_std::os::SignalError::UnsupportedSignal(_) => {
            err_outcome(scope, "TypeError", &err.to_string())
        }
        vaeljs_std::os::SignalError::UncatchableSignal(_) => {
            err_outcome(scope, "RangeError", &err.to_string())
        }
        vaeljs_std::os::SignalError::Timeout(_) => {
            err_outcome_with_code(scope, "Error", "VAEL_OS_SIGNAL_TIMEOUT", &err.to_string())
        }
        vaeljs_std::os::SignalError::ListenerCap => err_outcome_with_code(
            scope,
            "Error",
            "VAEL_OS_SIGNAL_LISTENER_CAP",
            "signal listener cap exceeded",
        ),
        vaeljs_std::os::SignalError::System(_) | vaeljs_std::os::SignalError::Unsupported => {
            err_outcome(scope, "Error", &err.to_string())
        }
    }
}

#[op2]
fn op_vael_os_signals_map<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    let obj = response(scope);
    for (name, num) in vaeljs_std::os::supported_signals() {
        let val = v8::Integer::new(scope, num);
        set(scope, obj, name, val.into());
    }
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

#[op2]
fn op_vael_os_signals_subscribe<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    signal_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    if crate::runtime::is_worker() {
        return err_outcome_with_code(
            scope,
            "Error",
            "VAEL_OS_PERMISSION_DENIED",
            "VAEL_OS_PERMISSION_DENIED: workers cannot subscribe to process signals",
        );
    }
    let sig = match read_catchable_signal_v8(scope, signal_val) {
        Ok(s) => s,
        Err((name, msg)) => return err_outcome(scope, name, &msg),
    };
    let inner = Arc::new(SignalWatcherInner {
        pending: AtomicUsize::new(0),
        closed: AtomicBool::new(false),
        notify: tokio::sync::Notify::new(),
    });
    let inner_cb = Arc::clone(&inner);
    let subscription = match vaeljs_std::os::subscribe_signal(
        sig,
        Arc::new(move |_sig| {
            if !inner_cb.closed.load(Ordering::Acquire) {
                inner_cb.pending.fetch_add(1, Ordering::Release);
                inner_cb.notify.notify_one();
            }
        }),
    ) {
        Ok(sub) => sub,
        Err(err) => return signal_error_outcome(scope, &err),
    };
    let rid = state.resource_table.add(SignalWatcherResource {
        inner,
        _subscription: subscription,
    });
    let val = v8::Integer::new_from_unsigned(scope, rid);
    ok_outcome(scope, val.into())
}

#[op2]
async fn op_vael_os_signals_next(state: Rc<RefCell<OpState>>, #[smi] rid: ResourceId) -> bool {
    let inner = {
        let state = state.borrow();
        let Ok(res) = state.resource_table.get::<SignalWatcherResource>(rid) else {
            return false;
        };
        Arc::clone(&res.inner)
    };
    loop {
        let notified = inner.notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if inner.closed.load(Ordering::Acquire) {
            return false;
        }
        let prev = inner.pending.load(Ordering::Acquire);
        if prev > 0
            && inner
                .pending
                .compare_exchange(prev, prev - 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            return true;
        }
        notified.await;
    }
}

#[op2(fast)]
fn op_vael_os_signals_dispose(state: Rc<RefCell<OpState>>, #[smi] rid: ResourceId) -> bool {
    let mut state = state.borrow_mut();
    let Ok(res) = state.resource_table.take::<SignalWatcherResource>(rid) else {
        return false;
    };
    res.inner.closed.store(true, Ordering::Release);
    res.inner.notify.notify_waiters();
    true
}

#[op2]
fn op_vael_os_signals_wait_start<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    signal_val: v8::Local<'s, v8::Value>,
    options_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    if crate::runtime::is_worker() {
        return err_outcome_with_code(
            scope,
            "Error",
            "VAEL_OS_PERMISSION_DENIED",
            "VAEL_OS_PERMISSION_DENIED: workers cannot wait for process signals",
        );
    }
    let sig = match read_catchable_signal_v8(scope, signal_val) {
        Ok(s) => s,
        Err((name, msg)) => return err_outcome(scope, name, &msg),
    };
    let timeout = match read_wait_options_v8(scope, options_val) {
        Ok(t) => t,
        Err((name, msg)) => return err_outcome(scope, name, msg),
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = match vaeljs_std::os::wait_for_signal(
        sig,
        timeout,
        Box::new(move |res| {
            let _ = tx.send(res);
        }),
    ) {
        Ok(h) => h,
        Err(err) => return signal_error_outcome(scope, &err),
    };
    let rid = state.resource_table.add(SignalWaitResource {
        handle: RefCell::new(Some(handle)),
        rx: tokio::sync::Mutex::new(Some(rx)),
    });
    let val = v8::Integer::new_from_unsigned(scope, rid);
    ok_outcome(scope, val.into())
}

#[op2]
#[string]
async fn op_vael_os_signals_wait_join(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
) -> String {
    let res = {
        let state = state.borrow();
        match state.resource_table.get::<SignalWaitResource>(rid) {
            Ok(r) => r,
            Err(_) => return "cancelled".to_owned(),
        }
    };
    let rx = {
        let mut guard = res.rx.lock().await;
        guard.take()
    };
    let Some(rx) = rx else {
        return "cancelled".to_owned();
    };
    let outcome = match rx.await {
        Ok(Ok(sig)) => format!("ok:{}", sig.as_str()),
        Ok(Err(vaeljs_std::os::SignalError::Timeout(sig_name))) => {
            format!("timeout:timed out waiting for signal {sig_name}")
        }
        Ok(Err(err)) => format!("err:{err}"),
        Err(_) => "cancelled".to_owned(),
    };
    let mut state = state.borrow_mut();
    if let Ok(wait_res) = state.resource_table.take::<SignalWaitResource>(rid)
        && let Some(mut handle) = wait_res.handle.borrow_mut().take()
    {
        handle.cancel();
    }
    outcome
}

#[op2(fast)]
fn op_vael_os_signals_wait_dispose(state: Rc<RefCell<OpState>>, #[smi] rid: ResourceId) -> bool {
    let mut state = state.borrow_mut();
    let Ok(res) = state.resource_table.take::<SignalWaitResource>(rid) else {
        return false;
    };
    if let Some(mut handle) = res.handle.borrow_mut().take() {
        handle.cancel();
    }
    true
}

#[op2]
fn op_vael_os_signals_send<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    pid_val: v8::Local<'s, v8::Value>,
    signal_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    if crate::runtime::is_worker() {
        return err_outcome_with_code(
            scope,
            "Error",
            "VAEL_OS_PERMISSION_DENIED",
            "VAEL_OS_PERMISSION_DENIED: workers cannot signal other processes",
        );
    }
    let pid = match read_strict_pid_v8(scope, pid_val) {
        Ok(p) => p,
        Err((name, msg)) => return err_outcome(scope, name, msg),
    };
    let target = if signal_val.is_undefined() {
        vaeljs_std::os::SignalSendTarget::Signal(vaeljs_std::os::Signal::SigTerm)
    } else if signal_val.is_string() {
        let text =
            match read_strict_string(scope, signal_val, "signal must be a string or number", 64) {
                Ok(s) => s,
                Err((name, msg)) => return err_outcome(scope, name, msg),
            };
        let Some(sig) = vaeljs_std::os::Signal::from_name(&text) else {
            return err_outcome(scope, "TypeError", &format!("unsupported signal: {text}"));
        };
        vaeljs_std::os::SignalSendTarget::Signal(sig)
    } else if signal_val.is_number() {
        let Some(num) = signal_val.number_value(scope) else {
            return err_outcome(scope, "TypeError", "signal must be a string or number");
        };
        if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > 64.0 {
            return err_outcome(
                scope,
                "RangeError",
                "signal number must be an integer in 0..=64",
            );
        }
        vaeljs_std::os::SignalSendTarget::Number(num as i32)
    } else {
        return err_outcome(scope, "TypeError", "signal must be a string or number");
    };
    match vaeljs_std::os::send_signal(pid, target) {
        Ok(()) => ok_outcome(scope, v8::undefined(scope).into()),
        Err(err) => signal_error_outcome(scope, &err),
    }
}

#[op2]
fn op_vael_os_signals_raise<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    signal_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    if crate::runtime::is_worker() {
        return err_outcome_with_code(
            scope,
            "Error",
            "VAEL_OS_PERMISSION_DENIED",
            "VAEL_OS_PERMISSION_DENIED: workers cannot raise process signals",
        );
    }
    if signal_val.is_undefined() {
        return err_outcome(scope, "TypeError", "signal must be a string or number");
    }
    let target = if signal_val.is_string() {
        let text =
            match read_strict_string(scope, signal_val, "signal must be a string or number", 64) {
                Ok(s) => s,
                Err((name, msg)) => return err_outcome(scope, name, msg),
            };
        let Some(sig) = vaeljs_std::os::Signal::from_name(&text) else {
            return err_outcome(scope, "TypeError", &format!("unsupported signal: {text}"));
        };
        return match vaeljs_std::os::raise_signal(sig) {
            Ok(()) => ok_outcome(scope, v8::undefined(scope).into()),
            Err(err) => signal_error_outcome(scope, &err),
        };
    } else if signal_val.is_number() {
        let Some(num) = signal_val.number_value(scope) else {
            return err_outcome(scope, "TypeError", "signal must be a string or number");
        };
        if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > 64.0 {
            return err_outcome(
                scope,
                "RangeError",
                "signal number must be an integer in 0..=64",
            );
        }
        vaeljs_std::os::SignalSendTarget::Number(num as i32)
    } else {
        return err_outcome(scope, "TypeError", "signal must be a string or number");
    };
    match vaeljs_std::os::send_signal(std::process::id(), target) {
        Ok(()) => ok_outcome(scope, v8::undefined(scope).into()),
        Err(err) => signal_error_outcome(scope, &err),
    }
}

#[op2]
fn op_vael_os_sysinfo_hostname<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> v8::Local<'s, v8::Value> {
    match vaeljs_std::os::hostname() {
        Ok(host) => match v8::String::new(scope, &host) {
            Some(s) => ok_outcome(scope, s.into()),
            None => err_outcome(scope, "Error", "failed to allocate hostname string"),
        },
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_sysinfo_uptime<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    match vaeljs_std::os::uptime() {
        Ok(secs) => {
            let num = v8::Number::new(scope, secs);
            ok_outcome(scope, num.into())
        }
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_sysinfo_cpus<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    match vaeljs_std::os::cpus() {
        Ok(list) => {
            let mut elements = Vec::with_capacity(list.len());
            for cpu in &list {
                let obj = response(scope);
                set_string(scope, obj, "model", &cpu.model);
                set(
                    scope,
                    obj,
                    "speedMHz",
                    v8::Number::new(scope, cpu.speed_mhz).into(),
                );
                set(
                    scope,
                    obj,
                    "logicalIndex",
                    v8::Number::new(scope, f64::from(cpu.logical_index)).into(),
                );
                let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
                elements.push(obj.into());
            }
            let arr = v8::Array::new_with_elements(scope, &elements);
            let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
            ok_outcome(scope, arr.into())
        }
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_sysinfo_memory<'s, 'i>(scope: &mut v8::PinScope<'s, 'i>) -> v8::Local<'s, v8::Value> {
    match vaeljs_std::os::memory() {
        Ok(mem) => {
            let obj = response(scope);
            set(
                scope,
                obj,
                "totalBytes",
                v8::Number::new(scope, mem.total_bytes as f64).into(),
            );
            set(
                scope,
                obj,
                "freeBytes",
                v8::Number::new(scope, mem.free_bytes as f64).into(),
            );
            set(
                scope,
                obj,
                "availableBytes",
                v8::Number::new(scope, mem.available_bytes as f64).into(),
            );
            set(
                scope,
                obj,
                "usedBytes",
                v8::Number::new(scope, mem.used_bytes as f64).into(),
            );
            set(
                scope,
                obj,
                "swapTotalBytes",
                v8::Number::new(scope, mem.swap_total_bytes as f64).into(),
            );
            set(
                scope,
                obj,
                "swapFreeBytes",
                v8::Number::new(scope, mem.swap_free_bytes as f64).into(),
            );
            let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
            ok_outcome(scope, obj.into())
        }
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_sysinfo_disk_usage<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    path_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let path = match read_strict_string(scope, path_val, "path must be a string", 16_384) {
        Ok(s) => s,
        Err((name, msg)) => return err_outcome(scope, name, msg),
    };
    match vaeljs_std::os::disk_usage(&path) {
        Ok(usage) => {
            let obj = response(scope);
            set_string(scope, obj, "path", &usage.path);
            set(
                scope,
                obj,
                "totalBytes",
                v8::Number::new(scope, usage.total_bytes as f64).into(),
            );
            set(
                scope,
                obj,
                "freeBytes",
                v8::Number::new(scope, usage.free_bytes as f64).into(),
            );
            set(
                scope,
                obj,
                "availableBytes",
                v8::Number::new(scope, usage.available_bytes as f64).into(),
            );
            set(
                scope,
                obj,
                "usedBytes",
                v8::Number::new(scope, usage.used_bytes as f64).into(),
            );
            let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
            ok_outcome(scope, obj.into())
        }
        Err(vaeljs_std::os::SysInfoError::InvalidInput(msg)) => {
            err_outcome(scope, "TypeError", msg)
        }
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_sysinfo_loadavg<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> v8::Local<'s, v8::Value> {
    match vaeljs_std::os::loadavg() {
        Ok(loads) => {
            let els = [
                v8::Number::new(scope, loads[0]).into(),
                v8::Number::new(scope, loads[1]).into(),
                v8::Number::new(scope, loads[2]).into(),
            ];
            let arr = v8::Array::new_with_elements(scope, &els);
            let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
            ok_outcome(scope, arr.into())
        }
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

#[op2]
fn op_vael_os_sysinfo_network_interfaces<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> v8::Local<'s, v8::Value> {
    match vaeljs_std::os::network_interfaces() {
        Ok(map) => {
            let root = response(scope);
            for (iface_name, entries) in &map {
                let mut arr_els = Vec::with_capacity(entries.len());
                for info in entries {
                    let obj = response(scope);
                    set_string(scope, obj, "address", &info.address);
                    set_string(scope, obj, "netmask", &info.netmask);
                    set_string(scope, obj, "family", info.family.as_str());
                    set_string(scope, obj, "mac", &info.mac);
                    set(
                        scope,
                        obj,
                        "internal",
                        v8::Boolean::new(scope, info.internal).into(),
                    );
                    set_opt_string(scope, obj, "cidr", info.cidr.as_deref());
                    if let Some(scope_id) = info.scope_id {
                        set(
                            scope,
                            obj,
                            "scopeId",
                            v8::Number::new(scope, f64::from(scope_id)).into(),
                        );
                    }
                    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
                    arr_els.push(obj.into());
                }
                let arr = v8::Array::new_with_elements(scope, &arr_els);
                let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
                set(scope, root, iface_name, arr.into());
            }
            let _ = root.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
            ok_outcome(scope, root.into())
        }
        Err(err) => err_outcome(scope, "Error", &err.to_string()),
    }
}

fn process_info_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    proc_info: &vaeljs_std::os::ProcessInfo,
) -> v8::Local<'s, v8::Value> {
    let obj = response(scope);
    set(
        scope,
        obj,
        "pid",
        v8::Number::new(scope, f64::from(proc_info.pid)).into(),
    );
    set_opt_u32(scope, obj, "ppid", proc_info.ppid);
    set_string(scope, obj, "name", &proc_info.name);
    set_opt_string(scope, obj, "exe", proc_info.exe.as_deref());
    let cmdline = string_list_to_v8(scope, &proc_info.cmdline);
    set(scope, obj, "cmdline", cmdline);
    set_opt_u32(scope, obj, "uid", proc_info.uid);
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

fn proc_error_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    err: &vaeljs_std::os::ProcError,
) -> v8::Local<'s, v8::Value> {
    match err {
        vaeljs_std::os::ProcError::InvalidInput(msg) => err_outcome(scope, "TypeError", msg),
        vaeljs_std::os::ProcError::OutOfRange(msg) => err_outcome(scope, "RangeError", msg),
        vaeljs_std::os::ProcError::System(_) | vaeljs_std::os::ProcError::Unsupported => {
            err_outcome(scope, "Error", &err.to_string())
        }
    }
}

#[op2]
fn op_vael_os_proc_current<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    match vaeljs_std::os::current_process() {
        Ok(mut info) => {
            if let Some(argv) = state.try_borrow::<crate::runtime::ScriptArgv>() {
                info.cmdline.clone_from(&argv.0);
            }
            let val = process_info_to_v8(scope, &info);
            ok_outcome(scope, val)
        }
        Err(err) => proc_error_outcome(scope, &err),
    }
}

fn read_proc_query<'s>(
    scope: &v8::PinScope<'s, '_>,
    options_val: v8::Local<'s, v8::Value>,
    allow_case: bool,
) -> Result<(vaeljs_std::os::ProcQuery, bool), (&'static str, &'static str)> {
    let mut query = vaeljs_std::os::ProcQuery::default();
    let mut case_sensitive = !cfg!(target_os = "windows");
    parse_options_v8(scope, options_val, |scope, key, val| {
        if key == "maxProcesses" && !val.is_undefined() {
            if !val.is_number() {
                return Err(("TypeError", "options.maxProcesses must be a number"));
            }
            let num = val.number_value(scope).unwrap_or(f64::NAN);
            if !num.is_finite()
                || num.fract() != 0.0
                || num < 1.0
                || num > (vaeljs_std::os::MAX_PROCESS_COUNT as f64)
            {
                return Err((
                    "RangeError",
                    "options.maxProcesses must be a safe integer between 1 and 65536",
                ));
            }
            query.max_processes = num as usize;
        } else if key == "includeCmdline" && !val.is_undefined() {
            if !val.is_boolean() {
                return Err(("TypeError", "options.includeCmdline must be a boolean"));
            }
            query.include_cmdline = val.boolean_value(scope);
        } else if allow_case && key == "caseSensitive" && !val.is_undefined() {
            if !val.is_boolean() {
                return Err(("TypeError", "options.caseSensitive must be a boolean"));
            }
            case_sensitive = val.boolean_value(scope);
        }
        Ok(())
    })?;
    Ok((query, case_sensitive))
}

fn proc_list_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    list: Vec<vaeljs_std::os::ProcessInfo>,
) -> v8::Local<'s, v8::Value> {
    let mut elements = Vec::with_capacity(list.len());
    for info in &list {
        elements.push(process_info_to_v8(scope, info));
    }
    let arr = v8::Array::new_with_elements(scope, &elements);
    let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    ok_outcome(scope, arr.into())
}

fn deny_worker_proc<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Value>> {
    if crate::runtime::is_worker() {
        Some(err_outcome_with_code(
            scope,
            "Error",
            "VAEL_OS_PERMISSION_DENIED",
            "VAEL_OS_PERMISSION_DENIED: workers cannot inspect other processes",
        ))
    } else {
        None
    }
}

#[op2]
fn op_vael_os_proc_list<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    options_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    if let Some(denied) = deny_worker_proc(scope) {
        return denied;
    }
    let query = match read_proc_query(scope, options_val, false) {
        Ok((query, _)) => query,
        Err((name, msg)) => return err_outcome(scope, name, msg),
    };
    match vaeljs_std::os::list_processes_with(query) {
        Ok(list) => proc_list_outcome(scope, list),
        Err(err) => proc_error_outcome(scope, &err),
    }
}

#[op2]
fn op_vael_os_proc_get<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    pid_val: v8::Local<'s, v8::Value>,
    options_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    if let Some(denied) = deny_worker_proc(scope) {
        return denied;
    }
    let pid = match read_strict_pid_v8(scope, pid_val) {
        Ok(p) => p,
        Err((name, msg)) => return err_outcome(scope, name, msg),
    };
    let query = match read_proc_query(scope, options_val, false) {
        Ok((query, _)) => query,
        Err((name, msg)) => return err_outcome(scope, name, msg),
    };
    match vaeljs_std::os::get_process_with(pid, query) {
        Ok(Some(info)) => {
            let val = process_info_to_v8(scope, &info);
            ok_outcome(scope, val)
        }
        Ok(None) => ok_outcome(scope, v8::null(scope).into()),
        Err(err) => proc_error_outcome(scope, &err),
    }
}

#[op2]
fn op_vael_os_proc_find_by_name<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    name_val: v8::Local<'s, v8::Value>,
    options_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    if let Some(denied) = deny_worker_proc(scope) {
        return denied;
    }
    let name = match read_strict_string(scope, name_val, "name must be a string", 4096) {
        Ok(s) => s,
        Err((err_name, msg)) => return err_outcome(scope, err_name, msg),
    };
    let (query, case_sensitive) = match read_proc_query(scope, options_val, true) {
        Ok(parsed) => parsed,
        Err((err_name, msg)) => return err_outcome(scope, err_name, msg),
    };

    match vaeljs_std::os::find_processes_by_name_with(&name, case_sensitive, query) {
        Ok(list) => proc_list_outcome(scope, list),
        Err(err) => proc_error_outcome(scope, &err),
    }
}

#[op2]
fn op_vael_os_proc_is_running<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    pid_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let pid = match read_strict_pid_v8(scope, pid_val) {
        Ok(p) => p,
        Err((name, msg)) => return err_outcome(scope, name, msg),
    };
    match vaeljs_std::os::is_process_running(pid) {
        Ok(running) => ok_outcome(scope, v8::Boolean::new(scope, running).into()),
        Err(err) => proc_error_outcome(scope, &err),
    }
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
        op_vael_os_user_current_async,
        op_vael_os_user_lookup_async,
        op_vael_os_user_lookup_group_async,
        op_vael_os_user_groups_async,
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
        op_vael_os_signals_map,
        op_vael_os_signals_subscribe,
        op_vael_os_signals_next,
        op_vael_os_signals_dispose,
        op_vael_os_signals_wait_start,
        op_vael_os_signals_wait_join,
        op_vael_os_signals_wait_dispose,
        op_vael_os_signals_send,
        op_vael_os_signals_raise,
        op_vael_os_sysinfo_hostname,
        op_vael_os_sysinfo_uptime,
        op_vael_os_sysinfo_cpus,
        op_vael_os_sysinfo_memory,
        op_vael_os_sysinfo_disk_usage,
        op_vael_os_sysinfo_loadavg,
        op_vael_os_sysinfo_network_interfaces,
        op_vael_os_proc_current,
        op_vael_os_proc_list,
        op_vael_os_proc_get,
        op_vael_os_proc_find_by_name,
        op_vael_os_proc_is_running,
    ],
    docs = "OS release, user/group, standard directory, signal, sysinfo, and process ops behind `vael:os/*`."
);
