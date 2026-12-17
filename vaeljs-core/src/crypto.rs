//! Synchronous AES-256-GCM authenticated encryption for `vael:crypto`.
//!
//! Pure cryptographic logic (NEO1 envelope construction, associated-data
//! binding, size policy, and fallible OS CSPRNG calls) lives in
//! [`vaeljs_std::crypto::envelope`]. This module retains only the V8 typed-array
//! validation, result-object protocol, and `deno_core` ops.

use deno_core::op2;
use deno_core::v8;

pub(crate) use vaeljs_std::crypto::envelope::{
    CryptoLimits, EnvelopeError, EnvelopeErrorCode, KEY_LEN, MAX_ASSOCIATED_DATA_BYTES,
    MAX_ENVELOPE_BYTES, MAX_RANDOM_BYTES, TAG_LEN, decrypt, encrypt, generate_envelope_key,
    random_bytes, random_int,
};

/// Stable machine-readable failure category.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CryptoErrorCode {
    /// The key is not exactly 32 bytes.
    Key,
    /// The envelope is truncated or names an unknown format.
    Format,
    /// The tag did not verify under the supplied key and associated data.
    Authentication,
    /// The operating system CSPRNG failed.
    Random,
    /// An input exceeded a documented bound or an allocation was refused.
    Limit,
    /// The view's buffer was detached.
    Detached,
    /// The view is backed by a `SharedArrayBuffer`.
    Shared,
    /// An argument is not a `Uint8Array` or a number.
    Type,
    /// A numeric argument is not an integer or is outside its documented range.
    Range,
}

impl CryptoErrorCode {
    /// The value exposed as the JavaScript error's `code` property.
    ///
    /// Argument errors ([`CryptoErrorCode::Type`] and
    /// [`CryptoErrorCode::Range`]) have no code: the wrapper throws
    /// `TypeError` or `RangeError` instead, matching the documented contract.
    pub(crate) fn as_str(self) -> Option<&'static str> {
        Some(match self {
            Self::Key => "VAEL_CRYPTO_KEY",
            Self::Format => "VAEL_CRYPTO_FORMAT",
            Self::Authentication => "VAEL_CRYPTO_AUTH",
            Self::Random => "VAEL_CRYPTO_RANDOM",
            Self::Limit => "VAEL_CRYPTO_LIMIT",
            Self::Detached => "VAEL_CRYPTO_DETACHED",
            Self::Shared => "VAEL_CRYPTO_SHARED",
            Self::Type | Self::Range => return None,
        })
    }

    /// The JavaScript error class used for this failure.
    pub(crate) fn js_class(self) -> &'static str {
        match self {
            Self::Type => "TypeError",
            Self::Range => "RangeError",
            _ => "Error",
        }
    }
}

/// A failure safe to describe without echoing key, plaintext, or ciphertext.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CryptoError {
    code: CryptoErrorCode,
}

impl CryptoError {
    fn new(code: CryptoErrorCode) -> Self {
        Self { code }
    }

    pub(crate) fn code(self) -> CryptoErrorCode {
        self.code
    }

    /// A fixed message. It never contains input bytes.
    pub(crate) fn message(self) -> &'static str {
        match self.code {
            CryptoErrorCode::Key => "key must be exactly 32 bytes",
            CryptoErrorCode::Format => "malformed or unsupported crypto envelope",
            CryptoErrorCode::Authentication => "authentication failed",
            CryptoErrorCode::Random => "operating system random number generator failed",
            CryptoErrorCode::Limit => "input exceeds the crypto size limit",
            CryptoErrorCode::Detached => "input is detached or out of bounds",
            CryptoErrorCode::Shared => "SharedArrayBuffer-backed input cannot be copied coherently",
            CryptoErrorCode::Type => "expected a Uint8Array or a number",
            CryptoErrorCode::Range => "length must be a non-negative safe integer within the limit",
        }
    }
}

