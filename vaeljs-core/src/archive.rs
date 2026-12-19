//! V8/`deno_core` host ops for `vael:archive`.
//!
//! All hardened TAR/TAR.GZ/TAR.ZST/TAR.XZ/TAR.BZ2/ZIP parsing, writing, path traversal
//! validation, zip-bomb defense, and symlink-safe extraction live in
//! [`vaeljs_std::archive`]. This module parses V8 arguments strictly (rejecting
//! non-plain objects, getters, Proxies, `SharedArrayBuffer`,
//! `ResizableArrayBuffer`, and detached buffers), offloads file I/O in async
//! ops onto `tokio::task::spawn_blocking`, and materializes null-prototype
//! frozen result objects.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use deno_core::FromV8;
use deno_core::OpState;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
use vaeljs_std::archive::{
    ArchiveEntryInfo, ArchiveEntryKind, ArchiveError, ArchiveErrorCode, ArchiveFormat,
    ArchiveLimits, CreateOptions, CreateResult, CreateSource, DEFAULT_MAX_FILE_BYTES,
    DEFAULT_MAX_TOTAL_BYTES, ExtractOptions, ExtractResult, HARD_MAX_ENTRIES, PackEntry,
    UnpackedEntry, create_file, detect_format_from_bytes, detect_format_from_path, extract_file,
    list_file, pack_bytes_with_limits, read_entry_file, unpack_bytes,
};

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;

#[derive(Debug)]
enum ArchiveBindingError {
    Type(&'static str),
    Range(&'static str),
    PermissionDenied { verb: &'static str },
    Archive(ArchiveError),
}

/// Host-file archive backends are not yet permission-mediated: in checked
/// mode they fail closed. Byte-oriented ops over already-read buffers
/// remain available. Missing permission state also fails closed.
fn check_archive_host_file(state: &OpState, verb: &'static str) -> Result<(), ArchiveBindingError> {
    match state.try_borrow::<crate::perm_state::PermissionRuntimeState>() {
        Some(perm) if perm.is_unrestricted_fast_path() => Ok(()),
        _ => Err(ArchiveBindingError::PermissionDenied { verb }),
    }
}

impl From<ArchiveError> for ArchiveBindingError {
    fn from(err: ArchiveError) -> Self {
        Self::Archive(err)
    }
}

fn archive_error_code_str(code: ArchiveErrorCode) -> &'static str {
    match code {
        ArchiveErrorCode::InvalidFormat => "VAEL_ARCHIVE_INVALID_FORMAT",
        ArchiveErrorCode::InvalidArchive => "VAEL_ARCHIVE_INVALID_ARCHIVE",
        ArchiveErrorCode::UnsafePath => "VAEL_ARCHIVE_UNSAFE_PATH",
        ArchiveErrorCode::UnsupportedEntryType => "VAEL_ARCHIVE_UNSUPPORTED_ENTRY_TYPE",
        ArchiveErrorCode::DuplicateEntry => "VAEL_ARCHIVE_DUPLICATE_ENTRY",
        ArchiveErrorCode::LimitExceeded => "VAEL_ARCHIVE_LIMIT_EXCEEDED",
        // Frozen public JS contract maps ZipBombDetected -> "VAEL_ARCHIVE_ZIP_BOMB".
        ArchiveErrorCode::ZipBombDetected => "VAEL_ARCHIVE_ZIP_BOMB",
        ArchiveErrorCode::EntryNotFound => "VAEL_ARCHIVE_ENTRY_NOT_FOUND",
        ArchiveErrorCode::AlreadyExists => "VAEL_ARCHIVE_ALREADY_EXISTS",
        ArchiveErrorCode::Io | _ => "VAEL_ARCHIVE_IO",
    }
}

/// Per-isolate Tokio driver handle captured at isolate creation for fallback
/// when `run_file_async` is polled outside an ambient Tokio runtime.
struct ArchiveState {
    driver: Option<tokio::runtime::Handle>,
}

impl ArchiveState {
    fn capture() -> Self {
        Self {
            driver: tokio::runtime::Handle::try_current().ok(),
        }
    }
}

fn spawn_blocking_work<F, R>(
    state: &Rc<RefCell<OpState>>,
    work: F,
) -> Result<tokio::task::JoinHandle<R>, ArchiveBindingError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        return Ok(tokio::task::spawn_blocking(work));
    }
    let driver = state
        .borrow()
        .try_borrow::<ArchiveState>()
        .and_then(|s| s.driver.clone());
    if let Some(driver) = driver {
        return Ok(driver.spawn_blocking(work));
    }
    Err(ArchiveBindingError::Archive(ArchiveError::Io {
        reason: "async archive operation requires a Tokio runtime".to_owned(),
        source: None,
    }))
}

// ---------------------------------------------------------------------------
// Null-prototype frozen V8 result helpers
// ---------------------------------------------------------------------------

fn response_obj<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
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
) -> Result<(), ArchiveBindingError> {
    if object.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
        return Err(ArchiveBindingError::Archive(ArchiveError::Io {
            reason: "failed to freeze result object".to_owned(),
            source: None,
        }));
    }
    Ok(())
}

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    err: &ArchiveBindingError,
) {
    set_bool(scope, object, "ok", false);
    match err {
        ArchiveBindingError::Type(msg) => {
            set_string(scope, object, "name", "TypeError");
            set_string(scope, object, "message", msg);
        }
        ArchiveBindingError::Range(msg) => {
            set_string(scope, object, "name", "RangeError");
            set_string(scope, object, "message", msg);
        }
        ArchiveBindingError::PermissionDenied { verb } => {
            set_string(scope, object, "name", "Error");
            set_string(scope, object, "code", "VAEL_PERMISSION_DENIED");
            set_string(
                scope,
                object,
                "message",
                &format!("Permission denied: {verb}"),
            );
        }
        ArchiveBindingError::Archive(arch_err) => {
            set_string(scope, object, "name", "ArchiveError");
            set_string(
                scope,
                object,
                "code",
                archive_error_code_str(arch_err.code()),
            );
            set_string(scope, object, "message", &arch_err.to_string());
        }
    }
}

