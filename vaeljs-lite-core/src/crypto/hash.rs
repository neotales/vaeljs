//! Incremental SHA-2 hash and HMAC bindings for QuickJS.

use std::cell::Cell;

use rquickjs::{
    Class, Constructor, Ctx, Exception, Function, IntoJs, JsLifetime, Object, Result,
    String as JsString, Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::{Rest, This},
    object::Property,
};
use vaeljs_std::crypto::Zeroizing;
use vaeljs_std::crypto::hash::{
    DigestAlgorithm, HashAlgorithm, HashError, HashErrorCode, HmacAlgorithm, MAX_HMAC_KEY_BYTES,
    OutputEncoding, encode_digest,
};

/// Documented `vael:crypto` per-object / per-call input limit (16 MiB).
///
/// This is deliberately distinct from `vaeljs_std::crypto::hash::MAX_HASH_INPUT_BYTES`,
/// which is `usize::MAX / 2` so `node:crypto` streaming hashing is not capped.
const VAEL_CRYPTO_MAX_HASH_INPUT_BYTES: usize = 16 * 1024 * 1024;

use super::{
    CryptoAsyncOutcome, busy_error, bytes_to_uint8_array, catch_to_rejected_promise, define_method,
    detached_error, limit_error, read_ascii_or_utf8_string, read_uint8_bytes, read_utf8_bytes,
    reserve_async_budget, shared_buffer_error, spawn_crypto_async, throw_crypto_error,
};
use crate::native::{freeze_native, js_string_utf16_len, with_uint8_array_bytes_ex};

#[derive(Clone, Copy)]
struct HashHandle {
    id: u32,
    digested: bool,
    closed: bool,
    total: usize,
}

struct HashBrand(Cell<HashHandle>);

impl<'js> Trace<'js> for HashBrand {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

unsafe impl<'js> JsLifetime<'js> for HashBrand {
    type Changed<'to> = HashBrand;
}

impl<'js> JsClass<'js> for HashBrand {
    const NAME: &'static str = "Hash";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

struct HashSlotGuard<'a, 'js> {
    ctx: &'a Ctx<'js>,
    id: Option<u32>,
}

impl Drop for HashSlotGuard<'_, '_> {
    fn drop(&mut self) {
        if let Some(id) = self.id
            && let Some(state) = self.ctx.userdata::<crate::vael::VaelState>()
        {
            state.digest_table.borrow_mut().close(id);
        }
    }
}

fn hash_ctor<'js>(ctx: Ctx<'js>, _args: Rest<Value<'js>>) -> Result<()> {
    Err(Exception::throw_type(
        &ctx,
        "Hash objects cannot be constructed directly; use createHash() or createHmac()",
    ))
}

/// Builds the frozen `Hash.prototype` with a non-constructible `Hash` constructor.
pub(crate) fn build_hash_proto<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let ctor = Function::new(ctx.clone(), hash_ctor)?
        .with_name("Hash")?
        .with_length(0)?;
    freeze_native(ctx, ctor.as_object().ok_or(rquickjs::Error::Unknown)?)?;
    let proto = Object::new(ctx.clone())?;
    proto.prop(
        "constructor",
        Property::from(ctor).writable().configurable(),
    )?;
    freeze_native(ctx, &proto)?;
    Ok(proto)
}

fn throw_hash_error(ctx: &Ctx<'_>, error: HashError) -> rquickjs::Error {
    let code = match error.code() {
        HashErrorCode::Digested | HashErrorCode::Closed => "VAEL_CRYPTO_DIGESTED",
        other => other.as_str(),
    };
    throw_crypto_error(ctx, code, error.message())
}

pub(in crate::crypto) fn parse_hash_algorithm<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    code: &str,
    msg: &str,
) -> Result<HashAlgorithm> {
    parse_algorithm(ctx, value, code, msg, HashAlgorithm::parse)
}

