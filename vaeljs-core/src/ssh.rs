//! V8/`deno_core` op adapter for `vael:ssh`.
//!
//! All engine-neutral SSH session management, mandatory host-key / `known_hosts`
//! verification, credential validation & `Zeroizing` wiping, bounded deadlines,
//! handle lifecycle, and `VAEL_SSH_*` error codes live in [`vaeljs_ssh_core`].
//! This module validates V8 JavaScript arguments, translates them into
//! `vaeljs_ssh_core` types, manages the per-isolate [`SshState`] in `OpState`,
//! and builds null-prototype result objects for [`crate::builtins`].

use std::path::Path;
use std::time::Duration;

use deno_core::OpState;
use deno_core::op2;
use deno_core::v8;
use vaeljs_ssh_core::{
    AuthConfig, ConnectOptions, DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_EXEC_TIMEOUT_MS,
    DEFAULT_SFTP_MAX_BYTES, DEFAULT_SFTP_TIMEOUT_MS, HARD_MAX_SFTP_BYTES, HostTrust,
    MAX_AGENT_SOCKET_BYTES, MAX_COMMAND_BYTES, MAX_CONNECT_TIMEOUT_MS, MAX_EXEC_TIMEOUT_MS,
    MAX_HOST_BYTES, MAX_HOST_KEY_BYTES, MAX_KNOWN_HOSTS_BYTES, MAX_PASSPHRASE_BYTES,
    MAX_PASSWORD_BYTES, MAX_PRIVATE_KEY_BYTES, MAX_SFTP_DIR_ENTRIES, MAX_SFTP_PATH_BYTES,
    MAX_SFTP_TIMEOUT_MS, MAX_USERNAME_BYTES, SftpDirEntry, SftpStat, SftpTransferOptions,
    SftpTransferResult, SshError, SshState, Zeroizing, validate_host, validate_username,
};

/// V8 binding-level or core SSH failure carried back to `vael.js` as data.
#[derive(Debug)]
enum BindingError {
    /// Value is not an accepted JavaScript type, reported as `TypeError`.
    Type,
    /// Number is outside the documented range, reported as `RangeError`.
    Range,
    /// Core SSH failure with stable `VAEL_SSH_*` code.
    Ssh(SshError),
}

impl From<SshError> for BindingError {
    fn from(error: SshError) -> Self {
        Self::Ssh(error)
    }
}

fn type_error() -> BindingError {
    BindingError::Type
}

fn range_error() -> BindingError {
    BindingError::Range
}

fn limit_error() -> BindingError {
    BindingError::Ssh(SshError::limit("SSH data exceeds a documented size limit"))
}

fn argument_error() -> BindingError {
    BindingError::Ssh(SshError::argument("an SSH option is invalid"))
}

fn internal_error() -> BindingError {
    BindingError::Ssh(SshError::internal())
}

// ---------------------------------------------------------------------------
// JavaScript value handling
// ---------------------------------------------------------------------------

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

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    error: BindingError,
) {
    set(scope, object, "ok", v8::Boolean::new(scope, false).into());
    match error {
        BindingError::Type => {
            if let Some(name) = v8::String::new(scope, "TypeError") {
                set(scope, object, "name", name.into());
            }
            if let Some(message) = v8::String::new(scope, "an SSH option has the wrong type") {
                set(scope, object, "message", message.into());
            }
        }
        BindingError::Range => {
            if let Some(name) = v8::String::new(scope, "RangeError") {
                set(scope, object, "name", name.into());
            }
            if let Some(message) =
                v8::String::new(scope, "an SSH option is outside the documented range")
            {
                set(scope, object, "message", message.into());
            }
        }
        BindingError::Ssh(error) => {
            if let Some(name) = v8::String::new(scope, "SshError") {
                set(scope, object, "name", name.into());
            }
            if let Some(code) = v8::String::new(scope, error.code().as_str()) {
                set(scope, object, "code", code.into());
            }
            if let Some(message) = v8::String::new(scope, &error.to_string()) {
                set(scope, object, "message", message.into());
            }
        }
    }
}

fn failure<'s>(scope: &mut v8::PinScope<'s, '_>, error: BindingError) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    set_failure(scope, object, error);
    object.into()
}

