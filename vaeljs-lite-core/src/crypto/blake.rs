//! Synchronous BLAKE3 and BLAKE2b/BLAKE2s bindings for QuickJS.

use rquickjs::{Ctx, Exception, Result, TypedArray, Value, function::Rest};
use vaeljs_std::crypto::Zeroizing;
use vaeljs_std::crypto::blake::{
    BLAKE2B_MAX_KEY, BLAKE2B_MAX_OUTPUT, BLAKE2S_MAX_KEY, BLAKE2S_MAX_OUTPUT, BLAKE3_KEY_LEN,
    BlakeError, BlakeErrorCode, DEFAULT_BLAKE3_OUTPUT_BYTES, MAX_BLAKE3_OUTPUT_BYTES,
    blake2b as core_blake2b, blake2s as core_blake2s, blake3_derive_key as core_blake3_derive_key,
    blake3_hash as core_blake3_hash, blake3_keyed as core_blake3_keyed,
};
/// Documented `vael:crypto` per-call input limit (16 MiB), matching `hash.rs`.
const VAEL_CRYPTO_MAX_HASH_INPUT_BYTES: usize = 16 * 1024 * 1024;

use super::{
    bytes_to_uint8_array, detached_error, read_integer, read_uint8_bytes, read_utf8_bytes,
    throw_crypto_error,
};
use crate::native::{parse_options, with_uint8_array_bytes_ex};

fn throw_blake_error(ctx: &Ctx<'_>, error: BlakeError) -> rquickjs::Error {
    match error.code().as_str() {
        Some(code) => throw_crypto_error(ctx, code, error.message()),
        None => match error.code() {
            BlakeErrorCode::Range => Exception::throw_range(ctx, error.message()),
            _ => throw_crypto_error(ctx, "VAEL_CRYPTO_INTERNAL", error.message()),
        },
    }
}

fn reject_shared(ctx: &Ctx<'_>) -> rquickjs::Error {
    Exception::throw_type(ctx, "SharedArrayBuffer-backed Uint8Array is not supported")
}

fn read_data_input<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Zeroizing<Vec<u8>>> {
    if value.is_string() {
        read_utf8_bytes(
            ctx,
            value,
            "expected a Uint8Array or a string",
            VAEL_CRYPTO_MAX_HASH_INPUT_BYTES,
            "input exceeds the hash size limit",
        )
    } else if value.is_object() {
        with_uint8_array_bytes_ex(
            ctx,
            value,
            "expected a Uint8Array or a string",
            detached_error,
            |slice, is_shared| {
                if is_shared {
                    return Err(reject_shared(ctx));
                }
                if slice.len() > VAEL_CRYPTO_MAX_HASH_INPUT_BYTES {
                    return Err(throw_crypto_error(
                        ctx,
                        "VAEL_CRYPTO_LIMIT",
                        "input exceeds the hash size limit",
                    ));
                }
                let mut out = Zeroizing::new(Vec::new());
                out.try_reserve_exact(slice.len()).map_err(|_| {
                    throw_crypto_error(
                        ctx,
                        "VAEL_CRYPTO_LIMIT",
                        "input exceeds the hash size limit",
                    )
                })?;
                out.extend_from_slice(slice);
                Ok(out)
            },
        )
    } else {
        read_uint8_bytes(
            ctx,
            value,
            "expected a Uint8Array or a string",
            VAEL_CRYPTO_MAX_HASH_INPUT_BYTES,
            "input exceeds the hash size limit",
            false,
        )
    }
}

fn read_blake3_key<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Zeroizing<Vec<u8>>> {
    with_uint8_array_bytes_ex(
        ctx,
        value,
        "key must be a Uint8Array",
        detached_error,
        |slice, is_shared| {
            if is_shared {
                return Err(reject_shared(ctx));
            }
            if slice.len() != BLAKE3_KEY_LEN {
                return Err(throw_crypto_error(
                    ctx,
                    "VAEL_CRYPTO_KEY",
                    "key must be exactly 32 bytes",
                ));
            }
            let mut out = Zeroizing::new(Vec::new());
            out.try_reserve_exact(slice.len()).map_err(|_| {
                throw_crypto_error(
                    ctx,
                    "VAEL_CRYPTO_LIMIT",
                    "input exceeds the crypto size limit",
                )
            })?;
            out.extend_from_slice(slice);
            Ok(out)
        },
    )
}

fn parse_blake3_options<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<usize> {
    let mut output_len = DEFAULT_BLAKE3_OUTPUT_BYTES;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, val| match key {
            "outputLength" => {
                if !val.is_undefined() {
                    output_len = read_integer(
                        ctx,
                        val,
                        1,
                        MAX_BLAKE3_OUTPUT_BYTES,
                        "options.outputLength must be a number",
                        "output length is outside its documented range",
                    )?;
                }
                Ok(())
            }
            _ => Err(Exception::throw_type(ctx, "unknown option key")),
        },
    )?;
    Ok(output_len)
}

