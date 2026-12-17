//! Native `vael:crypto` synchronous bindings for QuickJS.
//!
//! All pure cryptographic primitives, bounded stateful `CipherTable` /
//! `DigestTable` handle tables, BLAKE2/BLAKE3, password hashing, and Shamir
//! secret sharing live in [`vaeljs_std::crypto`]. This module exposes the 31
//! exports (22 synchronous and 9 `*Async`) in [`EXPORTS`] on one frozen registry object per context
//! and serves those exact function objects from both
//! `Vael.getBuiltInModule("vael:crypto")` and `import ... from "vael:crypto"`.

mod blake;
mod cipher;
mod hash;
mod password;
mod shamir;

use std::cell::RefCell;
use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rquickjs::{
    Ctx, Exception, Function, Object, Persistent, Promise, Result, TypedArray, Value,
    function::Rest, function::This, module::ModuleDef, object::Property, qjs,
};
use vaeljs_std::crypto::Zeroizing;
use vaeljs_std::crypto::envelope::{
    CryptoLimits, EnvelopeError, EnvelopeErrorCode, KEY_LEN, MAX_ASSOCIATED_DATA_BYTES,
    MAX_ENVELOPE_BYTES, MAX_PLAINTEXT_BYTES, MAX_RANDOM_BYTES, decrypt as core_decrypt,
    encrypt as core_encrypt, generate_envelope_key as core_generate_envelope_key,
    random_bytes as core_random_bytes,
};

use crate::native::{
    freeze_native, js_string_utf16_len, make_coded_error, parse_options, throw_coded_error,
    with_uint8_array_bytes_ex,
};

pub(super) use self::cipher::build_cipher_proto;
pub(super) use self::hash::build_hash_proto;

/// Canonical module specifier for `vael:crypto`.
pub(super) const SPECIFIER: &str = "vael:crypto";

/// All exports exposed by `vael:crypto` in QuickJS (`Vael.engine === "vael-lite"`).
pub(super) const EXPORTS: &[&str] = &[
    "bcryptHash",
    "bcryptHashAsync",
    "bcryptVerify",
    "bcryptVerifyAsync",
    "blake2b",
    "blake2s",
    "blake3",
    "blake3DeriveKey",
    "blake3Keyed",
    "createDecryptor",
    "createEncryptor",
    "createHash",
    "createHmac",
    "decrypt",
    "encrypt",
    "generateEnvelopeKey",
    "hashAsync",
    "hmacAsync",
    "hmacVerify",
    "hmacVerifyAsync",
    "pbkdf2",
    "pbkdf2Async",
    "randomBytes",
    "randomInt",
    "scrypt",
    "scryptAsync",
    "shamirCombine",
    "shamirCombineAsync",
    "shamirSplit",
    "shamirSplitAsync",
    "timingSafeEqual",
];

/// Maximum number of concurrently queued/running async crypto jobs.
pub(crate) const MAX_PENDING_ASYNC_JOBS: usize = 64;
/// Maximum total pending input bytes across async crypto jobs.
///
/// Above the 64 MiB Shamir share-byte cap so a documented maximum split is
/// admissible. See `vaeljs-core`'s matching constant.
pub(crate) const MAX_PENDING_ASYNC_BYTES: usize = 80 * 1024 * 1024;

#[derive(Default)]
struct CryptoBudgetState {
    pending_jobs: usize,
    pending_bytes: usize,
}

/// Shared admission budget across all 7 `*Async` `vael:crypto` helpers.
#[derive(Default)]
pub(crate) struct CryptoAsyncBudget {
    state: Mutex<CryptoBudgetState>,
}

impl CryptoAsyncBudget {
    pub(super) fn reserve(self: &Arc<Self>, bytes: usize) -> Option<CryptoPendingReservation> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.pending_jobs >= MAX_PENDING_ASYNC_JOBS {
            return None;
        }
        let next_bytes = guard.pending_bytes.checked_add(bytes)?;
        if next_bytes > MAX_PENDING_ASYNC_BYTES {
            return None;
        }
        guard.pending_jobs += 1;
        guard.pending_bytes = next_bytes;
        Some(CryptoPendingReservation {
            budget: Arc::clone(self),
            bytes,
        })
    }
}

pub(super) struct CryptoPendingReservation {
    budget: Arc<CryptoAsyncBudget>,
    bytes: usize,
}

impl Drop for CryptoPendingReservation {
    fn drop(&mut self) {
        let mut guard = self.budget.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending_jobs = guard.pending_jobs.saturating_sub(1);
        guard.pending_bytes = guard.pending_bytes.saturating_sub(self.bytes);
    }
}

pub(super) fn busy_error(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    throw_crypto_error(ctx, "VAEL_CRYPTO_BUSY", message)
}

pub(super) fn reserve_async_budget(
    ctx: &Ctx<'_>,
    bytes: usize,
    busy_msg: &str,
) -> Result<CryptoPendingReservation> {
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state
        .crypto_async_budget
        .reserve(bytes)
        .ok_or_else(|| busy_error(ctx, busy_msg))
}

