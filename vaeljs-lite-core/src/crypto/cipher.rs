//! Bounded stateful AES-256-CBC and AES-256-GCM cipher bindings for QuickJS.

use std::cell::Cell;

use rquickjs::{
    Class, Constructor, Ctx, Exception, Function, JsLifetime, Object, Result, TypedArray, Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::{Rest, This},
    object::Property,
};
use vaeljs_std::crypto::Zeroizing;
use vaeljs_std::crypto::cipher::{
    CipherAlgorithm, CipherDirection, CipherError, CipherErrorCode, CipherTable,
    MAX_CIPHER_AAD_BYTES,
};
use vaeljs_std::crypto::envelope::{KEY_LEN, TAG_LEN};

use super::{
    bytes_to_uint8_array, define_method, read_ascii_or_utf8_string, read_uint8_bytes,
    read_uint8_exact, read_utf8_bytes, throw_crypto_error,
};
use crate::native::{freeze_native, parse_options};

#[derive(Clone, Copy)]
struct CipherHandle {
    id: u32,
    is_encrypt: bool,
    is_gcm: bool,
    finalized: bool,
    closed: bool,
}

/// Per-handle cap on retained emitted output for buffered adapters.
const MAX_BUFFERED_EMITTED_BYTES: usize = 8 * 1024 * 1024;

struct CipherBrand {
    handle: Cell<CipherHandle>,
    emitted: std::cell::RefCell<Zeroizing<Vec<u8>>>,
    budget: std::sync::Arc<vaeljs_std::crypto::cipher::CipherBudget>,
}

impl CipherBrand {
    fn discard_emitted(&self) {
        let mut emitted = self.emitted.borrow_mut();
        let len = emitted.len();
        if len > 0 {
            zeroize::Zeroize::zeroize(&mut *emitted);
            emitted.clear();
            self.budget.release(len);
        }
    }

    /// Permanently poison this handle: mark it closed/finalized (every
    /// subsequent update/final fails closed via `assert_buffering` /
    /// `assert_open`) and wipe/release any buffered emitted bytes.
    fn poison(&self) {
        let mut cur = self.handle.get();
        cur.closed = true;
        cur.finalized = true;
        self.handle.set(cur);
        self.discard_emitted();
    }
}

/// Advance table handle `id` by `bytes`, retaining emitted output on
/// `brand` charged against the budget. On a state-update or
/// budget-charge failure the cipher has already advanced
/// (CTR/GHASH etc.), so the brand is poisoned, the table entry is
/// closed, and buffered output is wiped/released — a later `final()`
/// can never yield silently truncated output whose tag still verifies
/// (matching `vaeljs_std::crypto::cipher::{Encryptor,Decryptor}`).
fn buffered_update(
    table: &mut CipherTable,
    brand: &CipherBrand,
    id: u32,
    bytes: &[u8],
) -> std::result::Result<(), CipherError> {
    let emitted = match table.get_mut(id) {
        Ok(state) => match state.update(bytes) {
            Ok(emitted) => emitted,
            Err(error) => {
                brand.poison();
                table.close(id);
                return Err(error);
            }
        },
        Err(error) => {
            brand.poison();
            return Err(error);
        }
    };
    let emitted = Zeroizing::new(emitted);
    if let Err(error) = brand.budget.charge(emitted.len()) {
        brand.poison();
        table.close(id);
        return Err(error);
    }
    brand.emitted.borrow_mut().extend_from_slice(&emitted);
    Ok(())
}

impl Drop for CipherBrand {
    fn drop(&mut self) {
        self.discard_emitted();
    }
}