fn outcome_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<v8::Local<'s, v8::Value>, ArchiveBindingError>,
) -> v8::Local<'s, v8::Value> {
    let object = response_obj(scope);
    match result {
        Ok(value) => {
            set_bool(scope, object, "ok", true);
            set(scope, object, "value", value);
        }
        Err(ref err) => set_failure(scope, object, err),
    }
    object.into()
}

fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Result<v8::Local<'s, v8::Value>, ArchiveBindingError> {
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
    array.map(Into::into).ok_or_else(|| {
        ArchiveBindingError::Archive(ArchiveError::Io {
            reason: "failed to allocate Uint8Array".to_owned(),
            source: None,
        })
    })
}

fn unpacked_entries_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    entries: Vec<UnpackedEntry>,
) -> Result<v8::Local<'s, v8::Value>, ArchiveBindingError> {
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        let data = bytes_to_v8(scope, entry.data)?;
        let item = response_obj(scope);
        set_string(scope, item, "path", &entry.path);
        #[allow(clippy::cast_precision_loss)]
        set_number(scope, item, "size", entry.size as f64);
        set_bool(
            scope,
            item,
            "isDir",
            entry.kind == ArchiveEntryKind::Directory,
        );
        match entry.mode {
            Some(mode) => set_number(scope, item, "mode", f64::from(mode)),
            None => set(scope, item, "mode", v8::null(scope).into()),
        }
        match entry.mtime {
            #[allow(clippy::cast_precision_loss)]
            Some(mtime) => set_number(scope, item, "mtime", mtime as f64),
            None => set(scope, item, "mtime", v8::null(scope).into()),
        }
        set(scope, item, "data", data);
        freeze_object(scope, item)?;
        items.push(item.into());
    }
    Ok(v8::Array::new_with_elements(scope, &items).into())
}

fn entry_info_list_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    entries: Vec<ArchiveEntryInfo>,
) -> Result<v8::Local<'s, v8::Value>, ArchiveBindingError> {
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        let item = response_obj(scope);
        set_string(scope, item, "path", &entry.path);
        #[allow(clippy::cast_precision_loss)]
        set_number(scope, item, "size", entry.size as f64);
        match entry.compressed_size {
            #[allow(clippy::cast_precision_loss)]
            Some(cs) => set_number(scope, item, "compressedSize", cs as f64),
            None => set(scope, item, "compressedSize", v8::null(scope).into()),
        }
        set_bool(
            scope,
            item,
            "isDir",
            entry.kind == ArchiveEntryKind::Directory,
        );
        match entry.mode {
            Some(mode) => set_number(scope, item, "mode", f64::from(mode)),
            None => set(scope, item, "mode", v8::null(scope).into()),
        }
        match entry.mtime {
            #[allow(clippy::cast_precision_loss)]
            Some(mtime) => set_number(scope, item, "mtime", mtime as f64),
            None => set(scope, item, "mtime", v8::null(scope).into()),
        }
        freeze_object(scope, item)?;
        items.push(item.into());
    }
    Ok(v8::Array::new_with_elements(scope, &items).into())
}

fn extract_result_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    res: &ExtractResult,
) -> Result<v8::Local<'s, v8::Value>, ArchiveBindingError> {
    let obj = response_obj(scope);
    #[allow(clippy::cast_precision_loss)]
    set_number(scope, obj, "filesExtracted", res.files_extracted as f64);
    #[allow(clippy::cast_precision_loss)]
    set_number(scope, obj, "dirsCreated", res.dirs_created as f64);
    #[allow(clippy::cast_precision_loss)]
    set_number(scope, obj, "totalBytes", res.bytes_written as f64);
    freeze_object(scope, obj)?;
    Ok(obj.into())
}

fn create_result_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    dest_path: &str,
    res: &CreateResult,
) -> Result<v8::Local<'s, v8::Value>, ArchiveBindingError> {
    let obj = response_obj(scope);
    set_string(scope, obj, "path", dest_path);
    #[allow(clippy::cast_precision_loss)]
    set_number(scope, obj, "entriesWritten", res.entries_written as f64);
    #[allow(clippy::cast_precision_loss)]
    set_number(scope, obj, "archiveBytes", res.bytes_written as f64);
    freeze_object(scope, obj)?;
    Ok(obj.into())
}

// ---------------------------------------------------------------------------
// Strict V8 argument & own-property plain-object validation
// ---------------------------------------------------------------------------

fn copy_strict_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<String, ArchiveBindingError> {
    if !value.is_string() {
        return Err(ArchiveBindingError::Type(type_msg));
    }
    let string = v8::Local::<v8::String>::try_from(value)
        .map_err(|_| ArchiveBindingError::Type(type_msg))?;
    let length = string.utf8_length(scope);
    let capacity = length.checked_add(4).ok_or_else(|| {
        ArchiveBindingError::Archive(ArchiveError::LimitExceeded {
            reason: "string length overflow".to_owned(),
        })
    })?;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(capacity).map_err(|_| {
        ArchiveBindingError::Archive(ArchiveError::Io {
            reason: "failed to allocate string buffer".to_owned(),
            source: None,
        })
    })?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    buffer.truncate(written);
    String::from_utf8(buffer)
        .map_err(|_| ArchiveBindingError::Type("string contains an unpaired UTF-16 surrogate"))
}

