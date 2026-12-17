//! Native zeroization of a non-shared `Uint8Array` view.
//!
//! Lives outside `platform_os` because that module forbids unsafe code, and
//! writing the backing store requires a raw slice. Callers reject spoofable
//! `.constructor` / `.buffer` property reads; this module inspects the V8
//! view and its backing store directly.

use std::sync::atomic::{Ordering, compiler_fence};

use deno_core::v8;
use zeroize::Zeroize;

/// Rejects anything other than a non-shared, non-resizable, attached
/// `Uint8Array`, then zeroes that view's exact byte range.
pub(crate) fn wipe_uint8_array(
    scope: &mut v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
) -> Result<(), &'static str> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(val) else {
        return Err("wipeSecret requires a Uint8Array");
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err("Uint8Array buffer is detached");
    };
    if buffer.was_detached() {
        return Err("Uint8Array buffer is detached");
    }
    if buffer.is_immutable() {
        return Err("immutable ArrayBuffer cannot be wiped");
    }
    let store = buffer.get_backing_store();
    if store.is_shared() || buffer.cast::<v8::Value>().is_shared_array_buffer() {
        return Err("SharedArrayBuffer-backed Uint8Array is not supported");
    }
    if store.is_resizable_by_user_javascript() || buffer.is_resizable_by_user_javascript() {
        return Err("ResizableArrayBuffer-backed Uint8Array is not supported");
    }
    let offset = view.byte_offset();
    let length = view.byte_length();
    let end = offset
        .checked_add(length)
        .ok_or("Uint8Array buffer is detached or out of bounds")?;
    if end > store.byte_length() || end > buffer.byte_length() {
        return Err("Uint8Array buffer is detached or out of bounds");
    }
    if length == 0 {
        compiler_fence(Ordering::SeqCst);
        return Ok(());
    }
    let Some(data) = store.data() else {
        return Err("Uint8Array buffer is detached");
    };
    // SAFETY: the range was checked against a non-shared, non-resizable,
    // non-detached backing store. No JavaScript runs while the slice is live,
    // so the store cannot be detached or resized underneath the write.
    unsafe {
        let ptr = data.as_ptr().cast::<u8>().add(offset);
        let bytes = std::slice::from_raw_parts_mut(ptr, length);
        bytes.zeroize();
    }
    compiler_fence(Ordering::SeqCst);
    Ok(())
}