pub(super) fn catch_to_rejected_promise<'js>(
    ctx: &Ctx<'js>,
    f: impl FnOnce(&Ctx<'js>) -> Result<Value<'js>>,
) -> Result<Value<'js>> {
    match f(ctx) {
        Ok(val) => Ok(val),
        Err(rquickjs::Error::Exception) if ctx.has_exception() => {
            let exc = ctx.catch();
            let (promise, _, reject) = Promise::new(ctx)?;
            let _ = reject.call::<_, Value<'js>>((exc,))?;
            Ok(promise.into_value())
        }
        Err(err) => Err(err),
    }
}

pub(super) fn resolved_promise<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Value<'js>> {
    let (promise, resolve, _) = Promise::new(ctx)?;
    let _ = resolve.call::<_, Value<'js>>((value,))?;
    Ok(promise.into_value())
}

pub(super) fn rejected_coded_error<'js>(
    ctx: &Ctx<'js>,
    code: &str,
    message: &str,
) -> Result<Value<'js>> {
    let err = make_coded_error(ctx, None, code, message)?;
    let (promise, _, reject) = Promise::new(ctx)?;
    let _ = reject.call::<_, Value<'js>>((err,))?;
    Ok(promise.into_value())
}

pub(super) enum CryptoAsyncOutcome<'js> {
    Resolve(Value<'js>),
    RejectCoded { code: &'static str, message: String },
    RejectRange(String),
}

fn finish_crypto_inline<'js, T>(
    ctx: &Ctx<'js>,
    reservation: CryptoPendingReservation,
    work: impl FnOnce() -> T,
    to_js: impl FnOnce(&Ctx<'js>, T) -> Result<CryptoAsyncOutcome<'js>>,
) -> Result<Value<'js>> {
    let output = work();
    let outcome = to_js(ctx, output)?;
    drop(reservation);
    match outcome {
        CryptoAsyncOutcome::Resolve(val) => resolved_promise(ctx, val),
        CryptoAsyncOutcome::RejectCoded { code, message } => {
            rejected_coded_error(ctx, code, &message)
        }
        CryptoAsyncOutcome::RejectRange(msg) => {
            let err = Exception::throw_range(ctx, &msg);
            Err(err)
        }
    }
}

pub(super) fn spawn_crypto_async<'js, T: Send + 'static>(
    ctx: &Ctx<'js>,
    reservation: CryptoPendingReservation,
    work: impl FnOnce() -> T + Send + 'static,
    to_js: impl for<'a> FnOnce(&Ctx<'a>, T) -> Result<CryptoAsyncOutcome<'a>> + Send + 'static,
) -> Result<Value<'js>> {
    #[cfg(target_arch = "wasm32")]
    {
        finish_crypto_inline(ctx, reservation, work, |c, out| to_js(c, out))
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if state.in_virtual_fs || !state.reactor.borrow().allow_host_workers() {
            return finish_crypto_inline(ctx, reservation, work, |c, out| to_js(c, out));
        }

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let mut reactor = state.reactor.borrow_mut();
        let completions = reactor.completions_handle();
        let (op_id, promise) = reactor.create_promise(
            ctx,
            false,
            Some(crate::reactor::CancelHandle::Flag(Arc::clone(&cancel))),
        )?;
        let job = Box::new(move || {
            let _reservation = reservation;
            if cancel_worker.load(Ordering::Acquire) {
                return;
            }
            let output = work();
            completions.push_resolve(
                op_id,
                Box::new(move |ctx| {
                    let outcome = to_js(ctx, output);
                    drop(_reservation);
                    match outcome? {
                        CryptoAsyncOutcome::Resolve(val) => {
                            Ok(crate::reactor::JsOutcome::Resolve(val))
                        }
                        CryptoAsyncOutcome::RejectCoded { code, message } => {
                            let err = make_coded_error(ctx, None, code, &message)?;
                            Ok(crate::reactor::JsOutcome::Reject(err))
                        }
                        CryptoAsyncOutcome::RejectRange(msg) => {
                            let _ = Exception::throw_range(ctx, &msg);
                            let exc = ctx.catch();
                            Ok(crate::reactor::JsOutcome::Reject(exc))
                        }
                    }
                }),
            );
        });
        if let Err(err) = reactor.spawn_worker(job) {
            let _ = reactor.cancel_op(op_id);
            let msg = match err {
                crate::reactor::WorkerDispatchError::QueueFull => {
                    "too much asynchronous crypto work is pending"
                }
                crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
            };
            return rejected_coded_error(ctx, "VAEL_CRYPTO_BUSY", msg);
        }
        Ok(promise.into_value())
    }
}

pub(super) fn define_method<'js>(
    object: &Object<'js>,
    name: &str,
    func: Function<'js>,
    length: usize,
) -> Result<()> {
    let func = func.with_name(name)?.with_length(length)?;
    object.prop(
        name,
        Property::from(func).writable().enumerable().configurable(),
    )?;
    Ok(())
}