fn read_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_copy_len: Option<usize>,
    reject_over_cap: bool,
) -> Result<Vec<u8>, ArchiveBindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(ArchiveBindingError::Type(type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(ArchiveBindingError::Type("Uint8Array buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(ArchiveBindingError::Type("Uint8Array buffer is detached"));
    }
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Err(ArchiveBindingError::Type(
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    if store.is_resizable_by_user_javascript() {
        return Err(ArchiveBindingError::Type(
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    let full_length = view.byte_length();
    if reject_over_cap
        && let Some(cap) = max_copy_len
        && full_length > cap
    {
        return Err(ArchiveBindingError::Archive(ArchiveError::LimitExceeded {
            reason: format!("archive input exceeds {cap}-byte limit"),
        }));
    }
    let length = match max_copy_len {
        Some(cap) => full_length.min(cap),
        None => full_length,
    };
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| {
        ArchiveBindingError::Archive(ArchiveError::Io {
            reason: "failed to allocate byte buffer".to_owned(),
            source: None,
        })
    })?;
    bytes.resize(length, 0);
    if length == 0 {
        return Ok(bytes);
    }
    if length == full_length && length <= i32::MAX as usize {
        if view.copy_contents(&mut bytes) != length {
            return Err(ArchiveBindingError::Type(
                "Uint8Array buffer is detached or out of bounds",
            ));
        }
    } else {
        let offset = view.byte_offset();
        let end = offset.checked_add(length).ok_or(ArchiveBindingError::Type(
            "Uint8Array buffer is out of bounds",
        ))?;
        let slice = store.get(offset..end).ok_or(ArchiveBindingError::Type(
            "Uint8Array buffer is out of bounds",
        ))?;
        for (dst, src) in bytes.iter_mut().zip(slice.iter()) {
            *dst = src.get();
        }
    }
    Ok(bytes)
}

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
    type_msg: &'static str,
) -> Result<v8::Local<'s, v8::Value>, ArchiveBindingError> {
    let object = v8::Object::new(scope);
    object
        .get_prototype(scope)
        .ok_or(ArchiveBindingError::Type(type_msg))
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    type_msg: &'static str,
) -> Result<Option<v8::Local<'s, v8::Value>>, ArchiveBindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(ArchiveBindingError::Type(type_msg));
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => object
            .get(scope, key.into())
            .map(Some)
            .ok_or(ArchiveBindingError::Type(type_msg)),
        Some(false) => Ok(None),
        None => Err(ArchiveBindingError::Type(type_msg)),
    }
}

fn own_descriptor_boolean(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
    type_msg: &'static str,
) -> Result<bool, ArchiveBindingError> {
    let Some(value) = own_descriptor_field(scope, object, name, type_msg)? else {
        return Err(ArchiveBindingError::Type(type_msg));
    };
    if !value.is_boolean() {
        return Err(ArchiveBindingError::Type(type_msg));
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
    ) -> Result<(), ArchiveBindingError>,
) -> Result<(), ArchiveBindingError> {
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(ArchiveBindingError::Type(type_msg));
    }
    let object = v8::Local::<v8::Object>::try_from(value)
        .map_err(|_| ArchiveBindingError::Type(type_msg))?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(ArchiveBindingError::Type(type_msg));
    };
    if !prototype.is_null() && prototype != plain_object_prototype(scope, type_msg)? {
        return Err(ArchiveBindingError::Type(type_msg));
    }

    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(ArchiveBindingError::Type(type_msg));
    };

    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(ArchiveBindingError::Type(type_msg));
        };
        if name_value.is_symbol() {
            return Err(ArchiveBindingError::Type(
                "options must not contain symbol properties",
            ));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(ArchiveBindingError::Type(type_msg));
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(ArchiveBindingError::Type(type_msg));
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(ArchiveBindingError::Type(type_msg));
        };
        if !own_descriptor_boolean(scope, descriptor, "enumerable", type_msg)? {
            return Err(ArchiveBindingError::Type(
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, descriptor, "get", type_msg)?.is_some()
            || own_descriptor_field(scope, descriptor, "set", type_msg)?.is_some()
        {
            return Err(ArchiveBindingError::Type(
                "options must not contain accessor properties",
            ));
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(ArchiveBindingError::Type(type_msg));
        };
        let key = key_str.to_rust_string_lossy(scope);
        let Some(field_value) = own_descriptor_field(scope, descriptor, "value", type_msg)? else {
            return Err(ArchiveBindingError::Type(type_msg));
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
) -> Result<(), ArchiveBindingError> {
    if value.is_undefined() {
        return Ok(());
    }
    if !value.is_boolean() {
        return Err(ArchiveBindingError::Type(msg));
    }
    *target = value.boolean_value(scope);
    Ok(())
}

fn read_safe_u64(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    range_msg: &'static str,
) -> Result<u64, ArchiveBindingError> {
    if !value.is_number() {
        return Err(ArchiveBindingError::Type(type_msg));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(ArchiveBindingError::Type(type_msg));
    };
    if !num.is_finite() || num.trunc() != num || num < 0.0 || num > MAX_SAFE_INTEGER_F64 {
        return Err(ArchiveBindingError::Range(range_msg));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(num as u64)
}

fn read_usize(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    range_msg: &'static str,
) -> Result<usize, ArchiveBindingError> {
    let v = read_safe_u64(scope, value, type_msg, range_msg)?;
    usize::try_from(v).map_err(|_| ArchiveBindingError::Range(range_msg))
}

fn read_u32(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    range_msg: &'static str,
) -> Result<u32, ArchiveBindingError> {
    let v = read_safe_u64(scope, value, type_msg, range_msg)?;
    u32::try_from(v).map_err(|_| ArchiveBindingError::Range(range_msg))
}

fn parse_format_opt(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Option<ArchiveFormat>, ArchiveBindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let raw = copy_strict_string(scope, value, "options.format must be a string")?;
    Ok(Some(ArchiveFormat::parse(&raw)?))
}

fn parse_limits(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<(ArchiveLimits, bool), ArchiveBindingError> {
    if value.is_undefined() {
        return Ok((ArchiveLimits::default(), false));
    }
    let mut limits = ArchiveLimits::default();
    let mut dup_explicit = false;
    visit_plain_object_own(
        scope,
        value,
        "options.limits must be a plain object",
        |scope, key, val| match key {
            "maxEntries" => {
                if !val.is_undefined() {
                    limits.max_entries = read_usize(
                        scope,
                        val,
                        "limits.maxEntries must be a number",
                        "limits.maxEntries must be a non-negative safe integer",
                    )?;
                }
                Ok(())
            }
            "maxFileBytes" => {
                if !val.is_undefined() {
                    limits.max_file_bytes = read_safe_u64(
                        scope,
                        val,
                        "limits.maxFileBytes must be a number",
                        "limits.maxFileBytes must be a non-negative safe integer",
                    )?;
                }
                Ok(())
            }
            "maxTotalBytes" => {
                if !val.is_undefined() {
                    limits.max_total_bytes = read_safe_u64(
                        scope,
                        val,
                        "limits.maxTotalBytes must be a number",
                        "limits.maxTotalBytes must be a non-negative safe integer",
                    )?;
                }
                Ok(())
            }
            "maxCompressionRatio" => {
                if !val.is_undefined() {
                    limits.max_compression_ratio = read_u32(
                        scope,
                        val,
                        "limits.maxCompressionRatio must be a number",
                        "limits.maxCompressionRatio must be a non-negative 32-bit integer",
                    )?;
                }
                Ok(())
            }
            "maxPathLen" => {
                if !val.is_undefined() {
                    limits.max_path_len = read_usize(
                        scope,
                        val,
                        "limits.maxPathLen must be a number",
                        "limits.maxPathLen must be a non-negative safe integer",
                    )?;
                }
                Ok(())
            }
            "maxDepth" => {
                if !val.is_undefined() {
                    limits.max_depth = read_usize(
                        scope,
                        val,
                        "limits.maxDepth must be a number",
                        "limits.maxDepth must be a non-negative safe integer",
                    )?;
                }
                Ok(())
            }
            "allowDuplicateEntries" => {
                if !val.is_undefined() {
                    dup_explicit = true;
                }
                opt_bool(
                    scope,
                    val,
                    &mut limits.allow_duplicate_entries,
                    "limits.allowDuplicateEntries must be a boolean",
                )
            }
            _ => Err(ArchiveBindingError::Type("unknown limits option key")),
        },
    )?;
    Ok((limits, dup_explicit))
}

#[derive(Default)]
struct UnpackOpts {
    format: Option<ArchiveFormat>,
    limits: ArchiveLimits,
}

fn parse_unpack_options(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<UnpackOpts, ArchiveBindingError> {
    if value.is_undefined() {
        return Ok(UnpackOpts::default());
    }
    let mut opts = UnpackOpts::default();
    let mut allow_dup_override: Option<bool> = None;
    let mut limits_dup_explicit = false;
    visit_plain_object_own(
        scope,
        value,
        "options must be a plain object",
        |scope, key, val| match key {
            "format" => {
                opts.format = parse_format_opt(scope, val)?;
                Ok(())
            }
            "allowDuplicateEntries" => {
                if !val.is_undefined() {
                    let mut flag = false;
                    opt_bool(
                        scope,
                        val,
                        &mut flag,
                        "options.allowDuplicateEntries must be a boolean",
                    )?;
                    allow_dup_override = Some(flag);
                }
                Ok(())
            }
            "limits" => {
                let (limits, explicit) = parse_limits(scope, val)?;
                limits_dup_explicit = explicit;
                opts.limits = limits;
                Ok(())
            }
            _ => Err(ArchiveBindingError::Type("unknown option key")),
        },
    )?;
    if let Some(flag) = allow_dup_override {
        if limits_dup_explicit && opts.limits.allow_duplicate_entries != flag {
            return Err(ArchiveBindingError::Type(
                "specify allowDuplicateEntries either at the top level or in limits, not both with different values",
            ));
        }
        opts.limits.allow_duplicate_entries = flag;
    }
    Ok(opts)
}

struct PackOpts {
    format: ArchiveFormat,
    level: Option<i32>,
    limits: ArchiveLimits,
}

fn parse_level(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Option<i32>, ArchiveBindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    if !value.is_number() {
        return Err(ArchiveBindingError::Type("options.level must be a number"));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(ArchiveBindingError::Type("options.level must be a number"));
    };
    if !num.is_finite() || num.trunc() != num || num < 0.0 || num > 22.0 {
        return Err(ArchiveBindingError::Range(
            "options.level must be an integer in 0..=22",
        ));
    }
    #[allow(clippy::cast_possible_truncation)]
    Ok(Some(num as i32))
}

fn parse_pack_options(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<PackOpts, ArchiveBindingError> {
    if value.is_undefined() {
        return Err(ArchiveBindingError::Type(
            "options must be a plain object with a format",
        ));
    }
    let mut format: Option<ArchiveFormat> = None;
    let mut level: Option<i32> = None;
    let mut limits = ArchiveLimits::default();
    visit_plain_object_own(
        scope,
        value,
        "options must be a plain object",
        |scope, key, val| match key {
            "format" => {
                format = parse_format_opt(scope, val)?;
                Ok(())
            }
            "level" => {
                level = parse_level(scope, val)?;
                Ok(())
            }
            "limits" => {
                limits = parse_limits(scope, val)?.0;
                Ok(())
            }
            _ => Err(ArchiveBindingError::Type("unknown option key")),
        },
    )?;
    let Some(format) = format else {
        return Err(ArchiveBindingError::Type("options.format is required"));
    };
    Ok(PackOpts {
        format,
        level,
        limits,
    })
}

fn own_array_element<'s>(
    scope: &v8::PinScope<'s, '_>,
    array: v8::Local<'s, v8::Array>,
    index: u32,
    missing_msg: &'static str,
    accessor_msg: &'static str,
) -> Result<v8::Local<'s, v8::Value>, ArchiveBindingError> {
    if array.is_proxy() {
        return Err(ArchiveBindingError::Type(missing_msg));
    }
    let key_str = index.to_string();
    let name: v8::Local<'_, v8::Name> = v8::String::new(scope, &key_str)
        .ok_or(ArchiveBindingError::Type(missing_msg))?
        .into();
    let obj: v8::Local<'_, v8::Object> = array.into();
    let Some(desc_val) = obj.get_own_property_descriptor(scope, name) else {
        return Err(ArchiveBindingError::Type(missing_msg));
    };
    if desc_val.is_undefined() {
        return Err(ArchiveBindingError::Type(missing_msg));
    }
    let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
        return Err(ArchiveBindingError::Type(missing_msg));
    };
    if own_descriptor_field(scope, desc, "get", accessor_msg)?.is_some()
        || own_descriptor_field(scope, desc, "set", accessor_msg)?.is_some()
    {
        return Err(ArchiveBindingError::Type(accessor_msg));
    }
    own_descriptor_field(scope, desc, "value", missing_msg)?
        .ok_or(ArchiveBindingError::Type(missing_msg))
}

fn validate_level_for_format(
    format: ArchiveFormat,
    level: Option<i32>,
) -> Result<(), ArchiveBindingError> {
    let Some(lvl) = level else {
        return Ok(());
    };
    match format {
        ArchiveFormat::Tar | ArchiveFormat::TarGz | ArchiveFormat::TarXz | ArchiveFormat::Zip
            if !(0..=9).contains(&lvl) =>
        {
            Err(ArchiveBindingError::Range(
                "options.level must be an integer in 0..=9",
            ))
        }
        // libbz2 has no level 0: `tar.bz2` levels are exactly 1..=9.
        ArchiveFormat::TarBz2 if !(1..=9).contains(&lvl) => Err(ArchiveBindingError::Range(
            "options.level must be an integer in 1..=9 for tar.bz2",
        )),
        ArchiveFormat::TarZst if !(0..=22).contains(&lvl) => Err(ArchiveBindingError::Range(
            "options.level must be an integer in 0..=22",
        )),
        _ => Ok(()),
    }
}

fn parse_pack_entries(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Vec<PackEntry>, ArchiveBindingError> {
    if value.is_proxy() || !value.is_array() {
        return Err(ArchiveBindingError::Type("entries must be an array"));
    }
    let array = v8::Local::<v8::Array>::try_from(value)
        .map_err(|_| ArchiveBindingError::Type("entries must be an array"))?;
    let len = array.length() as usize;
    if len > HARD_MAX_ENTRIES {
        return Err(ArchiveBindingError::Archive(ArchiveError::LimitExceeded {
            reason: format!("entry count {len} exceeds hard limit of {HARD_MAX_ENTRIES}"),
        }));
    }
    let mut entries = Vec::with_capacity(len);
    let mut total_bytes: u64 = 0;
    for i in 0..array.length() {
        let elem = own_array_element(
            scope,
            array,
            i,
            "each entry must be a plain object",
            "entry element must not use an accessor",
        )?;
        let mut path: Option<String> = None;
        let mut is_dir = false;
        let mut data: Option<Vec<u8>> = None;
        let mut mode: Option<u32> = None;
        let mut mtime: Option<u64> = None;
        let entry_cap =
            DEFAULT_MAX_FILE_BYTES.min(DEFAULT_MAX_TOTAL_BYTES.saturating_sub(total_bytes));

        visit_plain_object_own(
            scope,
            elem,
            "each entry must be a plain object",
            |scope, key, val| match key {
                "path" => {
                    path = Some(copy_strict_string(
                        scope,
                        val,
                        "entry.path must be a string",
                    )?);
                    Ok(())
                }
                "isDir" => opt_bool(scope, val, &mut is_dir, "entry.isDir must be a boolean"),
                "data" => {
                    if val.is_undefined() {
                        return Ok(());
                    }
                    if val.is_string() {
                        let string = v8::Local::<v8::String>::try_from(val).map_err(|_| {
                            ArchiveBindingError::Type("entry.data must be a Uint8Array or string")
                        })?;
                        if (string.utf8_length(scope) as u64) > entry_cap {
                            return Err(ArchiveBindingError::Archive(
                                ArchiveError::LimitExceeded {
                                    reason: format!(
                                        "entry data exceeds limit of {entry_cap} bytes"
                                    ),
                                },
                            ));
                        }
                        let text = copy_strict_string(
                            scope,
                            val,
                            "entry.data must be a Uint8Array or string",
                        )?;
                        data = Some(text.into_bytes());
                    } else {
                        let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(val) else {
                            return Err(ArchiveBindingError::Type(
                                "entry.data must be a Uint8Array or string",
                            ));
                        };
                        if (view.byte_length() as u64) > entry_cap {
                            return Err(ArchiveBindingError::Archive(
                                ArchiveError::LimitExceeded {
                                    reason: format!(
                                        "entry data exceeds limit of {entry_cap} bytes"
                                    ),
                                },
                            ));
                        }
                        let bytes = read_uint8_array(
                            scope,
                            val,
                            "entry.data must be a Uint8Array or string",
                            None,
                            false,
                        )?;
                        data = Some(bytes);
                    }
                    Ok(())
                }
                "mode" => {
                    if !val.is_undefined() {
                        mode = Some(read_u32(
                            scope,
                            val,
                            "entry.mode must be a number",
                            "entry.mode must be a non-negative 32-bit integer",
                        )?);
                    }
                    Ok(())
                }
                "mtime" => {
                    if !val.is_undefined() {
                        mtime = Some(read_safe_u64(
                            scope,
                            val,
                            "entry.mtime must be a number",
                            "entry.mtime must be a non-negative safe integer",
                        )?);
                    }
                    Ok(())
                }
                _ => Err(ArchiveBindingError::Type("unknown entry option key")),
            },
        )?;

        let Some(path) = path else {
            return Err(ArchiveBindingError::Type("entry.path is required"));
        };
        let entry_data = data.unwrap_or_default();
        total_bytes = total_bytes.saturating_add(entry_data.len() as u64);
        entries.push(PackEntry {
            path,
            kind: if is_dir {
                ArchiveEntryKind::Directory
            } else {
                ArchiveEntryKind::File
            },
            data: entry_data,
            mode,
            mtime,
        });
    }
    Ok(entries)
}

fn parse_extract_options(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<ExtractOptions, ArchiveBindingError> {
    if value.is_undefined() {
        return Ok(ExtractOptions::default());
    }
    let mut opts = ExtractOptions::default();
    let mut allow_dup_override: Option<bool> = None;
    let mut limits_dup_explicit = false;
    visit_plain_object_own(
        scope,
        value,
        "options must be a plain object",
        |scope, key, val| match key {
            "format" => {
                opts.format = parse_format_opt(scope, val)?;
                Ok(())
            }
            "overwrite" => opt_bool(
                scope,
                val,
                &mut opts.overwrite,
                "options.overwrite must be a boolean",
            ),
            "stripComponents" => {
                if !val.is_undefined() {
                    opts.strip_components = read_usize(
                        scope,
                        val,
                        "options.stripComponents must be a number",
                        "options.stripComponents must be a non-negative safe integer",
                    )?;
                }
                Ok(())
            }
            "allowDuplicateEntries" => {
                if !val.is_undefined() {
                    let mut flag = false;
                    opt_bool(
                        scope,
                        val,
                        &mut flag,
                        "options.allowDuplicateEntries must be a boolean",
                    )?;
                    allow_dup_override = Some(flag);
                }
                Ok(())
            }
            "limits" => {
                let (limits, explicit) = parse_limits(scope, val)?;
                limits_dup_explicit = explicit;
                opts.limits = limits;
                Ok(())
            }
            _ => Err(ArchiveBindingError::Type("unknown option key")),
        },
    )?;
    if let Some(flag) = allow_dup_override {
        // Reject only when both sites were explicitly supplied with different values.
        if limits_dup_explicit && opts.limits.allow_duplicate_entries != flag {
            return Err(ArchiveBindingError::Type(
                "specify allowDuplicateEntries either at the top level or in limits, not both with different values",
            ));
        }
        opts.limits.allow_duplicate_entries = flag;
    }
    Ok(opts)
}

fn parse_create_sources(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Vec<CreateSource>, ArchiveBindingError> {
    if value.is_proxy() || !value.is_array() {
        return Err(ArchiveBindingError::Type("sources must be an array"));
    }
    let array = v8::Local::<v8::Array>::try_from(value)
        .map_err(|_| ArchiveBindingError::Type("sources must be an array"))?;
    let len = array.length() as usize;
    if len > HARD_MAX_ENTRIES {
        return Err(ArchiveBindingError::Archive(ArchiveError::LimitExceeded {
            reason: format!("source count {len} exceeds hard limit of {HARD_MAX_ENTRIES}"),
        }));
    }
    let mut sources = Vec::with_capacity(len);
    for i in 0..array.length() {
        let elem = own_array_element(
            scope,
            array,
            i,
            "each source must be a string or plain object",
            "source element must not use an accessor",
        )?;
        if elem.is_string() {
            let path =
                copy_strict_string(scope, elem, "each source must be a string or plain object")?;
            sources.push(CreateSource::new(path));
            continue;
        }
        let mut path: Option<String> = None;
        let mut archive_path: Option<String> = None;
        visit_plain_object_own(
            scope,
            elem,
            "each source must be a string or plain object",
            |scope, key, val| match key {
                "path" => {
                    path = Some(copy_strict_string(
                        scope,
                        val,
                        "source.path must be a string",
                    )?);
                    Ok(())
                }
                "archivePath" => {
                    if !val.is_undefined() {
                        archive_path = Some(copy_strict_string(
                            scope,
                            val,
                            "source.archivePath must be a string",
                        )?);
                    }
                    Ok(())
                }
                _ => Err(ArchiveBindingError::Type("unknown source option key")),
            },
        )?;
        let Some(path) = path else {
            return Err(ArchiveBindingError::Type("source.path is required"));
        };
        sources.push(CreateSource {
            source_path: PathBuf::from(path),
            archive_path,
        });
    }
    Ok(sources)
}

fn parse_create_options(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<CreateOptions, ArchiveBindingError> {
    if value.is_undefined() {
        return Ok(CreateOptions::default());
    }
    let mut opts = CreateOptions::default();
    visit_plain_object_own(
        scope,
        value,
        "options must be a plain object",
        |scope, key, val| match key {
            "format" => {
                opts.format = parse_format_opt(scope, val)?;
                Ok(())
            }
            "level" => {
                opts.level = parse_level(scope, val)?;
                Ok(())
            }
            "overwrite" => opt_bool(
                scope,
                val,
                &mut opts.overwrite,
                "options.overwrite must be a boolean",
            ),
            "followSymlinks" => opt_bool(
                scope,
                val,
                &mut opts.follow_symlinks,
                "options.followSymlinks must be a boolean",
            ),
            "limits" => {
                opts.limits = parse_limits(scope, val)?.0;
                Ok(())
            }
            _ => Err(ArchiveBindingError::Type("unknown option key")),
        },
    )?;
    Ok(opts)
}

// ---------------------------------------------------------------------------
// Scoped FromV8 / ToV8 wrappers for async ops
// ---------------------------------------------------------------------------

struct ArchivePathArg(Result<String, ArchiveBindingError>);

impl<'a> FromV8<'a> for ArchivePathArg {
    type Error = JsErrorBox;

    fn from_v8(
        scope: &mut v8::PinScope<'a, '_>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(copy_strict_string(
            scope,
            value,
            "path must be a string",
        )))
    }
}

struct UnpackOptsArg(Result<UnpackOpts, ArchiveBindingError>);

impl<'a> FromV8<'a> for UnpackOptsArg {
    type Error = JsErrorBox;

    fn from_v8(
        scope: &mut v8::PinScope<'a, '_>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_unpack_options(scope, value)))
    }
}

struct ExtractOptsArg(Result<ExtractOptions, ArchiveBindingError>);

impl<'a> FromV8<'a> for ExtractOptsArg {
    type Error = JsErrorBox;

    fn from_v8(
        scope: &mut v8::PinScope<'a, '_>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_extract_options(scope, value)))
    }
}

struct CreateSourcesArg(Result<Vec<CreateSource>, ArchiveBindingError>);

impl<'a> FromV8<'a> for CreateSourcesArg {
    type Error = JsErrorBox;

    fn from_v8(
        scope: &mut v8::PinScope<'a, '_>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_create_sources(scope, value)))
    }
}