fn failure_closed<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    error: BindingError,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    set_failure(scope, object, error);
    set(
        scope,
        object,
        "closed",
        v8::Boolean::new(scope, true).into(),
    );
    object.into()
}

fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Option<v8::Local<'s, v8::Uint8Array>> {
    let length = bytes.len();
    if length == 0 {
        let buffer = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buffer, 0, 0);
    }
    let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
    let store = store.make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, length)
}

/// Read an optional string and copy it, bounding it before the copy.
fn optional_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Option<String>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(type_error());
    };
    Ok(Some(copy_string(scope, string, max)?))
}

/// Encode one V8 string as UTF-8 without silently replacing a lone surrogate.
///
/// `to_rust_string_lossy` substitutes U+FFFD for an unpaired surrogate, which
/// would quietly change a password or an exact command. V8's UTF-8 writer is
/// asked for the original code units instead; the result is decoded as strict
/// UTF-8, so an unpaired surrogate is an argument error rather than a different
/// value.
fn copy_string(
    scope: &v8::PinScope<'_, '_>,
    string: v8::Local<'_, v8::String>,
    max: usize,
) -> Result<String, BindingError> {
    let length = string.utf8_length(scope);
    if length > max {
        return Err(limit_error());
    }
    // The extra room covers any difference between V8's length count and the
    // exact encoding, so a write is never silently truncated.
    let capacity = length.checked_add(4).ok_or_else(limit_error)?;
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| limit_error())?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    if written > max {
        return Err(limit_error());
    }
    buffer.truncate(written);
    String::from_utf8(buffer).map_err(|_| argument_error())
}

/// Copy an optional secret string into a zeroizing buffer.
///
/// The intermediate UTF-8 bytes and the returned string are wiped on drop.
/// Every validation return after this call therefore wipes the parsed copy.
fn optional_secret_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Option<Zeroizing<String>>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(type_error());
    };
    let length = string.utf8_length(scope);
    if length > max {
        return Err(limit_error());
    }
    let capacity = length.checked_add(4).ok_or_else(limit_error)?;
    let mut buffer = Zeroizing::new(Vec::new());
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| limit_error())?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    if written > max {
        return Err(limit_error());
    }
    buffer.truncate(written);
    let text = std::str::from_utf8(&buffer).map_err(|_| argument_error())?;
    // `to_owned` allocates a second buffer; the first is wiped when `buffer`
    // drops at the end of this function, and the second is wiped by its
    // `Zeroizing` wrapper.
    Ok(Some(Zeroizing::new(text.to_owned())))
}

/// Copy an optional secret `Uint8Array` into a zeroizing buffer.
fn optional_secret_bytes(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Option<Zeroizing<Vec<u8>>>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(type_error());
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(argument_error());
    };
    if buffer.was_detached() {
        return Err(argument_error());
    }
    if buffer.get_backing_store().is_shared() {
        return Err(type_error());
    }
    let length = view.byte_length();
    if length > max {
        return Err(limit_error());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    bytes.try_reserve_exact(length).map_err(|_| limit_error())?;
    bytes.resize(length, 0);
    if view.copy_contents(&mut bytes) != length {
        return Err(argument_error());
    }
    Ok(Some(bytes))
}

/// Copy an optional `Uint8Array`, bounding it before the copy.
fn optional_bytes(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Option<Vec<u8>>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(type_error());
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(argument_error());
    };
    if buffer.was_detached() {
        return Err(argument_error());
    }
    if buffer.get_backing_store().is_shared() {
        return Err(type_error());
    }
    let length = view.byte_length();
    if length > max {
        return Err(limit_error());
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| limit_error())?;
    bytes.resize(length, 0);
    if view.copy_contents(&mut bytes) != length {
        return Err(argument_error());
    }
    Ok(Some(bytes))
}

fn optional_integer_in_range(
    value: v8::Local<'_, v8::Value>,
    min: u64,
    max: u64,
) -> Result<Option<u64>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(number) = v8::Local::<v8::Number>::try_from(value) else {
        return Err(type_error());
    };
    let value = number.value();
    if !value.is_finite() || value.fract() != 0.0 {
        return Err(range_error());
    }
    if value < min as f64 || value > max as f64 {
        return Err(range_error());
    }
    Ok(Some(value as u64))
}

