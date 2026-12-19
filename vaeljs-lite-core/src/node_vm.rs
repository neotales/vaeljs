//! Same-runtime QuickJS contexts, without initializing any Vael host bindings.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rquickjs::{
    Array, Context, Ctx, Error, Function, Object, Persistent, Result, String as JsString, Value,
    qjs,
};
use rquickjs::{function::This, object::Property};
use vaeljs_node_core::vm::{
    Deadlines, MAX_CONTEXTS, MAX_METADATA_BYTES, MAX_PARAMETERS, MAX_SANDBOX_KEYS,
    MAX_SCRIPT_BYTES, ORIGIN_PREFIX,
};

use crate::node_compat::throw_with_code;

type Roots = Persistent<Function<'static>>;

#[allow(dead_code)] // constructor roots the guest Function for parity
struct Realm {
    sandbox: Persistent<Object<'static>>,
    before: Option<Roots>,
    after: Option<Roots>,
    constructor: Roots,
    owner: Context,
    /// `contextName`/`name` from create options (NVM-12): retained for
    /// diagnostics and used to label script origins for this realm.
    name: String,
    /// `contextOrigin`/`origin` from create options (NVM-12).
    origin_label: String,
}

/// Shared SIGINT-arming state for `breakOnSigint` runs. The depth is
/// reference-counted under this mutex (the same lock the OS signal
/// callback takes before setting the interrupt flag), so nested armed
/// runs cannot drop the subscription, clear the flag, or lose a fired
/// signal while an outer frame is still active, and disarming is
/// serialized against the callback instead of racing it.
struct LiteSigintShared {
    flag: Option<Arc<AtomicBool>>,
    depth: usize,
}

fn lock_sigint_shared(
    shared: &Mutex<LiteSigintShared>,
) -> std::sync::MutexGuard<'_, LiteSigintShared> {
    shared.lock().unwrap_or_else(|err| err.into_inner())
}

/// Runtime userdata contains only an identity (not a strong root into QuickJS).
struct MainContext(NonNull<qjs::JSContext>);

// SAFETY: the pointer is only compared for identity; it does not borrow a
// Ctx or a JS value, and the parent context is held by Runtime.
unsafe impl<'js> rquickjs::JsLifetime<'js> for MainContext {
    type Changed<'to> = MainContext;
}

// Field order matters (NVM-13): dependent roots (`realms`,
// `main_constructor`, `stack_getter`) are declared before `runtime`,
// which is dropped last, and `Drop` below performs the same cleanup as
// `clear()` so dropping a VmState without an explicit clear cannot free
// Persistents after their runtime. `main_ctx` is an owned Context clone
// rather than a raw pointer, eliminating the dangling-pointer invariant.
#[allow(dead_code)] // main_constructor retained for clear()/install parity
pub(super) struct VmState {
    main_ctx: Context,
    main_constructor: RefCell<Option<Roots>>,
    stack_getter: RefCell<Option<Roots>>,
    realms: RefCell<Vec<Rc<Realm>>>,
    pending_realms: Cell<usize>,
    next_origin: Cell<u64>,
    deadlines: Rc<RefCell<Deadlines>>,
    external_interrupt: Box<dyn Fn() -> bool>,
    sigint_shared: Arc<Mutex<LiteSigintShared>>,
    #[cfg(not(target_arch = "wasm32"))]
    sigint_subscription: Mutex<Option<vaeljs_std::os::signals::Subscription>>,
    runtime: rquickjs::Runtime,
}

impl VmState {
    pub(super) fn new(
        runtime: &rquickjs::Runtime,
        context: &Context,
        deadlines: Rc<RefCell<Deadlines>>,
        external_interrupt: Box<dyn Fn() -> bool>,
    ) -> Self {
        Self {
            main_ctx: context.clone(),
            main_constructor: RefCell::new(None),
            stack_getter: RefCell::new(None),
            realms: RefCell::default(),
            pending_realms: Cell::new(0),
            next_origin: Cell::new(0),
            deadlines,
            external_interrupt,
            sigint_shared: Arc::new(Mutex::new(LiteSigintShared {
                flag: None,
                depth: 0,
            })),
            #[cfg(not(target_arch = "wasm32"))]
            sigint_subscription: Mutex::new(None),
            runtime: runtime.clone(),
        }
    }

    fn main_raw(&self) -> NonNull<qjs::JSContext> {
        self.main_ctx.as_raw()
    }

    /// Install the runtime's SIGINT interrupt flag (the same flag the
    /// QuickJS interrupt handler polls when the `repl` feature is on).
    #[allow(dead_code)] // caller is cfg(node-compat, native)-gated
    pub(super) fn set_sigint_flag(&self, flag: Arc<AtomicBool>) {
        lock_sigint_shared(&self.sigint_shared).flag = Some(flag);
    }