struct CreateOptsArg(Result<CreateOptions, ArchiveBindingError>);

impl<'a> FromV8<'a> for CreateOptsArg {
    type Error = JsErrorBox;

    fn from_v8(
        scope: &mut v8::PinScope<'a, '_>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_create_options(scope, value)))
    }
}

enum ArchiveAsyncOutcome {
    List(Result<Vec<ArchiveEntryInfo>, ArchiveBindingError>),
    Bytes(Result<Vec<u8>, ArchiveBindingError>),
    Extract(Result<ExtractResult, ArchiveBindingError>),
    Create(Result<(String, CreateResult), ArchiveBindingError>),
}

impl<'a> ToV8<'a> for ArchiveAsyncOutcome {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let mapped = match self {
            Self::List(res) => res.and_then(|list| entry_info_list_to_v8(scope, list)),
            Self::Bytes(res) => res.and_then(|bytes| bytes_to_v8(scope, bytes)),
            Self::Extract(res) => res.and_then(|r| extract_result_to_v8(scope, &r)),
            Self::Create(res) => res.and_then(|(dest, r)| create_result_to_v8(scope, &dest, &r)),
        };
        Ok(outcome_value(scope, mapped))
    }
}

// ---------------------------------------------------------------------------
// Host ops
// ---------------------------------------------------------------------------