fn parse_algorithm<'js, A>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    code: &str,
    msg: &str,
    parse: impl FnOnce(&str) -> Option<A>,
) -> Result<A> {
    let name = read_ascii_or_utf8_string(ctx, value, "algorithm must be a string", 16, |ctx| {
        throw_crypto_error(ctx, code, msg)
    })?;
    parse(&name).ok_or_else(|| throw_crypto_error(ctx, code, msg))
}

fn parse_hmac_algorithm<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<HmacAlgorithm> {
    // UTF-16 length is a lower bound and does not copy. Reject before
    // `JS_ToCStringLenUTF16` / `to_string()` materializes a huge algorithm name.
    if value.is_string() && js_string_utf16_len(ctx, value).is_some_and(|len| len > 16) {
        return Err(throw_crypto_error(
            ctx,
            "VAEL_CRYPTO_ALGORITHM",
            "unsupported hash algorithm",
        ));
    }
    parse_algorithm(
        ctx,
        value,
        "VAEL_CRYPTO_ALGORITHM",
        "unsupported hash algorithm",
        HmacAlgorithm::parse,
    )
}

fn parse_input_encoding<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<()> {
    let Some(value) = value else {
        return Ok(());
    };
    if value.is_undefined() {
        return Ok(());
    }
    let name = read_ascii_or_utf8_string(ctx, value, "encoding must be a string", 16, |ctx| {
        Exception::throw_type(ctx, "unsupported input encoding")
    })?;
    if name.eq_ignore_ascii_case("utf8") || name.eq_ignore_ascii_case("utf-8") {
        Ok(())
    } else {
        Err(Exception::throw_type(ctx, "unsupported input encoding"))
    }
}

fn parse_output_encoding<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
) -> Result<OutputEncoding> {
    let Some(value) = value else {
        return Ok(OutputEncoding::Binary);
    };
    if value.is_undefined() {
        return Ok(OutputEncoding::Binary);
    }
    let name = read_ascii_or_utf8_string(ctx, value, "encoding must be a string", 16, |ctx| {
        Exception::throw_type(ctx, "unsupported digest encoding")
    })?;
    OutputEncoding::parse(&name)
        .ok_or_else(|| Exception::throw_type(ctx, "unsupported digest encoding"))
}

pub(super) fn create_hash<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "createHash takes exactly one argument",
        ));
    }
    let algorithm = parse_hash_algorithm(
        &ctx,
        &args.0[0],
        "VAEL_CRYPTO_ALGORITHM",
        "unsupported hash algorithm",
    )?;
    let id = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut table = state.digest_table.borrow_mut();
        table
            .create_hash(algorithm)
            .map_err(|e| throw_hash_error(&ctx, e))?
    };
    build_hash_object(&ctx, id)
}

pub(super) fn create_hmac<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "createHmac takes exactly two arguments",
        ));
    }
    let algorithm = parse_hmac_algorithm(&ctx, &args.0[0])?;
    let key_val = &args.0[1];
    let key = if key_val.is_string() {
        read_utf8_bytes(
            &ctx,
            key_val,
            "expected a Uint8Array or a string",
            MAX_HMAC_KEY_BYTES,
            "input exceeds the hash size limit",
        )?
    } else {
        read_uint8_bytes(
            &ctx,
            key_val,
            "expected a Uint8Array or a string",
            MAX_HMAC_KEY_BYTES,
            "input exceeds the hash size limit",
            true,
        )?
    };
    let id = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut table = state.digest_table.borrow_mut();
        table
            .create_hmac(algorithm, &key)
            .map_err(|e| throw_hash_error(&ctx, e))?
    };
    build_hash_object(&ctx, id)
}

fn check_receiver<'js>(ctx: &Ctx<'js>, this: &Value<'js>) -> Result<Class<'js, HashBrand>> {
    this.as_object()
        .and_then(Class::<HashBrand>::from_object)
        .ok_or_else(|| Exception::throw_type(ctx, "invalid Hash receiver"))
}

