//! BLAKE3 (hash, keyed MAC, KDF with XOF) and BLAKE2b/BLAKE2s host ops for
//! `vael:crypto`.
//!
//! Pure cryptographic primitives live in [`vaeljs_std::crypto::blake`]. This
//! module enforces V8 buffer safety (rejecting `SharedArrayBuffer`,
//! `ResizableArrayBuffer`, and detached buffers), strict own-property
//! plain-object option validation, and zeroized key copies.

#![forbid(unsafe_code)]

use deno_core::op2;
use deno_core::v8;
use vaeljs_std::crypto::blake::{
    BLAKE2B_MAX_KEY, BLAKE2B_MAX_OUTPUT, BLAKE2S_MAX_KEY, BLAKE2S_MAX_OUTPUT, BLAKE3_KEY_LEN,
    BlakeError, BlakeErrorCode, DEFAULT_BLAKE3_OUTPUT_BYTES, MAX_BLAKE3_OUTPUT_BYTES, blake2b,
    blake2s, blake3_derive_key, blake3_hash, blake3_keyed,
};
use zeroize::Zeroizing;

use crate::crypto_hash::VAEL_CRYPTO_MAX_HASH_INPUT_BYTES;

use crate::crypto::{bytes_to_v8, response, set, set_failure_parts, uint8_view_out_of_bounds};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BlakeBindingErrorCode {
    Key,
    Limit,
    Detached,
    Type,
    Range,
}

impl BlakeBindingErrorCode {
    fn as_str(self) -> Option<&'static str> {
        Some(match self {
            Self::Key => "VAEL_CRYPTO_KEY",
            Self::Limit => "VAEL_CRYPTO_LIMIT",
            Self::Detached => "VAEL_CRYPTO_DETACHED",
            Self::Type | Self::Range => return None,
        })
    }

    fn js_class(self) -> &'static str {
        match self {
            Self::Type => "TypeError",
            Self::Range => "RangeError",
            _ => "Error",
        }
    }
}

#[derive(Debug)]
struct BlakeBindingError {
    code: BlakeBindingErrorCode,
    message: &'static str,
}

impl BlakeBindingError {
    fn type_err(message: &'static str) -> Self {
        Self {
            code: BlakeBindingErrorCode::Type,
            message,
        }
    }

    fn range_err(message: &'static str) -> Self {
        Self {
            code: BlakeBindingErrorCode::Range,
            message,
        }
    }

    fn detached() -> Self {
        Self {
            code: BlakeBindingErrorCode::Detached,
            message: "input is detached or out of bounds",
        }
    }

    fn limit() -> Self {
        Self {
            code: BlakeBindingErrorCode::Limit,
            message: "input exceeds the crypto size limit",
        }
    }
}

impl From<BlakeError> for BlakeBindingError {
    fn from(err: BlakeError) -> Self {
        let code = match err.code() {
            BlakeErrorCode::Key => BlakeBindingErrorCode::Key,
            BlakeErrorCode::Limit => BlakeBindingErrorCode::Limit,
            BlakeErrorCode::Range => BlakeBindingErrorCode::Range,
            _ => BlakeBindingErrorCode::Limit,
        };
        Self {
            code,
            message: err.message(),
        }
    }
}

fn outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<Vec<u8>, BlakeBindingError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(bytes) => match bytes_to_v8(scope, bytes) {
            Some(value) => {
                set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                set(scope, object, "value", value.into());
            }
            None => set_failure_parts(
                scope,
                object,
                "Error",
                Some("VAEL_CRYPTO_LIMIT"),
                "output allocation exceeds the crypto size limit",
            ),
        },
        Err(err) => set_failure_parts(
            scope,
            object,
            err.code.js_class(),
            err.code.as_str(),
            err.message,
        ),
    }
    object.into()
}