/// Creates the frozen public registry object for `vael:crypto`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    define_method(
        &object,
        "bcryptHash",
        Function::new(ctx.clone(), password::bcrypt_hash)?,
        2,
    )?;
    define_method(
        &object,
        "bcryptHashAsync",
        Function::new(ctx.clone(), password::bcrypt_hash_async)?,
        2,
    )?;
    define_method(
        &object,
        "bcryptVerify",
        Function::new(ctx.clone(), password::bcrypt_verify)?,
        2,
    )?;
    define_method(
        &object,
        "bcryptVerifyAsync",
        Function::new(ctx.clone(), password::bcrypt_verify_async)?,
        2,
    )?;
    define_method(
        &object,
        "blake2b",
        Function::new(ctx.clone(), blake::blake2b)?,
        2,
    )?;
    define_method(
        &object,
        "blake2s",
        Function::new(ctx.clone(), blake::blake2s)?,
        2,
    )?;
    define_method(
        &object,
        "blake3",
        Function::new(ctx.clone(), blake::blake3)?,
        2,
    )?;
    define_method(
        &object,
        "blake3DeriveKey",
        Function::new(ctx.clone(), blake::blake3_derive_key)?,
        3,
    )?;
    define_method(
        &object,
        "blake3Keyed",
        Function::new(ctx.clone(), blake::blake3_keyed)?,
        3,
    )?;
    define_method(
        &object,
        "createDecryptor",
        Function::new(ctx.clone(), cipher::create_decryptor)?,
        4,
    )?;
    define_method(
        &object,
        "createEncryptor",
        Function::new(ctx.clone(), cipher::create_encryptor)?,
        4,
    )?;
    define_method(
        &object,
        "createHash",
        Function::new(ctx.clone(), hash::create_hash)?,
        1,
    )?;
    define_method(
        &object,
        "createHmac",
        Function::new(ctx.clone(), hash::create_hmac)?,
        2,
    )?;
    define_method(&object, "decrypt", Function::new(ctx.clone(), decrypt)?, 3)?;
    define_method(&object, "encrypt", Function::new(ctx.clone(), encrypt)?, 3)?;
    define_method(
        &object,
        "generateEnvelopeKey",
        Function::new(ctx.clone(), generate_envelope_key)?,
        0,
    )?;
    define_method(
        &object,
        "hashAsync",
        Function::new(ctx.clone(), hash::hash_async)?,
        3,
    )?;
    define_method(
        &object,
        "hmacAsync",
        Function::new(ctx.clone(), hash::hmac_async)?,
        4,
    )?;
    define_method(
        &object,
        "hmacVerify",
        Function::new(ctx.clone(), hash::hmac_verify)?,
        4,
    )?;
    define_method(
        &object,
        "hmacVerifyAsync",
        Function::new(ctx.clone(), hash::hmac_verify_async)?,
        4,
    )?;
    define_method(
        &object,
        "pbkdf2",
        Function::new(ctx.clone(), password::pbkdf2)?,
        5,
    )?;
    define_method(
        &object,
        "pbkdf2Async",
        Function::new(ctx.clone(), password::pbkdf2_async)?,
        5,
    )?;
    define_method(
        &object,
        "randomBytes",
        Function::new(ctx.clone(), random_bytes)?,
        1,
    )?;
    define_method(
        &object,
        "randomInt",
        Function::new(ctx.clone(), random_int)?,
        2,
    )?;
    define_method(&object, "scrypt", Function::new(ctx.clone(), scrypt)?, 4)?;
    define_method(
        &object,
        "scryptAsync",
        Function::new(ctx.clone(), scrypt_async)?,
        4,
    )?;
    define_method(
        &object,
        "shamirCombine",
        Function::new(ctx.clone(), shamir::shamir_combine)?,
        2,
    )?;
    define_method(
        &object,
        "shamirCombineAsync",
        Function::new(ctx.clone(), shamir::shamir_combine_async)?,
        2,
    )?;
    define_method(
        &object,
        "shamirSplit",
        Function::new(ctx.clone(), shamir::shamir_split)?,
        3,
    )?;
    define_method(
        &object,
        "timingSafeEqual",
        Function::new(ctx.clone(), timing_safe_equal)?,
        2,
    )?;
    define_method(
        &object,
        "shamirSplitAsync",
        Function::new(ctx.clone(), shamir::shamir_split_async)?,
        3,
    )?;
    freeze_native(ctx, &object)?;
    Ok(object)
}

/// Which native slot table a `FinalizationRegistry` callback reclaims.
#[derive(Clone, Copy)]
pub(super) enum GcSlotKind {
    /// Stateful `Cipher` slots.
    Cipher,
    /// Stateful `Hash` / HMAC slots.
    Hash,
}