#[op2]
fn op_vael_archive_detect_format<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    input: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let detected = if input.is_string() {
            let path = copy_strict_string(scope, input, "input must be a string or Uint8Array")?;
            check_archive_host_file(state, "fs:read")?;
            detect_format_from_path(std::path::Path::new(&path))
        } else {
            let bytes = read_uint8_array(
                scope,
                input,
                "input must be a string or Uint8Array",
                Some(512),
                false,
            )?;
            detect_format_from_bytes(&bytes)
        };
        match detected {
            Some(fmt) => v8::String::new(scope, fmt.as_str())
                .map(Into::into)
                .ok_or_else(|| {
                    ArchiveBindingError::Archive(ArchiveError::Io {
                        reason: "failed to allocate JS string".to_owned(),
                        source: None,
                    })
                }),
            None => Ok(v8::null(scope).into()),
        }
    })();
    outcome_value(scope, result)
}

#[op2]
fn op_vael_archive_pack_bytes_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    entries: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let entries = parse_pack_entries(scope, entries)?;
        let opts = parse_pack_options(scope, options)?;
        validate_level_for_format(opts.format, opts.level)?;
        let bytes = pack_bytes_with_limits(&entries, opts.format, opts.level, &opts.limits)?;
        bytes_to_v8(scope, bytes)
    })();
    outcome_value(scope, result)
}