impl From<EnvelopeError> for CryptoError {
    fn from(error: EnvelopeError) -> Self {
        let code = match error.code() {
            EnvelopeErrorCode::Key => CryptoErrorCode::Key,
            EnvelopeErrorCode::Format => CryptoErrorCode::Format,
            EnvelopeErrorCode::Authentication => CryptoErrorCode::Authentication,
            EnvelopeErrorCode::Random => CryptoErrorCode::Random,
            EnvelopeErrorCode::Limit => CryptoErrorCode::Limit,
            _ => CryptoErrorCode::Limit,
        };
        Self::new(code)
    }
}

/// A validated `Uint8Array` argument, before its bytes are copied.
///
/// Shared with [`crate::crypto_hash`], which applies the same typed-array
/// validation to hash and HMAC inputs.
pub(crate) struct View<'s> {
    pub(crate) view: v8::Local<'s, v8::Uint8Array>,
    pub(crate) length: usize,
    pub(crate) shared: bool,
}

/// Validate a JavaScript value as a `Uint8Array` and read its length.
pub(crate) fn checked_view<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<View<'s>, CryptoError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(CryptoError::new(CryptoErrorCode::Type));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(CryptoError::new(CryptoErrorCode::Detached));
    };
    if buffer.was_detached() {
        return Err(CryptoError::new(CryptoErrorCode::Detached));
    }
    if uint8_view_out_of_bounds(view, buffer) {
        return Err(CryptoError::new(CryptoErrorCode::Detached));
    }
    let length = view.byte_length();
    Ok(View {
        view,
        length,
        shared: buffer.get_backing_store().is_shared(),
    })
}

/// Whether a `Uint8Array` is detached or a resizable view shrunk out of bounds.
///
/// Compares the view's public offset and length with both `buffer.byte_length()`
/// and the backing-store length. V8's public `byte_offset` / `byte_length` both
/// report `0` once a fixed view is out of bounds, so that comparison alone
/// cannot see a view whose buffer shrank to `0`. `ArrayBufferView::GetContents`
/// returns a null span for that detached-or-out-of-bounds state and a non-null
/// span for an in-bounds empty view, including a `0`-length view at offset `0`
/// on a non-empty resizable buffer. An in-bounds length-tracking view still
/// reports its live offset and length.
pub(crate) fn uint8_view_out_of_bounds(
    view: v8::Local<'_, v8::Uint8Array>,
    buffer: v8::Local<'_, v8::ArrayBuffer>,
) -> bool {
    if buffer.was_detached() {
        return true;
    }
    // `has_buffer` is false for a small on-heap typed array that has not been
    // externalized. Those views are still in bounds; detachment is reported by
    // `was_detached` above. A resizable buffer is always off-heap.
    let store = buffer.get_backing_store();
    let offset = view.byte_offset();
    let length = view.byte_length();
    let end = offset.checked_add(length);
    if end.is_none_or(|end| end > buffer.byte_length() || end > store.byte_length()) {
        return true;
    }
    // Public offset/length collapse to 0/0 for an out-of-bounds fixed view,
    // including one whose resizable buffer was resized to 0. A valid empty
    // view at offset 0 stays in bounds and GetContents returns a non-null span.
    offset == 0
        && length == 0
        && store.is_resizable_by_user_javascript()
        && v8_view_contents_missing(view)
}

#[repr(C)]
struct V8MemorySpan {
    data: *mut u8,
    size: usize,
}

unsafe extern "C" {
    fn v8__ArrayBufferView__GetContents(
        this: *const v8::ArrayBufferView,
        storage: V8MemorySpan,
    ) -> V8MemorySpan;
}

