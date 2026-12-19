//! Bounded pointer reads and writes.
//!
//! These helpers validate a null pointer, checked pointer arithmetic, and the
//! configured byte cap. They cannot prove that a non-null pointer refers to a
//! live C allocation; callers (the JavaScript `node:ffi` facade) are asking to
//! dereference native memory and are responsible for the lifetime of that
//! memory. The JavaScript-facing limits are enforced here so a hostile length
//! can never turn into an unbounded `slice::from_raw_parts`.

use std::ffi::CStr;
use std::ptr;

use crate::error::{FfiError, Result};

/// Maximum bytes read or written through `toBuffer`, `toArrayBuffer`,
/// `toString`, and the `export*` helpers (64 MiB).
pub const MAX_TRANSFER_BYTES: usize = 64 * 1024 * 1024;

fn checked_address(pointer: u64, offset: u64, size: usize) -> Result<usize> {
    if pointer == 0 {
        return Err(FfiError::InvalidPointer);
    }
    let offset = usize::try_from(offset).map_err(|_| {
        FfiError::OutOfRange("The offset must fit in the platform address space".to_owned())
    })?;
    let base = usize::try_from(pointer).map_err(|_| FfiError::InvalidPointer)?;
    let end = base
        .checked_add(offset)
        .and_then(|value| value.checked_add(size))
        .ok_or_else(|| FfiError::OutOfRange("Pointer arithmetic overflowed".to_owned()))?;
    if end < base {
        return Err(FfiError::OutOfRange(
            "Pointer arithmetic overflowed".to_owned(),
        ));
    }
    Ok(base + offset)
}

fn read<T: Copy>(pointer: u64, offset: u64) -> Result<T> {
    let address = checked_address(pointer, offset, std::mem::size_of::<T>())?;
    // SAFETY: the caller supplied a native address; `checked_address` rejects
    // null and overflow. The FFI contract necessarily trusts the C allocation.
    Ok(unsafe { ptr::read_unaligned(address as *const T) })
}

fn write<T: Copy>(pointer: u64, offset: u64, value: T) -> Result<()> {
    let address = checked_address(pointer, offset, std::mem::size_of::<T>())?;
    // SAFETY: see `read`.
    unsafe { ptr::write_unaligned(address as *mut T, value) };
    Ok(())
}

/// Reads a signed 8-bit integer at `pointer + offset`.
pub fn read_i8(pointer: u64, offset: u64) -> Result<i8> {
    read(pointer, offset)
}

/// Reads an unsigned 8-bit integer at `pointer + offset`.
pub fn read_u8(pointer: u64, offset: u64) -> Result<u8> {
    read(pointer, offset)
}

/// Reads a signed 16-bit integer at `pointer + offset`.
pub fn read_i16(pointer: u64, offset: u64) -> Result<i16> {
    read(pointer, offset)
}

/// Reads an unsigned 16-bit integer at `pointer + offset`.
pub fn read_u16(pointer: u64, offset: u64) -> Result<u16> {
    read(pointer, offset)
}

/// Reads a signed 32-bit integer at `pointer + offset`.
pub fn read_i32(pointer: u64, offset: u64) -> Result<i32> {
    read(pointer, offset)
}

/// Reads an unsigned 32-bit integer at `pointer + offset`.
pub fn read_u32(pointer: u64, offset: u64) -> Result<u32> {
    read(pointer, offset)
}

/// Reads a signed 64-bit integer at `pointer + offset`.
pub fn read_i64(pointer: u64, offset: u64) -> Result<i64> {
    read(pointer, offset)
}

/// Reads an unsigned 64-bit integer at `pointer + offset`.
pub fn read_u64(pointer: u64, offset: u64) -> Result<u64> {
    read(pointer, offset)
}

/// Reads an `f32` at `pointer + offset`.
pub fn read_f32(pointer: u64, offset: u64) -> Result<f32> {
    read(pointer, offset)
}

/// Reads an `f64` at `pointer + offset`.
pub fn read_f64(pointer: u64, offset: u64) -> Result<f64> {
    read(pointer, offset)
}

