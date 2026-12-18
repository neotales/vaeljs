//! Zero-copy UTF-8 decode from a non-shared `Uint8Array` backing store.
//!
//! Isolated so `fetch` and `http` can keep `forbid(unsafe_code)`.

#![allow(unsafe_code)]

use deno_core::v8;

/// Decodes `value` as strict UTF-8 directly from its backing store.
///
/// Returns `Ok(None)` when the value is not an in-bounds non-shared
/// `Uint8Array` (caller should surface a type error). Returns `Err(())` when
/// the bytes are not strict UTF-8.
// Only `vael:http` calls this today; keep it available for feature combos
// that compile `utf8_view` without `vael-http` (e.g. fetch-only builds).
#[allow(dead_code)]
pub(crate) fn string_from_uint8_utf8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Option<v8::Local<'s, v8::String>>, ()> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Ok(None);
    };
    let Some(buffer) = view.buffer(scope) else {
        return Ok(None);
    };
    let buffer_value: v8::Local<'_, v8::Value> = buffer.into();
    if buffer.was_detached() || buffer_value.is_shared_array_buffer() {
        return Ok(None);
    }
    let length = view.byte_length();
    let offset = view.byte_offset();
    let store = buffer.get_backing_store();
    if store.is_shared() {
        return Ok(None);
    }
    let store_len = store.byte_length();
    let Some(end) = offset
        .checked_add(length)
        .filter(|end| *end <= store_len && *end <= buffer.byte_length())
    else {
        return Ok(None);
    };
    if length == 0 {
        return Ok(Some(v8::String::empty(scope)));
    }
    let Some(ptr) = store.data() else {
        return Ok(None);
    };
    // SAFETY: `buffer` is attached and non-shared, `store_len` is the backing
    // store's own length, and `end` was checked against both `store_len` and
    // the public buffer length before slicing this live allocation.
    let base = unsafe { std::slice::from_raw_parts(ptr.as_ptr().cast::<u8>(), store_len) };
    let slice = &base[offset..end];
    if std::str::from_utf8(slice).is_err() {
        return Err(());
    }
    Ok(v8::String::new_from_utf8(
        scope,
        slice,
        v8::NewStringType::Normal,
    ))
}
