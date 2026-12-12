//! Private native adapters for the shared Web encoding and crypto factories.

use std::sync::OnceLock;

use deno_core::{JsRuntime, op2, v8};
use deno_error::JsErrorBox;
use vaeljs_builtins::web_intrinsics::{
    MAX_TEXT_DECODE_BYTES, MAX_TEXT_ENCODE_BYTES, WEB_PLATFORM_JS,
};
use vaeljs_std::crypto::Zeroizing;
use vaeljs_std::crypto::envelope::random_bytes;
use vaeljs_std::crypto::hash::{
    HashAlgorithm, HmacAlgorithm, HmacHasher, MAX_HASH_INPUT_BYTES, MAX_HMAC_KEY_BYTES,
    OutputEncoding, digest,
};

use crate::crypto::{checked_view, copy_view};

fn read_bytes(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    limit: usize,
) -> Result<Vec<u8>, JsErrorBox> {
    let view = checked_view(scope, value).map_err(|err| JsErrorBox::type_error(err.message()))?;
    if view.length > limit {
        return Err(JsErrorBox::range_error(
            "BufferSource exceeds the byte limit",
        ));
    }
    if view
        .view
        .buffer(scope)
        .is_some_and(|buffer| buffer.get_backing_store().is_shared())
    {
        return Err(JsErrorBox::type_error(
            "SharedArrayBuffer-backed inputs are not supported",
        ));
    }
    copy_view(&view).map_err(|err| JsErrorBox::type_error(err.message()))
}

#[op2]
#[buffer]
fn op_web_encode_utf8(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::String>,
) -> Result<Vec<u8>, JsErrorBox> {
    if value.utf8_length(scope) > MAX_TEXT_ENCODE_BYTES {
        return Err(JsErrorBox::range_error(
            "UTF-8 output exceeds the byte limit",
        ));
    }
    Ok(value.to_rust_string_lossy(scope).into_bytes())
}

#[op2]
#[string]
fn op_web_decode_utf8(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    fatal: bool,
) -> Result<Option<String>, JsErrorBox> {
    let bytes = read_bytes(scope, value, MAX_TEXT_DECODE_BYTES)?;
    Ok(if fatal {
        String::from_utf8(bytes).ok()
    } else {
        Some(
            String::from_utf8(bytes)
                .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned()),
        )
    })
}

#[op2]
#[buffer]
fn op_web_random_bytes(size: u32) -> Result<Vec<u8>, JsErrorBox> {
    random_bytes(size as usize).map_err(|err| JsErrorBox::generic(err.to_string()))
}

#[op2]
#[buffer]
fn op_web_digest(
    scope: &mut v8::PinScope<'_, '_>,
    #[string] name: &str,
    data: v8::Local<'_, v8::Value>,
) -> Result<Vec<u8>, JsErrorBox> {
    let algorithm = HashAlgorithm::parse(name).ok_or_else(unsupported_algorithm)?;
    let bytes = read_bytes(scope, data, MAX_HASH_INPUT_BYTES)?;
    digest(algorithm, &bytes, OutputEncoding::Binary)
        .map_err(|err| JsErrorBox::generic(err.message()))
}

fn unsupported_algorithm() -> JsErrorBox {
    JsErrorBox::type_error("unsupported digest algorithm")
}

fn hmac_state(
    scope: &mut v8::PinScope<'_, '_>,
    algorithm: HmacAlgorithm,
    key: v8::Local<'_, v8::Value>,
    data: v8::Local<'_, v8::Value>,
) -> Result<HmacHasher, JsErrorBox> {
    let key = Zeroizing::new(read_bytes(scope, key, MAX_HMAC_KEY_BYTES)?);
    let mut mac =
        HmacHasher::new(algorithm, &key).map_err(|err| JsErrorBox::generic(err.message()))?;
    let bytes = read_bytes(scope, data, MAX_HASH_INPUT_BYTES)?;
    mac.update(&bytes)
        .map_err(|err| JsErrorBox::generic(err.message()))?;
    Ok(mac)
}

#[op2]
#[buffer]
fn op_web_hmac(
    scope: &mut v8::PinScope<'_, '_>,
    #[string] name: &str,
    key: v8::Local<'_, v8::Value>,
    data: v8::Local<'_, v8::Value>,
) -> Result<Vec<u8>, JsErrorBox> {
    let algorithm = HmacAlgorithm::parse(name).ok_or_else(unsupported_algorithm)?;
    Ok(hmac_state(scope, algorithm, key, data)?.finalize())
}

#[op2(fast)]
fn op_web_verify_hmac(
    scope: &mut v8::PinScope<'_, '_>,
    #[string] name: &str,
    key: v8::Local<'_, v8::Value>,
    data: v8::Local<'_, v8::Value>,
    tag: v8::Local<'_, v8::Value>,
) -> Result<bool, JsErrorBox> {
    let algorithm = HmacAlgorithm::parse(name).ok_or_else(unsupported_algorithm)?;
    let view = checked_view(scope, tag).map_err(|err| JsErrorBox::type_error(err.message()))?;
    if view.length != algorithm.digest_len() {
        return Ok(false);
    }
    let tag = read_bytes(scope, tag, algorithm.digest_len())?;
    Ok(hmac_state(scope, algorithm, key, data)?.verify(&tag))
}

deno_core::extension!(
    vaeljs_web_platform,
    ops = [
        op_web_encode_utf8,
        op_web_decode_utf8,
        op_web_random_bytes,
        op_web_digest,
        op_web_hmac,
        op_web_verify_hmac,
    ],
);

/// An expression constructing the realm's platform with private Deno ops.
/// Only trusted bootstrap scripts evaluate this while `Deno` is still visible.
pub(super) fn bootstrap(allow_crypto: bool) -> &'static str {
    static ENABLED: OnceLock<String> = OnceLock::new();
    static DENIED: OnceLock<String> = OnceLock::new();
    (if allow_crypto { &ENABLED } else { &DENIED }).get_or_init(|| {
        format!(
            r#"((ops) => ({WEB_PLATFORM_JS})({{
                __proto__: null,
                encodeUtf8: ops.op_web_encode_utf8,
                decodeUtf8: ops.op_web_decode_utf8,
                maxTextDecodeBytes: {MAX_TEXT_DECODE_BYTES},
                randomBytes: ops.op_web_random_bytes,
                digest: ops.op_web_digest,
                hmac: ops.op_web_hmac,
                verifyHmac: ops.op_web_verify_hmac,
                maxHmacKeyBytes: {MAX_HMAC_KEY_BYTES},
            }}, {allow_crypto}))(Deno.core.ops)"#,
        )
    })
}

pub(super) fn install(js: &mut JsRuntime, allow_crypto: bool) -> Result<(), String> {
    static ENABLED: OnceLock<String> = OnceLock::new();
    static DENIED: OnceLock<String> = OnceLock::new();
    let source = (if allow_crypto { &ENABLED } else { &DENIED })
        .get_or_init(|| format!("{}.createCrypto();", bootstrap(allow_crypto)));
    js.execute_script("<vaeljs:web-platform>", source.as_str())
        .map(|_| ())
        .map_err(|err| err.to_string())
}