/// Whether V8 reports this view as detached or out of bounds via `GetContents`.
///
/// An in-bounds empty view returns a non-null data pointer (the backing store,
/// or V8's empty-buffer sentinel). A detached or out-of-bounds view returns a
/// null span before any copy.
fn v8_view_contents_missing(view: v8::Local<'_, v8::Uint8Array>) -> bool {
    // On-heap typed arrays copy into this storage; 64 bytes is V8's default
    // `TYPED_ARRAY_MAX_SIZE_IN_HEAP`. The 0/0 case never needs those bytes.
    let mut storage = [0u8; 64];
    let span = unsafe {
        // `Uint8Array` and `ArrayBufferView` are both single-field opaque V8
        // handles. GetContents is defined on the view base.
        let this = &*view as *const v8::Uint8Array as *const v8::ArrayBufferView;
        v8__ArrayBufferView__GetContents(
            this,
            V8MemorySpan {
                data: storage.as_mut_ptr(),
                size: storage.len(),
            },
        )
    };
    span.data.is_null()
}

/// Copy the validated view's bytes into a new buffer.
///
/// `SharedArrayBuffer` views are rejected: a concurrent agent can tear the
/// copy so it never existed at one instant.
pub(crate) fn copy_view(view: &View<'_>) -> Result<Vec<u8>, CryptoError> {
    if view.shared {
        return Err(CryptoError::new(CryptoErrorCode::Shared));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(view.length)
        .map_err(|_| CryptoError::new(CryptoErrorCode::Limit))?;
    bytes.resize(view.length, 0);
    let written = view.view.copy_contents(&mut bytes);
    if written != view.length {
        return Err(CryptoError::new(CryptoErrorCode::Detached));
    }
    Ok(bytes)
}

fn key_from_view(view: &View<'_>) -> Result<zeroize::Zeroizing<Vec<u8>>, CryptoError> {
    if view.length != KEY_LEN {
        Err(CryptoError::new(CryptoErrorCode::Key))
    } else {
        copy_view(view).map(zeroize::Zeroizing::new)
    }
}

/// Validate a `randomBytes` length without consulting JavaScript hooks.
fn random_length<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<usize, CryptoError> {
    if !value.is_number() {
        return Err(CryptoError::new(CryptoErrorCode::Type));
    }
    let Some(number) = value.number_value(scope) else {
        return Err(CryptoError::new(CryptoErrorCode::Type));
    };
    if !number.is_finite()
        || number.trunc() != number
        || number < 0.0
        || number > MAX_RANDOM_BYTES as f64
    {
        return Err(CryptoError::new(CryptoErrorCode::Range));
    }
    Ok(number as usize)
}

/// Read an optional trailing associated-data argument.
fn associated_data_from<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Vec<u8>, CryptoError> {
    if value.is_undefined() {
        return Ok(Vec::new());
    }
    let view = checked_view(scope, value)?;
    if view.length > MAX_ASSOCIATED_DATA_BYTES {
        return Err(CryptoError::new(CryptoErrorCode::Limit));
    }
    copy_view(&view)
}

/// Create the null-prototype result object the JavaScript wrapper reads.
pub(crate) fn response<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let prototype = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[])
}

pub(crate) fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) {
    let Some(key) = v8::String::new(scope, name) else {
        return;
    };
    object.create_data_property(scope, key.into(), value);
}

pub(crate) fn set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: &str,
) {
    let Some(value) = v8::String::new(scope, value) else {
        return;
    };
    set(scope, object, name, value.into());
}

/// Wrap a Rust byte vector as a `Uint8Array` that owns its backing store.
pub(crate) fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Option<v8::Local<'s, v8::Uint8Array>> {
    let length = bytes.len();
    if length == 0 {
        let buffer = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buffer, 0, 0);
    }
    let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
    let store = store.make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, length)
}

pub(crate) fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    error: CryptoError,
) {
    set_failure_parts(
        scope,
        object,
        error.code().js_class(),
        error.code().as_str(),
        error.message(),
    );
}