    /// Arm SIGINT interruption for one VM run, reference-counted so
    /// nested `breakOnSigint` runs share one OS subscription. Returns
    /// whether arming succeeded: a flag must be installed (absent
    /// when built without the node-compat VM plumbing) and, on native targets, the
    /// OS SIGINT subscription must succeed. Callers fail closed with
    /// `ERR_NOT_IMPLEMENTED` instead of running uninterruptible.
    fn arm_sigint(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (flag, was_zero) = {
                let mut shared = lock_sigint_shared(&self.sigint_shared);
                let Some(flag) = shared.flag.clone() else {
                    return false;
                };
                let was_zero = shared.depth == 0;
                if was_zero {
                    flag.store(false, Ordering::Release);
                }
                shared.depth += 1;
                (flag, was_zero)
            };
            if was_zero {
                let mut subscription = self
                    .sigint_subscription
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                if subscription.is_none() {
                    let shared = Arc::clone(&self.sigint_shared);
                    let flag_cb = Arc::clone(&flag);
                    match vaeljs_std::os::signals::subscribe(
                        vaeljs_std::os::signals::Signal::SigInt,
                        Arc::new(move |_| {
                            let shared = lock_sigint_shared(&shared);
                            if shared.depth > 0 {
                                flag_cb.store(true, Ordering::Release);
                            }
                        }),
                    ) {
                        Ok(sub) => *subscription = Some(sub),
                        Err(_) => {
                            drop(subscription);
                            let mut shared = lock_sigint_shared(&self.sigint_shared);
                            shared.depth = shared.depth.saturating_sub(1);
                            return false;
                        }
                    }
                }
            }
            true
        }
    }

    /// Disarm one arming, serialized under the shared-state mutex
    /// against the signal callback, and return whether SIGINT fired.
    /// The snapshot is taken (and, at depth zero, the flag cleared)
    /// while the lock is held, before the caller inspects the result
    /// or clears the flag, so a late signal can neither poison later
    /// host JS nor be lost. At depth zero the OS subscription is
    /// dropped after the lock is released.
    fn disarm_sigint_snapshot(&self) -> bool {
        let (fired, became_zero) = {
            let mut shared = lock_sigint_shared(&self.sigint_shared);
            if shared.depth > 0 {
                shared.depth -= 1;
            }
            let fired = shared
                .flag
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire));
            let became_zero = shared.depth == 0;
            if became_zero && let Some(flag) = shared.flag.as_ref() {
                flag.store(false, Ordering::Release);
            }
            (fired, became_zero)
        };
        if became_zero {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let subscription = self
                    .sigint_subscription
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .take();
                drop(subscription);
            }
            #[cfg(target_arch = "wasm32")]
            let _ = became_zero;
        }
        fired
    }

    fn disarm_sigint(&self) {
        let _ = self.disarm_sigint_snapshot();
    }

    fn clear_sigint_flag(&self) {
        let shared = lock_sigint_shared(&self.sigint_shared);
        if let Some(flag) = shared.flag.as_ref() {
            flag.store(false, Ordering::Release);
        }
    }

    pub(super) fn clear(&self) {
        self.realms.borrow_mut().clear();
        self.main_constructor.borrow_mut().take();
        self.stack_getter.borrow_mut().take();
    }

    fn find<'js>(&self, ctx: &Ctx<'js>, target: &Value<'js>) -> Option<Rc<Realm>> {
        self.realms.borrow().iter().find_map(|realm| {
            let sandbox = realm.sandbox.clone().restore(ctx).ok()?;
            (sandbox.as_value() == target).then(|| Rc::clone(realm))
        })
    }

    fn target<'js>(&self, ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Option<Rc<Realm>>> {
        if value.is_null() {
            Ok(None)
        } else {
            self.find(ctx, value).map(Some).ok_or_else(|| {
                coded(
                    ctx,
                    "ERR_INVALID_ARG_TYPE",
                    "Expected a contextified sandbox",
                )
            })
        }
    }

    fn create<'js>(
        &self,
        parent: &Ctx<'js>,
        sandbox: Value<'js>,
        name: String,
        origin_label: String,
    ) -> Result<Object<'js>> {
        if let Some(existing) = self.find(parent, &sandbox) {
            return existing.sandbox.clone().restore(parent);
        }
        let _frame = self.enter(parent, 0)?;
        let pending = self.pending_realms.get();
        if self.realms.borrow().len() + pending >= MAX_CONTEXTS {
            return Err(coded(
                parent,
                "ERR_VM_CONTEXT_LIMIT",
                "Too many VM context allocations",
            ));
        }
        let sandbox = if sandbox.is_null() {
            None
        } else {
            Some(sandbox.into_object().ok_or_else(|| {
                coded(parent, "ERR_INVALID_ARG_TYPE", "Expected a sandbox object")
            })?)
        };
        self.pending_realms.set(pending + 1);
        struct Reservation<'a>(&'a Cell<usize>, usize);
        impl Drop for Reservation<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let _reservation = Reservation(&self.pending_realms, pending);
        let owner = new_realm(parent, &self.runtime)?;
        let guest = enter(parent, owner.as_raw());
        let global = guest.globals();
        // QuickJS-NG ships a few optional web conveniences with its standard
        // context. Guests get ECMAScript intrinsics, not the web surface.
        for key in [
            "atob",
            "btoa",
            "DOMException",
            "performance",
            "queueMicrotask",
        ] {
            global.remove(key)?;
        }
        let constructor = Persistent::save(&guest, global.get::<_, Function>("Function")?);
        let (sandbox, before, after) = if let Some(sandbox) = sandbox {
            let bootstrap: Function = eval(
                &guest,
                include_bytes!("node_vm_bridge.js"),
                &self.origin(parent)?,
                false,
            )?
            .into_function()
            .ok_or(Error::Unknown)?;
            let bridge: Object = bootstrap.call((sandbox.clone(), MAX_SANDBOX_KEYS))?;
            let before = Persistent::save(&guest, bridge.get::<_, Function>("before")?);
            let after = Persistent::save(&guest, bridge.get::<_, Function>("after")?);
            (sandbox, Some(before), Some(after))
        } else {
            (global, None, None)
        };
        // Sandbox proxies can reenter context creation through their traps.
        // Keep the first successfully contextified identity if that happens.
        if self.find(parent, sandbox.as_value()).is_some() {
            return Ok(sandbox);
        }
        self.realms.borrow_mut().push(Rc::new(Realm {
            sandbox: Persistent::save(parent, sandbox.clone()),
            before,
            after,
            constructor,
            owner,
            name,
            origin_label,
        }));
        Ok(sandbox)
    }

    fn origin(&self, ctx: &Ctx<'_>) -> Result<std::ffi::CString> {
        let serial = self.next_origin.get();
        self.next_origin.set(
            serial
                .checked_add(1)
                .ok_or_else(|| coded(ctx, "ERR_OUT_OF_RANGE", "VM origin counter exhausted"))?,
        );
        Ok(std::ffi::CString::new(format!("{ORIGIN_PREFIX}{serial}"))
            .expect("numeric resource name"))
    }

    /// Origin for scripts running in `realm`: labels the resource with
    /// the realm's `contextName` (sanitized, truncated) when present so
    /// stack traces identify the guest context (NVM-12). The
    /// `vael-vm:` prefix is preserved so loader confinement applies.
    fn origin_for(&self, ctx: &Ctx<'_>, realm: Option<&Realm>) -> Result<std::ffi::CString> {
        let serial = self.next_origin.get();
        self.next_origin.set(
            serial
                .checked_add(1)
                .ok_or_else(|| coded(ctx, "ERR_OUT_OF_RANGE", "VM origin counter exhausted"))?,
        );
        if let Some(realm) = realm
            && (!realm.name.is_empty() || !realm.origin_label.is_empty())
        {
            let label = if !realm.name.is_empty() {
                &realm.name
            } else {
                &realm.origin_label
            };
            let sanitized: String = label
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                        ch
                    } else {
                        '_'
                    }
                })
                .take(64)
                .collect();
            if !sanitized.is_empty() {
                return Ok(std::ffi::CString::new(format!(
                    "{ORIGIN_PREFIX}ctx:{sanitized}:{serial}"
                ))
                .expect("sanitized resource name"));
            }
        }
        Ok(std::ffi::CString::new(format!("{ORIGIN_PREFIX}{serial}"))
            .expect("numeric resource name"))
    }

    fn enter<'a>(&'a self, ctx: &Ctx<'_>, timeout: u32) -> Result<Frame<'a>> {
        let index = self.deadlines.borrow_mut().push(timeout);
        let index =
            index.ok_or_else(|| coded(ctx, "ERR_VM_RECURSION", "Too many nested VM calls"))?;
        Ok(Frame {
            deadlines: &self.deadlines,
            index,
            popped: false,
        })
    }

    fn stack_getter<'js>(&self, ctx: &Ctx<'js>) -> Result<Function<'js>> {
        let root = self.stack_getter.borrow().clone().ok_or(Error::Unknown)?;
        root.restore(ctx)
    }
}