fn optional_bool(value: v8::Local<'_, v8::Value>) -> Result<Option<bool>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(flag) = v8::Local::<v8::Boolean>::try_from(value) else {
        return Err(type_error());
    };
    Ok(Some(flag.is_true()))
}

fn required_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<String, BindingError> {
    optional_string(scope, value, max)?.ok_or_else(type_error)
}

fn require_string_value<'s>(
    value: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::String>, BindingError> {
    v8::Local::<v8::String>::try_from(value).map_err(|_| type_error())
}

fn copy_remote_path(
    scope: &v8::PinScope<'_, '_>,
    string: v8::Local<'_, v8::String>,
) -> Result<String, BindingError> {
    if string.utf8_length(scope) > MAX_SFTP_PATH_BYTES {
        return Err(BindingError::Ssh(SshError::argument(
            "remotePath must be a non-empty path of at most 4096 bytes without NUL bytes",
        )));
    }
    let path = copy_string(scope, string, MAX_SFTP_PATH_BYTES)?;
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err(BindingError::Ssh(SshError::argument(
            "remotePath must be a non-empty path of at most 4096 bytes without NUL bytes",
        )));
    }
    Ok(path)
}

fn copy_local_path(
    scope: &v8::PinScope<'_, '_>,
    string: v8::Local<'_, v8::String>,
) -> Result<String, BindingError> {
    let path = copy_string(scope, string, MAX_SFTP_PATH_BYTES)?;
    if path.is_empty() || path.as_bytes().contains(&0) {
        return Err(BindingError::Ssh(SshError::argument(
            "localPath must be a non-empty path without NUL bytes",
        )));
    }
    Ok(path)
}

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let object = v8::Object::new(scope);
    object.get_prototype(scope).ok_or_else(type_error)
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, BindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(type_error());
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => object
            .get(scope, key.into())
            .map(Some)
            .ok_or_else(type_error),
        Some(false) => Ok(None),
        None => Err(type_error()),
    }
}

fn own_descriptor_boolean(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, BindingError> {
    let Some(value) = own_descriptor_field(scope, object, name)? else {
        return Err(type_error());
    };
    if !value.is_boolean() {
        return Err(type_error());
    }
    Ok(value.boolean_value(scope))
}

/// Validates a plain object without consulting inherited properties, getters,
/// or Proxy traps, and passes each own enumerable data key/value pair to
/// `on_field`.
fn parse_plain_object<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingError>,
) -> Result<(), BindingError> {
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(type_error());
    }
    let object = v8::Local::<v8::Object>::try_from(value).map_err(|_| type_error())?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(type_error());
    };
    if !prototype.is_null() && prototype != plain_object_prototype(scope)? {
        return Err(type_error());
    }

    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(type_error());
    };

    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(type_error());
        };
        if name_value.is_symbol() {
            return Err(type_error());
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(type_error());
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(type_error());
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(type_error());
        };
        if !own_descriptor_boolean(scope, descriptor, "enumerable")? {
            return Err(type_error());
        }
        if own_descriptor_field(scope, descriptor, "get")?.is_some()
            || own_descriptor_field(scope, descriptor, "set")?.is_some()
        {
            return Err(type_error());
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(type_error());
        };
        let key = key_str.to_rust_string_lossy(scope);
        let Some(field_value) = own_descriptor_field(scope, descriptor, "value")? else {
            return Err(type_error());
        };
        on_field(scope, &key, field_value)?;
    }
    Ok(())
}

fn parse_optional_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingError>,
) -> Result<(), BindingError> {
    if value.is_undefined() {
        return Ok(());
    }
    parse_plain_object(scope, value, on_field)
}

fn freeze_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
) -> Result<(), BindingError> {
    if object.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
        return Err(internal_error());
    }
    Ok(())
}

fn opt_u32<'s>(scope: &mut v8::PinScope<'s, '_>, value: Option<u32>) -> v8::Local<'s, v8::Value> {
    match value {
        Some(n) => v8::Number::new(scope, f64::from(n)).into(),
        None => v8::null(scope).into(),
    }
}

const MAX_SAFE_INTEGER_U64: u64 = 9_007_199_254_740_991;