/// Context-local `FinalizationRegistry` wiring for abandoned `Cipher` and
/// `Hash` handles when QuickJS exposes `FinalizationRegistry`.
///
/// The unregister token is an opaque null-prototype object held only by this
/// registry, matching `vael:ssh` / `vael:keepass`: explicit `.close()` and
/// `[Symbol.dispose]` unregister the token, and a collected object runs the
/// cleanup with the numeric slot id.
pub(super) struct SlotGcRegistry {
    registry: Persistent<Object<'static>>,
    register: Persistent<Function<'static>>,
    unregister: Persistent<Function<'static>>,
    tokens: RefCell<BTreeMap<u32, Persistent<Object<'static>>>>,
}

type CryptoFrHandles<'js> = (
    Function<'js>,
    Persistent<Function<'static>>,
    Persistent<Function<'static>>,
);

fn crypto_fr_handles<'js>(ctx: &Ctx<'js>) -> Result<Option<CryptoFrHandles<'js>>> {
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let (Some(ctor), Some(register), Some(unregister)) = (
        state.crypto_fr_ctor.as_ref(),
        state.crypto_fr_register.as_ref(),
        state.crypto_fr_unregister.as_ref(),
    ) else {
        return Ok(None);
    };
    Ok(Some((
        ctor.clone().restore(ctx)?,
        register.clone(),
        unregister.clone(),
    )))
}

fn gc_slot(state: &crate::vael::VaelState, kind: GcSlotKind) -> &RefCell<Option<SlotGcRegistry>> {
    match kind {
        GcSlotKind::Cipher => &state.cipher_gc,
        GcSlotKind::Hash => &state.hash_gc,
    }
}

fn close_gc_slot(state: &crate::vael::VaelState, kind: GcSlotKind, id: u32) {
    match kind {
        GcSlotKind::Cipher => state.cipher_table.borrow_mut().close(id),
        GcSlotKind::Hash => state.digest_table.borrow_mut().close(id),
    }
}

/// Installs one opaque-token finalizer registry for `kind`.
pub(super) fn init_slot_gc<'js>(
    ctx: &Ctx<'js>,
    kind: GcSlotKind,
) -> Result<Option<SlotGcRegistry>> {
    let Some((fr_ctor, register_fn, unregister_fn)) = crypto_fr_handles(ctx)? else {
        return Ok(None);
    };
    let cleanup_fn = Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: u32| -> Result<()> {
        if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
            {
                let gc_borrow = gc_slot(&state, kind).borrow();
                if let Some(ref gc) = *gc_borrow {
                    gc.tokens.borrow_mut().remove(&id);
                }
            }
            close_gc_slot(&state, kind, id);
        }
        Ok(())
    })?;
    let make_registry: Function<'js> = ctx.eval("(Ctor, cb) => new Ctor(cb)")?;
    let registry_obj: Object<'js> = make_registry.call((fr_ctor, cleanup_fn))?;
    Ok(Some(SlotGcRegistry {
        registry: Persistent::save(ctx, registry_obj),
        register: register_fn,
        unregister: unregister_fn,
        tokens: RefCell::new(BTreeMap::new()),
    }))
}

/// Registers `target` so collecting it reclaims native slot `id` and zeroizes
/// the cipher or hash state. No-op when `FinalizationRegistry` is absent.
pub(super) fn register_slot_gc<'js>(
    ctx: &Ctx<'js>,
    kind: GcSlotKind,
    target: &Object<'js>,
    id: u32,
) -> Result<()> {
    let Some(state) = ctx.userdata::<crate::vael::VaelState>() else {
        return Ok(());
    };
    let gc_borrow = gc_slot(&state, kind).borrow();
    let Some(ref gc) = *gc_borrow else {
        return Ok(());
    };
    let token = Object::new(ctx.clone())?;
    crate::native::set_null_proto(ctx, &token)?;
    let registry = gc.registry.clone().restore(ctx)?;
    let register = gc.register.clone().restore(ctx)?;
    register.call::<_, Value<'js>>((This(registry), target.clone(), id, token.clone()))?;
    gc.tokens
        .borrow_mut()
        .insert(id, Persistent::save(ctx, token));
    Ok(())
}

/// Drops the opaque unregister token so an explicit close does not run the
/// finalizer a second time.
pub(super) fn unregister_slot_gc(ctx: &Ctx<'_>, kind: GcSlotKind, id: u32) {
    let Some(state) = ctx.userdata::<crate::vael::VaelState>() else {
        return;
    };
    let gc_borrow = gc_slot(&state, kind).borrow();
    let Some(ref gc) = *gc_borrow else {
        return;
    };
    let Some(token) = gc.tokens.borrow_mut().remove(&id) else {
        return;
    };
    if let (Ok(registry), Ok(unregister), Ok(token_obj)) = (
        gc.registry.clone().restore(ctx),
        gc.unregister.clone().restore(ctx),
        token.restore(ctx),
    ) {
        let _ = unregister.call::<_, Value<'_>>((This(registry), token_obj));
    }
}

