//! Retains [`OutputBudgetHold`] until V8 collects the captured-output buffer.
//!
//! `vaeljs-core/src/exec.rs` forbids unsafe code. The backing-store deleter that
//! frees the captured `Vec<u8>` and drops the budget hold lives here so the
//! process-wide 128 MiB cap stays charged for the JavaScript buffer's lifetime.

use std::ffi::c_void;
use std::sync::Arc;

use deno_core::v8;
use vaeljs_std::exec::OutputBudgetHold;

struct BudgetOwner {
    bytes: Vec<u8>,
    holds: Vec<Arc<OutputBudgetHold>>,
}

impl Drop for BudgetOwner {
    fn drop(&mut self) {
        self.bytes.clear();
        self.holds.clear();
    }
}

unsafe extern "C" fn release_budget_owner(
    _data: *mut c_void,
    _byte_length: usize,
    deleter_data: *mut c_void,
) {
    if deleter_data.is_null() {
        return;
    }
    // SAFETY: `deleter_data` is the `Box<BudgetOwner>` handed to V8, and V8
    // calls this deleter exactly once when the backing store is collected.
    drop(unsafe { Box::from_raw(deleter_data.cast::<BudgetOwner>()) });
}

/// Builds a `Uint8Array` whose backing store owns `bytes` and `holds`.
///
/// Empty buffers drop `holds` immediately (a zero-byte hold charges nothing).
/// A non-empty buffer keeps every hold alive until V8 collects the
/// `ArrayBuffer`, including holds shared with a sibling stream via `Arc`.
pub(crate) fn uint8_array_retaining_budget<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
    holds: Vec<Arc<OutputBudgetHold>>,
) -> Option<v8::Local<'s, v8::Value>> {
    let length = bytes.len();
    if length == 0 {
        drop(holds);
        let buffer = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buffer, 0, 0).map(Into::into);
    }
    if holds.iter().all(|hold| hold.bytes() == 0) {
        drop(holds);
        let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
        let store = store.make_shared();
        let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
        return v8::Uint8Array::new(scope, buffer, 0, length).map(Into::into);
    }
    let mut owner = Box::new(BudgetOwner { bytes, holds });
    let data = owner.bytes.as_mut_ptr().cast::<c_void>();
    let context = Box::into_raw(owner).cast::<c_void>();
    // SAFETY: `data` points into the vector owned by `context`. The deleter
    // frees that box, which drops the vector and the budget holds together.
    let store = unsafe {
        v8::ArrayBuffer::new_backing_store_from_ptr(data, length, release_budget_owner, context)
    };
    let store = store.make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, length).map(Into::into)
}
