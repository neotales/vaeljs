//! Thread-checked libffi closures for `registerCallback`.
//!
//! A libffi closure is a native function pointer that C code may call at any
//! time from any thread. The trampoline therefore checks the owner thread
//! before doing anything that could touch V8 or QuickJS. A foreign-thread call
//! writes zeroed return storage and records a diagnostic; it never enters the
//! engine.
//!
//! Unregistered closures are kept allocated until the runtime drops. That
//! deliberately trades a bounded amount of memory for use-after-free safety if
//! C code retained a pointer after `unregisterCallback`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, ThreadId};

use libffi::low::{ffi_arg, ffi_cif, ffi_sarg};
use libffi::middle::{Cif, Closure};

use crate::error::{FfiError, Result};
use crate::types::{FfiSignature, FfiType, FfiValue};

/// Number of active callbacks accepted by [`CallbackRegistry`].
pub const MAX_ACTIVE_CALLBACKS: usize = 256;

/// Backstop bound on closure allocations kept alive to make stale C
/// pointers harmless.
///
/// Unregistered slots return to a per-signature free list and are reused
/// by later registrations with the same signature, so the live bound is
/// the *active* cap ([`MAX_ACTIVE_CALLBACKS`]) plus distinct-signature
/// churn (NFFI-10). This large backstop only trips on pathological
/// signature churn while slots stay busy.
pub const MAX_RETAINED_CALLBACKS: usize = 65536;

/// A JavaScript callback handler invoked by a libffi trampoline.
pub type CallbackHandler = Box<dyn Fn(&[FfiValue]) -> Result<FfiValue>>;

/// 16-byte scratch storage libffi writes the C return value into.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct RetBuf(pub [u8; 16]);

/// Engine-level handler shared with the trampoline for the duration of one
/// call. Cloning it out of the slot keeps `RefCell` borrows from spanning
/// engine call frames, so a handler may unregister itself or close its
/// library without a `BorrowMutError` unwinding through C/C++.
type SharedCallbackHandler = Arc<dyn Fn(&[FfiValue]) -> Result<FfiValue>>;

/// Cross-thread header of a [`CallbackSlot`]: the only part a libffi
/// trampoline may touch before the owner-thread check.
///
/// libffi may invoke the closure from any thread, so the userdata the
/// trampoline receives must be genuinely `Sync`. Every field here is
/// atomic or immutable after creation; the `!Sync` handler/signature
/// live behind this header in [`CallbackSlot`] and are dereferenced
/// only after the header proves the call is on the owner thread
/// (NFFI-03).
#[repr(C)]
pub struct CallbackHeader {
    owner_thread: ThreadId,
    active: AtomicBool,
    wrong_thread_calls: AtomicUsize,
}

// SAFETY: `owner_thread` is immutable after creation and the other
// fields are atomic, so sharing `&CallbackHeader` across threads cannot
// race. This is a type-level guarantee, replacing the previous
// runtime-only invariant on the `!Sync` slot.
unsafe impl Sync for CallbackHeader {}

/// The JavaScript-side callback plus its thread and signature metadata.
///
/// `#[repr(C)]` with `header` first: the trampoline reconstructs
/// `&CallbackSlot` from `&CallbackHeader` (offset 0) only after the
/// owner-thread check passes, i.e. only ever on the owner thread.
#[repr(C)]
pub struct CallbackSlot {
    header: CallbackHeader,
    signature: FfiSignature,
    handler: RefCell<Option<SharedCallbackHandler>>,
    refs: AtomicUsize,
    owner_lib: Cell<Option<u64>>,
}

/// A registered closure plus its owned userdata allocation.
struct CallbackEntry {
    code: u64,
    closure: Option<Closure<'static>>,
    slot: *mut CallbackSlot,
}

impl Drop for CallbackEntry {
    fn drop(&mut self) {
        // Drop libffi's trampoline before freeing the userdata it points at.
        self.closure.take();
        if !self.slot.is_null() {
            // SAFETY: `slot` was created with Box::into_raw in `register` and
            // is freed exactly once here.
            unsafe { drop(Box::from_raw(self.slot)) };
            self.slot = ptr::null_mut();
        }
    }
}