/// Fill a result object's failure fields from a JavaScript error class, an
/// optional stable code, and a fixed message.
pub(crate) fn set_failure_parts<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    code: Option<&str>,
    message: &str,
) {
    set(scope, object, "ok", v8::Boolean::new(scope, false).into());
    set_string(scope, object, "name", name);
    if let Some(code) = code {
        set_string(scope, object, "code", code);
    }
    set_string(scope, object, "message", message);
}

/// Turn a Rust result into `{ ok: true, value }` or `{ ok: false, ... }`.
fn outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<Vec<u8>, CryptoError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(bytes) => match bytes_to_v8(scope, bytes) {
            Some(value) => {
                set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                set(scope, object, "value", value.into());
            }
            None => set_failure(scope, object, CryptoError::new(CryptoErrorCode::Limit)),
        },
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

#[op2]
fn op_vael_crypto_generate_envelope_key<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> v8::Local<'s, v8::Value> {
    outcome(
        scope,
        generate_envelope_key().map(Vec::from).map_err(Into::into),
    )
}

#[op2]
fn op_vael_crypto_random_bytes<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    length: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = random_length(scope, length).and_then(|len| random_bytes(len).map_err(Into::into));
    outcome(scope, result)
}

fn bool_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<bool, CryptoError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(value) => {
            set(scope, object, "ok", v8::Boolean::new(scope, true).into());
            set(
                scope,
                object,
                "value",
                v8::Boolean::new(scope, value).into(),
            );
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

fn number_outcome<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: Result<i64, CryptoError>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    match result {
        Ok(value) => {
            set(scope, object, "ok", v8::Boolean::new(scope, true).into());
            set(
                scope,
                object,
                "value",
                v8::Number::new(scope, value as f64).into(),
            );
        }
        Err(error) => set_failure(scope, object, error),
    }
    object.into()
}

/// Largest slice `timingSafeEqual` will copy. Larger views fail with
/// `VAEL_CRYPTO_LIMIT` before either side is read into a native buffer.
pub(crate) const MAX_TIMING_SAFE_EQUAL_BYTES: usize = 8 * 1024 * 1024;

/// Constant-time equality of two equal-length slices.
///
/// Callers must reject unequal lengths before copying. `black_box` keeps the
/// XOR fold from being shortened to a prefix compare.
fn timing_safe_equal(left: &[u8], right: &[u8]) -> bool {
    debug_assert_eq!(left.len(), right.len());
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= std::hint::black_box(a ^ b);
    }
    std::hint::black_box(diff) == 0
}

fn read_safe_int<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<i64, CryptoError> {
    if !value.is_number() {
        return Err(CryptoError::new(CryptoErrorCode::Type));
    }
    let number = value
        .number_value(scope)
        .ok_or_else(|| CryptoError::new(CryptoErrorCode::Type))?;
    if !number.is_finite() || number.trunc() != number {
        return Err(CryptoError::new(CryptoErrorCode::Range));
    }
    // Safe integers only. Values outside `±(2^53 - 1)` are not exact in `f64`,
    // so converting the sampled `i64` back to a JavaScript number could round
    // onto the exclusive upper bound.
    const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
    if number < -MAX_SAFE || number > MAX_SAFE {
        return Err(CryptoError::new(CryptoErrorCode::Range));
    }
    Ok(number as i64)
}

#[op2]
fn op_vael_crypto_timing_safe_equal<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    left: v8::Local<'s, v8::Value>,
    right: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let left = checked_view(scope, left)?;
        let right = checked_view(scope, right)?;
        if left.shared || right.shared {
            return Err(CryptoError::new(CryptoErrorCode::Shared));
        }
        if left.length > MAX_TIMING_SAFE_EQUAL_BYTES || right.length > MAX_TIMING_SAFE_EQUAL_BYTES {
            return Err(CryptoError::new(CryptoErrorCode::Limit));
        }
        // Different lengths are not a secret. Return before copying either view.
        if left.length != right.length {
            return Ok(false);
        }
        let left = copy_view(&left)?;
        let right = copy_view(&right)?;
        Ok(timing_safe_equal(&left, &right))
    })();
    bool_outcome(scope, result)
}

