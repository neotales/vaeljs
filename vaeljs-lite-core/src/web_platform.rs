//! Private native adapters for the shared Web encoding, URL, and crypto factories.

use rquickjs::function::Opt;
use rquickjs::{Ctx, Exception, Function, Object, Result, TypedArray, Value};
use vaeljs_builtins::web_intrinsics::{
    MAX_TEXT_DECODE_BYTES, MAX_TEXT_ENCODE_BYTES, WEB_PLATFORM_JS,
};
use vaeljs_builtins::web_url::{MAX_URL_BYTES, ParsedUrl, UrlComponent, parse_url, update_url};

use crate::native::{
    BoundedStringError, define_own_prop, js_string_to_bounded_utf8, new_null_proto_object,
    throw_coded_type_error, with_uint8_array_bytes_non_shared,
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

fn bounded_url_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    field_name: &str,
    max_bytes: usize,
) -> Result<String> {
    match js_string_to_bounded_utf8(ctx, value, max_bytes) {
        Ok(s) => Ok(s),
        Err(BoundedStringError::NotString) => Err(throw_coded_type_error(
            ctx,
            "ERR_INVALID_URL",
            &format!("{field_name} must be a string"),
        )),
        Err(BoundedStringError::TooLarge) => Err(throw_coded_type_error(
            ctx,
            "ERR_INVALID_URL",
            &format!("URL input exceeds maximum length of {max_bytes} bytes"),
        )),
        Err(BoundedStringError::Engine) => Err(Exception::throw_type(
            ctx,
            &format!("failed to read {field_name} string"),
        )),
    }
}

fn parsed_url_to_js<'js>(ctx: &Ctx<'js>, parsed: ParsedUrl) -> Result<Object<'js>> {
    let obj = new_null_proto_object(ctx)?;
    define_own_prop(ctx, &obj, "href", parsed.href)?;
    define_own_prop(ctx, &obj, "origin", parsed.origin)?;
    define_own_prop(ctx, &obj, "protocol", parsed.protocol)?;
    define_own_prop(ctx, &obj, "username", parsed.username)?;
    define_own_prop(ctx, &obj, "password", parsed.password)?;
    define_own_prop(ctx, &obj, "host", parsed.host)?;
    define_own_prop(ctx, &obj, "hostname", parsed.hostname)?;
    define_own_prop(ctx, &obj, "port", parsed.port)?;
    define_own_prop(ctx, &obj, "pathname", parsed.pathname)?;
    define_own_prop(ctx, &obj, "search", parsed.search)?;
    define_own_prop(ctx, &obj, "hash", parsed.hash)?;
    Ok(obj)
}

fn url_parse<'js>(
    ctx: Ctx<'js>,
    input_val: Value<'js>,
    base_val: Opt<Value<'js>>,
) -> Result<Object<'js>> {
    let input = bounded_url_string(&ctx, &input_val, "input", MAX_URL_BYTES)?;
    let base = match base_val.0 {
        None => None,
        Some(v) if v.is_null() || v.is_undefined() => None,
        Some(v) => Some(bounded_url_string(&ctx, &v, "base", MAX_URL_BYTES)?),
    };
    let parsed = parse_url(&input, base.as_deref())
        .map_err(|err| throw_coded_type_error(&ctx, err.code(), &err.to_string()))?;
    parsed_url_to_js(&ctx, parsed)
}

fn url_update<'js>(
    ctx: Ctx<'js>,
    href_val: Value<'js>,
    component_val: Value<'js>,
    value_val: Value<'js>,
) -> Result<Object<'js>> {
    let href = bounded_url_string(&ctx, &href_val, "href", MAX_URL_BYTES)?;
    let component = bounded_url_string(&ctx, &component_val, "component", 64)?;
    let value = bounded_url_string(&ctx, &value_val, "value", MAX_URL_BYTES)?;
    let comp = UrlComponent::parse(&component)
        .ok_or_else(|| Exception::throw_type(&ctx, "invalid URL component"))?;
    let parsed = update_url(&href, comp, &value)
        .map_err(|err| throw_coded_type_error(&ctx, err.code(), &err.to_string()))?;
    parsed_url_to_js(&ctx, parsed)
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

/// Install text and URL globals immediately; keep the crypto factory private
/// until the caller supplies the optional extended adapter.
pub(super) fn install<'js>(ctx: &Ctx<'js>, allowed: bool) -> Result<Object<'js>> {
    let host = Object::new(ctx.clone())?;
    host.set("encodeUtf8", Function::new(ctx.clone(), text_encode)?)?;
    host.set("decodeUtf8", Function::new(ctx.clone(), text_decode)?)?;
    host.set("maxTextDecodeBytes", MAX_TEXT_DECODE_BYTES)?;
    host.set("urlParse", Function::new(ctx.clone(), url_parse)?)?;
    host.set("urlUpdate", Function::new(ctx.clone(), url_update)?)?;
    let allow_crypto = allowed && cfg!(any(feature = "node-compat", feature = "vael-crypto"));
    #[cfg(any(feature = "node-compat", feature = "vael-crypto"))]
    if allow_crypto {
        install_crypto_ops(ctx, &host)?;
    }
    let install: Function = ctx.eval(WEB_PLATFORM_JS)?;
    install.call((host, allow_crypto))
}

/// Finish native-only bootstrap without any Node adapters.
pub(super) fn install_native(ctx: &Ctx<'_>, allow_crypto: bool) -> Result<()> {
    let platform = install(ctx, allow_crypto)?;
    let create: Function = platform.get("createCrypto")?;
    let _: Value = create.call(())?;
    Ok(())
}