/// The native QuickJS module served for `vael:crypto`.
pub(super) struct CryptoModule;

impl ModuleDef for CryptoModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, SPECIFIER, EXPORTS, false)
    }
}

pub(super) fn throw_crypto_error(ctx: &Ctx<'_>, code: &str, message: &str) -> rquickjs::Error {
    throw_coded_error(ctx, None, code, message)
}

pub(super) fn detached_error(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_crypto_error(
        ctx,
        "VAEL_CRYPTO_DETACHED",
        "input is detached or out of bounds",
    )
}

pub(super) fn shared_buffer_error(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_crypto_error(
        ctx,
        "VAEL_CRYPTO_SHARED",
        "SharedArrayBuffer-backed input cannot be copied coherently",
    )
}

pub(super) fn shamir_shared_error(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_crypto_error(
        ctx,
        "VAEL_CRYPTO_SHAMIR_SHARED",
        "SharedArrayBuffer-backed input cannot be copied coherently",
    )
}

pub(super) fn limit_error(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    throw_crypto_error(ctx, "VAEL_CRYPTO_LIMIT", message)
}

fn throw_envelope_error(ctx: &Ctx<'_>, error: EnvelopeError) -> rquickjs::Error {
    let code = match error.code() {
        EnvelopeErrorCode::Key => "VAEL_CRYPTO_KEY",
        EnvelopeErrorCode::Format => "VAEL_CRYPTO_FORMAT",
        EnvelopeErrorCode::Authentication => "VAEL_CRYPTO_AUTH",
        EnvelopeErrorCode::Random => "VAEL_CRYPTO_RANDOM",
        EnvelopeErrorCode::Limit => "VAEL_CRYPTO_LIMIT",
        _ => "VAEL_CRYPTO_LIMIT",
    };
    throw_crypto_error(ctx, code, error.message())
}

pub(super) fn bytes_to_uint8_array<'js>(
    ctx: &Ctx<'js>,
    bytes: &[u8],
) -> Result<TypedArray<'js, u8>> {
    TypedArray::<u8>::new_copy(ctx.clone(), bytes)
}

pub(super) fn read_uint8_bytes<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    max_len: usize,
    limit_msg: &str,
    allow_shared: bool,
) -> Result<Zeroizing<Vec<u8>>> {
    with_uint8_array_bytes_ex(ctx, value, type_msg, detached_error, |slice, is_shared| {
        let _ = allow_shared;
        if is_shared {
            return Err(shared_buffer_error(ctx));
        }
        if slice.len() > max_len {
            return Err(limit_error(ctx, limit_msg));
        }
        let mut out = Zeroizing::new(Vec::new());
        out.try_reserve_exact(slice.len())
            .map_err(|_| limit_error(ctx, limit_msg))?;
        out.extend_from_slice(slice);
        Ok(out)
    })
}

pub(super) fn read_uint8_exact<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    expected_len: usize,
    wrong_len_code: &str,
    wrong_len_msg: &str,
) -> Result<Zeroizing<Vec<u8>>> {
    with_uint8_array_bytes_ex(ctx, value, type_msg, detached_error, |slice, is_shared| {
        if is_shared {
            return Err(shared_buffer_error(ctx));
        }
        if slice.len() != expected_len {
            return Err(throw_crypto_error(ctx, wrong_len_code, wrong_len_msg));
        }
        let mut out = Zeroizing::new(Vec::new());
        out.try_reserve_exact(slice.len())
            .map_err(|_| limit_error(ctx, "input exceeds the crypto size limit"))?;
        out.extend_from_slice(slice);
        Ok(out)
    })
}

struct CStringUtf16Guard(*mut qjs::JSContext, *const u16);

impl Drop for CStringUtf16Guard {
    fn drop(&mut self) {
        unsafe { qjs::JS_FreeCStringUTF16(self.0, self.1) };
    }
}

pub(super) fn with_string_utf16<'js, T>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    f: impl FnOnce(&[u16]) -> Result<T>,
) -> Result<T> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let raw = ctx.as_raw().as_ptr();
    let mut len: qjs::size_t = 0;
    let ptr = unsafe { qjs::JS_ToCStringLenUTF16(raw, &mut len, value.as_raw()) };
    if ptr.is_null() {
        if ctx.has_exception() {
            return Err(rquickjs::Error::Exception);
        }
        return Err(throw_crypto_error(
            ctx,
            "VAEL_CRYPTO_INTERNAL",
            "failed to read string",
        ));
    }
    let _guard = CStringUtf16Guard(raw, ptr);
    // SAFETY: `ptr` points to `len` UTF-16 code units valid until `_guard` drops.
    let units = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    f(units)
}

pub(super) fn utf8_len_with_replacement(units: &[u16]) -> usize {
    char::decode_utf16(units.iter().copied())
        .map(|res| match res {
            Ok(ch) => ch.len_utf8(),
            Err(_) => char::REPLACEMENT_CHARACTER.len_utf8(),
        })
        .sum()
}