fn check_active(ctx: &Ctx<'_>, handle: &Cell<HashHandle>) -> Result<u32> {
    let cur = handle.get();
    if cur.closed {
        return Err(throw_crypto_error(
            ctx,
            "VAEL_CRYPTO_CLOSED",
            "the hash object is closed",
        ));
    }
    if cur.digested {
        return Err(throw_crypto_error(
            ctx,
            "VAEL_CRYPTO_DIGESTED",
            "digest has already been called",
        ));
    }
    Ok(cur.id)
}

fn build_hash_object<'js>(ctx: &Ctx<'js>, id: u32) -> Result<Object<'js>> {
    let mut slot_guard = HashSlotGuard { ctx, id: Some(id) };
    let proto = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .hash_proto
            .borrow()
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?
    };
    let cls = Class::instance_proto(
        HashBrand(Cell::new(HashHandle {
            id,
            digested: false,
            closed: false,
            total: 0,
        })),
        proto,
    )?;

    let update_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            let cls = check_receiver(&ctx, &this.0)?;
            let h = &cls.borrow().0;
            if args.0.is_empty() || args.0.len() > 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "update takes one or two arguments",
                ));
            }
            let did = check_active(&ctx, h)?;
            let data = &args.0[0];
            let encoding = args.0.get(1);
            if data.is_string() {
                parse_input_encoding(&ctx, encoding)?;
            } else if encoding.is_some_and(|v| !v.is_undefined()) {
                return Err(Exception::throw_type(
                    &ctx,
                    "encoding must not be supplied for binary input",
                ));
            }
            let remaining = VAEL_CRYPTO_MAX_HASH_INPUT_BYTES.saturating_sub(h.get().total);
            let bytes = if data.is_string() {
                read_utf8_bytes(
                    &ctx,
                    data,
                    "expected a Uint8Array or a string",
                    remaining,
                    "input exceeds the hash size limit",
                )?
            } else {
                read_uint8_bytes(
                    &ctx,
                    data,
                    "expected a Uint8Array or a string",
                    remaining,
                    "input exceeds the hash size limit",
                    true,
                )?
            };
            // Atomic `vael:crypto` 16 MiB cap: reject before feeding the
            // digest table so a rejected update adds no partial prefix.
            let next_total = h.get().total.checked_add(bytes.len());
            if !next_total.is_some_and(|n| n <= VAEL_CRYPTO_MAX_HASH_INPUT_BYTES) {
                return Err(limit_error(&ctx, "input exceeds the hash size limit"));
            }
            {
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let mut table = state.digest_table.borrow_mut();
                table
                    .update(did, &bytes)
                    .map_err(|e| throw_hash_error(&ctx, e))?;
            }
            let mut cur = h.get();
            cur.total = next_total.expect("checked above");
            h.set(cur);
            Ok(this.0)
        },
    )?;

    let digest_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            let cls = check_receiver(&ctx, &this.0)?;
            let h = &cls.borrow().0;
            if args.0.len() > 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "digest takes at most one argument",
                ));
            }
            let did = check_active(&ctx, h)?;
            let encoding = parse_output_encoding(&ctx, args.0.first())?;
            let mut cur = h.get();
            cur.digested = true;
            h.set(cur);

            let bytes = Zeroizing::new({
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let mut table = state.digest_table.borrow_mut();
                table
                    .digest(did, encoding)
                    .map_err(|e| throw_hash_error(&ctx, e))?
            });
            match encoding {
                OutputEncoding::Binary => {
                    let ta = bytes_to_uint8_array(&ctx, &bytes)?;
                    Ok(ta.into_value())
                }
                OutputEncoding::Latin1 => {
                    let text: String = bytes.iter().copied().map(char::from).collect();
                    JsString::from_str(ctx, &text).map(JsString::into_value)
                }
                OutputEncoding::Hex | OutputEncoding::Base64 | OutputEncoding::Base64Url => {
                    let text = std::str::from_utf8(&bytes).map_err(|_| {
                        throw_crypto_error(&ctx, "VAEL_CRYPTO_INTERNAL", "invalid encoded digest")
                    })?;
                    text.into_js(&ctx)
                }
            }
        },
    )?;

    let close_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| -> Result<()> {
            let cls = check_receiver(&ctx, &this.0)?;
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "close takes no arguments"));
            }
            close_hash_handle(&ctx, &cls.borrow().0)
        },
    )?;

    let dispose_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| -> Result<()> {
            let cls = check_receiver(&ctx, &this.0)?;
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "dispose takes no arguments"));
            }
            close_hash_handle(&ctx, &cls.borrow().0)
        },
    )?;

    define_method(&cls, "update", update_fn, 2)?;
    define_method(&cls, "digest", digest_fn, 1)?;
    define_method(&cls, "close", close_fn, 0)?;
    define_method(&cls, "dispose", dispose_fn.clone(), 0)?;
    if let Ok(dispose_sym) = crate::vael::symbol_dispose(ctx) {
        let atom = rquickjs::Atom::from_value(ctx.clone(), &dispose_sym)?;
        cls.prop(atom, Property::from(dispose_fn))?;
    }
    freeze_native(ctx, &cls)?;
    super::register_slot_gc(ctx, super::GcSlotKind::Hash, &cls, id)?;
    slot_guard.id = None;
    Ok((*cls).clone())
}