/// Registry of active and retained libffi closures.
#[derive(Default)]
pub struct CallbackRegistry {
    entries: Vec<CallbackEntry>,
    active: HashMap<u64, usize>,
    /// Indices of inactive entries available for reuse by a later
    /// registration with the same signature (NFFI-10).
    free: Vec<usize>,
}

impl std::fmt::Debug for CallbackRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallbackRegistry")
            .field("active", &self.active.len())
            .field("allocated", &self.entries.len())
            .finish()
    }
}

impl CallbackRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of currently registered callbacks.
    #[must_use]
    pub fn active_len(&self) -> usize {
        self.active.len()
    }

    /// Returns the number of closure allocations retained for UAF safety.
    #[must_use]
    pub fn allocated_len(&self) -> usize {
        self.entries.len()
    }

    /// Registers a callback and returns its native code pointer.
    ///
    /// # Errors
    ///
    /// Returns [`FfiError::TooManyCallbacks`] when the active or retained
    /// bound is reached, or [`FfiError::CallFailed`] when libffi cannot build
    /// the closure.
    pub fn register(
        &mut self,
        signature: FfiSignature,
        owner_lib: Option<u64>,
        handler: CallbackHandler,
    ) -> Result<u64> {
        if self.active.len() >= MAX_ACTIVE_CALLBACKS {
            return Err(FfiError::TooManyCallbacks);
        }
        // Reuse an inactive slot with the same signature: the code
        // pointer stays valid (stale C pointers may invoke the new
        // handler, the documented pooling trade-off), and the retained
        // allocation count stays bounded by concurrent signatures
        // instead of lifetime registrations (NFFI-10).
        if let Some(position) = self.free.iter().rposition(|&index| {
            // SAFETY: the slot is retained by `entries` until registry drop.
            unsafe { (*self.entries[index].slot).signature == signature }
        }) {
            let index = self.free.remove(position);
            let entry = &self.entries[index];
            let code = entry.code;
            // SAFETY: the slot is retained by `entries`; registration runs
            // on the owner thread, which exclusively owns handler mutation.
            // Shared borrow only (C2): a `&'static CallbackHeader` may
            // be live in libffi, so never construct a mutable slot reference
            // overlapping it. `owner_lib` is interior-mutable `Cell`;
            // registration runs on the owner thread.
            let slot = unsafe { &*entry.slot };
            slot.owner_lib.set(owner_lib);
            slot.refs.store(0, Ordering::Release);
            *slot.handler.borrow_mut() = Some(Arc::from(handler));
            slot.header.active.store(true, Ordering::Release);
            self.active.insert(code, index);
            return Ok(code);
        }
        if self.entries.len() >= MAX_RETAINED_CALLBACKS {
            return Err(FfiError::TooManyCallbacks);
        }

        let cif = Cif::try_new(signature.ffi_argument_types(), signature.ffi_return_type())
            .map_err(|error| FfiError::CallFailed(format!("libffi: {error:?}")))?;

        let slot = Box::new(CallbackSlot {
            header: CallbackHeader {
                owner_thread: thread::current().id(),
                active: AtomicBool::new(true),
                wrong_thread_calls: AtomicUsize::new(0),
            },
            signature,
            handler: RefCell::new(Some(Arc::from(handler))),
            refs: AtomicUsize::new(0),
            owner_lib: Cell::new(owner_lib),
        });
        let slot = Box::into_raw(slot);
        // SAFETY: `slot` is a leaked allocation that lives until the registry
        // drops this entry; it is never moved. Only its `Sync` header is
        // handed to libffi as userdata (NFFI-03).
        let header_ref: &'static CallbackHeader = unsafe { &(*slot).header };

        let closure = match Closure::try_new(cif, trampoline, header_ref) {
            Ok(closure) => closure,
            Err(error) => {
                // SAFETY: recover the allocation after libffi refused it.
                unsafe { drop(Box::from_raw(slot)) };
                return Err(FfiError::CallFailed(format!("libffi: {error:?}")));
            }
        };
        let code = *closure.code_ptr() as usize as u64;
        let index = self.entries.len();
        self.entries.push(CallbackEntry {
            code,
            closure: Some(closure),
            slot,
        });
        self.active.insert(code, index);
        Ok(code)
    }

    /// Marks one callback inactive and returns whether it was active.
    pub fn unregister(&mut self, code: u64) -> bool {
        let Some(index) = self.active.remove(&code) else {
            return false;
        };
        if let Some(entry) = self.entries.get(index) {
            // SAFETY: the slot is retained by `entries` until registry drop.
            let slot = unsafe { &*entry.slot };
            slot.header.active.store(false, Ordering::Release);
            // Drop the engine root (V8 Global / QuickJS Persistent) promptly.
            slot.handler.borrow_mut().take();
        }
        self.free.push(index);
        true
    }

    /// Marks every callback owned by `owner` inactive and returns its code
    /// pointers.
    pub fn remove_by_owner(&mut self, owner: u64) -> Vec<u64> {
        let mut removed = Vec::new();
        for (&code, &index) in &self.active {
            let entry = &self.entries[index];
            // SAFETY: see `unregister`.
            let slot = unsafe { &*entry.slot };
            if slot.owner_lib.get() == Some(owner) {
                removed.push(code);
            }
        }
        for code in &removed {
            self.active.remove(code);
            if let Some((index, entry)) = self
                .entries
                .iter()
                .enumerate()
                .find(|(_, entry)| entry.code == *code)
            {
                // SAFETY: see `unregister`.
                let slot = unsafe { &*entry.slot };
                slot.header.active.store(false, Ordering::Release);
                slot.handler.borrow_mut().take();
                self.free.push(index);
            }
        }
        removed
    }

    /// Updates the ref state of an active callback.
    ///
    /// # Errors
    ///
    /// Returns [`FfiError::InvalidArgValue`] for an unknown callback pointer.
    pub fn set_ref(&mut self, code: u64, enabled: bool) -> Result<usize> {
        let Some(index) = self.active.get(&code).copied() else {
            return Err(FfiError::InvalidArgValue("Callback not found".to_owned()));
        };
        // SAFETY: the slot is retained by `entries`.
        let refs = unsafe { &(*self.entries[index].slot).refs };
        if enabled {
            Ok(refs.fetch_add(1, Ordering::AcqRel) + 1)
        } else {
            loop {
                let current = refs.load(Ordering::Acquire);
                if current == 0 {
                    return Ok(0);
                }
                if refs
                    .compare_exchange(current, current - 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    return Ok(current - 1);
                }
            }
        }
    }

    /// Returns the ref count for an active callback.
    #[must_use]
    pub fn ref_count(&self, code: u64) -> Option<usize> {
        let index = self.active.get(&code)?;
        // SAFETY: the slot is retained by `entries`.
        Some(unsafe { (*self.entries[*index].slot).refs.load(Ordering::Acquire) })
    }

    /// Drops every callback handler without freeing the trampoline
    /// allocations. The runtime calls this before tearing down its engine so
    /// V8 `Global` / QuickJS `Persistent` roots never outlive the isolate.
    pub fn clear_handlers(&mut self) {
        for entry in &self.entries {
            // SAFETY: the slot is retained by `entries`.
            let slot = unsafe { &*entry.slot };
            slot.header.active.store(false, Ordering::Release);
            slot.handler.borrow_mut().take();
        }
        let mut freed: Vec<usize> = self.active.values().copied().collect();
        self.active.clear();
        self.free.append(&mut freed);
    }

    /// Returns the number of foreign-thread calls observed across all
    /// retained callbacks.
    #[must_use]
    pub fn wrong_thread_calls(&self) -> usize {
        self.entries
            .iter()
            .map(|entry| {
                // SAFETY: the slot is retained by `entries`.
                unsafe {
                    (*entry.slot)
                        .header
                        .wrong_thread_calls
                        .load(Ordering::Acquire)
                }
            })
            .sum()
    }
}

