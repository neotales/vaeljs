//! V8 backing-store owner that keeps a fetch byte-budget hold alive until the
//! `ArrayBuffer` is freed.
#![allow(unsafe_code)]

use std::ffi::c_void;

use deno_core::v8;
use vaeljs_std::fetch::FetchByteReservation;

struct HeldBytes {
    bytes: Vec<u8>,
    #[allow(dead_code)]
    hold: Option<FetchByteReservation>,
}

unsafe extern "C" fn release_held_bytes(
    _data: *mut c_void,
    _byte_length: usize,
    deleter_data: *mut c_void,
) {
    if deleter_data.is_null() {
        return;
    }
    // SAFETY: `deleter_data` is the `Box<HeldBytes>` handed to V8, and V8 calls
    // this deleter exactly once.
    drop(unsafe { Box::from_raw(deleter_data.cast::<HeldBytes>()) });
}

pub(crate) fn bytes_with_hold_to_uint8array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
    hold: Option<FetchByteReservation>,
) -> Option<v8::Local<'s, v8::Uint8Array>> {
    let length = bytes.len();
    if length == 0 {
        drop(hold);
        let buffer = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buffer, 0, 0);
    }
    let mut owner = Box::new(HeldBytes { bytes, hold });
    let data = owner.bytes.as_mut_ptr().cast::<c_void>();
    let context = Box::into_raw(owner).cast::<c_void>();
    // SAFETY: `data` points into the vector owned by `context`. V8 calls
    // `release_held_bytes` exactly once, which drops that owner.
    let store = unsafe {
        v8::ArrayBuffer::new_backing_store_from_ptr(data, length, release_held_bytes, context)
    };
    let store = store.make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, length)
}