impl<'js> Trace<'js> for CipherBrand {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

unsafe impl<'js> JsLifetime<'js> for CipherBrand {
    type Changed<'to> = CipherBrand;
}

impl<'js> JsClass<'js> for CipherBrand {
    const NAME: &'static str = "Cipher";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

struct CipherSlotGuard<'a, 'js> {
    ctx: &'a Ctx<'js>,
    id: Option<u32>,
}

impl Drop for CipherSlotGuard<'_, '_> {
    fn drop(&mut self) {
        if let Some(id) = self.id
            && let Some(state) = self.ctx.userdata::<crate::vael::VaelState>()
        {
            state.cipher_table.borrow_mut().close(id);
        }
    }
}

fn cipher_ctor<'js>(ctx: Ctx<'js>, _args: Rest<Value<'js>>) -> Result<()> {
    Err(Exception::throw_type(
        &ctx,
        "Cipher objects cannot be constructed directly; use createEncryptor() or createDecryptor()",
    ))
}

/// Builds the frozen `Cipher.prototype` with a non-constructible `Cipher` constructor.
pub(crate) fn build_cipher_proto<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let ctor = Function::new(ctx.clone(), cipher_ctor)?
        .with_name("Cipher")?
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

fn throw_cipher_error(ctx: &Ctx<'_>, error: CipherError) -> rquickjs::Error {
    throw_crypto_error(ctx, error.code().as_str(), error.message())
}

fn parse_cipher_algorithm<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<CipherAlgorithm> {
    let name = read_ascii_or_utf8_string(ctx, value, "algorithm must be a string", 32, |ctx| {
        throw_crypto_error(ctx, "VAEL_CRYPTO_ALGORITHM", "unsupported cipher algorithm")
    })?;
    CipherAlgorithm::parse(&name).ok_or_else(|| {
        throw_crypto_error(ctx, "VAEL_CRYPTO_ALGORITHM", "unsupported cipher algorithm")
    })
}

fn parse_cipher_options<'js>(
    ctx: &Ctx<'js>,
    algorithm: CipherAlgorithm,
    value: Option<&Value<'js>>,
) -> Result<bool> {
    let type_msg = "options must be a plain or null-prototype object with own enumerable data properties; only CBC accepts padding";
    let mut padding = true;
    parse_options(ctx, value, type_msg, |ctx, key, field| {
        if algorithm == CipherAlgorithm::Aes256Gcm {
            return Err(Exception::throw_type(ctx, type_msg));
        }
        if key != "padding" {
            return Err(Exception::throw_type(ctx, type_msg));
        }
        if field.is_undefined() {
            return Ok(());
        }
        let Some(enabled) = field.as_bool() else {
            return Err(Exception::throw_type(ctx, type_msg));
        };
        padding = enabled;
        Ok(())
    })?;
    Ok(padding)
}

pub(super) fn create_encryptor<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() < 3 || args.0.len() > 4 {
        return Err(Exception::throw_type(
            &ctx,
            "createEncryptor takes three or four arguments",
        ));
    }
    create_cipher(&ctx, CipherDirection::Encrypt, &args.0)
}

pub(super) fn create_decryptor<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() < 3 || args.0.len() > 4 {
        return Err(Exception::throw_type(
            &ctx,
            "createDecryptor takes three or four arguments",
        ));
    }
    create_cipher(&ctx, CipherDirection::Decrypt, &args.0)
}

fn create_cipher<'js>(
    ctx: &Ctx<'js>,
    direction: CipherDirection,
    args: &[Value<'js>],
) -> Result<Object<'js>> {
    let algorithm = parse_cipher_algorithm(ctx, &args[0])?;
    let padding = parse_cipher_options(ctx, algorithm, args.get(3))?;
    let key = read_uint8_exact(
        ctx,
        &args[1],
        "key must be a Uint8Array",
        KEY_LEN,
        "VAEL_CRYPTO_KEY",
        "key must be exactly 32 bytes",
    )?;
    let iv = read_uint8_exact(
        ctx,
        &args[2],
        "iv must be a Uint8Array",
        algorithm.iv_len(),
        "VAEL_CRYPTO_IV",
        "iv has the wrong length for the cipher algorithm",
    )?;

    let id = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let mut table = state.cipher_table.borrow_mut();
        table
            .create(direction, algorithm, &key, &iv, padding)
            .map_err(|e| throw_cipher_error(ctx, e))?
    };

    build_cipher_object(
        ctx,
        id,
        direction == CipherDirection::Encrypt,
        algorithm == CipherAlgorithm::Aes256Gcm,
    )
}

fn check_receiver<'js>(ctx: &Ctx<'js>, this: &Value<'js>) -> Result<Class<'js, CipherBrand>> {
    this.as_object()
        .and_then(Class::<CipherBrand>::from_object)
        .ok_or_else(|| Exception::throw_type(ctx, "invalid Cipher receiver"))
}