fn stat_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    stat: &SftpStat,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    if stat.size > MAX_SAFE_INTEGER_U64 {
        return Err(limit_error());
    }
    let object = response(scope);
    set(
        scope,
        object,
        "size",
        v8::Number::new(scope, stat.size as f64).into(),
    );
    set(
        scope,
        object,
        "isFile",
        v8::Boolean::new(scope, stat.is_file).into(),
    );
    set(
        scope,
        object,
        "isDir",
        v8::Boolean::new(scope, stat.is_dir).into(),
    );
    set(
        scope,
        object,
        "isSymlink",
        v8::Boolean::new(scope, stat.is_symlink).into(),
    );
    let permissions = opt_u32(scope, stat.permissions);
    let uid = opt_u32(scope, stat.uid);
    let gid = opt_u32(scope, stat.gid);
    let atime = opt_u32(scope, stat.atime);
    let mtime = opt_u32(scope, stat.mtime);
    set(scope, object, "permissions", permissions);
    set(scope, object, "uid", uid);
    set(scope, object, "gid", gid);
    set(scope, object, "atime", atime);
    set(scope, object, "mtime", mtime);
    freeze_object(scope, object)?;
    Ok(object.into())
}

fn dir_entries_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    entries: &[SftpDirEntry],
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        let item = response(scope);
        let name = v8::String::new(scope, &entry.name).ok_or_else(internal_error)?;
        let long_name = v8::String::new(scope, &entry.long_name).ok_or_else(internal_error)?;
        set(scope, item, "name", name.into());
        set(scope, item, "longName", long_name.into());
        let stat = stat_to_v8(scope, &entry.stat)?;
        set(scope, item, "stat", stat);
        freeze_object(scope, item)?;
        items.push(item.into());
    }
    let array = v8::Array::new_with_elements(scope, &items);
    freeze_object(scope, array.into())?;
    Ok(array.into())
}

fn transfer_result_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: SftpTransferResult,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let object = response(scope);
    set(
        scope,
        object,
        "bytesTransferred",
        v8::Number::new(scope, result.bytes_transferred as f64).into(),
    );
    freeze_object(scope, object)?;
    Ok(object.into())
}

fn ok_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
    set(scope, object, "value", value);
    object.into()
}

fn sftp_error_response<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &SshState,
    id: u32,
    error: SshError,
) -> v8::Local<'s, v8::Value> {
    if state.is_open(id) {
        failure(scope, error.into())
    } else {
        failure_closed(scope, error.into())
    }
}

fn sftp_unit_response<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &SshState,
    id: u32,
    result: Result<(), SshError>,
) -> v8::Local<'s, v8::Value> {
    match result {
        Ok(()) => {
            let object = response(scope);
            set(scope, object, "ok", v8::Boolean::new(scope, true).into());
            object.into()
        }
        Err(error) => sftp_error_response(scope, state, id, error),
    }
}

#[derive(Default)]
struct ConnectRawFields<'s> {
    host: Option<v8::Local<'s, v8::Value>>,
    port: Option<v8::Local<'s, v8::Value>>,
    username: Option<v8::Local<'s, v8::Value>>,
    password: Option<v8::Local<'s, v8::Value>>,
    private_key: Option<v8::Local<'s, v8::Value>>,
    agent: Option<v8::Local<'s, v8::Value>>,
    agent_socket: Option<v8::Local<'s, v8::Value>>,
    passphrase: Option<v8::Local<'s, v8::Value>>,
    host_key: Option<v8::Local<'s, v8::Value>>,
    known_hosts: Option<v8::Local<'s, v8::Value>>,
    connect_timeout_ms: Option<v8::Local<'s, v8::Value>>,
    exec_timeout_ms: Option<v8::Local<'s, v8::Value>>,
    sftp_timeout_ms: Option<v8::Local<'s, v8::Value>>,
}