pub(super) fn read_utf8_bytes<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    limit: usize,
    limit_msg: &str,
) -> Result<Zeroizing<Vec<u8>>> {
    with_string_utf16(ctx, value, type_msg, |units| {
        let byte_len = utf8_len_with_replacement(units);
        if byte_len > limit {
            return Err(limit_error(ctx, limit_msg));
        }
        let mut out = Zeroizing::new(Vec::new());
        out.try_reserve_exact(byte_len)
            .map_err(|_| limit_error(ctx, limit_msg))?;
        let mut buf = Zeroizing::new([0u8; 4]);
        for res in char::decode_utf16(units.iter().copied()) {
            let ch = res.unwrap_or(char::REPLACEMENT_CHARACTER);
            out.extend_from_slice(ch.encode_utf8(&mut *buf).as_bytes());
        }
        Ok(out)
    })
}

pub(super) fn read_ascii_or_utf8_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    max_units: usize,
    on_over_limit: impl FnOnce(&Ctx<'js>) -> rquickjs::Error,
) -> Result<String> {
    // Measure UTF-16 length before `JS_ToCStringLenUTF16` copies the string.
    if value.is_string() && js_string_utf16_len(ctx, value).is_some_and(|len| len > max_units) {
        return Err(on_over_limit(ctx));
    }
    with_string_utf16(ctx, value, type_msg, |units| {
        if units.len() > max_units {
            return Err(on_over_limit(ctx));
        }
        let mut out = String::with_capacity(units.len());
        for res in char::decode_utf16(units.iter().copied()) {
            out.push(res.unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        Ok(out)
    })
}

pub(super) fn read_integer(
    ctx: &Ctx<'_>,
    value: &Value<'_>,
    minimum: usize,
    maximum: usize,
    type_msg: &str,
    range_msg: &str,
) -> Result<usize> {
    if !value.is_number() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let Some(number) = value.as_number() else {
        return Err(Exception::throw_type(ctx, type_msg));
    };
    if !number.is_finite()
        || number.trunc() != number
        || number < minimum as f64
        || number > maximum as f64
    {
        return Err(Exception::throw_range(ctx, range_msg));
    }
    Ok(number as usize)
}

fn generate_envelope_key<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
) -> Result<TypedArray<'js, u8>> {
    if !args.0.is_empty() {
        return Err(Exception::throw_type(
            &ctx,
            "generateEnvelopeKey takes no arguments",
        ));
    }
    let key =
        Zeroizing::new(core_generate_envelope_key().map_err(|e| throw_envelope_error(&ctx, e))?);
    bytes_to_uint8_array(&ctx, key.as_slice())
}

fn random_bytes<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<TypedArray<'js, u8>> {
    if args.0.len() != 1 {
        return Err(Exception::throw_type(
            &ctx,
            "randomBytes takes exactly one argument",
        ));
    }
    let len = read_integer(
        &ctx,
        &args.0[0],
        0,
        MAX_RANDOM_BYTES,
        "length must be a number",
        "length must be a non-negative safe integer within the limit",
    )?;
    let bytes = Zeroizing::new(core_random_bytes(len).map_err(|e| throw_envelope_error(&ctx, e))?);
    bytes_to_uint8_array(&ctx, &bytes)
}

fn random_int<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<i64> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "randomInt takes exactly two arguments",
        ));
    }
    let min = read_i64(&ctx, &args.0[0])?;
    let max = read_i64(&ctx, &args.0[1])?;
    vaeljs_std::crypto::random_int(min, max).map_err(|e| throw_envelope_error(&ctx, e))
}

fn read_i64<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<i64> {
    let Some(number) = value.as_number() else {
        return Err(Exception::throw_type(ctx, "bound must be a number"));
    };
    if !number.is_finite() || number.trunc() != number {
        return Err(Exception::throw_range(ctx, "bound must be an integer"));
    }
    const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
    if number < -MAX_SAFE || number > MAX_SAFE {
        return Err(Exception::throw_range(
            ctx,
            "bound is outside the safe integer range",
        ));
    }
    Ok(number as i64)
}

fn timing_safe_equal<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<bool> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "timingSafeEqual takes exactly two arguments",
        ));
    }
    let left_len = uint8_view_len(&ctx, &args.0[0])?;
    let right_len = uint8_view_len(&ctx, &args.0[1])?;
    const MAX_TIMING_SAFE_EQUAL_BYTES: usize = 8 * 1024 * 1024;
    if left_len > MAX_TIMING_SAFE_EQUAL_BYTES || right_len > MAX_TIMING_SAFE_EQUAL_BYTES {
        return Err(limit_error(&ctx, "input exceeds the crypto size limit"));
    }
    if left_len != right_len {
        return Ok(false);
    }
    let left = read_uint8_bytes(
        &ctx,
        &args.0[0],
        "expected a Uint8Array",
        MAX_TIMING_SAFE_EQUAL_BYTES,
        "input exceeds the crypto size limit",
        false,
    )?;
    let right = read_uint8_bytes(
        &ctx,
        &args.0[1],
        "expected a Uint8Array",
        MAX_TIMING_SAFE_EQUAL_BYTES,
        "input exceeds the crypto size limit",
        false,
    )?;
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= std::hint::black_box(a ^ b);
    }
    Ok(std::hint::black_box(diff) == 0)
}

