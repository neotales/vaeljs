//! Private native adapters for the shared Web encoding and crypto factories.

use rquickjs::{Ctx, Exception, Function, Object, Result, TypedArray, Value};
use vaeljs_builtins::web_intrinsics::{
    MAX_TEXT_DECODE_BYTES, MAX_TEXT_ENCODE_BYTES, WEB_PLATFORM_JS,
};

use crate::native::{
    BoundedStringError, js_string_to_bounded_utf8, with_uint8_array_bytes_non_shared,
};

#[cfg(any(feature = "node-compat", feature = "vael-crypto"))]
use vaeljs_std::crypto::{
    envelope::random_bytes,
    hash::{
        HashAlgorithm, HmacAlgorithm, HmacHasher, MAX_HASH_INPUT_BYTES, MAX_HMAC_KEY_BYTES,
        OutputEncoding, digest,
    },
};

fn text_encode<'js>(ctx: Ctx<'js>, value: Value<'js>) -> Result<TypedArray<'js, u8>> {
    let text =
        js_string_to_bounded_utf8(&ctx, &value, MAX_TEXT_ENCODE_BYTES).map_err(
            |err| match err {
                BoundedStringError::TooLarge => {
                    Exception::throw_range(&ctx, "UTF-8 output exceeds the byte limit")
                }
                BoundedStringError::NotString => Exception::throw_type(&ctx, "expected a string"),
                BoundedStringError::Engine => {
                    Exception::throw_message(&ctx, "could not read string")
                }
            },
        )?;
    TypedArray::new(ctx, text.into_bytes())
}

fn with_bytes<'js, T>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    limit: usize,
    convert: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<T> {
    with_uint8_array_bytes_non_shared(ctx, value, "expected a Uint8Array", |bytes| {
        if bytes.len() > limit {
            return Err(Exception::throw_range(
                ctx,
                "BufferSource exceeds the byte limit",
            ));
        }
        convert(bytes)
    })
}

fn text_decode<'js>(ctx: Ctx<'js>, value: Value<'js>, fatal: bool) -> Result<Option<String>> {
    with_bytes(&ctx, &value, MAX_TEXT_DECODE_BYTES, |bytes| {
        Ok(if fatal {
            std::str::from_utf8(bytes).ok().map(str::to_owned)
        } else {
            Some(String::from_utf8_lossy(bytes).into_owned())
        })
    })
}

#[cfg(any(feature = "node-compat", feature = "vael-crypto"))]
fn install_crypto_ops<'js>(ctx: &Ctx<'js>, host: &Object<'js>) -> Result<()> {
    host.set("maxHmacKeyBytes", MAX_HMAC_KEY_BYTES)?;
    host.set(
        "randomBytes",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, size: u32| {
            let bytes = random_bytes(size as usize)
                .map_err(|err| Exception::throw_message(&ctx, err.message()))?;
            TypedArray::<u8>::new(ctx, bytes)
        })?,
    )?;
    host.set(
        "digest",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, name: String, data: Value<'js>| {
                let algorithm =
                    HashAlgorithm::parse(&name).ok_or_else(|| unsupported_algorithm(&ctx))?;
                let bytes = with_bytes(&ctx, &data, MAX_HASH_INPUT_BYTES, |data| {
                    digest(algorithm, data, OutputEncoding::Binary)
                        .map_err(|err| Exception::throw_message(&ctx, err.message()))
                })?;
                TypedArray::<u8>::new(ctx, bytes)
            },
        )?,
    )?;
    host.set(
        "hmac",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, name: String, key: Value<'js>, data: Value<'js>| {
                let algorithm =
                    HmacAlgorithm::parse(&name).ok_or_else(|| unsupported_algorithm(&ctx))?;
                let bytes = hmac_state(&ctx, algorithm, &key, &data)?.finalize();
                TypedArray::<u8>::new(ctx, bytes)
            },
        )?,
    )?;
    host.set(
        "verifyHmac",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, name: String, key: Value<'js>, data: Value<'js>, tag: Value<'js>| {
                let algorithm =
                    HmacAlgorithm::parse(&name).ok_or_else(|| unsupported_algorithm(&ctx))?;
                with_bytes(&ctx, &tag, MAX_TEXT_DECODE_BYTES, |tag| {
                    if tag.len() != algorithm.digest_len() {
                        return Ok(false);
                    }
                    Ok(hmac_state(&ctx, algorithm, &key, &data)?.verify(tag))
                })
            },
        )?,
    )?;
    Ok(())
}

#[cfg(any(feature = "node-compat", feature = "vael-crypto"))]
fn unsupported_algorithm(ctx: &Ctx<'_>) -> rquickjs::Error {
    Exception::throw_type(ctx, "unsupported digest algorithm")
}

#[cfg(any(feature = "node-compat", feature = "vael-crypto"))]
fn hmac_state<'js>(
    ctx: &Ctx<'js>,
    algorithm: HmacAlgorithm,
    key: &Value<'js>,
    data: &Value<'js>,
) -> Result<HmacHasher> {
    let mut mac = with_bytes(ctx, key, MAX_HMAC_KEY_BYTES, |key| {
        HmacHasher::new(algorithm, key).map_err(|err| Exception::throw_message(ctx, err.message()))
    })?;
    with_bytes(ctx, data, MAX_HASH_INPUT_BYTES, |data| {
        mac.update(data)
            .map_err(|err| Exception::throw_message(ctx, err.message()))
    })?;
    Ok(mac)
}

/// Install text globals immediately; keep the crypto factory private until
/// the caller supplies the optional extended adapter.
pub(super) fn install<'js>(ctx: &Ctx<'js>, allowed: bool) -> Result<Object<'js>> {
    let host = Object::new(ctx.clone())?;
    host.set("encodeUtf8", Function::new(ctx.clone(), text_encode)?)?;
    host.set("decodeUtf8", Function::new(ctx.clone(), text_decode)?)?;
    host.set("maxTextDecodeBytes", MAX_TEXT_DECODE_BYTES)?;
    let allow_crypto = allowed && cfg!(any(feature = "node-compat", feature = "vael-crypto"));
    #[cfg(any(feature = "node-compat", feature = "vael-crypto"))]
    if allow_crypto {
        install_crypto_ops(ctx, &host)?;
    }
    let install: Function = ctx.eval(WEB_PLATFORM_JS)?;
    install.call((host, allow_crypto))
}

/// Finish native-only bootstrap without any Node adapters.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn install_native(ctx: &Ctx<'_>, allow_crypto: bool) -> Result<()> {
    let platform = install(ctx, allow_crypto)?;
    let create: Function = platform.get("createCrypto")?;
    let _: Value = create.call(())?;
    Ok(())
}