fn parse_connect_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    options: v8::Local<'s, v8::Value>,
) -> Result<ConnectOptions, BindingError> {
    let mut fields = ConnectRawFields::default();
    parse_plain_object(scope, options, |_scope, key, val| {
        match key {
            "host" => fields.host = Some(val),
            "port" => fields.port = Some(val),
            "username" => fields.username = Some(val),
            "password" => fields.password = Some(val),
            "privateKey" => fields.private_key = Some(val),
            "agent" => fields.agent = Some(val),
            "agentSocket" => fields.agent_socket = Some(val),
            "passphrase" => fields.passphrase = Some(val),
            "hostKey" => fields.host_key = Some(val),
            "knownHosts" => fields.known_hosts = Some(val),
            "connectTimeoutMs" => fields.connect_timeout_ms = Some(val),
            "execTimeoutMs" => fields.exec_timeout_ms = Some(val),
            "sftpTimeoutMs" => fields.sftp_timeout_ms = Some(val),
            _ => return Err(type_error()),
        }
        Ok(())
    })?;

    let host = required_string(scope, fields.host.ok_or_else(type_error)?, MAX_HOST_BYTES)?;
    validate_host(&host)?;
    let port = match fields.port {
        Some(v) => optional_integer_in_range(v, 1, 65_535)?,
        None => None,
    }
    .unwrap_or(22) as u16;
    let username = required_string(
        scope,
        fields.username.ok_or_else(type_error)?,
        MAX_USERNAME_BYTES,
    )?;
    validate_username(&username)?;

    let password = match fields.password {
        Some(v) => optional_secret_string(scope, v, MAX_PASSWORD_BYTES)?,
        None => None,
    };
    let private_key = match fields.private_key {
        Some(v) => optional_secret_bytes(scope, v, MAX_PRIVATE_KEY_BYTES)?,
        None => None,
    };
    let agent = match fields.agent {
        Some(v) => optional_bool(v)?,
        None => None,
    };
    let agent_socket = match fields.agent_socket {
        Some(v) => optional_string(scope, v, MAX_AGENT_SOCKET_BYTES)?,
        None => None,
    };
    let passphrase = match fields.passphrase {
        Some(v) => optional_secret_string(scope, v, MAX_PASSPHRASE_BYTES)?,
        None => None,
    };
    if agent == Some(false) && agent_socket.is_some() {
        return Err(SshError::AuthMethod.into());
    }
    let auth = AuthConfig::from_parts_with_agent_socket(
        password,
        private_key,
        agent.unwrap_or(false),
        agent_socket,
        passphrase,
    )?;

    let host_key = match fields.host_key {
        Some(v) => optional_bytes(scope, v, MAX_HOST_KEY_BYTES)?,
        None => None,
    };
    let known_hosts = match fields.known_hosts {
        Some(v) => optional_string(scope, v, MAX_KNOWN_HOSTS_BYTES)?,
        None => None,
    };
    let trust = HostTrust::from_parts(host_key.as_deref(), known_hosts.as_deref())?;

    let connect_timeout = Duration::from_millis(
        match fields.connect_timeout_ms {
            Some(v) => optional_integer_in_range(v, 1, MAX_CONNECT_TIMEOUT_MS)?,
            None => None,
        }
        .unwrap_or(DEFAULT_CONNECT_TIMEOUT_MS),
    );
    let exec_timeout = Duration::from_millis(
        match fields.exec_timeout_ms {
            Some(v) => optional_integer_in_range(v, 1, MAX_EXEC_TIMEOUT_MS)?,
            None => None,
        }
        .unwrap_or(DEFAULT_EXEC_TIMEOUT_MS),
    );
    let sftp_timeout = Duration::from_millis(
        match fields.sftp_timeout_ms {
            Some(v) => optional_integer_in_range(v, 1, MAX_SFTP_TIMEOUT_MS)?,
            None => None,
        }
        .unwrap_or(DEFAULT_SFTP_TIMEOUT_MS),
    );

    Ok(ConnectOptions::new(host, port, username, auth, trust)
        .with_connect_timeout(connect_timeout)
        .with_exec_timeout(exec_timeout)
        .with_sftp_timeout(sftp_timeout))
}

// ---------------------------------------------------------------------------
// Ops
// ---------------------------------------------------------------------------

#[op2]
fn op_vael_ssh_connect<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let options = match parse_connect_options(scope, options) {
        Ok(options) => options,
        Err(error) => return failure(scope, error),
    };

    let Some(state) = op_state.try_borrow_mut::<SshState>() else {
        return failure(scope, internal_error());
    };
    let id = match state.connect(options) {
        Ok(id) => id,
        Err(error) => return failure(scope, error.into()),
    };

    let object = response(scope);
    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
    set(
        scope,
        object,
        "id",
        v8::Number::new(scope, f64::from(id)).into(),
    );
    object.into()
}