/// Reads a pointer-sized value at `pointer + offset` as a `u64`.
pub fn read_pointer(pointer: u64, offset: u64) -> Result<u64> {
    let value = read::<*const std::ffi::c_void>(pointer, offset)?;
    Ok(value as usize as u64)
}

/// Writes a pointer-sized value at `pointer + offset`.
pub fn write_pointer(pointer: u64, offset: u64, value: u64) -> Result<()> {
    write(pointer, offset, value as usize as *const std::ffi::c_void)
}

/// Writes a signed 8-bit integer at `pointer + offset`.
pub fn write_i8(pointer: u64, offset: u64, value: i8) -> Result<()> {
    write(pointer, offset, value)
}

/// Writes an unsigned 8-bit integer at `pointer + offset`.
pub fn write_u8(pointer: u64, offset: u64, value: u8) -> Result<()> {
    write(pointer, offset, value)
}

/// Writes a signed 16-bit integer at `pointer + offset`.
pub fn write_i16(pointer: u64, offset: u64, value: i16) -> Result<()> {
    write(pointer, offset, value)
}

/// Writes an unsigned 16-bit integer at `pointer + offset`.
pub fn write_u16(pointer: u64, offset: u64, value: u16) -> Result<()> {
    write(pointer, offset, value)
}

/// Writes a signed 32-bit integer at `pointer + offset`.
pub fn write_i32(pointer: u64, offset: u64, value: i32) -> Result<()> {
    write(pointer, offset, value)
}

/// Writes an unsigned 32-bit integer at `pointer + offset`.
pub fn write_u32(pointer: u64, offset: u64, value: u32) -> Result<()> {
    write(pointer, offset, value)
}

/// Writes a signed 64-bit integer at `pointer + offset`.
pub fn write_i64(pointer: u64, offset: u64, value: i64) -> Result<()> {
    write(pointer, offset, value)
}

/// Writes an unsigned 64-bit integer at `pointer + offset`.
pub fn write_u64(pointer: u64, offset: u64, value: u64) -> Result<()> {
    write(pointer, offset, value)
}

/// Writes an `f32` at `pointer + offset`.
pub fn write_f32(pointer: u64, offset: u64, value: f32) -> Result<()> {
    write(pointer, offset, value)
}

/// Writes an `f64` at `pointer + offset`.
pub fn write_f64(pointer: u64, offset: u64, value: f64) -> Result<()> {
    write(pointer, offset, value)
}

/// Copies `length` bytes from a native address into a new `Vec<u8>`.
///
/// # Errors
///
/// Returns [`FfiError::InvalidPointer`] for a null pointer and
/// [`FfiError::OutOfRange`] when `length` exceeds [`MAX_TRANSFER_BYTES`].
pub fn read_bytes(pointer: u64, length: usize) -> Result<Vec<u8>> {
    if pointer == 0 {
        return Err(FfiError::InvalidPointer);
    }
    if length > MAX_TRANSFER_BYTES {
        return Err(FfiError::OutOfRange(format!(
            "The requested length exceeds the {MAX_TRANSFER_BYTES} byte FFI transfer limit"
        )));
    }
    if length == 0 {
        return Ok(Vec::new());
    }
    let address = checked_address(pointer, 0, length)?;
    // SAFETY: the caller supplied a live native range; length is bounded.
    let slice = unsafe { std::slice::from_raw_parts(address as *const u8, length) };
    Ok(slice.to_vec())
}

/// Copies `bytes` into a native address.
///
/// # Errors
///
/// Returns [`FfiError::InvalidPointer`] for a null pointer and
/// [`FfiError::OutOfRange`] when `bytes.len()` exceeds [`MAX_TRANSFER_BYTES`].
pub fn write_bytes(pointer: u64, bytes: &[u8]) -> Result<()> {
    if pointer == 0 {
        return Err(FfiError::InvalidPointer);
    }
    if bytes.len() > MAX_TRANSFER_BYTES {
        return Err(FfiError::OutOfRange(format!(
            "The requested length exceeds the {MAX_TRANSFER_BYTES} byte FFI transfer limit"
        )));
    }
    if bytes.is_empty() {
        return Ok(());
    }
    let address = checked_address(pointer, 0, bytes.len())?;
    // SAFETY: the caller supplied a writable native range; length is bounded.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), address as *mut u8, bytes.len()) };
    Ok(())
}