#[op2]
fn op_vael_archive_unpack_bytes_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    archive_bytes: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let opts = parse_unpack_options(scope, options)?;
        // Encoded-input ceiling is independent of `maxTotalBytes`. An empty
        // archive must succeed even when the uncompressed cap is zero.
        let bytes = read_uint8_array(
            scope,
            archive_bytes,
            "archiveBytes must be a Uint8Array",
            Some(256 * 1024 * 1024),
            true,
        )?;
        let entries = unpack_bytes(&bytes, opts.format, &opts.limits)?;
        unpacked_entries_to_v8(scope, entries)
    })();
    outcome_value(scope, result)
}

#[op2]
fn op_vael_archive_list_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let path = copy_strict_string(scope, path, "path must be a string")?;
        check_archive_host_file(state, "fs:read")?;
        let opts = parse_unpack_options(scope, options)?;
        let entries = list_file(std::path::Path::new(&path), opts.format, &opts.limits)?;
        entry_info_list_to_v8(scope, entries)
    })();
    outcome_value(scope, result)
}

#[op2]
async fn op_vael_archive_list(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: ArchivePathArg,
    #[scoped] options: UnpackOptsArg,
) -> ArchiveAsyncOutcome {
    {
        let borrowed = state.borrow();
        if let Err(err) = check_archive_host_file(&borrowed, "fs:read") {
            return ArchiveAsyncOutcome::List(Err(err));
        }
    }
    let path = match path.0 {
        Ok(p) => p,
        Err(err) => return ArchiveAsyncOutcome::List(Err(err)),
    };
    let opts = match options.0 {
        Ok(o) => o,
        Err(err) => return ArchiveAsyncOutcome::List(Err(err)),
    };
    let join = match spawn_blocking_work(&state, move || {
        list_file(std::path::Path::new(&path), opts.format, &opts.limits)
    }) {
        Ok(h) => h,
        Err(err) => return ArchiveAsyncOutcome::List(Err(err)),
    };
    match join.await {
        Ok(res) => ArchiveAsyncOutcome::List(res.map_err(ArchiveBindingError::Archive)),
        Err(_) => ArchiveAsyncOutcome::List(Err(ArchiveBindingError::Archive(ArchiveError::Io {
            reason: "archive worker task panicked or was cancelled".to_owned(),
            source: None,
        }))),
    }
}