#[op2]
fn op_vael_ssh_exec<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] id: u32,
    command: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let command = match read_command(scope, command) {
        Ok(command) => command,
        Err(error) => return failure(scope, error),
    };

    let Some(state) = op_state.try_borrow_mut::<SshState>() else {
        return failure_closed(scope, internal_error());
    };

    match state.exec(id, &command) {
        Ok(output) => {
            let object = response(scope);
            let Some(stdout) = bytes_to_v8(scope, output.stdout) else {
                state.close(id);
                return failure_closed(scope, limit_error());
            };
            set(scope, object, "ok", v8::Boolean::new(scope, true).into());
            set(scope, object, "stdout", stdout.into());
            set(
                scope,
                object,
                "status",
                v8::Number::new(scope, f64::from(output.status)).into(),
            );
            object.into()
        }
        Err(error) => sftp_error_response(scope, state, id, error),
    }
}

fn read_command(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Vec<u8>, BindingError> {
    if let Ok(string) = v8::Local::<v8::String>::try_from(value) {
        return Ok(copy_string(scope, string, MAX_COMMAND_BYTES)?.into_bytes());
    }
    optional_bytes(scope, value, MAX_COMMAND_BYTES)?.ok_or_else(type_error)
}

#[op2]
fn op_vael_ssh_close<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] id: u32,
) -> v8::Local<'s, v8::Value> {
    let Some(state) = op_state.try_borrow_mut::<SshState>() else {
        return failure(scope, internal_error());
    };
    let removed = state.close(id);
    let object = response(scope);
    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
    set(
        scope,
        object,
        "value",
        v8::Boolean::new(scope, removed).into(),
    );
    object.into()
}

#[op2]
fn op_vael_ssh_sftp_stat<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] id: u32,
    remote_path: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let remote_str = match require_string_value(remote_path) {
        Ok(s) => s,
        Err(error) => return failure(scope, error),
    };
    let Some(state) = op_state.try_borrow_mut::<SshState>() else {
        return failure_closed(scope, internal_error());
    };
    if !state.is_open(id) {
        return failure_closed(scope, SshError::Closed.into());
    }
    let remote_path = match copy_remote_path(scope, remote_str) {
        Ok(path) => path,
        Err(error) => return failure(scope, error),
    };
    match state.sftp_stat(id, &remote_path) {
        Ok(stat) => match stat_to_v8(scope, &stat) {
            Ok(value) => ok_value(scope, value),
            Err(error) => failure(scope, error),
        },
        Err(error) => sftp_error_response(scope, state, id, error),
    }
}

#[op2]
fn op_vael_ssh_sftp_read_dir<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] id: u32,
    remote_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let parsed: Result<(v8::Local<'s, v8::String>, Option<usize>), BindingError> = (|| {
        let remote_str = require_string_value(remote_path)?;
        let mut max_entries_val = None;
        parse_optional_options(scope, options, |_scope, key, val| match key {
            "maxEntries" => {
                max_entries_val = Some(val);
                Ok(())
            }
            _ => Err(type_error()),
        })?;
        let max_entries = match max_entries_val {
            Some(v) => {
                optional_integer_in_range(v, 1, MAX_SFTP_DIR_ENTRIES as u64)?.map(|n| n as usize)
            }
            None => None,
        };
        Ok((remote_str, max_entries))
    })();

    let (remote_str, max_entries) = match parsed {
        Ok(pair) => pair,
        Err(error) => return failure(scope, error),
    };
    let Some(state) = op_state.try_borrow_mut::<SshState>() else {
        return failure_closed(scope, internal_error());
    };
    if !state.is_open(id) {
        return failure_closed(scope, SshError::Closed.into());
    }
    let remote_path = match copy_remote_path(scope, remote_str) {
        Ok(path) => path,
        Err(error) => return failure(scope, error),
    };
    match state.sftp_read_dir(id, &remote_path, max_entries) {
        Ok(entries) => match dir_entries_to_v8(scope, &entries) {
            Ok(value) => ok_value(scope, value),
            Err(error) => failure(scope, error),
        },
        Err(error) => sftp_error_response(scope, state, id, error),
    }
}