impl Drop for VmState {
    fn drop(&mut self) {
        // Release all QuickJS roots while the runtime field is still
        // alive (it is also declared last, so field-order drop agrees).
        self.clear();
        self.disarm_sigint();
    }
}

struct Frame<'a> {
    deadlines: &'a RefCell<Deadlines>,
    index: usize,
    popped: bool,
}

impl Frame<'_> {
    fn pop(&mut self) -> bool {
        self.popped = true;
        self.deadlines.borrow_mut().pop(self.index)
    }
}

impl Drop for Frame<'_> {
    fn drop(&mut self) {
        if !self.popped {
            self.pop();
        }
    }
}

fn coded(ctx: &Ctx<'_>, code: &'static str, message: &str) -> Error {
    throw_with_code(ctx, None, Some(code), message)
}

fn new_realm(parent: &Ctx<'_>, runtime: &rquickjs::Runtime) -> Result<Context> {
    // SAFETY: the caller holds the parent's runtime lock through the active
    // Ctx. JS_NewContext takes no Rust lock and transfers one owned reference.
    let context = unsafe {
        NonNull::new(qjs::JS_NewContext(qjs::JS_GetRuntime(
            parent.as_raw().as_ptr(),
        )))
    }
    .ok_or(Error::Allocation)?;
    // SAFETY: the supplied runtime is the one that created parent; from_raw
    // takes the sole context reference and installs rquickjs' ContextOpaque.
    Ok(unsafe { Context::from_raw(context, runtime.clone()) })
}

fn enter<'js>(parent: &Ctx<'js>, raw: NonNull<qjs::JSContext>) -> Ctx<'js> {
    // SAFETY: raw is rooted by the runtime (main) or a locally held Realm;
    // Ctx::from_raw duplicates its reference with the active lock lifetime.
    unsafe {
        assert_eq!(
            qjs::JS_GetRuntime(parent.as_raw().as_ptr()),
            qjs::JS_GetRuntime(raw.as_ptr())
        );
        Ctx::from_raw(raw)
    }
}

fn bounded<'js>(
    ctx: &Ctx<'js>,
    value: JsString<'js>,
    limit: usize,
) -> Result<rquickjs::CString<'js>> {
    // SAFETY: reading the virtual own length of a primitive string cannot
    // run JS. Check the UTF-16 lower bound before allocating a UTF-8 copy.
    let length = unsafe {
        let raw = qjs::JS_GetPropertyStr(
            ctx.as_raw().as_ptr(),
            value.as_value().as_raw(),
            c"length".as_ptr(),
        );
        Value::from_raw(ctx.clone(), raw)
    };
    if length.is_exception() {
        return Err(Error::Exception);
    }
    let too_large = || {
        coded(
            ctx,
            "ERR_OUT_OF_RANGE",
            "VM source or metadata exceeds its byte limit",
        )
    };
    if length.as_int().is_none_or(|length| length as usize > limit) {
        return Err(too_large());
    }
    let text = value.to_cstring()?;
    if text.len() > limit {
        Err(too_large())
    } else {
        Ok(text)
    }
}