/// Reads a NUL-terminated string from a native address.
///
/// Returns `Ok(None)` for a null pointer (matching Node's
/// `toString(0n) === null`). Scans at most [`MAX_TRANSFER_BYTES`] bytes and
/// fails with [`FfiError::OutOfRange`] when no terminator is found.
pub fn read_cstring(pointer: u64, max_len: usize) -> Result<Option<String>> {
    if pointer == 0 {
        return Ok(None);
    }
    let limit = max_len.min(MAX_TRANSFER_BYTES);
    if limit == 0 {
        return Err(FfiError::OutOfRange(
            "The maximum string length must be greater than zero".to_owned(),
        ));
    }
    // Scan one byte at a time. Never claim a 64 MiB contiguous slice before the
    // NUL is found: that would assert a live allocation that may not exist and
    // can spuriously fail near the top of the address space. The base
    // conversion and overflow bound are hoisted out of the loop (NFFI-13).
    let base = usize::try_from(pointer).map_err(|_| FfiError::InvalidPointer)?;
    let max_offset = limit.checked_sub(1).ok_or_else(|| {
        FfiError::OutOfRange("The maximum string length must be greater than zero".to_owned())
    })?;
    if base.checked_add(max_offset).is_none() {
        return Err(FfiError::OutOfRange(
            "Pointer arithmetic overflowed".to_owned(),
        ));
    }
    let mut bytes = Vec::with_capacity(64.min(limit));
    for offset in 0..limit {
        // SAFETY: the caller supplied a readable native range up to `limit`;
        // the checked bound above proves every address fits.
        let byte = unsafe { ptr::read((base + offset) as *const u8) };
        if byte == 0 {
            return Ok(Some(String::from_utf8_lossy(&bytes).into_owned()));
        }
        bytes.push(byte);
    }
    Err(FfiError::OutOfRange(format!(
        "C string exceeds the {limit} byte scan limit or is not NUL-terminated"
    )))
}

/// Reads a NUL-terminated string without a caller-supplied cap.
///
/// Uses [`MAX_TRANSFER_BYTES`] as the scan bound.
pub fn read_cstring_bounded(pointer: u64) -> Result<Option<String>> {
    read_cstring(pointer, MAX_TRANSFER_BYTES)
}

/// Converts a Rust string into a NUL-terminated byte vector.
///
/// # Errors
///
/// Returns [`FfiError::InvalidArgValue`] when the string contains an interior
/// NUL byte.
pub fn cstring_bytes(value: &str) -> Result<Vec<u8>> {
    if value.as_bytes().contains(&0) {
        return Err(FfiError::InvalidArgValue(
            "String arguments must not contain null bytes".to_owned(),
        ));
    }
    let mut bytes = Vec::with_capacity(value.len() + 1);
    bytes.extend_from_slice(value.as_bytes());
    bytes.push(0);
    Ok(bytes)
}

/// Returns the address of a static C string (used by tests and safe wrappers).
#[must_use]
pub fn static_cstring(pointer: *const std::os::raw::c_char) -> u64 {
    pointer as usize as u64
}

/// Returns a borrowed `CStr` for a non-null pointer, or `None` for null.
///
/// # Safety
///
/// The pointer must reference a NUL-terminated C string valid for the returned
/// borrow.
#[must_use]
pub unsafe fn cstr<'a>(pointer: *const std::os::raw::c_char) -> Option<&'a CStr> {
    if pointer.is_null() {
        None
    } else {
        // SAFETY: delegated to the caller.
        Some(unsafe { CStr::from_ptr(pointer) })
    }
}