#[op2]
fn op_vael_ssh_sftp_mkdir<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] id: u32,
    remote_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let parsed: Result<(v8::Local<'s, v8::String>, Option<u32>), BindingError> = (|| {
        let remote_str = require_string_value(remote_path)?;
        let mut mode_val = None;
        parse_optional_options(scope, options, |_scope, key, val| match key {
            "mode" => {
                mode_val = Some(val);
                Ok(())
            }
            _ => Err(type_error()),
        })?;
        let mode = match mode_val {
            Some(v) => optional_integer_in_range(v, 0, 0o7777)?.map(|n| n as u32),
            None => None,
        };
        Ok((remote_str, mode))
    })();

    let (remote_str, mode) = match parsed {
        Ok(pair) => pair,
        Err(error) => return failure(scope, error),
    };
    let Some(state) = op_state.try_borrow_mut::<SshState>() else {
        return failure_closed(scope, internal_error());
    };
    if !state.is_open(id) {
        return failure_closed(scope, SshError::Closed.into());
    }
    let remote_path = match copy_remote_path(scope, remote_str) {
        Ok(path) => path,
        Err(error) => return failure(scope, error),
    };
    let res = state.sftp_mkdir(id, &remote_path, mode);
    sftp_unit_response(scope, state, id, res)
}

#[op2]
fn op_vael_ssh_sftp_remove<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] id: u32,
    remote_path: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let remote_str = match require_string_value(remote_path) {
        Ok(s) => s,
        Err(error) => return failure(scope, error),
    };
    let Some(state) = op_state.try_borrow_mut::<SshState>() else {
        return failure_closed(scope, internal_error());
    };
    if !state.is_open(id) {
        return failure_closed(scope, SshError::Closed.into());
    }
    let remote_path = match copy_remote_path(scope, remote_str) {
        Ok(path) => path,
        Err(error) => return failure(scope, error),
    };
    let res = state.sftp_remove(id, &remote_path);
    sftp_unit_response(scope, state, id, res)
}

#[op2]
fn op_vael_ssh_sftp_rmdir<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] id: u32,
    remote_path: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let remote_str = match require_string_value(remote_path) {
        Ok(s) => s,
        Err(error) => return failure(scope, error),
    };
    let Some(state) = op_state.try_borrow_mut::<SshState>() else {
        return failure_closed(scope, internal_error());
    };
    if !state.is_open(id) {
        return failure_closed(scope, SshError::Closed.into());
    }
    let remote_path = match copy_remote_path(scope, remote_str) {
        Ok(path) => path,
        Err(error) => return failure(scope, error),
    };
    let res = state.sftp_rmdir(id, &remote_path);
    sftp_unit_response(scope, state, id, res)
}

#[op2]
fn op_vael_ssh_sftp_upload<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] id: u32,
    local_path: v8::Local<'s, v8::Value>,
    remote_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let parsed: Result<
        (
            v8::Local<'s, v8::String>,
            v8::Local<'s, v8::String>,
            SftpTransferOptions,
        ),
        BindingError,
    > = (|| {
        let local_str = require_string_value(local_path)?;
        let remote_str = require_string_value(remote_path)?;
        let mut max_bytes_val = None;
        let mut overwrite_val = None;
        let mut mode_val = None;
        let mut follow_symlinks_val = None;
        parse_optional_options(scope, options, |_scope, key, val| {
            match key {
                "maxBytes" => max_bytes_val = Some(val),
                "overwrite" => overwrite_val = Some(val),
                "mode" => mode_val = Some(val),
                "followSymlinks" => follow_symlinks_val = Some(val),
                _ => return Err(type_error()),
            }
            Ok(())
        })?;
        let opts = SftpTransferOptions {
            max_bytes: match max_bytes_val {
                Some(v) => optional_integer_in_range(v, 1, HARD_MAX_SFTP_BYTES)?,
                None => None,
            }
            .unwrap_or(DEFAULT_SFTP_MAX_BYTES),
            overwrite: match overwrite_val {
                Some(v) => optional_bool(v)?,
                None => None,
            }
            .unwrap_or(true),
            mode: match mode_val {
                Some(v) => optional_integer_in_range(v, 0, 0o7777)?.map(|n| n as u32),
                None => None,
            },
            follow_symlinks: match follow_symlinks_val {
                Some(v) => optional_bool(v)?,
                None => None,
            }
            .unwrap_or(false),
        };
        Ok((local_str, remote_str, opts))
    })();

    let (local_str, remote_str, opts) = match parsed {
        Ok(tuple) => tuple,
        Err(error) => return failure(scope, error),
    };
    let Some(state) = op_state.try_borrow_mut::<SshState>() else {
        return failure_closed(scope, internal_error());
    };
    if !state.is_open(id) {
        return failure_closed(scope, SshError::Closed.into());
    }
    let local_path = match copy_local_path(scope, local_str) {
        Ok(path) => path,
        Err(error) => return failure(scope, error),
    };
    let remote_path = match copy_remote_path(scope, remote_str) {
        Ok(path) => path,
        Err(error) => return failure(scope, error),
    };
    match state.sftp_upload(id, Path::new(&local_path), &remote_path, &opts) {
        Ok(result) => match transfer_result_to_v8(scope, result) {
            Ok(value) => ok_value(scope, value),
            Err(error) => failure(scope, error),
        },
        Err(error) => sftp_error_response(scope, state, id, error),
    }
}