fn eval<'js>(
    ctx: &Ctx<'js>,
    code: &[u8],
    origin: &std::ffi::CStr,
    check: bool,
) -> Result<Value<'js>> {
    // Unlike CString::new, this preserves embedded NULs for the parser.
    let mut input = Vec::with_capacity(code.len() + 1);
    input.extend_from_slice(code);
    input.push(0);
    let flags = qjs::JS_EVAL_TYPE_GLOBAL
        | if check {
            qjs::JS_EVAL_FLAG_COMPILE_ONLY
        } else {
            0
        };
    // SAFETY: input and origin are NUL-terminated, live through JS_Eval, and
    // the returned owned value is transferred to Value exactly once.
    let value = unsafe {
        let raw = qjs::JS_Eval(
            ctx.as_raw().as_ptr(),
            input.as_ptr().cast(),
            code.len() as _,
            origin.as_ptr(),
            flags as i32,
        );
        Value::from_raw(ctx.clone(), raw)
    };
    if value.is_exception() {
        Err(Error::Exception)
    } else {
        Ok(value)
    }
}

/// Owned `JS_WriteObject` result. The buffer is allocated by QuickJS
/// with `js_malloc` and must be returned through `js_free`; this guard
/// does so on drop, including on the early-return verification paths.
struct WrittenBytecode {
    ctx: *mut qjs::JSContext,
    buf: *mut u8,
    len: usize,
}

impl WrittenBytecode {
    /// Serialize `value` with bytecode kept and debug/source info
    /// stripped. With debug stripped, `JS_WriteFunctionTag` writes the
    /// outer function's byte code last, so the outer byte code is the
    /// trailing `byte_code_len` bytes of the result.
    fn write(ctx: &Ctx<'_>, value: &Value<'_>) -> Option<Self> {
        let mut len = std::mem::MaybeUninit::uninit();
        // SAFETY: `value` is a live compiled function bytecode owned by
        // the caller; `JS_WriteObject` borrows it (const) and allocates
        // the result buffer, transferred to the guard exactly once.
        let buf = unsafe {
            qjs::JS_WriteObject(
                ctx.as_raw().as_ptr(),
                len.as_mut_ptr(),
                value.as_raw(),
                (qjs::JS_WRITE_OBJ_BYTECODE
                    | qjs::JS_WRITE_OBJ_STRIP_DEBUG
                    | qjs::JS_WRITE_OBJ_STRIP_SOURCE) as i32,
            )
        };
        if buf.is_null() {
            return None;
        }
        // SAFETY: on success the size out-parameter was initialized.
        let len = unsafe { len.assume_init() } as usize;
        Some(Self {
            ctx: ctx.as_raw().as_ptr(),
            buf,
            len,
        })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the guard owns `len` initialized bytes until drop.
        unsafe { std::slice::from_raw_parts(self.buf, self.len) }
    }
}

impl Drop for WrittenBytecode {
    fn drop(&mut self) {
        if !self.buf.is_null() {
            // SAFETY: `buf` came from `JS_WriteObject` for this context
            // and has not been freed yet.
            unsafe { qjs::js_free(self.ctx, self.buf.cast()) };
        }
    }
}

/// One `JSVarDef` entry as serialized by `JS_WriteFunctionTag`.
#[derive(PartialEq)]
struct BcVarDef {
    atom: u32,
    scope_level: u32,
    scope_next_plus_one: u32,
    flags: u8,
    captured_idx: Option<u32>,
}

/// The outer header of a serialized `BC_TAG_FUNCTION_BYTECODE` value,
/// in `JS_WriteFunctionTag` field order (quickjs.c): flags (u16 LE),
/// strict-mode byte, func-name atom, then LEB128 `arg_count`,
/// `var_count`, `defined_arg_count`, `stack_size`, `var_ref_count`,
/// `closure_var_count`, `cpool_count`, `byte_code_len`, the vardef
/// count and entries, and finally the closure-var entries. The
/// constant-pool entries follow; the byte code itself is written
/// after them (see [`WrittenBytecode::write`]).
#[derive(PartialEq)]
struct OuterBcHeader {
    flags: u16,
    strict: u8,
    func_name_atom: u32,
    arg_count: u32,
    var_count: u32,
    defined_arg_count: u32,
    stack_size: u32,
    var_ref_count: u32,
    closure_var_count: u32,
    cpool_count: u32,
    byte_code_len: u32,
    vardefs: Vec<BcVarDef>,
    closure_vars: Vec<(u32, u32, u32)>,
}

/// Cursor over a serialized bytecode buffer; every read is bounds
/// checked and any overflow or truncation fails closed (`None`).
struct BcCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> BcCursor<'a> {
    fn u8(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.pos)?;
        self.pos += 1;
        Some(byte)
    }

    fn leb128(&mut self) -> Option<u32> {
        let mut value: u32 = 0;
        let mut shift = 0u32;
        loop {
            let byte = self.u8()?;
            if shift >= 32 {
                return None;
            }
            value |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
            shift += 7;
        }
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        self.pos = self.pos.checked_add(count)?;
        if self.pos > self.bytes.len() {
            return None;
        }
        Some(())
    }
}