fn assert_open(ctx: &Ctx<'_>, handle: &Cell<CipherHandle>) -> Result<()> {
    if handle.get().closed {
        return Err(throw_cipher_error(
            ctx,
            CipherError::new(CipherErrorCode::Closed),
        ));
    }
    Ok(())
}

fn assert_buffering(ctx: &Ctx<'_>, handle: &Cell<CipherHandle>) -> Result<()> {
    assert_open(ctx, handle)?;
    if handle.get().finalized {
        return Err(throw_crypto_error(
            ctx,
            "VAEL_CRYPTO_STATE",
            "the cipher has already been finalized",
        ));
    }
    Ok(())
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

fn build_cipher_object<'js>(
    ctx: &Ctx<'js>,
    id: u32,
    is_encrypt: bool,
    is_gcm: bool,
) -> Result<Object<'js>> {
    let mut slot_guard = CipherSlotGuard { ctx, id: Some(id) };
    let proto = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        state
            .cipher_proto
            .borrow()
            .as_ref()
            .ok_or(rquickjs::Error::Unknown)?
            .clone()
            .restore(ctx)?
    };
    let cls = Class::instance_proto(
        CipherBrand {
            handle: Cell::new(CipherHandle {
                id,
                is_encrypt,
                is_gcm,
                finalized: false,
                closed: false,
            }),
            emitted: std::cell::RefCell::new(Zeroizing::new(Vec::new())),
            budget: {
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                state.cipher_table.borrow().budget()
            },
        },
        proto,
    )?;

    let update_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            let cls = check_receiver(&ctx, &this.0)?;
            let h = &cls.borrow().handle;
            if args.0.is_empty() || args.0.len() > 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "update takes one or two arguments",
                ));
            }
            assert_buffering(&ctx, h)?;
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
            let cid = h.get().id;
            let remaining = {
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let table = state.cipher_table.borrow();
                table
                    .get(cid)
                    .map_err(|e| throw_cipher_error(&ctx, e))?
                    .remaining_input()
            };
            let bytes = if data.is_string() {
                read_utf8_bytes(
                    &ctx,
                    data,
                    "expected a Uint8Array or a string",
                    remaining,
                    "input exceeds the cipher size limit",
                )?
            } else {
                read_uint8_bytes(
                    &ctx,
                    data,
                    "expected a Uint8Array or a string",
                    remaining,
                    "input exceeds the cipher size limit",
                    true,
                )?
            };
            {
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let mut table = state.cipher_table.borrow_mut();
                if cls
                    .borrow()
                    .emitted
                    .borrow()
                    .len()
                    .saturating_add(bytes.len())
                    > MAX_BUFFERED_EMITTED_BYTES
                {
                    return Err(throw_crypto_error(
                        &ctx,
                        "VAEL_CRYPTO_LIMIT",
                        "input exceeds the cipher size limit",
                    ));
                }
                // On update/charge failure `buffered_update` poisons
                // the brand, closes the table entry, and wipes
                // buffered output (see its docs).
                buffered_update(&mut table, &cls.borrow(), cid, &bytes)
                    .map_err(|e| throw_cipher_error(&ctx, e))?;
            }
            Ok(this.0)
        },
    )?;

    let final_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>,
         this: This<Value<'js>>,
         args: Rest<Value<'js>>|
         -> Result<TypedArray<'js, u8>> {
            let cls = check_receiver(&ctx, &this.0)?;
            let h = &cls.borrow().handle;
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "final takes no arguments"));
            }
            assert_buffering(&ctx, h)?;
            let mut cur = h.get();
            cur.finalized = true;
            h.set(cur);
            let output = {
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let mut table = state.cipher_table.borrow_mut();
                let tail = match table
                    .get_mut(cur.id)
                    .map_err(|e| throw_cipher_error(&ctx, e))?
                    .finalize()
                {
                    Ok(tail) => tail,
                    Err(e) => {
                        cls.borrow().discard_emitted();
                        return Err(throw_cipher_error(&ctx, e));
                    }
                };
                let retained = cls.borrow().emitted.borrow().len();
                let mut all = std::mem::take(&mut **cls.borrow().emitted.borrow_mut());
                cls.borrow().budget.release(retained);
                all.extend(tail);
                Zeroizing::new(all)
            };
            bytes_to_uint8_array(&ctx, &output)
        },
    )?;

    let set_aad_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            let cls = check_receiver(&ctx, &this.0)?;
            let h = &cls.borrow().handle;
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "setAAD takes exactly one argument",
                ));
            }
            assert_buffering(&ctx, h)?;
            let cur = h.get();
            if !cur.is_gcm {
                return Err(throw_crypto_error(
                    &ctx,
                    "VAEL_CRYPTO_UNSUPPORTED",
                    "associated data is only supported for aes-256-gcm",
                ));
            }
            let mut aad = read_uint8_bytes(
                &ctx,
                &args.0[0],
                "aad must be a Uint8Array",
                MAX_CIPHER_AAD_BYTES,
                "input exceeds the cipher size limit",
                true,
            )?;
            {
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let mut table = state.cipher_table.borrow_mut();
                table
                    .get_mut(cur.id)
                    .map_err(|e| throw_cipher_error(&ctx, e))?
                    .set_aad(std::mem::take(&mut *aad))
                    .map_err(|e| throw_cipher_error(&ctx, e))?;
            }
            Ok(this.0)
        },
    )?;

    let set_tag_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            let cls = check_receiver(&ctx, &this.0)?;
            let h = &cls.borrow().handle;
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "setAuthTag takes exactly one argument",
                ));
            }
            assert_buffering(&ctx, h)?;
            let cur = h.get();
            if !cur.is_gcm || cur.is_encrypt {
                return Err(throw_crypto_error(
                    &ctx,
                    "VAEL_CRYPTO_UNSUPPORTED",
                    "setAuthTag is only supported on aes-256-gcm decryptors",
                ));
            }
            let tag = read_uint8_exact(
                &ctx,
                &args.0[0],
                "tag must be a Uint8Array",
                TAG_LEN,
                "VAEL_CRYPTO_TAG",
                "authentication tag must be exactly 16 bytes",
            )?;
            {
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let mut table = state.cipher_table.borrow_mut();
                table
                    .get_mut(cur.id)
                    .map_err(|e| throw_cipher_error(&ctx, e))?
                    .set_tag(&tag)
                    .map_err(|e| throw_cipher_error(&ctx, e))?;
            }
            Ok(this.0)
        },
    )?;

    let get_tag_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>,
         this: This<Value<'js>>,
         args: Rest<Value<'js>>|
         -> Result<TypedArray<'js, u8>> {
            let cls = check_receiver(&ctx, &this.0)?;
            let h = &cls.borrow().handle;
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "getAuthTag takes no arguments"));
            }
            assert_open(&ctx, h)?;
            let cur = h.get();
            if !cur.is_gcm || !cur.is_encrypt {
                return Err(throw_crypto_error(
                    &ctx,
                    "VAEL_CRYPTO_UNSUPPORTED",
                    "getAuthTag is only supported on aes-256-gcm encryptors",
                ));
            }
            if !cur.finalized {
                return Err(throw_crypto_error(
                    &ctx,
                    "VAEL_CRYPTO_STATE",
                    "final must be called before getAuthTag",
                ));
            }
            let tag = Zeroizing::new({
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let table = state.cipher_table.borrow();
                table
                    .get(cur.id)
                    .map_err(|e| throw_cipher_error(&ctx, e))?
                    .auth_tag()
                    .map_err(|e| throw_cipher_error(&ctx, e))?
            });
            bytes_to_uint8_array(&ctx, tag.as_slice())
        },
    )?;

    let set_padding_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            let cls = check_receiver(&ctx, &this.0)?;
            let h = &cls.borrow().handle;
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "setAutoPadding takes exactly one argument",
                ));
            }
            assert_buffering(&ctx, h)?;
            let cur = h.get();
            if cur.is_gcm {
                return Err(throw_crypto_error(
                    &ctx,
                    "VAEL_CRYPTO_UNSUPPORTED",
                    "padding is not supported for aes-256-gcm",
                ));
            }
            let Some(enabled) = args.0[0].as_bool() else {
                return Err(Exception::throw_type(
                    &ctx,
                    "setAutoPadding expects a boolean",
                ));
            };
            {
                let state = ctx
                    .userdata::<crate::vael::VaelState>()
                    .ok_or(rquickjs::Error::Unknown)?;
                let mut table = state.cipher_table.borrow_mut();
                table
                    .get_mut(cur.id)
                    .map_err(|e| throw_cipher_error(&ctx, e))?
                    .set_padding(enabled)
                    .map_err(|e| throw_cipher_error(&ctx, e))?;
            }
            Ok(this.0)
        },
    )?;

    let close_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| -> Result<()> {
            let cls = check_receiver(&ctx, &this.0)?;
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "close takes no arguments"));
            }
            cls.borrow().discard_emitted();
            close_cipher_handle(&ctx, &cls.borrow().handle)
        },
    )?;

    let dispose_fn = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| -> Result<()> {
            let cls = check_receiver(&ctx, &this.0)?;
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "dispose takes no arguments"));
            }
            cls.borrow().discard_emitted();
            close_cipher_handle(&ctx, &cls.borrow().handle)
        },
    )?;

    define_method(&cls, "update", update_fn, 2)?;
    define_method(&cls, "final", final_fn, 0)?;
    define_method(&cls, "setAAD", set_aad_fn, 1)?;
    define_method(&cls, "setAuthTag", set_tag_fn, 1)?;
    define_method(&cls, "getAuthTag", get_tag_fn, 0)?;
    define_method(&cls, "setAutoPadding", set_padding_fn, 1)?;
    define_method(&cls, "close", close_fn, 0)?;
    define_method(&cls, "dispose", dispose_fn.clone(), 0)?;
    if let Ok(dispose_sym) = crate::vael::symbol_dispose(ctx) {
        let atom = rquickjs::Atom::from_value(ctx.clone(), &dispose_sym)?;
        cls.prop(atom, Property::from(dispose_fn))?;
    }
    freeze_native(ctx, &cls)?;
    super::register_slot_gc(ctx, super::GcSlotKind::Cipher, &cls, id)?;
    slot_guard.id = None;
    Ok((*cls).clone())
}