fn parse_blake2_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    default_output: usize,
    max_output: usize,
    max_key: usize,
) -> Result<(usize, Option<Zeroizing<Vec<u8>>>)> {
    let mut output_len = default_output;
    let mut key_bytes: Option<Zeroizing<Vec<u8>>> = None;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |ctx, key, val| match key {
            "outputLength" => {
                if !val.is_undefined() {
                    output_len = read_integer(
                        ctx,
                        val,
                        1,
                        max_output,
                        "options.outputLength must be a number",
                        "output length is outside its documented range",
                    )?;
                }
                Ok(())
            }
            "key" => {
                if !val.is_undefined() {
                    let bytes = with_uint8_array_bytes_ex(
                        ctx,
                        val,
                        "options.key must be a Uint8Array",
                        detached_error,
                        |slice, is_shared| {
                            if is_shared {
                                return Err(reject_shared(ctx));
                            }
                            if slice.len() > max_key {
                                return Err(throw_crypto_error(
                                    ctx,
                                    "VAEL_CRYPTO_KEY",
                                    "invalid key length for BLAKE operation",
                                ));
                            }
                            let mut out = Zeroizing::new(Vec::new());
                            out.try_reserve_exact(slice.len()).map_err(|_| {
                                throw_crypto_error(
                                    ctx,
                                    "VAEL_CRYPTO_LIMIT",
                                    "input exceeds the crypto size limit",
                                )
                            })?;
                            out.extend_from_slice(slice);
                            Ok(out)
                        },
                    )?;
                    key_bytes = Some(bytes);
                }
                Ok(())
            }
            _ => Err(Exception::throw_type(ctx, "unknown option key")),
        },
    )?;
    Ok((output_len, key_bytes))
}

pub(super) fn blake3<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<TypedArray<'js, u8>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "blake3 takes one or two arguments",
        ));
    }
    let output_len = parse_blake3_options(&ctx, args.0.get(1))?;
    let data = read_data_input(&ctx, &args.0[0])?;
    let digest = Zeroizing::new(
        core_blake3_hash(&data, output_len).map_err(|e| throw_blake_error(&ctx, e))?,
    );
    bytes_to_uint8_array(&ctx, &digest)
}

pub(super) fn blake3_keyed<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
) -> Result<TypedArray<'js, u8>> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "blake3Keyed takes two or three arguments",
        ));
    }
    let output_len = parse_blake3_options(&ctx, args.0.get(2))?;
    let key = read_blake3_key(&ctx, &args.0[0])?;
    let data = read_data_input(&ctx, &args.0[1])?;
    let digest = Zeroizing::new(
        core_blake3_keyed(&key, &data, output_len).map_err(|e| throw_blake_error(&ctx, e))?,
    );
    bytes_to_uint8_array(&ctx, &digest)
}

pub(super) fn blake3_derive_key<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
) -> Result<TypedArray<'js, u8>> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "blake3DeriveKey takes two or three arguments",
        ));
    }
    let context_bytes = read_utf8_bytes(
        &ctx,
        &args.0[0],
        "context must be a string",
        VAEL_CRYPTO_MAX_HASH_INPUT_BYTES,
        "context exceeds the hash size limit",
    )?;
    let context = String::from_utf8(context_bytes.to_vec())
        .map_err(|_| Exception::throw_type(&ctx, "context must be valid UTF-8"))?;
    let key_material = read_data_input(&ctx, &args.0[1])?;
    let output_len = parse_blake3_options(&ctx, args.0.get(2))?;
    let digest = Zeroizing::new(
        core_blake3_derive_key(&context, &key_material, output_len)
            .map_err(|e| throw_blake_error(&ctx, e))?,
    );
    bytes_to_uint8_array(&ctx, &digest)
}

pub(super) fn blake2b<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<TypedArray<'js, u8>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "blake2b takes one or two arguments",
        ));
    }
    let (output_len, key) = parse_blake2_options(
        &ctx,
        args.0.get(1),
        BLAKE2B_MAX_OUTPUT,
        BLAKE2B_MAX_OUTPUT,
        BLAKE2B_MAX_KEY,
    )?;
    let data = read_data_input(&ctx, &args.0[0])?;
    let digest = Zeroizing::new(
        core_blake2b(&data, key.as_deref().map(Vec::as_slice), output_len)
            .map_err(|e| throw_blake_error(&ctx, e))?,
    );
    bytes_to_uint8_array(&ctx, &digest)
}

pub(super) fn blake2s<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<TypedArray<'js, u8>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "blake2s takes one or two arguments",
        ));
    }
    let (output_len, key) = parse_blake2_options(
        &ctx,
        args.0.get(1),
        BLAKE2S_MAX_OUTPUT,
        BLAKE2S_MAX_OUTPUT,
        BLAKE2S_MAX_KEY,
    )?;
    let data = read_data_input(&ctx, &args.0[0])?;
    let digest = Zeroizing::new(
        core_blake2s(&data, key.as_deref().map(Vec::as_slice), output_len)
            .map_err(|e| throw_blake_error(&ctx, e))?,
    );
    bytes_to_uint8_array(&ctx, &digest)
}