fn uint8_view_len<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<usize> {
    with_uint8_array_bytes_ex(
        ctx,
        value,
        "expected a Uint8Array",
        detached_error,
        |slice, is_shared| {
            if is_shared {
                return Err(shared_buffer_error(ctx));
            }
            Ok(slice.len())
        },
    )
}

fn scrypt<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<TypedArray<'js, u8>> {
    if args.0.len() < 3 || args.0.len() > 4 {
        return Err(Exception::throw_type(
            &ctx,
            "scrypt takes three or four arguments",
        ));
    }
    let (log_n, r, p, maxmem) = scrypt_options(&ctx, args.0.get(3))?;
    let keylen = read_integer(
        &ctx,
        &args.0[2],
        0,
        vaeljs_std::crypto::scrypt::MAX_SCRYPT_KEYLEN,
        "keyLen must be a number",
        "keyLen is outside its documented range",
    )?;
    let password = read_uint8_or_string(&ctx, &args.0[0])?;
    let salt = read_uint8_or_string(&ctx, &args.0[1])?;
    let derived = Zeroizing::new(
        vaeljs_std::crypto::scrypt::scrypt_derive(&password, &salt, keylen, log_n, r, p, maxmem)
            .map_err(|error| throw_scrypt(&ctx, error))?,
    );
    bytes_to_uint8_array(&ctx, &derived)
}

fn scrypt_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        if args.0.len() < 3 || args.0.len() > 4 {
            return Err(Exception::throw_type(
                ctx,
                "scryptAsync takes three or four arguments",
            ));
        }
        let (log_n, r, p, maxmem) = scrypt_options(ctx, args.0.get(3))?;
        let keylen = read_integer(
            ctx,
            &args.0[2],
            0,
            vaeljs_std::crypto::scrypt::MAX_SCRYPT_KEYLEN,
            "keyLen must be a number",
            "keyLen is outside its documented range",
        )?;
        let password = read_uint8_or_string(ctx, &args.0[0])?;
        let salt = read_uint8_or_string(ctx, &args.0[1])?;
        let scratch = vaeljs_std::crypto::scrypt::scrypt_scratch_bytes(log_n, r, p, maxmem)
            .map_err(|error| throw_scrypt(ctx, error))?;
        let pending = password
            .len()
            .saturating_add(salt.len())
            .saturating_add(keylen)
            .saturating_add(scratch);
        let reservation =
            reserve_async_budget(ctx, pending, "too much asynchronous crypto work is pending")?;
        spawn_crypto_async(
            ctx,
            reservation,
            move || {
                vaeljs_std::crypto::scrypt::scrypt_derive(
                    &password, &salt, keylen, log_n, r, p, maxmem,
                )
                .map(Zeroizing::new)
            },
            move |ctx, res| match res {
                Ok(bytes) => Ok(CryptoAsyncOutcome::Resolve(
                    bytes_to_uint8_array(ctx, &bytes)?.into_value(),
                )),
                Err(error) => Ok(CryptoAsyncOutcome::RejectCoded {
                    code: error.code().as_str().unwrap_or("VAEL_CRYPTO_INTERNAL"),
                    message: error.message().to_owned(),
                }),
            },
        )
    })
}

fn scrypt_options<'js>(
    ctx: &Ctx<'js>,
    options: Option<&Value<'js>>,
) -> Result<(u8, u32, u32, Option<usize>)> {
    let Some(options) = options.filter(|value| !value.is_undefined()) else {
        return Ok((14, 8, 1, None));
    };
    let mut log_n = 14u8;
    let mut n_log = None;
    let mut r = 8u32;
    let mut p = 1u32;
    let mut maxmem = None;
    parse_options(
        ctx,
        Some(options),
        "scrypt options must be an object",
        |ctx, key, value| {
            if !matches!(key, "logN" | "N" | "r" | "p" | "maxmem") {
                return Err(Exception::throw_type(ctx, "unknown scrypt option"));
            }
            if value.is_undefined() {
                return Ok(());
            }
            match key {
                "logN" => {
                    log_n =
                        read_integer(ctx, value, 1, 30, "logN must be a number", "invalid logN")?
                            as u8;
                }
                "N" => {
                    let n =
                        read_integer(ctx, value, 2, 1 << 30, "N must be a number", "invalid N")?;
                    if !n.is_power_of_two() {
                        return Err(Exception::throw_range(ctx, "N must be a power of two"));
                    }
                    n_log = Some(n.trailing_zeros() as u8);
                }
                "r" => {
                    r = read_integer(
                        ctx,
                        value,
                        1,
                        u32::MAX as usize,
                        "r must be a number",
                        "invalid r",
                    )? as u32;
                }
                "p" => {
                    p = read_integer(
                        ctx,
                        value,
                        1,
                        u32::MAX as usize,
                        "p must be a number",
                        "invalid p",
                    )? as u32;
                }
                "maxmem" => {
                    maxmem = Some(read_integer(
                        ctx,
                        value,
                        1,
                        vaeljs_std::crypto::scrypt::VAEL_CRYPTO_SCRYPT_MAXMEM,
                        "maxmem must be a number",
                        "invalid maxmem",
                    )?);
                }
                _ => {
                    return Err(Exception::throw_type(ctx, "unknown scrypt option"));
                }
            }
            Ok(())
        },
    )?;
    if let Some(log_n_from_n) = n_log {
        log_n = log_n_from_n;
    }
    Ok((log_n, r, p, maxmem))
}