/// Parse the atoms prefix and the outer function header of a
/// `JS_WriteObject` buffer produced with
/// [`WrittenBytecode::write`]. The buffer is
/// `version || checksum || atom_count || atoms || object`, where each
/// atom entry is either a const-atom marker (`>= 0x80`) or a type byte
/// followed by a length-prefixed string (see `JS_WriteObjectAtoms` and
/// `JS_WriteString` in quickjs.c).
fn parse_outer_header(bytes: &[u8]) -> Option<OuterBcHeader> {
    let mut cursor = BcCursor { bytes, pos: 0 };
    // BC_VERSION (29) and the 4-byte checksum.
    if cursor.u8()? != 29 {
        return None;
    }
    cursor.skip(4)?;
    let atom_count = cursor.leb128()?;
    for _ in 0..atom_count {
        let marker = cursor.u8()?;
        if marker & 0x80 != 0 {
            // Const atom: a single byte below 0xC0, otherwise a
            // following LEB128 high part.
            if marker & 0x40 != 0 {
                cursor.leb128()?;
            }
        } else {
            // Dynamic atom: type byte, then a BC string.
            let encoded_len = cursor.leb128()?;
            let char_count = (encoded_len >> 1) as usize;
            let byte_count = if encoded_len & 1 == 1 {
                char_count.checked_mul(2)?
            } else {
                char_count
            };
            cursor.skip(byte_count)?;
        }
    }
    // BC_TAG_FUNCTION_BYTECODE.
    if cursor.u8()? != 12 {
        return None;
    }
    let flags_low = u32::from(cursor.u8()?);
    let flags = (flags_low | u32::from(cursor.u8()?) << 8) as u16;
    let strict = cursor.u8()?;
    let func_name_atom = cursor.leb128()?;
    let arg_count = cursor.leb128()?;
    let var_count = cursor.leb128()?;
    let defined_arg_count = cursor.leb128()?;
    let stack_size = cursor.leb128()?;
    let var_ref_count = cursor.leb128()?;
    let closure_var_count = cursor.leb128()?;
    let cpool_count = cursor.leb128()?;
    let byte_code_len = cursor.leb128()?;
    let vardef_count = cursor.leb128()?;
    let mut vardefs = Vec::new();
    for _ in 0..vardef_count {
        let atom = cursor.leb128()?;
        let scope_level = cursor.leb128()?;
        let scope_next_plus_one = cursor.leb128()?;
        let vardef_flags = cursor.u8()?;
        // Vardef flags pack var_kind (bits 0..4), is_const (bit 4),
        // is_lexical (bit 5) and is_captured (bit 6); a captured vardef
        // is followed by its var-ref index.
        let captured_idx = if vardef_flags & 0x40 != 0 {
            Some(cursor.leb128()?)
        } else {
            None
        };
        vardefs.push(BcVarDef {
            atom,
            scope_level,
            scope_next_plus_one,
            flags: vardef_flags,
            captured_idx,
        });
    }
    let mut closure_vars = Vec::new();
    for _ in 0..closure_var_count {
        let atom = cursor.leb128()?;
        let var_idx = cursor.leb128()?;
        let closure_flags = cursor.leb128()?;
        closure_vars.push((atom, var_idx, closure_flags));
    }
    Some(OuterBcHeader {
        flags,
        strict,
        func_name_atom,
        arg_count,
        var_count,
        defined_arg_count,
        stack_size,
        var_ref_count,
        closure_var_count,
        cpool_count,
        byte_code_len,
        vardefs,
        closure_vars,
    })
}

/// Byte-for-byte outer proof: `suspect` has exactly the outer header
/// and trailing outer byte code of the clean empty template. The
/// script-level function therefore does nothing but create and return
/// its single constant-pool closure; a body that closed the wrapper
/// and added operators, calls, property accesses or assignments at
/// script level necessarily changes the header (`cpool_count`,
/// `stack_size`, `byte_code_len`, ...) or those trailing bytes.
fn outer_bytecode_matches(suspect: &[u8], template: &[u8]) -> bool {
    let (Some(suspect_header), Some(template_header)) =
        (parse_outer_header(suspect), parse_outer_header(template))
    else {
        return false;
    };
    if suspect_header != template_header {
        return false;
    }
    let byte_code_len = suspect_header.byte_code_len as usize;
    if suspect.len() < byte_code_len || template.len() < byte_code_len {
        return false;
    }
    suspect[suspect.len() - byte_code_len..] == template[template.len() - byte_code_len..]
}

fn wrapped_function_source(params: &[String], body: &[u8]) -> Vec<u8> {
    let mut wrapped: Vec<u8> = Vec::with_capacity(body.len() + 64);
    wrapped.extend_from_slice(b"(function(");
    for (index, param) in params.iter().enumerate() {
        if index > 0 {
            wrapped.push(b',');
        }
        wrapped.extend_from_slice(param.as_bytes());
    }
    wrapped.extend_from_slice(b"){\n");
    wrapped.extend_from_slice(body);
    wrapped.extend_from_slice(b"\n})");
    wrapped
}