fn close_hash_handle(ctx: &Ctx<'_>, handle: &Cell<HashHandle>) -> Result<()> {
    let mut cur = handle.get();
    if cur.closed {
        return Ok(());
    }
    cur.closed = true;
    handle.set(cur);
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.digest_table.borrow_mut().close(cur.id);
    drop(state);
    super::unregister_slot_gc(ctx, super::GcSlotKind::Hash, cur.id);
    Ok(())
}

fn measure_hash_input_len<'js>(ctx: &Ctx<'js>, value: &Value<'js>, limit: usize) -> Result<usize> {
    if value.is_string() {
        // UTF-16 length is a lower bound on the UTF-8 size and does not copy
        // the string. Reject before `JS_ToCStringLenUTF16` extracts it.
        let Some(utf16_len) = js_string_utf16_len(ctx, value) else {
            return Err(Exception::throw_type(
                ctx,
                "expected a Uint8Array or a string",
            ));
        };
        if utf16_len > limit {
            return Err(limit_error(ctx, "input exceeds the hash size limit"));
        }
        // Worst-case UTF-8 expansion is 3 bytes per UTF-16 code unit. Charge
        // that, capped at the documented limit, so admission covers the copy.
        Ok(utf16_len.saturating_mul(3).min(limit))
    } else {
        with_uint8_array_bytes_ex(
            ctx,
            value,
            "expected a Uint8Array or a string",
            detached_error,
            |slice, is_shared| {
                if is_shared {
                    return Err(shared_buffer_error(ctx));
                }
                if slice.len() > limit {
                    return Err(limit_error(ctx, "input exceeds the hash size limit"));
                }
                Ok(slice.len())
            },
        )
    }
}

fn read_hash_input_zeroizing<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>> {
    if value.is_string() {
        let Some(utf16_len) = js_string_utf16_len(ctx, value) else {
            return Err(Exception::throw_type(
                ctx,
                "expected a Uint8Array or a string",
            ));
        };
        if utf16_len > limit {
            return Err(limit_error(ctx, "input exceeds the hash size limit"));
        }
        read_utf8_bytes(
            ctx,
            value,
            "expected a Uint8Array or a string",
            limit,
            "input exceeds the hash size limit",
        )
    } else {
        read_uint8_bytes(
            ctx,
            value,
            "expected a Uint8Array or a string",
            limit,
            "input exceeds the hash size limit",
            true,
        )
    }
}