/// The libffi trampoline. It returns zeroed storage unless the call arrives on
/// the thread that registered the callback.
///
/// `result` is deliberately typed as `&mut u8` (alignment 1). libffi's closure
/// stubs do not guarantee 16-byte alignment for the return slot on Win64
/// (`rvalue` is 8-byte aligned) or 32-bit x86 (`rettemp` is 4-byte aligned), so
/// forming a `&mut RetBuf` there would be immediate UB. Every write below goes
/// through unaligned pointer operations.
unsafe extern "C" fn trampoline(
    _cif: &ffi_cif,
    result: &mut u8,
    args: *const *const c_void,
    userdata: &CallbackHeader,
) {
    let dest = result as *mut u8;
    // SAFETY: libffi's closure stubs provide at least a full `ffi_arg` (and on
    // the supported ABIs 16 bytes of return scratch); byte writes need no
    // alignment.
    unsafe { ptr::write_bytes(dest, 0, 16) };

    // Only the `Sync` header is touched until the owner-thread check has
    // passed (NFFI-03); the `!Sync` slot behind it is dereferenced below,
    // exclusively on the owner thread.
    if !userdata.active.load(Ordering::Acquire) {
        return;
    }
    if thread::current().id() != userdata.owner_thread {
        userdata.wrong_thread_calls.fetch_add(1, Ordering::AcqRel);
        return;
    }

    // SAFETY: `header` is the first field of the `#[repr(C)]`
    // `CallbackSlot` allocation created in `register`, whose address is
    // the userdata pointer libffi stored. Reconstructing the slot here
    // is sound because this thread is the owner: handler mutation only
    // ever happens on this thread (registry ops and this trampoline).
    let slot: &CallbackSlot =
        unsafe { &*(userdata as *const CallbackHeader as *const CallbackSlot) };

    // Reused per-thread scratch for the marshaled arguments: a pool
    // stack so a nested callback invocation checks out a distinct
    // vector while the outer one is live (NFFI-13).
    let mut values = checkout_values();
    // SAFETY: libffi passes `nargs` pointers described by the CIF.
    if unsafe { marshal_arguments(args, &slot.signature, &mut values) }.is_none() {
        checkin_values(values);
        return;
    }

    // Clone the handler out of the slot and release the `RefCell` borrow before
    // entering V8/QuickJS. The JS callback may call `unregisterCallback(self)`
    // or `lib.close()`, both of which take the handler out of this same slot.
    let handler = {
        let Ok(handler) = slot.handler.try_borrow() else {
            checkin_values(values);
            return;
        };
        match handler.as_ref() {
            Some(handler) => Arc::clone(handler),
            None => {
                checkin_values(values);
                return;
            }
        }
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| handler(&values)));
    checkin_values(values);
    if let Ok(Ok(value)) = outcome {
        // SAFETY: `dest` points at libffi's return scratch; `write_return` only
        // performs unaligned writes within a full `ffi_arg`/scalar slot.
        unsafe { write_return(dest, slot.signature.return_type, value) };
    }
}