/// Compile `(function(<params>){\n<body>\n})` under `filename` and
/// return the constructed function, proving first -- with zero code
/// executed -- that `body` cannot break out of the wrapper. A
/// compile-only declaration parse is not enough: a body such as
/// `} + (globalThis.pwned = 1) && function(){` is a complete function
/// declaration followed by an expression statement in declaration
/// context, so it parses there yet executes the assignment at script
/// level when spliced into the wrapped script. Instead the wrapped
/// script is compiled with `JS_EVAL_FLAG_COMPILE_ONLY`, its outer
/// bytecode is compared byte-for-byte against the clean empty
/// template `(function(<params>){\n\n})` (see
/// [`outer_bytecode_matches`]), and only a proven-clean compilation
/// is executed, via `JS_EvalFunction` on the already-compiled value,
/// which creates and returns the single closure. Parameters reach
/// here only as validated simple identifiers.
pub(crate) fn eval_function_with_filename<'js>(
    ctx: &Ctx<'js>,
    params: &[String],
    body: &[u8],
    filename: &std::ffi::CStr,
) -> Result<Value<'js>> {
    let wrapped = wrapped_function_source(params, body);
    let template_source = wrapped_function_source(params, b"");
    let compiled = eval(ctx, &wrapped, filename, true)?;
    let template = eval(ctx, &template_source, filename, true)?;
    let suspect_written = WrittenBytecode::write(ctx, &compiled);
    let template_written = WrittenBytecode::write(ctx, &template);
    let verified = match (&suspect_written, &template_written) {
        (Some(suspect), Some(template)) => {
            outer_bytecode_matches(suspect.bytes(), template.bytes())
        }
        _ => false,
    };
    drop(template_written);
    drop(template);
    if !verified {
        // Free the compiled bytecode without executing it.
        drop(compiled);
        if ctx.has_exception() {
            ctx.catch();
        }
        // SAFETY: the format is a plain literal with no placeholders,
        // and the throw replaces any exception cleared above.
        unsafe {
            qjs::JS_ThrowSyntaxError(ctx.as_raw().as_ptr(), c"Invalid function body".as_ptr());
        }
        return Err(Error::Exception);
    }
    // `JS_EvalFunction` consumes the bytecode reference it is given,
    // so dup the verified value first and let the original `Value`
    // drop normally afterwards (forgetting it would also leak the
    // dup'd `JSContext` reference inside its `Ctx`).
    // SAFETY: `compiled` is the verified compile-only result above;
    // the dup'd reference is transferred to `JS_EvalFunction`, and
    // the returned owned value is transferred to `Value` exactly once.
    let value = unsafe {
        let dup = qjs::JS_DupValue(ctx.as_raw().as_ptr(), compiled.as_raw());
        let raw_value = qjs::JS_EvalFunction(ctx.as_raw().as_ptr(), dup);
        Value::from_raw(ctx.clone(), raw_value)
    };
    drop(compiled);
    if value.is_exception() {
        Err(Error::Exception)
    } else {
        Ok(value)
    }
}

fn sync(ctx: &Ctx<'_>, root: Option<&Roots>) -> Result<()> {
    if let Some(root) = root {
        root.clone().restore(ctx)?.call::<_, ()>(())?;
    }
    Ok(())
}

fn evaluate<'js>(
    ctx: &Ctx<'js>,
    code: &[u8],
    origin: &std::ffi::CStr,
    realm: Option<&Realm>,
) -> Result<Value<'js>> {
    sync(ctx, realm.and_then(|realm| realm.before.as_ref()))?;
    let after = realm.and_then(|realm| realm.after.as_ref());
    match eval(ctx, code, origin, false) {
        Ok(value) => {
            sync(ctx, after)?;
            Ok(value)
        }
        Err(Error::Exception) if after.is_some() => {
            let error = ctx.catch();
            // SAFETY: error is live under this runtime lock.
            if !unsafe { qjs::JS_IsUncatchableError(error.as_raw()) } && sync(ctx, after).is_err() {
                // Cleanup must not replace the original script exception.
                // An uncatchable cleanup interruption still belongs to the
                // runtime and must be propagated.
                let cleanup = ctx.catch();
                if unsafe { qjs::JS_IsUncatchableError(cleanup.as_raw()) } {
                    return Err(ctx.throw(cleanup));
                }
            }
            Err(ctx.throw(error))
        }
        Err(error) => Err(error),
    }
}

struct DisplayOptions<'js> {
    filename: JsString<'js>,
    line: i32,
    column: i32,
    enabled: bool,
}

impl<'js> DisplayOptions<'js> {
    fn read(ctx: &Ctx<'js>, filename: JsString<'js>, options: Array<'js>) -> Result<Self> {
        bounded(ctx, filename.clone(), MAX_METADATA_BYTES)?;
        Ok(Self {
            filename,
            line: options.get(0)?,
            column: options.get(1)?,
            enabled: options.get(2)?,
        })
    }

    fn annotate<T>(
        &self,
        vm: &VmState,
        ctx: &Ctx<'js>,
        result: Result<T>,
        resource: &str,
        wrapper_lines: i64,
    ) -> Result<T> {
        if !self.enabled || !matches!(result, Err(Error::Exception)) || !ctx.has_exception() {
            return result;
        }
        let error = ctx.catch();
        // SAFETY: this is the live exception from this entered runtime.
        if unsafe { qjs::JS_IsError(error.as_raw()) && !qjs::JS_IsUncatchableError(error.as_raw()) }
            && let Some(object) = error.as_object()
            && let Err(Error::Exception) = self.attach(vm, ctx, object, resource, wrapper_lines)
        {
            // Never replace the original exception with a diagnostic error.
            ctx.catch();
        }
        Err(ctx.throw(error))
    }