#[op2]
fn op_vael_archive_read_entry_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    path: v8::Local<'s, v8::Value>,
    entry_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let path = copy_strict_string(scope, path, "path must be a string")?;
        let entry_path = copy_strict_string(scope, entry_path, "entryPath must be a string")?;
        check_archive_host_file(state, "fs:read")?;
        let opts = parse_unpack_options(scope, options)?;
        let bytes = read_entry_file(
            std::path::Path::new(&path),
            &entry_path,
            opts.format,
            &opts.limits,
        )?;
        bytes_to_v8(scope, bytes)
    })();
    outcome_value(scope, result)
}

#[op2]
async fn op_vael_archive_read_entry(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: ArchivePathArg,
    #[scoped] entry_path: ArchivePathArg,
    #[scoped] options: UnpackOptsArg,
) -> ArchiveAsyncOutcome {
    {
        let borrowed = state.borrow();
        if let Err(err) = check_archive_host_file(&borrowed, "fs:read") {
            return ArchiveAsyncOutcome::Bytes(Err(err));
        }
    }
    let path = match path.0 {
        Ok(p) => p,
        Err(err) => return ArchiveAsyncOutcome::Bytes(Err(err)),
    };
    let entry_path = match entry_path.0 {
        Ok(ep) => ep,
        Err(ArchiveBindingError::Type(_)) => {
            return ArchiveAsyncOutcome::Bytes(Err(ArchiveBindingError::Type(
                "entryPath must be a string",
            )));
        }
        Err(err) => return ArchiveAsyncOutcome::Bytes(Err(err)),
    };
    let opts = match options.0 {
        Ok(o) => o,
        Err(err) => return ArchiveAsyncOutcome::Bytes(Err(err)),
    };
    let join = match spawn_blocking_work(&state, move || {
        read_entry_file(
            std::path::Path::new(&path),
            &entry_path,
            opts.format,
            &opts.limits,
        )
    }) {
        Ok(h) => h,
        Err(err) => return ArchiveAsyncOutcome::Bytes(Err(err)),
    };
    match join.await {
        Ok(res) => ArchiveAsyncOutcome::Bytes(res.map_err(ArchiveBindingError::Archive)),
        Err(_) => ArchiveAsyncOutcome::Bytes(Err(ArchiveBindingError::Archive(ArchiveError::Io {
            reason: "archive worker task panicked or was cancelled".to_owned(),
            source: None,
        }))),
    }
}