thread_local! {
    /// Per-thread pool of marshaled-argument vectors (NFFI-13).
    static VALUES_POOL: RefCell<Vec<Vec<FfiValue>>> = const { RefCell::new(Vec::new()) };
}

fn checkout_values() -> Vec<FfiValue> {
    VALUES_POOL
        .with(|pool| pool.borrow_mut().pop())
        .unwrap_or_default()
}

fn checkin_values(mut values: Vec<FfiValue>) {
    values.clear();
    VALUES_POOL.with(|pool| {
        let mut pool = pool.borrow_mut();
        if pool.len() < 8 {
            pool.push(values);
        }
    });
}

unsafe fn marshal_arguments(
    args: *const *const c_void,
    signature: &FfiSignature,
    values: &mut Vec<FfiValue>,
) -> Option<()> {
    values.clear();
    for (index, ty) in signature.arguments.iter().copied().enumerate() {
        // SAFETY: libffi supplies one pointer per CIF argument.
        let arg = unsafe { ptr::read_unaligned(args.add(index)) };
        if arg.is_null() {
            return None;
        }
        let value = match ty {
            FfiType::Void => return None,
            FfiType::Pointer
            | FfiType::Buffer
            | FfiType::ArrayBuffer
            | FfiType::Function
            | FfiType::String => {
                // SAFETY: a pointer argument's storage holds one pointer.
                let pointer = unsafe { ptr::read_unaligned(arg as *const *const c_void) };
                FfiValue::Pointer(pointer as usize as u64)
            }
            FfiType::Bool => {
                // SAFETY: C `_Bool` is one byte.
                FfiValue::Bool(unsafe { ptr::read_unaligned(arg as *const u8) } != 0)
            }
            FfiType::Char if crate::types::CHAR_UNSIGNED => {
                // SAFETY: see the CIF declaration.
                FfiValue::U64(u64::from(unsafe { ptr::read_unaligned(arg as *const u8) }))
            }
            FfiType::Char | FfiType::Int8 => {
                // SAFETY: see the CIF declaration.
                FfiValue::I64(i64::from(unsafe { ptr::read_unaligned(arg as *const i8) }))
            }
            FfiType::Uint8 => {
                // SAFETY: see the CIF declaration.
                FfiValue::U64(u64::from(unsafe { ptr::read_unaligned(arg as *const u8) }))
            }
            FfiType::Int16 => {
                // SAFETY: see the CIF declaration.
                FfiValue::I64(i64::from(unsafe { ptr::read_unaligned(arg as *const i16) }))
            }
            FfiType::Uint16 => {
                // SAFETY: see the CIF declaration.
                FfiValue::U64(u64::from(unsafe { ptr::read_unaligned(arg as *const u16) }))
            }
            FfiType::Int32 => {
                // SAFETY: see the CIF declaration.
                FfiValue::I64(i64::from(unsafe { ptr::read_unaligned(arg as *const i32) }))
            }
            FfiType::Uint32 => {
                // SAFETY: see the CIF declaration.
                FfiValue::U64(u64::from(unsafe { ptr::read_unaligned(arg as *const u32) }))
            }
            FfiType::Int64 => {
                // SAFETY: see the CIF declaration.
                FfiValue::I64(unsafe { ptr::read_unaligned(arg as *const i64) })
            }
            FfiType::Uint64 => {
                // SAFETY: see the CIF declaration.
                FfiValue::U64(unsafe { ptr::read_unaligned(arg as *const u64) })
            }
            FfiType::Float | FfiType::Float32 => {
                // SAFETY: see the CIF declaration.
                FfiValue::F64(f64::from(unsafe { ptr::read_unaligned(arg as *const f32) }))
            }
            FfiType::Double | FfiType::Float64 => {
                // SAFETY: see the CIF declaration.
                FfiValue::F64(unsafe { ptr::read_unaligned(arg as *const f64) })
            }
        };
        values.push(value);
    }
    Some(())
}

