//! Core synchronous POSIX mode, ACL, extended attribute (`xattr`), and Windows
//! DACL host ops for `vael:fs/acl` on V8.
//!
//! All ACL/mode/xattr operations live in [`vaeljs_std::fs::acl`]. This module
//! parses V8 arguments strictly (own-property plain-object validation,
//! rejecting Proxies, accessors, `SharedArrayBuffer`, `ResizableArrayBuffer`,
//! and detached views) and returns null-prototype frozen objects.

#![forbid(unsafe_code)]

use std::path::Path;

use deno_core::v8;
use deno_core::{OpState, op2};
use vaeljs_std::fs::acl::{
    AclEntry, AclError, AclInfo, AclScheme, MAX_XATTR_SIZE, ModeInfo, SetAclOptions, capabilities,
    get_acl, get_mode, get_xattr, list_xattrs, remove_xattr, set_acl, set_mode, set_xattr,
};

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

#[derive(Debug)]
enum AclBindingError {
    Type(&'static str),
    Range(&'static str),
    PermissionDenied { verb: &'static str },
    Acl(AclError),
}

fn check_acl_perm(
    state: &OpState,
    verb: vaeljs_module_policy::permissions::FsVerb,
    path: &str,
    follow_symlinks: bool,
    operation: &str,
) -> Result<String, AclBindingError> {
    let Some(perm) = state.try_borrow::<crate::perm_state::PermissionRuntimeState>() else {
        return Err(AclBindingError::PermissionDenied {
            verb: vaeljs_module_policy::permissions::Verb::Fs(verb).name(),
        });
    };
    if perm.is_unrestricted_fast_path() {
        return Ok(path.to_owned());
    }
    let resolved = crate::perm_state::check_fs_host_checked(
        &perm.engine,
        &perm.startup_cwd,
        verb,
        path,
        !follow_symlinks,
        "vael:fs/acl",
        operation,
    )
    .map_err(|denied| AclBindingError::PermissionDenied {
        verb: denied.verb.name(),
    })?;
    Ok(resolved.to_string_lossy().into_owned())
}

impl From<AclError> for AclBindingError {
    fn from(err: AclError) -> Self {
        Self::Acl(err)
    }
}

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

fn set_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: bool,
) {
    set(scope, object, name, v8::Boolean::new(scope, value).into());
}

fn set_number<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: f64,
) {
    set(scope, object, name, v8::Number::new(scope, value).into());
}

fn freeze_object(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
) -> Result<(), AclBindingError> {
    if object.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
        return Err(AclBindingError::Acl(AclError::io(
            "failed to freeze result object",
            None,
        )));
    }
    Ok(())
}

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    error: AclBindingError,
) {
    set_bool(scope, object, "ok", false);
    match error {
        AclBindingError::Type(msg) => {
            set_string(scope, object, "name", "TypeError");
            set_string(scope, object, "message", msg);
        }
        AclBindingError::Range(msg) => {
            set_string(scope, object, "name", "RangeError");
            set_string(scope, object, "message", msg);
        }
        AclBindingError::PermissionDenied { verb } => {
            set_string(scope, object, "name", "Error");
            set_string(scope, object, "code", "VAEL_PERMISSION_DENIED");
            set_string(
                scope,
                object,
                "message",
                &format!("Permission denied: {verb}"),
            );
        }
        AclBindingError::Acl(err) => {
            set_string(scope, object, "name", "AclError");
            set_string(scope, object, "code", err.code().as_str());
            set_string(scope, object, "message", &err.to_string());
        }
    }
}

fn ok_unit<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    set_bool(scope, object, "ok", true);
    object.into()
}

fn outcome_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<v8::Local<'s, v8::Value>, AclBindingError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(value) => {
            set_bool(scope, object, "ok", true);
            set(scope, object, "value", value);
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

fn outcome_unit<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<(), AclBindingError>,
) -> v8::Local<'s, v8::Value> {
    match result {
        Ok(()) => ok_unit(scope),
        Err(error) => {
            let object = response(scope);
            set_failure(scope, object, error);
            object.into()
        }
    }
}