    fn attach(
        &self,
        vm: &VmState,
        ctx: &Ctx<'js>,
        error: &Object<'js>,
        resource: &str,
        wrapper_lines: i64,
    ) -> Result<()> {
        if has_own(ctx, error, c"vmLocation")? {
            return Ok(());
        }
        // QuickJS stores genuine Errors' stack in [[ErrorData]]. Call the
        // boot-captured native accessor, not any user-supplied `.stack`.
        let stack: Value = vm.stack_getter(ctx)?.call((This(error.clone()),))?;
        let Some(stack) = stack.into_string() else {
            return Ok(());
        };
        let stack = bounded(ctx, stack, 16 * 1024)?.validate()?;
        let frame = stack.as_str().lines().find_map(|line| {
            let frame = line.trim().strip_prefix("at ")?;
            let source = frame
                .rsplit_once(" (")
                .and_then(|(_, suffix)| suffix.strip_suffix(')'))
                .unwrap_or(frame);
            let (line, column) = source
                .strip_prefix(resource)?
                .strip_prefix(':')?
                .split_once(':')?;
            Some((
                i64::from(line.parse::<i32>().ok()?),
                i64::from(column.parse::<i32>().ok()?),
            ))
        });
        if let Some((line, column)) = frame {
            let line = line - wrapper_lines;
            let location = Object::new(ctx.clone())?;
            location.prop(
                "filename",
                Property::from(self.filename.clone()).enumerable(),
            )?;
            location.prop(
                "line",
                Property::from((line + i64::from(self.line)) as f64).enumerable(),
            )?;
            let column = column + if line == 1 { i64::from(self.column) } else { 0 };
            location.prop("column", Property::from(column as f64).enumerable())?;
            error.prop("vmLocation", Property::from(location).configurable())?;
        }
        Ok(())
    }
}

/// Keep the diagnostic read separate from authorization and avoid running an
/// accessor installed on the error or its prototypes.
fn has_own(ctx: &Ctx<'_>, object: &Object<'_>, key: &std::ffi::CStr) -> Result<bool> {
    // SAFETY: caller passed a real Error, not a Proxy. We only need property
    // presence, not descriptor values; the created atom is freed once.
    unsafe {
        let raw = ctx.as_raw().as_ptr();
        let atom = qjs::JS_NewAtom(raw, key.as_ptr());
        if atom == qjs::JS_ATOM_NULL {
            return Err(Error::Exception);
        }
        let status =
            qjs::JS_GetOwnProperty(raw, std::ptr::null_mut(), object.as_value().as_raw(), atom);
        qjs::JS_FreeAtom(raw, atom);
        if status < 0 {
            Err(Error::Exception)
        } else {
            Ok(status > 0)
        }
    }
}

fn state(ctx: &Ctx<'_>, handle: &Weak<VmState>) -> Result<Rc<VmState>> {
    handle
        .upgrade()
        .ok_or_else(|| coded(ctx, "ERR_INVALID_STATE", "VM runtime has closed"))
}