#[op2]
fn op_vael_archive_extract_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    archive_path: v8::Local<'s, v8::Value>,
    dest_dir: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let archive_path = copy_strict_string(scope, archive_path, "archivePath must be a string")?;
        let dest_dir = copy_strict_string(scope, dest_dir, "destDir must be a string")?;
        check_archive_host_file(state, "fs:write")?;
        let opts = parse_extract_options(scope, options)?;
        let res = extract_file(
            std::path::Path::new(&archive_path),
            std::path::Path::new(&dest_dir),
            &opts,
        )?;
        extract_result_to_v8(scope, &res)
    })();
    outcome_value(scope, result)
}

#[op2]
async fn op_vael_archive_extract(
    state: Rc<RefCell<OpState>>,
    #[scoped] archive_path: ArchivePathArg,
    #[scoped] dest_dir: ArchivePathArg,
    #[scoped] options: ExtractOptsArg,
) -> ArchiveAsyncOutcome {
    {
        let borrowed = state.borrow();
        if let Err(err) = check_archive_host_file(&borrowed, "fs:write") {
            return ArchiveAsyncOutcome::Extract(Err(err));
        }
    }
    let archive_path = match archive_path.0 {
        Ok(p) => p,
        Err(ArchiveBindingError::Type(_)) => {
            return ArchiveAsyncOutcome::Extract(Err(ArchiveBindingError::Type(
                "archivePath must be a string",
            )));
        }
        Err(err) => return ArchiveAsyncOutcome::Extract(Err(err)),
    };
    let dest_dir = match dest_dir.0 {
        Ok(p) => p,
        Err(ArchiveBindingError::Type(_)) => {
            return ArchiveAsyncOutcome::Extract(Err(ArchiveBindingError::Type(
                "destDir must be a string",
            )));
        }
        Err(err) => return ArchiveAsyncOutcome::Extract(Err(err)),
    };
    let opts = match options.0 {
        Ok(o) => o,
        Err(err) => return ArchiveAsyncOutcome::Extract(Err(err)),
    };
    let join = match spawn_blocking_work(&state, move || {
        extract_file(
            std::path::Path::new(&archive_path),
            std::path::Path::new(&dest_dir),
            &opts,
        )
    }) {
        Ok(h) => h,
        Err(err) => return ArchiveAsyncOutcome::Extract(Err(err)),
    };
    match join.await {
        Ok(res) => ArchiveAsyncOutcome::Extract(res.map_err(ArchiveBindingError::Archive)),
        Err(_) => {
            ArchiveAsyncOutcome::Extract(Err(ArchiveBindingError::Archive(ArchiveError::Io {
                reason: "archive worker task panicked or was cancelled".to_owned(),
                source: None,
            })))
        }
    }
}

fn validate_create_opts_for_dest(
    dest_path: &str,
    opts: &CreateOptions,
) -> Result<(), ArchiveBindingError> {
    if let Some(fmt) = opts
        .format
        .or_else(|| detect_format_from_path(std::path::Path::new(dest_path)))
    {
        validate_level_for_format(fmt, opts.level)?;
    }
    Ok(())
}

#[op2]
fn op_vael_archive_create_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    dest_path: v8::Local<'s, v8::Value>,
    sources: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let dest_path = copy_strict_string(scope, dest_path, "destPath must be a string")?;
        let sources = parse_create_sources(scope, sources)?;
        check_archive_host_file(state, "fs:write")?;
        let opts = parse_create_options(scope, options)?;
        validate_create_opts_for_dest(&dest_path, &opts)?;
        let res = create_file(std::path::Path::new(&dest_path), &sources, &opts)?;
        create_result_to_v8(scope, &dest_path, &res)
    })();
    outcome_value(scope, result)
}

#[op2]
async fn op_vael_archive_create(
    state: Rc<RefCell<OpState>>,
    #[scoped] dest_path: ArchivePathArg,
    #[scoped] sources: CreateSourcesArg,
    #[scoped] options: CreateOptsArg,
) -> ArchiveAsyncOutcome {
    {
        let borrowed = state.borrow();
        if let Err(err) = check_archive_host_file(&borrowed, "fs:write") {
            return ArchiveAsyncOutcome::Create(Err(err));
        }
    }
    let dest_path = match dest_path.0 {
        Ok(p) => p,
        Err(ArchiveBindingError::Type(_)) => {
            return ArchiveAsyncOutcome::Create(Err(ArchiveBindingError::Type(
                "destPath must be a string",
            )));
        }
        Err(err) => return ArchiveAsyncOutcome::Create(Err(err)),
    };
    let sources = match sources.0 {
        Ok(s) => s,
        Err(err) => return ArchiveAsyncOutcome::Create(Err(err)),
    };
    let opts = match options.0 {
        Ok(o) => o,
        Err(err) => return ArchiveAsyncOutcome::Create(Err(err)),
    };
    if let Err(err) = validate_create_opts_for_dest(&dest_path, &opts) {
        return ArchiveAsyncOutcome::Create(Err(err));
    }
    let dest_clone = dest_path.clone();
    let join = match spawn_blocking_work(&state, move || {
        create_file(std::path::Path::new(&dest_clone), &sources, &opts)
    }) {
        Ok(h) => h,
        Err(err) => return ArchiveAsyncOutcome::Create(Err(err)),
    };
    match join.await {
        Ok(Ok(res)) => ArchiveAsyncOutcome::Create(Ok((dest_path, res))),
        Ok(Err(err)) => ArchiveAsyncOutcome::Create(Err(ArchiveBindingError::Archive(err))),
        Err(_) => {
            ArchiveAsyncOutcome::Create(Err(ArchiveBindingError::Archive(ArchiveError::Io {
                reason: "archive worker task panicked or was cancelled".to_owned(),
                source: None,
            })))
        }
    }
}

deno_core::extension!(
    vaeljs_archive,
    ops = [
        op_vael_archive_detect_format,
        op_vael_archive_pack_bytes_sync,
        op_vael_archive_unpack_bytes_sync,
        op_vael_archive_list_sync,
        op_vael_archive_list,
        op_vael_archive_read_entry_sync,
        op_vael_archive_read_entry,
        op_vael_archive_extract_sync,
        op_vael_archive_extract,
        op_vael_archive_create_sync,
        op_vael_archive_create,
    ],
    state = |state| {
        state.put(ArchiveState::capture());
    },
    docs = "Hardened archive ops behind `Vael.getBuiltInModule(\"vael:archive\")`."
);