fn copy_strict_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    surrogate_err: fn() -> AclError,
) -> Result<String, AclBindingError> {
    if !value.is_string() {
        return Err(AclBindingError::Type(type_msg));
    }
    let string =
        v8::Local::<v8::String>::try_from(value).map_err(|_| AclBindingError::Type(type_msg))?;
    let length = string.utf8_length(scope);
    let capacity = length
        .checked_add(4)
        .ok_or_else(|| AclBindingError::Acl(AclError::limit_exceeded("string length overflow")))?;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(capacity).map_err(|_| {
        AclBindingError::Acl(AclError::io("failed to allocate string buffer", None))
    })?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    buffer.truncate(written);
    String::from_utf8(buffer).map_err(|_| AclBindingError::Acl(surrogate_err()))
}

fn read_path(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<String, AclBindingError> {
    copy_strict_string(scope, value, type_msg, || {
        AclError::invalid_argument("path contains an unpaired UTF-16 surrogate")
    })
}

fn read_name(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<String, AclBindingError> {
    copy_strict_string(scope, value, type_msg, || {
        AclError::invalid_argument("attribute name contains an unpaired UTF-16 surrogate")
    })
}

fn read_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<Vec<u8>, AclBindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(AclBindingError::Type(type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(AclBindingError::Type("Uint8Array buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(AclBindingError::Type("Uint8Array buffer is detached"));
    }
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Err(AclBindingError::Type(
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    if store.is_resizable_by_user_javascript() {
        return Err(AclBindingError::Type(
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    let length = view.byte_length();
    if length > MAX_XATTR_SIZE {
        return Err(AclBindingError::Acl(AclError::limit_exceeded(
            "extended attribute value exceeds 64 KiB limit",
        )));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| AclBindingError::Acl(AclError::io("failed to allocate byte buffer", None)))?;
    bytes.resize(length, 0);
    if length > 0 && view.copy_contents(&mut bytes) != length {
        return Err(AclBindingError::Type(
            "Uint8Array buffer is detached or out of bounds",
        ));
    }
    Ok(bytes)
}

fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Result<v8::Local<'s, v8::Value>, AclBindingError> {
    let length = bytes.len();
    let array = if length == 0 {
        let buffer = v8::ArrayBuffer::new(scope, 0);
        v8::Uint8Array::new(scope, buffer, 0, 0)
    } else {
        let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
        let store = store.make_shared();
        let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
        v8::Uint8Array::new(scope, buffer, 0, length)
    };
    array
        .map(Into::into)
        .ok_or_else(|| AclBindingError::Acl(AclError::io("failed to allocate Uint8Array", None)))
}

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
    type_msg: &'static str,
) -> Result<v8::Local<'s, v8::Value>, AclBindingError> {
    let object = v8::Object::new(scope);
    object
        .get_prototype(scope)
        .ok_or(AclBindingError::Type(type_msg))
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    type_msg: &'static str,
) -> Result<Option<v8::Local<'s, v8::Value>>, AclBindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(AclBindingError::Type(type_msg));
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => object
            .get(scope, key.into())
            .map(Some)
            .ok_or(AclBindingError::Type(type_msg)),
        Some(false) => Ok(None),
        None => Err(AclBindingError::Type(type_msg)),
    }
}

fn own_descriptor_boolean(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
    type_msg: &'static str,
) -> Result<bool, AclBindingError> {
    let Some(value) = own_descriptor_field(scope, object, name, type_msg)? else {
        return Err(AclBindingError::Type(type_msg));
    };
    if !value.is_boolean() {
        return Err(AclBindingError::Type(type_msg));
    }
    Ok(value.boolean_value(scope))
}

fn visit_plain_object_own<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    type_msg: &'static str,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), AclBindingError>,
) -> Result<(), AclBindingError> {
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(AclBindingError::Type(type_msg));
    }
    let object =
        v8::Local::<v8::Object>::try_from(value).map_err(|_| AclBindingError::Type(type_msg))?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(AclBindingError::Type(type_msg));
    };
    if !prototype.is_null() && prototype != plain_object_prototype(scope, type_msg)? {
        return Err(AclBindingError::Type(type_msg));
    }

    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(AclBindingError::Type(type_msg));
    };

    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(AclBindingError::Type(type_msg));
        };
        if name_value.is_symbol() {
            return Err(AclBindingError::Type(
                "options must not contain symbol properties",
            ));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(AclBindingError::Type(type_msg));
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(AclBindingError::Type(type_msg));
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(AclBindingError::Type(type_msg));
        };
        if !own_descriptor_boolean(scope, descriptor, "enumerable", type_msg)? {
            return Err(AclBindingError::Type(
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, descriptor, "get", type_msg)?.is_some()
            || own_descriptor_field(scope, descriptor, "set", type_msg)?.is_some()
        {
            return Err(AclBindingError::Type(
                "options must not contain accessor properties",
            ));
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(AclBindingError::Type(type_msg));
        };
        let key = key_str.to_rust_string_lossy(scope);
        let Some(field_value) = own_descriptor_field(scope, descriptor, "value", type_msg)? else {
            return Err(AclBindingError::Type(type_msg));
        };
        on_field(scope, &key, field_value)?;
    }
    Ok(())
}