fn close_cipher_handle(ctx: &Ctx<'_>, handle: &Cell<CipherHandle>) -> Result<()> {
    let mut cur = handle.get();
    if cur.closed {
        return Ok(());
    }
    cur.closed = true;
    handle.set(cur);
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    state.cipher_table.borrow_mut().close(cur.id);
    drop(state);
    super::unregister_slot_gc(ctx, super::GcSlotKind::Cipher, cur.id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use vaeljs_std::crypto::cipher::{CipherBudget, CipherLimits};

    use super::*;

    // A budget failure on update must release buffered bytes, close
    // the table entry, and permanently poison the brand so subsequent
    // update/final fail closed instead of yielding truncated output
    // whose GCM tag still verifies.
    #[test]
    fn buffered_update_budget_failure_releases_and_poisons() {
        let budget = std::sync::Arc::new(CipherBudget::with_limits(4, 8));
        let mut table = CipherTable::new(CipherLimits::default(), std::sync::Arc::clone(&budget));
        let key: [u8; KEY_LEN] = std::array::from_fn(|_| 7);
        let nonce: [u8; 12] = std::array::from_fn(|_| 3);
        let id = table
            .create(
                CipherDirection::Encrypt,
                CipherAlgorithm::Aes256Gcm,
                &key,
                &nonce,
                false,
            )
            .unwrap();
        let brand = CipherBrand {
            handle: Cell::new(CipherHandle {
                id,
                is_encrypt: true,
                is_gcm: true,
                finalized: false,
                closed: false,
            }),
            emitted: std::cell::RefCell::new(Zeroizing::new(Vec::new())),
            budget: std::sync::Arc::clone(&budget),
        };
        buffered_update(&mut table, &brand, id, b"abcd").unwrap();
        assert_eq!(brand.emitted.borrow().len(), 4);
        // 4 retained + 5 new > 8-byte budget: Busy, despite the cipher
        // having advanced on this call.
        assert_eq!(
            buffered_update(&mut table, &brand, id, b"hello")
                .unwrap_err()
                .code(),
            CipherErrorCode::Busy
        );
        assert!(brand.emitted.borrow().is_empty());
        assert!(brand.handle.get().closed);
        assert!(brand.handle.get().finalized);
        assert!(table.is_empty());
        // Previously charged bytes were released on poison.
        budget.charge(8).unwrap();
        budget.release(8);
        // Subsequent update fails closed (brand poisoned, entry closed).
        assert_eq!(
            buffered_update(&mut table, &brand, id, b"again")
                .unwrap_err()
                .code(),
            CipherErrorCode::Closed
        );
    }
}