#[op2]
fn op_vael_ssh_sftp_download<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] id: u32,
    remote_path: v8::Local<'s, v8::Value>,
    local_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let parsed: Result<
        (
            v8::Local<'s, v8::String>,
            v8::Local<'s, v8::String>,
            SftpTransferOptions,
        ),
        BindingError,
    > = (|| {
        let remote_str = require_string_value(remote_path)?;
        let local_str = require_string_value(local_path)?;
        let mut max_bytes_val = None;
        let mut overwrite_val = None;
        parse_optional_options(scope, options, |_scope, key, val| {
            match key {
                "maxBytes" => max_bytes_val = Some(val),
                "overwrite" => overwrite_val = Some(val),
                _ => return Err(type_error()),
            }
            Ok(())
        })?;
        let opts = SftpTransferOptions {
            max_bytes: match max_bytes_val {
                Some(v) => optional_integer_in_range(v, 1, HARD_MAX_SFTP_BYTES)?,
                None => None,
            }
            .unwrap_or(DEFAULT_SFTP_MAX_BYTES),
            overwrite: match overwrite_val {
                Some(v) => optional_bool(v)?,
                None => None,
            }
            .unwrap_or(true),
            mode: None,
            follow_symlinks: false,
        };
        Ok((remote_str, local_str, opts))
    })();

    let (remote_str, local_str, opts) = match parsed {
        Ok(tuple) => tuple,
        Err(error) => return failure(scope, error),
    };
    let Some(state) = op_state.try_borrow_mut::<SshState>() else {
        return failure_closed(scope, internal_error());
    };
    if !state.is_open(id) {
        return failure_closed(scope, SshError::Closed.into());
    }
    let remote_path = match copy_remote_path(scope, remote_str) {
        Ok(path) => path,
        Err(error) => return failure(scope, error),
    };
    let local_path = match copy_local_path(scope, local_str) {
        Ok(path) => path,
        Err(error) => return failure(scope, error),
    };
    match state.sftp_download(id, &remote_path, Path::new(&local_path), &opts) {
        Ok(result) => match transfer_result_to_v8(scope, result) {
            Ok(value) => ok_value(scope, value),
            Err(error) => failure(scope, error),
        },
        Err(error) => sftp_error_response(scope, state, id, error),
    }
}

deno_core::extension!(
    vaeljs_ssh,
    ops = [
        op_vael_ssh_connect,
        op_vael_ssh_exec,
        op_vael_ssh_close,
        op_vael_ssh_sftp_stat,
        op_vael_ssh_sftp_read_dir,
        op_vael_ssh_sftp_mkdir,
        op_vael_ssh_sftp_remove,
        op_vael_ssh_sftp_rmdir,
        op_vael_ssh_sftp_upload,
        op_vael_ssh_sftp_download,
    ],
    state = |state| state.put(SshState::default()),
    docs =
        "Synchronous SSH command execution and SFTP behind `Vael.getBuiltInModule(\"vael:ssh\")`."
);