fn opt_bool(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    target: &mut bool,
    msg: &'static str,
) -> Result<(), AclBindingError> {
    if value.is_undefined() {
        return Ok(());
    }
    if !value.is_boolean() {
        return Err(AclBindingError::Type(msg));
    }
    *target = value.boolean_value(scope);
    Ok(())
}

fn follow_symlinks_option(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<bool, AclBindingError> {
    if value.is_undefined() {
        return Ok(false);
    }
    let mut follow = false;
    visit_plain_object_own(
        scope,
        value,
        "options must be a plain object",
        |scope, key, val| match key {
            "followSymlinks" => opt_bool(
                scope,
                val,
                &mut follow,
                "options.followSymlinks must be a boolean",
            ),
            _ => Err(AclBindingError::Type("unknown option key")),
        },
    )?;
    Ok(follow)
}

fn parse_u32(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    range_msg: &'static str,
) -> Result<u32, AclBindingError> {
    if !value.is_number() {
        return Err(AclBindingError::Type(type_msg));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(AclBindingError::Type(type_msg));
    };
    if !num.is_finite()
        || num.trunc() != num
        || num < 0.0
        || num > f64::from(u32::MAX)
        || num > MAX_SAFE_INTEGER_F64
    {
        return Err(AclBindingError::Range(range_msg));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(num as u32)
}

fn parse_set_acl_options(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<SetAclOptions, AclBindingError> {
    if value.is_undefined() {
        return Ok(SetAclOptions::default());
    }
    let mut opts = SetAclOptions::default();
    visit_plain_object_own(
        scope,
        value,
        "options must be a plain object",
        |scope, key, val| match key {
            "scheme" => {
                if val.is_undefined() {
                    return Ok(());
                }
                let raw =
                    copy_strict_string(scope, val, "options.scheme must be a string", || {
                        AclError::invalid_argument("scheme contains an unpaired UTF-16 surrogate")
                    })?;
                opts.scheme = match raw.as_str() {
                    "posix" => Some(AclScheme::Posix),
                    "windows" => Some(AclScheme::Windows),
                    _ => {
                        return Err(AclBindingError::Acl(AclError::invalid_argument(
                            "invalid ACL scheme; expected 'posix' or 'windows'",
                        )));
                    }
                };
                Ok(())
            }
            "followSymlinks" => opt_bool(
                scope,
                val,
                &mut opts.follow_symlinks,
                "options.followSymlinks must be a boolean",
            ),
            "replace" => opt_bool(
                scope,
                val,
                &mut opts.replace,
                "options.replace must be a boolean",
            ),
            _ => Err(AclBindingError::Type("unknown option key")),
        },
    )?;
    Ok(opts)
}

fn own_array_element<'s>(
    scope: &v8::PinScope<'s, '_>,
    array: v8::Local<'s, v8::Array>,
    index: u32,
    missing_msg: &'static str,
    accessor_msg: &'static str,
) -> Result<v8::Local<'s, v8::Value>, AclBindingError> {
    if array.is_proxy() {
        return Err(AclBindingError::Type(missing_msg));
    }
    let key_str = index.to_string();
    let name: v8::Local<'_, v8::Name> = v8::String::new(scope, &key_str)
        .ok_or(AclBindingError::Type(missing_msg))?
        .into();
    let obj: v8::Local<'_, v8::Object> = array.into();
    let Some(desc_val) = obj.get_own_property_descriptor(scope, name) else {
        return Err(AclBindingError::Type(missing_msg));
    };
    if desc_val.is_undefined() {
        return Err(AclBindingError::Type(missing_msg));
    }
    let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
        return Err(AclBindingError::Type(missing_msg));
    };
    if own_descriptor_field(scope, desc, "get", accessor_msg)?.is_some()
        || own_descriptor_field(scope, desc, "set", accessor_msg)?.is_some()
    {
        return Err(AclBindingError::Type(accessor_msg));
    }
    own_descriptor_field(scope, desc, "value", missing_msg)?
        .ok_or(AclBindingError::Type(missing_msg))
}