fn encoded_digest_to_js<'js>(
    ctx: &Ctx<'js>,
    encoding: OutputEncoding,
    bytes: &[u8],
) -> Result<Value<'js>> {
    match encoding {
        OutputEncoding::Binary => Ok(bytes_to_uint8_array(ctx, bytes)?.into_value()),
        OutputEncoding::Latin1 => {
            let text: String = bytes.iter().copied().map(char::from).collect();
            JsString::from_str(ctx.clone(), &text).map(JsString::into_value)
        }
        OutputEncoding::Hex | OutputEncoding::Base64 | OutputEncoding::Base64Url => {
            let text = std::str::from_utf8(bytes).map_err(|_| {
                throw_crypto_error(ctx, "VAEL_CRYPTO_INTERNAL", "invalid encoded digest")
            })?;
            text.into_js(ctx)
        }
    }
}

pub(super) fn hash_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        if args.0.len() < 2 || args.0.len() > 3 {
            return Err(Exception::throw_type(
                ctx,
                "hashAsync takes two or three arguments",
            ));
        }
        let encoding = parse_output_encoding(ctx, args.0.get(2))?;
        let algorithm = parse_hash_algorithm(
            ctx,
            &args.0[0],
            "VAEL_CRYPTO_ALGORITHM",
            "unsupported hash algorithm",
        )?;
        let data_len = measure_hash_input_len(ctx, &args.0[1], VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)?;
        let reservation =
            reserve_async_budget(ctx, data_len, "too much asynchronous hash work is pending")?;
        let data = read_hash_input_zeroizing(ctx, &args.0[1], VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)?;
        spawn_crypto_async(
            ctx,
            reservation,
            move || -> std::result::Result<Zeroizing<Vec<u8>>, HashError> {
                let mut state = DigestAlgorithm::Hash(algorithm).start(&[])?;
                state.update(&data)?;
                let digest = Zeroizing::new(state.finalize());
                Ok(Zeroizing::new(encode_digest(&digest, encoding)))
            },
            move |ctx, res| match res {
                Ok(encoded) => Ok(CryptoAsyncOutcome::Resolve(encoded_digest_to_js(
                    ctx, encoding, &encoded,
                )?)),
                Err(err) => {
                    let code = match err.code() {
                        HashErrorCode::Digested | HashErrorCode::Closed => "VAEL_CRYPTO_DIGESTED",
                        other => other.as_str(),
                    };
                    Ok(CryptoAsyncOutcome::RejectCoded {
                        code,
                        message: err.message().to_owned(),
                    })
                }
            },
        )
    })
}

pub(super) fn hmac_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        if args.0.len() < 3 || args.0.len() > 4 {
            return Err(Exception::throw_type(
                ctx,
                "hmacAsync takes three or four arguments", // hmac-verify-anchor
            ));
        }
        let encoding = parse_output_encoding(ctx, args.0.get(3))?;
        let algorithm = parse_hmac_algorithm(ctx, &args.0[0])?;
        let key_len = measure_hash_input_len(ctx, &args.0[1], MAX_HMAC_KEY_BYTES)?;
        let data_len = measure_hash_input_len(ctx, &args.0[2], VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)?;
        let pending_bytes = key_len
            .checked_add(data_len)
            .ok_or_else(|| busy_error(ctx, "too much asynchronous hash work is pending"))?;
        let reservation = reserve_async_budget(
            ctx,
            pending_bytes,
            "too much asynchronous hash work is pending",
        )?;
        let key = read_hash_input_zeroizing(ctx, &args.0[1], MAX_HMAC_KEY_BYTES)?;
        let data = read_hash_input_zeroizing(ctx, &args.0[2], VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)?;
        spawn_crypto_async(
            ctx,
            reservation,
            move || -> std::result::Result<Zeroizing<Vec<u8>>, HashError> {
                let mut state = DigestAlgorithm::Hmac(algorithm).start(&key)?;
                state.update(&data)?;
                let digest = Zeroizing::new(state.finalize());
                Ok(Zeroizing::new(encode_digest(&digest, encoding)))
            },
            move |ctx, res| match res {
                Ok(encoded) => Ok(CryptoAsyncOutcome::Resolve(encoded_digest_to_js(
                    ctx, encoding, &encoded,
                )?)),
                Err(err) => {
                    let code = match err.code() {
                        HashErrorCode::Digested | HashErrorCode::Closed => "VAEL_CRYPTO_DIGESTED",
                        other => other.as_str(),
                    };
                    Ok(CryptoAsyncOutcome::RejectCoded {
                        code,
                        message: err.message().to_owned(),
                    })
                }
            },
        )
    })
}