fn read_strict_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    limit: usize,
) -> Result<Vec<u8>, BlakeBindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(BlakeBindingError::type_err(type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(BlakeBindingError::detached());
    };
    if buffer.was_detached() || uint8_view_out_of_bounds(view, buffer) {
        return Err(BlakeBindingError::detached());
    }
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Err(BlakeBindingError::type_err(
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    // In-bounds resizable buffers are accepted. `copy_contents` snapshots the
    // view on this single-threaded isolate, matching envelope/hash/cipher.
    let _ = store.is_resizable_by_user_javascript();
    let length = view.byte_length();
    if length > limit {
        return Err(BlakeBindingError::limit());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| BlakeBindingError::limit())?;
    bytes.resize(length, 0);
    if length > 0 && view.copy_contents(&mut bytes) != length {
        return Err(BlakeBindingError::detached());
    }
    Ok(bytes)
}

fn read_string_bytes(
    scope: &v8::PinScope<'_, '_>,
    string: v8::Local<'_, v8::String>,
    limit: usize,
) -> Result<Vec<u8>, BlakeBindingError> {
    let length = string.utf8_length(scope);
    if length > limit {
        return Err(BlakeBindingError::limit());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| BlakeBindingError::limit())?;
    bytes.resize(length, 0);
    let written =
        string.write_utf8_v2(scope, &mut bytes, v8::WriteFlags::kReplaceInvalidUtf8, None);
    bytes.truncate(written);
    Ok(bytes)
}

fn read_input_bytes(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<Vec<u8>, BlakeBindingError> {
    if value.is_string() {
        let string = v8::Local::<v8::String>::try_from(value)
            .map_err(|_| BlakeBindingError::type_err(type_msg))?;
        return read_string_bytes(scope, string, VAEL_CRYPTO_MAX_HASH_INPUT_BYTES);
    }
    read_strict_uint8_array(scope, value, type_msg, VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)
}

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, BlakeBindingError> {
    let object = v8::Object::new(scope);
    object
        .get_prototype(scope)
        .ok_or_else(|| BlakeBindingError::type_err("options must be a plain object"))
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, BlakeBindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(BlakeBindingError::type_err(
            "options must be a plain object",
        ));
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => object
            .get(scope, key.into())
            .map(Some)
            .ok_or_else(|| BlakeBindingError::type_err("options must be a plain object")),
        Some(false) => Ok(None),
        None => Err(BlakeBindingError::type_err(
            "options must be a plain object",
        )),
    }
}

fn own_descriptor_boolean(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, BlakeBindingError> {
    let Some(value) = own_descriptor_field(scope, object, name)? else {
        return Err(BlakeBindingError::type_err(
            "options must be a plain object",
        ));
    };
    if !value.is_boolean() {
        return Err(BlakeBindingError::type_err(
            "options must be a plain object",
        ));
    }
    Ok(value.boolean_value(scope))
}

fn visit_plain_object_own<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BlakeBindingError>,
) -> Result<(), BlakeBindingError> {
    if value.is_undefined() {
        return Ok(());
    }
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(BlakeBindingError::type_err(
            "options must be a plain object",
        ));
    }
    let object = v8::Local::<v8::Object>::try_from(value)
        .map_err(|_| BlakeBindingError::type_err("options must be a plain object"))?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(BlakeBindingError::type_err(
            "options must be a plain object",
        ));
    };
    if !prototype.is_null() && prototype != plain_object_prototype(scope)? {
        return Err(BlakeBindingError::type_err(
            "options must be a plain object",
        ));
    }

    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(BlakeBindingError::type_err(
            "options must be a plain object",
        ));
    };

    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(BlakeBindingError::type_err(
                "options must be a plain object",
            ));
        };
        if name_value.is_symbol() {
            return Err(BlakeBindingError::type_err(
                "options must not contain symbol properties",
            ));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(BlakeBindingError::type_err(
                "options must be a plain object",
            ));
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(BlakeBindingError::type_err(
                "options must be a plain object",
            ));
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(BlakeBindingError::type_err(
                "options must be a plain object",
            ));
        };
        if !own_descriptor_boolean(scope, descriptor, "enumerable")? {
            return Err(BlakeBindingError::type_err(
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, descriptor, "get")?.is_some()
            || own_descriptor_field(scope, descriptor, "set")?.is_some()
        {
            return Err(BlakeBindingError::type_err(
                "options must not contain accessor properties",
            ));
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(BlakeBindingError::type_err(
                "options must be a plain object",
            ));
        };
        let key = key_str.to_rust_string_lossy(scope);
        let Some(field_value) = own_descriptor_field(scope, descriptor, "value")? else {
            return Err(BlakeBindingError::type_err(
                "options must be a plain object",
            ));
        };
        on_field(scope, &key, field_value)?;
    }
    Ok(())
}