fn parse_acl_entries(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Vec<AclEntry>, AclBindingError> {
    if value.is_proxy() || !value.is_array() {
        return Err(AclBindingError::Type("entries must be an array"));
    }
    let array = v8::Local::<v8::Array>::try_from(value)
        .map_err(|_| AclBindingError::Type("entries must be an array"))?;
    let len = array.length() as usize;
    if len > 4096 {
        return Err(AclBindingError::Acl(AclError::limit_exceeded(
            "too many ACL entries",
        )));
    }
    let mut entries = Vec::with_capacity(len);
    for i in 0..array.length() {
        let elem = own_array_element(
            scope,
            array,
            i,
            "each ACL entry must be a plain object",
            "entry element must not use an accessor",
        )?;
        let mut principal: Option<String> = None;
        let mut allow = true;
        let mut read: Option<bool> = None;
        let mut write: Option<bool> = None;
        let mut execute: Option<bool> = None;
        let mut raw_mask: Option<u32> = None;

        visit_plain_object_own(
            scope,
            elem,
            "each ACL entry must be a plain object",
            |scope, key, val| match key {
                "principal" => {
                    principal = Some(copy_strict_string(
                        scope,
                        val,
                        "entry.principal must be a string",
                        || {
                            AclError::invalid_argument(
                                "principal contains an unpaired UTF-16 surrogate",
                            )
                        },
                    )?);
                    Ok(())
                }
                "allow" => opt_bool(scope, val, &mut allow, "entry.allow must be a boolean"),
                "read" => {
                    if !val.is_boolean() {
                        return Err(AclBindingError::Type("entry.read must be a boolean"));
                    }
                    read = Some(val.boolean_value(scope));
                    Ok(())
                }
                "write" => {
                    if !val.is_boolean() {
                        return Err(AclBindingError::Type("entry.write must be a boolean"));
                    }
                    write = Some(val.boolean_value(scope));
                    Ok(())
                }
                "execute" => {
                    if !val.is_boolean() {
                        return Err(AclBindingError::Type("entry.execute must be a boolean"));
                    }
                    execute = Some(val.boolean_value(scope));
                    Ok(())
                }
                "rawMask" => {
                    if !val.is_undefined() && !val.is_null() {
                        raw_mask = Some(parse_u32(
                            scope,
                            val,
                            "entry.rawMask must be a number",
                            "entry.rawMask must be a non-negative 32-bit integer",
                        )?);
                    }
                    Ok(())
                }
                _ => Err(AclBindingError::Type("unknown ACL entry option key")),
            },
        )?;

        let Some(principal) = principal else {
            return Err(AclBindingError::Type("entry.principal is required"));
        };
        let Some(read) = read else {
            return Err(AclBindingError::Type("entry.read must be a boolean"));
        };
        let Some(write) = write else {
            return Err(AclBindingError::Type("entry.write must be a boolean"));
        };
        let Some(execute) = execute else {
            return Err(AclBindingError::Type("entry.execute must be a boolean"));
        };
        entries.push(AclEntry {
            principal,
            allow,
            read,
            write,
            execute,
            raw_mask,
        });
    }
    Ok(entries)
}

fn mode_info_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    info: ModeInfo,
) -> Result<v8::Local<'s, v8::Value>, AclBindingError> {
    let obj = response(scope);
    set_number(scope, obj, "mode", f64::from(info.mode));
    set_number(scope, obj, "permissions", f64::from(info.permissions));
    match info.owner {
        Some(uid) => set_number(scope, obj, "owner", f64::from(uid)),
        None => set(scope, obj, "owner", v8::null(scope).into()),
    }
    match info.group {
        Some(gid) => set_number(scope, obj, "group", f64::from(gid)),
        None => set(scope, obj, "group", v8::null(scope).into()),
    }
    set_bool(scope, obj, "readonly", info.readonly);
    freeze_object(scope, obj)?;
    Ok(obj.into())
}