unsafe fn write_return(dest: *mut u8, ty: FfiType, value: FfiValue) {
    let signed = || match value {
        FfiValue::I64(value) => value,
        FfiValue::U64(value) => value as i64,
        FfiValue::Bool(value) => i64::from(value),
        FfiValue::F64(value) => value as i64,
        FfiValue::Pointer(value) => value as i64,
        FfiValue::Void => 0,
    };
    let unsigned = || match value {
        FfiValue::U64(value) => value,
        FfiValue::I64(value) => value as u64,
        FfiValue::Bool(value) => u64::from(value),
        FfiValue::F64(value) => value as u64,
        FfiValue::Pointer(value) => value,
        FfiValue::Void => 0,
    };
    let float = || match value {
        FfiValue::F64(value) => value,
        FfiValue::I64(value) => value as f64,
        FfiValue::U64(value) => value as f64,
        FfiValue::Bool(value) => f64::from(u8::from(value)),
        FfiValue::Pointer(value) => value as f64,
        FfiValue::Void => 0.0,
    };
    let pointer = || match value {
        FfiValue::Pointer(value) => value,
        _ => 0,
    };

    // libffi's closure stubs read an integer return narrower than `ffi_arg`
    // from the low bytes of a full `ffi_arg`/`ffi_sarg` slot (with a
    // big-endian offset). Extend into the full slot and write that, instead of
    // writing a narrow value at offset 0.
    match ty {
        FfiType::Void => {}
        FfiType::Pointer
        | FfiType::Buffer
        | FfiType::ArrayBuffer
        | FfiType::Function
        | FfiType::String => {
            // SAFETY: `dest` provides at least pointer-sized return storage.
            unsafe {
                ptr::write_unaligned(dest as *mut *mut c_void, pointer() as usize as *mut c_void)
            };
        }
        FfiType::Bool => {
            let value = matches!(value, FfiValue::Bool(true))
                || matches!(value, FfiValue::I64(v) if v != 0)
                || matches!(value, FfiValue::U64(v) if v != 0);
            // SAFETY: `dest` provides a full `ffi_arg` of return storage.
            unsafe { ptr::write_unaligned(dest as *mut ffi_arg, ffi_arg::from(value)) };
        }
        FfiType::Char if crate::types::CHAR_UNSIGNED => {
            // SAFETY: zero-extending into `ffi_arg` places the low byte
            // correctly for big-endian closure stubs.
            unsafe { ptr::write_unaligned(dest as *mut ffi_arg, (unsigned() as u8) as ffi_arg) };
        }
        FfiType::Char | FfiType::Int8 => {
            // SAFETY: sign-extending into `ffi_sarg` preserves the low byte and
            // places it correctly for big-endian closure stubs.
            unsafe { ptr::write_unaligned(dest as *mut ffi_sarg, (signed() as i8) as ffi_sarg) };
        }
        FfiType::Uint8 => {
            // SAFETY: see `Int8`.
            unsafe { ptr::write_unaligned(dest as *mut ffi_arg, (unsigned() as u8) as ffi_arg) };
        }
        FfiType::Int16 => {
            // SAFETY: see `Int8`.
            unsafe { ptr::write_unaligned(dest as *mut ffi_sarg, (signed() as i16) as ffi_sarg) };
        }
        FfiType::Uint16 => {
            // SAFETY: see `Int8`.
            unsafe { ptr::write_unaligned(dest as *mut ffi_arg, (unsigned() as u16) as ffi_arg) };
        }
        FfiType::Int32 => {
            // SAFETY: see `Int8`.
            unsafe { ptr::write_unaligned(dest as *mut ffi_sarg, (signed() as i32) as ffi_sarg) };
        }
        FfiType::Uint32 => {
            // SAFETY: see `Int8`.
            unsafe { ptr::write_unaligned(dest as *mut ffi_arg, (unsigned() as u32) as ffi_arg) };
        }
        FfiType::Int64 => {
            // SAFETY: `dest` provides eight bytes of return storage.
            unsafe { ptr::write_unaligned(dest as *mut i64, signed()) };
        }
        FfiType::Uint64 => {
            // SAFETY: `dest` provides eight bytes of return storage.
            unsafe { ptr::write_unaligned(dest as *mut u64, unsigned()) };
        }
        FfiType::Float | FfiType::Float32 => {
            // SAFETY: `dest` provides four bytes of return storage.
            unsafe { ptr::write_unaligned(dest as *mut f32, float() as f32) };
        }
        FfiType::Double | FfiType::Float64 => {
            // SAFETY: `dest` provides eight bytes of return storage.
            unsafe { ptr::write_unaligned(dest as *mut f64, float()) };
        }
    }
}