#[op2]
fn op_vael_crypto_random_int<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    min: v8::Local<'s, v8::Value>,
    max: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let min = read_safe_int(scope, min)?;
        let max = read_safe_int(scope, max)?;
        random_int(min, max).map_err(Into::into)
    })();
    number_outcome(scope, result)
}

#[op2]
fn op_vael_crypto_encrypt<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    key: v8::Local<'s, v8::Value>,
    plaintext: v8::Local<'s, v8::Value>,
    associated_data: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let limits = CryptoLimits::default();
        let key = key_from_view(&checked_view(scope, key)?)?;
        let plaintext = checked_view(scope, plaintext)?;
        limits.check_plaintext(plaintext.length)?;
        let plaintext = copy_view(&plaintext)?;
        let associated_data = associated_data_from(scope, associated_data)?;
        Ok(encrypt(&key, plaintext, &associated_data, limits)?)
    })();
    outcome(scope, result)
}

#[op2]
fn op_vael_crypto_decrypt<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    key: v8::Local<'s, v8::Value>,
    envelope: v8::Local<'s, v8::Value>,
    associated_data: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let result = (|| {
        let limits = CryptoLimits::default();
        let key = key_from_view(&checked_view(scope, key)?)?;
        let envelope = checked_view(scope, envelope)?;
        if envelope.length > MAX_ENVELOPE_BYTES {
            return Err(CryptoError::new(CryptoErrorCode::Limit));
        }
        let envelope = copy_view(&envelope)?;
        let associated_data = associated_data_from(scope, associated_data)?;
        Ok(decrypt(&key, envelope, &associated_data, limits)?)
    })();
    outcome(scope, result)
}

deno_core::extension!(
    vaeljs_crypto,
    ops = [
        op_vael_crypto_generate_envelope_key,
        op_vael_crypto_random_bytes,
        op_vael_crypto_random_int,
        op_vael_crypto_timing_safe_equal,
        op_vael_crypto_encrypt,
        op_vael_crypto_decrypt
    ],
    docs = "Synchronous AES-256-GCM ops behind `Vael.getBuiltInModule(\"vael:crypto\")`."
);

#[cfg(test)]
mod tests {
    use super::*;

    // Unit test: JS adapter error code and class mapping.
    #[test]
    fn errors_have_stable_codes_and_no_input_bytes() {
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Key).code().as_str(),
            Some("VAEL_CRYPTO_KEY")
        );
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Format).code().as_str(),
            Some("VAEL_CRYPTO_FORMAT")
        );
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Authentication)
                .code()
                .as_str(),
            Some("VAEL_CRYPTO_AUTH")
        );
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Random).code().as_str(),
            Some("VAEL_CRYPTO_RANDOM")
        );
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Limit).code().as_str(),
            Some("VAEL_CRYPTO_LIMIT")
        );
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Detached).code().as_str(),
            Some("VAEL_CRYPTO_DETACHED")
        );
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Type).code().as_str(),
            None
        );
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Range).code().as_str(),
            None
        );
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Type).code().js_class(),
            "TypeError"
        );
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Range).code().js_class(),
            "RangeError"
        );
        assert_eq!(
            CryptoError::new(CryptoErrorCode::Random).code().js_class(),
            "Error"
        );
        for code in [
            CryptoErrorCode::Key,
            CryptoErrorCode::Format,
            CryptoErrorCode::Authentication,
            CryptoErrorCode::Random,
            CryptoErrorCode::Limit,
            CryptoErrorCode::Detached,
            CryptoErrorCode::Shared,
            CryptoErrorCode::Type,
            CryptoErrorCode::Range,
        ] {
            let message = CryptoError::new(code).message();
            assert!(!message.is_empty());
            assert!(!message.contains('\u{0}'));
        }
    }
}