fn acl_info_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    info: AclInfo,
) -> Result<v8::Local<'s, v8::Value>, AclBindingError> {
    let mut entry_vals = Vec::with_capacity(info.entries.len());
    for entry in info.entries {
        let item = response(scope);
        set_string(scope, item, "principal", &entry.principal);
        set_bool(scope, item, "allow", entry.allow);
        set_bool(scope, item, "read", entry.read);
        set_bool(scope, item, "write", entry.write);
        set_bool(scope, item, "execute", entry.execute);
        match entry.raw_mask {
            Some(mask) => set_number(scope, item, "rawMask", f64::from(mask)),
            None => set(scope, item, "rawMask", v8::null(scope).into()),
        }
        freeze_object(scope, item)?;
        entry_vals.push(item.into());
    }
    let entries_arr = v8::Array::new_with_elements(scope, &entry_vals);
    if entries_arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
        return Err(AclBindingError::Acl(AclError::io(
            "failed to freeze ACL entries array",
            None,
        )));
    }

    let obj = response(scope);
    set_string(scope, obj, "scheme", info.scheme.as_str());
    match info.mode {
        Some(mode) => set_number(scope, obj, "mode", f64::from(mode)),
        None => set(scope, obj, "mode", v8::null(scope).into()),
    }
    set(scope, obj, "entries", entries_arr.into());
    freeze_object(scope, obj)?;
    Ok(obj.into())
}

#[op2]
fn op_vael_fs_acl_capabilities<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> v8::Local<'s, v8::Value> {
    let caps = capabilities();
    let obj = response(scope);
    set_string(scope, obj, "platform", caps.platform);
    set_bool(scope, obj, "posixMode", caps.posix_mode);
    set_bool(scope, obj, "posixAcl", caps.posix_acl);
    set_bool(scope, obj, "xattr", caps.xattr);
    set_bool(scope, obj, "windowsDacl", caps.windows_dacl);
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

#[op2]
fn op_vael_fs_acl_get_mode<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let path = read_path(scope, path, "path must be a string")?;
        let follow = follow_symlinks_option(scope, options)?;
        let path = check_acl_perm(
            state,
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            follow,
            "getMode",
        )?;
        let info = get_mode(Path::new(&path), follow)?;
        mode_info_to_v8(scope, info)
    })();
    outcome_value(scope, result)
}

#[op2]
fn op_vael_fs_acl_set_mode<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    path: v8::Local<'s, v8::Value>,
    mode: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let path = read_path(scope, path, "path must be a string")?;
        let mode = parse_u32(
            scope,
            mode,
            "mode must be a number",
            "mode must be a non-negative 32-bit integer",
        )?;
        let follow = follow_symlinks_option(scope, options)?;
        let path = check_acl_perm(
            state,
            vaeljs_module_policy::permissions::FsVerb::Metadata,
            &path,
            follow,
            "setMode",
        )?;
        set_mode(Path::new(&path), mode, follow)?;
        Ok(())
    })();
    outcome_unit(scope, result)
}

#[op2]
fn op_vael_fs_acl_get_acl<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let path = read_path(scope, path, "path must be a string")?;
        let follow = follow_symlinks_option(scope, options)?;
        let path = check_acl_perm(
            state,
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            follow,
            "getAcl",
        )?;
        let info = get_acl(Path::new(&path), follow)?;
        acl_info_to_v8(scope, info)
    })();
    outcome_value(scope, result)
}

#[op2]
fn op_vael_fs_acl_set_acl<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    path: v8::Local<'s, v8::Value>,
    entries: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let path = read_path(scope, path, "path must be a string")?;
        let entries = parse_acl_entries(scope, entries)?;
        let opts = parse_set_acl_options(scope, options)?;
        let path = check_acl_perm(
            state,
            vaeljs_module_policy::permissions::FsVerb::Metadata,
            &path,
            opts.follow_symlinks,
            "setAcl",
        )?;
        set_acl(Path::new(&path), &entries, opts)?;
        Ok(())
    })();
    outcome_unit(scope, result)
}