pub(super) fn hmac_verify<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<bool> {
    if args.0.len() != 4 {
        return Err(Exception::throw_type(
            &ctx,
            "hmacVerify takes exactly four arguments",
        ));
    }
    let algorithm = parse_hmac_algorithm(&ctx, &args.0[0])?;
    if args.0[1].is_string() {
        measure_hash_input_len(&ctx, &args.0[1], MAX_HMAC_KEY_BYTES)?;
    }
    if args.0[2].is_string() {
        measure_hash_input_len(&ctx, &args.0[2], VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)?;
    }
    // Tags are raw bytes. Reject a string before any extraction or decode.
    if args.0[3].is_string() {
        return Err(Exception::throw_type(&ctx, "hmac tag must be a Uint8Array"));
    }
    let key = read_hash_input_zeroizing(&ctx, &args.0[1], MAX_HMAC_KEY_BYTES)?;
    let data = read_hash_input_zeroizing(&ctx, &args.0[2], VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)?;
    let tag = read_hash_input_zeroizing(&ctx, &args.0[3], 128)?;
    let mut state = DigestAlgorithm::Hmac(algorithm)
        .start(&key)
        .map_err(|err| throw_hash_error(&ctx, err))?;
    state
        .update(&data)
        .map_err(|err| throw_hash_error(&ctx, err))?;
    let vaeljs_std::crypto::hash::DigestState::Hmac(mac) = state else {
        return Err(throw_hash_error(
            &ctx,
            HashError::new(HashErrorCode::Internal),
        ));
    };
    Ok(mac.verify(&tag))
}

pub(super) fn hmac_verify_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        if args.0.len() != 4 {
            return Err(Exception::throw_type(
                ctx,
                "hmacVerifyAsync takes exactly four arguments",
            ));
        }
        let algorithm = parse_hmac_algorithm(ctx, &args.0[0])?;
        if args.0[3].is_string() {
            return Err(Exception::throw_type(ctx, "hmac tag must be a Uint8Array"));
        }
        let key_len = measure_hash_input_len(ctx, &args.0[1], MAX_HMAC_KEY_BYTES)?;
        let data_len = measure_hash_input_len(ctx, &args.0[2], VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)?;
        let tag_len = measure_hash_input_len(ctx, &args.0[3], 128)?;
        let pending = key_len
            .checked_add(data_len)
            .and_then(|n| n.checked_add(tag_len))
            .ok_or_else(|| busy_error(ctx, "too much asynchronous hash work is pending"))?;
        let reservation =
            reserve_async_budget(ctx, pending, "too much asynchronous hash work is pending")?;
        let key = read_hash_input_zeroizing(ctx, &args.0[1], MAX_HMAC_KEY_BYTES)?;
        let data = read_hash_input_zeroizing(ctx, &args.0[2], VAEL_CRYPTO_MAX_HASH_INPUT_BYTES)?;
        let tag = read_hash_input_zeroizing(ctx, &args.0[3], 128)?;
        spawn_crypto_async(
            ctx,
            reservation,
            move || -> std::result::Result<bool, HashError> {
                let mut state = DigestAlgorithm::Hmac(algorithm).start(&key)?;
                state.update(&data)?;
                let vaeljs_std::crypto::hash::DigestState::Hmac(mac) = state else {
                    return Err(HashError::new(HashErrorCode::Internal));
                };
                Ok(mac.verify(&tag))
            },
            move |ctx, res| match res {
                Ok(value) => Ok(CryptoAsyncOutcome::Resolve(Value::new_bool(
                    ctx.clone(),
                    value,
                ))),
                Err(err) => Ok(CryptoAsyncOutcome::RejectCoded {
                    code: err.code().as_str(),
                    message: err.message().to_owned(),
                }),
            },
        )
    })
}
