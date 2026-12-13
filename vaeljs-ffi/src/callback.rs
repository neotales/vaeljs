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

use std::cell::RefCell;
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

/// Total closure allocations kept alive to make stale C pointers harmless.
///
/// This bounds the leak-on-unregister policy. A runtime that registers and
/// unregisters more than this many closures must be restarted.
pub const MAX_RETAINED_CALLBACKS: usize = 4096;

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

/// The JavaScript-side callback plus its thread and signature metadata.
pub struct CallbackSlot {
    owner_thread: ThreadId,
    signature: FfiSignature,
    handler: RefCell<Option<SharedCallbackHandler>>,
    active: AtomicBool,
    owner_lib: Option<u64>,
    refs: AtomicUsize,
    wrong_thread_calls: AtomicUsize,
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
        if self.entries.len() >= MAX_RETAINED_CALLBACKS {
            return Err(FfiError::TooManyCallbacks);
        }

        let cif = Cif::try_new(signature.ffi_argument_types(), signature.ffi_return_type())
            .map_err(|error| FfiError::CallFailed(format!("libffi: {error:?}")))?;

        let slot = Box::new(CallbackSlot {
            owner_thread: thread::current().id(),
            signature,
            handler: RefCell::new(Some(Arc::from(handler))),
            active: AtomicBool::new(true),
            owner_lib,
            refs: AtomicUsize::new(0),
            wrong_thread_calls: AtomicUsize::new(0),
        });
        let slot = Box::into_raw(slot);
        // SAFETY: `slot` is a leaked allocation that lives until the registry
        // drops this entry; it is never moved.
        let slot_ref: &'static CallbackSlot = unsafe { &*slot };

        let closure = match Closure::try_new(cif, trampoline, slot_ref) {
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
            slot.active.store(false, Ordering::Release);
            // Drop the engine root (V8 Global / QuickJS Persistent) promptly.
            slot.handler.borrow_mut().take();
        }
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
            if slot.owner_lib == Some(owner) {
                removed.push(code);
            }
        }
        for code in &removed {
            self.active.remove(code);
            if let Some(entry) = self.entries.iter().find(|entry| entry.code == *code) {
                // SAFETY: see `unregister`.
                let slot = unsafe { &*entry.slot };
                slot.active.store(false, Ordering::Release);
                slot.handler.borrow_mut().take();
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
            slot.active.store(false, Ordering::Release);
            slot.handler.borrow_mut().take();
        }
        self.active.clear();
    }

    /// Returns the number of foreign-thread calls observed across all
    /// retained callbacks.
    #[must_use]
    pub fn wrong_thread_calls(&self) -> usize {
        self.entries
            .iter()
            .map(|entry| {
                // SAFETY: the slot is retained by `entries`.
                unsafe { (*entry.slot).wrong_thread_calls.load(Ordering::Acquire) }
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
    userdata: &CallbackSlot,
) {
    let dest = result as *mut u8;
    // SAFETY: libffi's closure stubs provide at least a full `ffi_arg` (and on
    // the supported ABIs 16 bytes of return scratch); byte writes need no
    // alignment.
    unsafe { ptr::write_bytes(dest, 0, 16) };

    if !userdata.active.load(Ordering::Acquire) {
        return;
    }
    if thread::current().id() != userdata.owner_thread {
        userdata.wrong_thread_calls.fetch_add(1, Ordering::AcqRel);
        return;
    }

    // SAFETY: libffi passes `nargs` pointers described by the CIF.
    let Some(values) = (unsafe { marshal_arguments(args, &userdata.signature) }) else {
        return;
    };

    // Clone the handler out of the slot and release the `RefCell` borrow before
    // entering V8/QuickJS. The JS callback may call `unregisterCallback(self)`
    // or `lib.close()`, both of which take the handler out of this same slot.
    let handler = {
        let Ok(handler) = userdata.handler.try_borrow() else {
            return;
        };
        match handler.as_ref() {
            Some(handler) => Arc::clone(handler),
            None => return,
        }
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| handler(&values)));
    if let Ok(Ok(value)) = outcome {
        // SAFETY: `dest` points at libffi's return scratch; `write_return` only
        // performs unaligned writes within a full `ffi_arg`/scalar slot.
        unsafe { write_return(dest, userdata.signature.return_type, value) };
    }
}

unsafe fn marshal_arguments(
    args: *const *const c_void,
    signature: &FfiSignature,
) -> Option<Vec<FfiValue>> {
    let mut values = Vec::with_capacity(signature.arguments.len());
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
    Some(values)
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