fn parse_output_length(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max_output: usize,
) -> Result<usize, BlakeBindingError> {
    if !value.is_number() {
        return Err(BlakeBindingError::type_err(
            "options.outputLength must be a number",
        ));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(BlakeBindingError::type_err(
            "options.outputLength must be a number",
        ));
    };
    if !num.is_finite() || num.trunc() != num || num < 1.0 || num > max_output as f64 {
        return Err(BlakeBindingError::range_err(
            "outputLength is outside its documented range",
        ));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(num as usize)
}

fn parse_blake3_options(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<usize, BlakeBindingError> {
    let mut output_length = DEFAULT_BLAKE3_OUTPUT_BYTES;
    visit_plain_object_own(scope, value, |scope, key, val| match key {
        "outputLength" => {
            if !val.is_undefined() {
                output_length = parse_output_length(scope, val, MAX_BLAKE3_OUTPUT_BYTES)?;
            }
            Ok(())
        }
        _ => Err(BlakeBindingError::type_err("unknown option key")),
    })?;
    Ok(output_length)
}

struct Blake2Options {
    output_length: usize,
    key: Option<Zeroizing<Vec<u8>>>,
}

fn parse_blake2_options(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    default_output: usize,
    max_output: usize,
    max_key: usize,
) -> Result<Blake2Options, BlakeBindingError> {
    let mut output_length = default_output;
    let mut key_bytes: Option<Zeroizing<Vec<u8>>> = None;
    visit_plain_object_own(scope, value, |scope, key, val| match key {
        "outputLength" => {
            if !val.is_undefined() {
                output_length = parse_output_length(scope, val, max_output)?;
            }
            Ok(())
        }
        "key" => {
            if !val.is_undefined() {
                let raw = Zeroizing::new(read_blake_key_bytes(
                    scope,
                    val,
                    "options.key must be a Uint8Array",
                    |len| len <= max_key,
                )?);
                key_bytes = Some(raw);
            }
            Ok(())
        }
        _ => Err(BlakeBindingError::type_err("unknown option key")),
    })?;
    Ok(Blake2Options {
        output_length,
        key: key_bytes,
    })
}

fn read_blake_key_bytes(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    valid_len: impl FnOnce(usize) -> bool,
) -> Result<Vec<u8>, BlakeBindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(BlakeBindingError::type_err(type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(BlakeBindingError::detached());
    };
    if buffer.was_detached() || uint8_view_out_of_bounds(view, buffer) {
        return Err(BlakeBindingError::detached());
    }
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Err(BlakeBindingError::type_err(
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    // In-bounds resizable buffers are accepted. `copy_contents` snapshots the
    // view on this single-threaded isolate, matching envelope/hash/cipher.
    let _ = store.is_resizable_by_user_javascript();
    let length = view.byte_length();
    if !valid_len(length) {
        return Err(BlakeError::new(BlakeErrorCode::Key).into());
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| BlakeBindingError::limit())?;
    bytes.resize(length, 0);
    if length > 0 && view.copy_contents(&mut bytes) != length {
        return Err(BlakeBindingError::detached());
    }
    Ok(bytes)
}

#[op2]
fn op_vael_crypto_blake3<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    data: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let output_length = parse_blake3_options(scope, options)?;
        let input = read_input_bytes(scope, data, "data must be a Uint8Array or string")?;
        Ok(blake3_hash(&input, output_length)?)
    })();
    outcome(scope, result)
}

#[op2]
fn op_vael_crypto_blake3_keyed<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    key: v8::Local<'s, v8::Value>,
    data: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let output_length = parse_blake3_options(scope, options)?;
        let key_bytes = Zeroizing::new(read_blake_key_bytes(
            scope,
            key,
            "key must be a Uint8Array",
            |len| len == BLAKE3_KEY_LEN,
        )?);
        let input = read_input_bytes(scope, data, "data must be a Uint8Array or string")?;
        Ok(blake3_keyed(&key_bytes, &input, output_length)?)
    })();
    outcome(scope, result)
}

#[op2]
fn op_vael_crypto_blake3_derive_key<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    context: v8::Local<'s, v8::Value>,
    key_material: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        if !context.is_string() {
            return Err(BlakeBindingError::type_err("context must be a string"));
        }
        let ctx_v8 = v8::Local::<v8::String>::try_from(context)
            .map_err(|_| BlakeBindingError::type_err("context must be a string"))?;
        let ctx_bytes = Zeroizing::new(read_string_bytes(
            scope,
            ctx_v8,
            VAEL_CRYPTO_MAX_HASH_INPUT_BYTES,
        )?);
        let ctx = std::str::from_utf8(&ctx_bytes)
            .map_err(|_| BlakeBindingError::type_err("context must be valid UTF-8"))?;
        let material = Zeroizing::new(read_input_bytes(
            scope,
            key_material,
            "keyMaterial must be a Uint8Array or string",
        )?);
        let output_length = parse_blake3_options(scope, options)?;
        Ok(blake3_derive_key(ctx, &material, output_length)?)
    })();
    outcome(scope, result)
}

#[op2]
fn op_vael_crypto_blake2b<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    data: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let opts = parse_blake2_options(
            scope,
            options,
            BLAKE2B_MAX_OUTPUT,
            BLAKE2B_MAX_OUTPUT,
            BLAKE2B_MAX_KEY,
        )?;
        let input = read_input_bytes(scope, data, "data must be a Uint8Array or string")?;
        let key_slice = opts.key.as_deref().map(Vec::as_slice);
        Ok(blake2b(&input, key_slice, opts.output_length)?)
    })();
    outcome(scope, result)
}

#[op2]
fn op_vael_crypto_blake2s<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    data: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let opts = parse_blake2_options(
            scope,
            options,
            BLAKE2S_MAX_OUTPUT,
            BLAKE2S_MAX_OUTPUT,
            BLAKE2S_MAX_KEY,
        )?;
        let input = read_input_bytes(scope, data, "data must be a Uint8Array or string")?;
        let key_slice = opts.key.as_deref().map(Vec::as_slice);
        Ok(blake2s(&input, key_slice, opts.output_length)?)
    })();
    outcome(scope, result)
}

deno_core::extension!(
    vaeljs_crypto_blake,
    ops = [
        op_vael_crypto_blake3,
        op_vael_crypto_blake3_keyed,
        op_vael_crypto_blake3_derive_key,
        op_vael_crypto_blake2b,
        op_vael_crypto_blake2s,
    ],
    docs = "BLAKE2 and BLAKE3 ops behind `Vael.getBuiltInModule(\"vael:crypto\")`."
);