pub(super) fn install<'js>(ctx: &Ctx<'js>, host: &Object<'js>, vm: &Rc<VmState>) -> Result<()> {
    ctx.store_userdata(MainContext(ctx.as_raw()))
        .map_err(|_| Error::Unknown)?;
    *vm.main_constructor.borrow_mut() = Some(Persistent::save(
        ctx,
        ctx.globals().get::<_, Function>("Function")?,
    ));
    *vm.stack_getter.borrow_mut() = Some(Persistent::save(
        ctx,
        ctx.eval::<Function, _>("Object.getOwnPropertyDescriptor(Error.prototype, 'stack').get")?,
    ));
    let handle = Rc::downgrade(vm);
    host.set(
        "vmIsContext",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, value: Value<'js>| {
            Ok::<_, Error>(state(&ctx, &handle)?.find(&ctx, &value).is_some())
        })?,
    )?;
    let handle = Rc::downgrade(vm);
    host.set(
        "vmCreate",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  sandbox: Value<'js>,
                  name: JsString<'js>,
                  origin: JsString<'js>| {
                let name_c = bounded(&ctx, name, MAX_METADATA_BYTES)?;
                let origin_c = bounded(&ctx, origin, MAX_METADATA_BYTES)?;
                let name = String::from_utf8_lossy(name_c.as_bytes()).into_owned();
                let origin_label = String::from_utf8_lossy(origin_c.as_bytes()).into_owned();
                state(&ctx, &handle)?.create(&ctx, sandbox, name, origin_label)
            },
        )?,
    )?;
    let handle = Rc::downgrade(vm);
    host.set(
        "vmCheck",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  source: JsString<'js>,
                  display: JsString<'js>,
                  options: Array<'js>| {
                let vm = state(&ctx, &handle)?;
                let _frame = vm.enter(&ctx, 0)?;
                let display = DisplayOptions::read(&ctx, display, options)?;
                let code = bounded(&ctx, source, MAX_SCRIPT_BYTES)?;
                let target = enter(&ctx, vm.main_raw());
                let origin = vm.origin(&ctx)?;
                let result = eval(&target, code.as_bytes(), &origin, true);
                display.annotate(&vm, &target, result, origin.to_str().unwrap(), 0)?;
                Ok::<_, Error>(())
            },
        )?,
    )?;
    let handle = Rc::downgrade(vm);
    host.set(
        "vmRun",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  source: JsString<'js>,
                  display: JsString<'js>,
                  options: Array<'js>,
                  target: Value<'js>,
                  timeout: u32,
                  sigint: bool| {
                let vm = state(&ctx, &handle)?;
                let display = DisplayOptions::read(&ctx, display, options)?;
                let code = bounded(&ctx, source, MAX_SCRIPT_BYTES)?;
                let realm = vm.target(&ctx, &target)?;
                let guest = enter(
                    &ctx,
                    realm
                        .as_ref()
                        .map_or(vm.main_raw(), |realm| realm.owner.as_raw()),
                );
                let origin = vm.origin_for(&ctx, realm.as_deref())?;
                // Fail closed when breakOnSigint cannot actually be
                // honored (no interrupt flag in this build, or the OS
                // SIGINT subscription failed) instead of silently
                // running a loop the user asked to be interruptible.
                let sigint_armed = if sigint {
                    if vm.arm_sigint() {
                        true
                    } else {
                        return Err(coded(
                            &ctx,
                            "ERR_NOT_IMPLEMENTED",
                            "breakOnSigint is not available in this build (SIGINT interruption is not installed)",
                        ));
                    }
                } else {
                    false
                };
                let mut frame = match vm.enter(&ctx, timeout) {
                    Ok(frame) => frame,
                    Err(err) => {
                        if sigint_armed {
                            vm.disarm_sigint();
                        }
                        return Err(err);
                    }
                };
                let result = evaluate(&guest, code.as_bytes(), &origin, realm.as_deref());
                // Disarm (serialized against the signal callback)
                // before inspecting whether SIGINT fired or clearing
                // the shared flag, so a signal arriving between the
                // script returning and the flag clear cannot poison
                // later host JS.
                let interrupted = sigint_armed && vm.disarm_sigint_snapshot();
                if interrupted {
                    vm.clear_sigint_flag();
                }
                if frame.pop() && !(vm.external_interrupt)() {
                    if guest.has_exception() {
                        guest.catch();
                    }
                    return Err(coded(
                        &ctx,
                        "ERR_SCRIPT_EXECUTION_TIMEOUT",
                        "Script execution timed out",
                    ));
                }
                if interrupted && !(vm.external_interrupt)() {
                    if guest.has_exception() {
                        guest.catch();
                    }
                    vm.clear_sigint_flag();
                    return Err(coded(
                        &ctx,
                        "ERR_SCRIPT_EXECUTION_INTERRUPTED",
                        "Script execution was interrupted by \"SIGINT\"",
                    ));
                }
                display.annotate(&vm, &guest, result, origin.to_str().unwrap(), 0)
            },
        )?,
    )?;
    let handle = Rc::downgrade(vm);
    host.set(
        "vmCompileFunction",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>,
                  body: JsString<'js>,
                  display: JsString<'js>,
                  options: Array<'js>,
                  target: Value<'js>,
                  params: Array<'js>,
                  extensions: Array<'js>| {
                let vm = state(&ctx, &handle)?;
                let _frame = vm.enter(&ctx, 0)?;
                let display = DisplayOptions::read(&ctx, display, options)?;
                let mut remaining =
                    MAX_SCRIPT_BYTES - bounded(&ctx, body.clone(), MAX_SCRIPT_BYTES)?.len();
                if !extensions.is_empty() {
                    return Err(coded(
                        &ctx,
                        "ERR_NOT_IMPLEMENTED",
                        "QuickJS does not support context extensions",
                    ));
                }
                let count = params.len();
                if count > MAX_PARAMETERS {
                    return Err(coded(
                        &ctx,
                        "ERR_OUT_OF_RANGE",
                        "Too many VM function parameters",
                    ));
                }
                let realm = vm.target(&ctx, &target)?;
                let guest = enter(
                    &ctx,
                    realm
                        .as_ref()
                        .map_or(vm.main_raw(), |realm| realm.owner.as_raw()),
                );
                sync(
                    &guest,
                    realm.as_ref().and_then(|realm| realm.before.as_ref()),
                )?;
                // Compile via JS_Eval under a `vael-vm:` origin instead of
                // the intrinsic Function constructor (which QuickJS names
                // `<input>`). The distinct origin is what the loader
                // denies for dynamic import, so escaped compiled
                // functions stay confined indefinitely. The body is
                // wrapped in a function expression; a leading
                // `"use strict"` in the body remains the wrapper's
                // directive, matching Function constructor semantics.
                let mut param_names: Vec<String> = Vec::with_capacity(count);
                for index in 0..count {
                    let param = params.get::<JsString>(index)?;
                    remaining -= bounded(&ctx, param.clone(), remaining)?.len();
                    param_names.push(param.to_string()?);
                }
                let body_code = bounded(&ctx, body.clone(), MAX_SCRIPT_BYTES)?;
                let origin = vm.origin_for(&ctx, realm.as_deref())?;
                // Compile-only outer-bytecode proof (see
                // `eval_function_with_filename`): a body such as
                // `} + (evil()) && function(){` parses as a complete
                // function followed by an expression statement, so a
                // declaration parse cannot reject it, but it changes
                // the script-level outer bytecode and is rejected
                // before anything executes.
                let result: Result<Function<'js>> = eval_function_with_filename(
                    &guest,
                    &param_names,
                    body_code.as_bytes(),
                    &origin,
                )
                .and_then(|value| value.into_function().ok_or(Error::Unknown));
                // The wrapper adds one line before the user's body.
                display.annotate(&vm, &guest, result, origin.to_str().unwrap(), 1)
            },
        )?,
    )?;
    Ok(())
}

pub(super) fn foreign_context(ctx: &Ctx<'_>) -> bool {
    ctx.userdata::<MainContext>()
        .is_some_and(|main| main.0 != ctx.as_raw())
}

pub(super) fn import_denied(ctx: &Ctx<'_>) -> Error {
    coded(
        ctx,
        "ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING",
        "Dynamic import is not available to VM code",
    )
}