fn read_uint8_or_string<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Zeroizing<Vec<u8>>> {
    if value.is_string() {
        let Some(utf16_len) = js_string_utf16_len(ctx, value) else {
            return Err(Exception::throw_type(
                ctx,
                "expected a Uint8Array or a string",
            ));
        };
        if utf16_len > vaeljs_std::crypto::scrypt::MAX_SCRYPT_INPUT_BYTES {
            return Err(limit_error(ctx, "input exceeds the scrypt size limit"));
        }
        return read_utf8_bytes(
            ctx,
            value,
            "expected a Uint8Array or a string",
            vaeljs_std::crypto::scrypt::MAX_SCRYPT_INPUT_BYTES,
            "input exceeds the scrypt size limit",
        );
    }
    read_uint8_bytes(
        ctx,
        value,
        "expected a Uint8Array or a string",
        vaeljs_std::crypto::scrypt::MAX_SCRYPT_INPUT_BYTES,
        "input exceeds the scrypt size limit",
        false,
    )
}

fn throw_scrypt<'js>(
    ctx: &Ctx<'js>,
    error: vaeljs_std::crypto::scrypt::ScryptError,
) -> rquickjs::Error {
    match error.code().as_str() {
        Some(code) => throw_coded_error(ctx, None, code, error.message()),
        None => Exception::throw_range(ctx, error.message()),
    }
}

fn read_optional_aad<'js>(ctx: &Ctx<'js>, value: Option<&Value<'js>>) -> Result<Vec<u8>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_undefined() {
        return Ok(Vec::new());
    }
    let mut aad = read_uint8_bytes(
        ctx,
        value,
        "associatedData must be a Uint8Array",
        MAX_ASSOCIATED_DATA_BYTES,
        "input exceeds the crypto size limit",
        true,
    )?;
    Ok(std::mem::take(&mut *aad))
}

fn encrypt<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<TypedArray<'js, u8>> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "encrypt takes two or three arguments",
        ));
    }
    let key = read_uint8_exact(
        &ctx,
        &args.0[0],
        "key must be a Uint8Array",
        KEY_LEN,
        "VAEL_CRYPTO_KEY",
        "key must be exactly 32 bytes",
    )?;
    let mut plaintext = read_uint8_bytes(
        &ctx,
        &args.0[1],
        "plaintext must be a Uint8Array",
        MAX_PLAINTEXT_BYTES,
        "input exceeds the crypto size limit",
        true,
    )?;
    let aad = read_optional_aad(&ctx, args.0.get(2))?;
    let envelope = core_encrypt(
        &key,
        std::mem::take(&mut *plaintext),
        &aad,
        CryptoLimits::default(),
    )
    .map_err(|e| throw_envelope_error(&ctx, e))?;
    TypedArray::<u8>::new(ctx, envelope)
}

fn decrypt<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<TypedArray<'js, u8>> {
    if args.0.len() < 2 || args.0.len() > 3 {
        return Err(Exception::throw_type(
            &ctx,
            "decrypt takes two or three arguments",
        ));
    }
    let key = read_uint8_exact(
        &ctx,
        &args.0[0],
        "key must be a Uint8Array",
        KEY_LEN,
        "VAEL_CRYPTO_KEY",
        "key must be exactly 32 bytes",
    )?;
    let mut envelope = read_uint8_bytes(
        &ctx,
        &args.0[1],
        "envelope must be a Uint8Array",
        MAX_ENVELOPE_BYTES,
        "input exceeds the crypto size limit",
        true,
    )?;
    let aad = read_optional_aad(&ctx, args.0.get(2))?;
    let plaintext = Zeroizing::new(
        core_decrypt(
            &key,
            std::mem::take(&mut *envelope),
            &aad,
            CryptoLimits::default(),
        )
        .map_err(|e| throw_envelope_error(&ctx, e))?,
    );
    bytes_to_uint8_array(&ctx, &plaintext)
}