#[op2]
fn op_vael_fs_acl_list_xattrs<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let path = read_path(scope, path, "path must be a string")?;
        let follow = follow_symlinks_option(scope, options)?;
        let path = check_acl_perm(
            state,
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            follow,
            "listXattrs",
        )?;
        let names = list_xattrs(Path::new(&path), follow)?;
        let mut items = Vec::with_capacity(names.len());
        for name in names {
            let s = v8::String::new(scope, &name).ok_or_else(|| {
                AclBindingError::Acl(AclError::io("failed to allocate JS string", None))
            })?;
            items.push(s.into());
        }
        Ok(v8::Array::new_with_elements(scope, &items).into())
    })();
    outcome_value(scope, result)
}

#[op2]
fn op_vael_fs_acl_get_xattr<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    path: v8::Local<'s, v8::Value>,
    name: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let path = read_path(scope, path, "path must be a string")?;
        let name = read_name(scope, name, "name must be a string")?;
        let follow = follow_symlinks_option(scope, options)?;
        let path = check_acl_perm(
            state,
            vaeljs_module_policy::permissions::FsVerb::Read,
            &path,
            follow,
            "getXattr",
        )?;
        match get_xattr(Path::new(&path), &name, follow)? {
            Some(bytes) => bytes_to_v8(scope, bytes),
            None => Ok(v8::null(scope).into()),
        }
    })();
    outcome_value(scope, result)
}

#[op2]
fn op_vael_fs_acl_set_xattr<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    path: v8::Local<'s, v8::Value>,
    name: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let path = read_path(scope, path, "path must be a string")?;
        let name = read_name(scope, name, "name must be a string")?;
        let bytes = if value.is_string() {
            let str_val = v8::Local::<v8::String>::try_from(value)
                .map_err(|_| AclBindingError::Type("value must be a Uint8Array or string"))?;
            if str_val.utf8_length(scope) > MAX_XATTR_SIZE {
                return Err(AclBindingError::Acl(AclError::limit_exceeded(
                    "extended attribute value exceeds 64 KiB limit",
                )));
            }
            let text =
                copy_strict_string(scope, value, "value must be a Uint8Array or string", || {
                    AclError::invalid_argument(
                        "attribute value contains an unpaired UTF-16 surrogate",
                    )
                })?;
            text.into_bytes()
        } else {
            read_uint8_array(scope, value, "value must be a Uint8Array or string")?
        };
        let follow = follow_symlinks_option(scope, options)?;
        let path = check_acl_perm(
            state,
            vaeljs_module_policy::permissions::FsVerb::Metadata,
            &path,
            follow,
            "setXattr",
        )?;
        set_xattr(Path::new(&path), &name, &bytes, follow)?;
        Ok(())
    })();
    outcome_unit(scope, result)
}

#[op2]
fn op_vael_fs_acl_remove_xattr<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    path: v8::Local<'s, v8::Value>,
    name: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let path = read_path(scope, path, "path must be a string")?;
        let name = read_name(scope, name, "name must be a string")?;
        let follow = follow_symlinks_option(scope, options)?;
        let path = check_acl_perm(
            state,
            vaeljs_module_policy::permissions::FsVerb::Metadata,
            &path,
            follow,
            "removeXattr",
        )?;
        remove_xattr(Path::new(&path), &name, follow)?;
        Ok(())
    })();
    outcome_unit(scope, result)
}

deno_core::extension!(
    vaeljs_fs_acl,
    ops = [
        op_vael_fs_acl_capabilities,
        op_vael_fs_acl_get_mode,
        op_vael_fs_acl_set_mode,
        op_vael_fs_acl_get_acl,
        op_vael_fs_acl_set_acl,
        op_vael_fs_acl_list_xattrs,
        op_vael_fs_acl_get_xattr,
        op_vael_fs_acl_set_xattr,
        op_vael_fs_acl_remove_xattr,
    ],
    docs = "Core synchronous mode, ACL, and xattr ops behind `Vael.getBuiltInModule(\"vael:fs/acl\")`."
);
