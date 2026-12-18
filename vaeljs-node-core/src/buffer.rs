//! Bounded binary/text encoding and decoding backing `node:buffer`.
//!
//! Supports `utf8`, `hex`, `base64`, `base64url`, `latin1`, and `ascii`
//! encodings with explicit input length bounds to prevent unbounded allocations.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};

use crate::error::NodeCoreError;

/// Node.js `Buffer.constants.MAX_LENGTH` (`2^53 - 1`) as a `u64`.
///
/// This is the JS-visible value; it does not fit in a 32-bit `usize`, so
/// target-sized host code must use [`MAX_LENGTH`] (capped at `usize::MAX`
/// on 32-bit targets) or this constant when comparing against `u64` sizes.
pub const MAX_LENGTH_U64: u64 = 9_007_199_254_740_991;

/// Target-sized maximum allocation length in bytes.
///
/// On 64-bit targets this equals Node.js `Buffer.constants.MAX_LENGTH`
/// (`2^53 - 1`); on 32-bit targets (including `wasm32-unknown-unknown`) it
/// saturates to `usize::MAX`, since the JS-visible value
/// ([`MAX_LENGTH_U64`]) cannot be represented.
#[cfg(target_pointer_width = "64")]
pub const MAX_LENGTH: usize = 9_007_199_254_740_991;

/// Target-sized maximum allocation length in bytes (32-bit cap).
#[cfg(not(target_pointer_width = "64"))]
pub const MAX_LENGTH: usize = usize::MAX;

/// Node.js `Buffer.constants.MAX_STRING_LENGTH` (max UTF-16 code units in a string).
pub const MAX_STRING_LENGTH: usize = 536_870_888;

/// Maximum input byte length accepted by [`decode`].
///
/// Sized for the largest UTF-8 byte representation of a max-length JS string
/// (every code unit a 3-byte BMP scalar gives `3 * MAX_STRING_LENGTH`; the
/// bound is rounded up to `2^31 - 1` so any string a JS engine can hold is
/// accepted and conversion is checked before copying at the host boundary).
pub const MAX_DECODE_INPUT_BYTES: usize = 2_147_483_647;

/// Maximum input byte length accepted by [`try_encode`].
///
/// Matches Node's `MAX_LENGTH`; the binding constraint is the produced
/// string length, enforced per encoding by [`encode_output_estimate`]
/// against [`MAX_STRING_LENGTH`].
pub const MAX_ENCODE_INPUT_BYTES: usize = MAX_LENGTH;

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// Supported buffer encodings matching `node:buffer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Encoding {
    /// UTF-8 text (`"utf8"` / `"utf-8"`).
    Utf8,
    /// Lowercase hexadecimal (`"hex"`).
    Hex,
    /// Standard Base64 (`"base64"`).
    Base64,
    /// URL-safe Base64 without padding (`"base64url"`).
    Base64Url,
    /// ISO-8859-1 / Latin-1 single-byte characters (`"latin1"` / `"binary"`).
    Latin1,
    /// 7-bit ASCII (`"ascii"`).
    Ascii,
    /// Little-endian UTF-16 (`"utf16le"` / `"utf-16le"` / `"ucs2"` / `"ucs-2"`).
    Utf16Le,
}

impl Encoding {
    /// Parses a Node.js buffer encoding name case-insensitively.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("utf8") || name.eq_ignore_ascii_case("utf-8") {
            Some(Self::Utf8)
        } else if name.eq_ignore_ascii_case("hex") {
            Some(Self::Hex)
        } else if name.eq_ignore_ascii_case("base64") {
            Some(Self::Base64)
        } else if name.eq_ignore_ascii_case("base64url") {
            Some(Self::Base64Url)
        } else if name.eq_ignore_ascii_case("latin1") || name.eq_ignore_ascii_case("binary") {
            Some(Self::Latin1)
        } else if name.eq_ignore_ascii_case("ascii") {
            Some(Self::Ascii)
        } else if name.eq_ignore_ascii_case("utf16le")
            || name.eq_ignore_ascii_case("utf-16le")
            || name.eq_ignore_ascii_case("ucs2")
            || name.eq_ignore_ascii_case("ucs-2")
        {
            Some(Self::Utf16Le)
        } else {
            None
        }
    }
}

/// Encodes raw bytes into a [`String`] using `enc`.
///
/// * [`Encoding::Utf8`] replaces invalid UTF-8 sequences with `U+FFFD`.
/// * [`Encoding::Hex`] emits lowercase hex pairs.
/// * [`Encoding::Base64`] emits standard Base64 with `=` padding.
/// * [`Encoding::Base64Url`] emits URL-safe Base64 without padding.
/// * [`Encoding::Latin1`] maps each byte `0x00..=0xFF` to Unicode `U+0000..=U+00FF`.
/// * [`Encoding::Ascii`] masks each byte with `0x7F`, matching Node.js `Buffer.toString('ascii')`.
/// * [`Encoding::Utf16Le`] decodes complete 2-byte little-endian UTF-16 code units,
///   ignoring any trailing odd byte (matching Node.js `Buffer.toString('utf16le')`).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::buffer::{Encoding, decode, encode};
///
/// let encoded = encode(b"hello?", Encoding::Base64Url);
/// assert_eq!(encoded, "aGVsbG8_");
/// assert_eq!(decode(&encoded, Encoding::Base64Url).unwrap(), b"hello?");
/// ```
#[must_use]
pub fn encode(bytes: &[u8], enc: Encoding) -> String {
    // Infallible convenience wrapper: the fallible core reserves exactly
    // before writing, so this only panics when that reservation genuinely
    // fails (out of memory for an already-resident input).
    encode_fallible(bytes, enc).expect("allocation failed while encoding buffer")
}

fn allocation_failed() -> NodeCoreError {
    NodeCoreError::InvalidInput {
        reason: "allocation failed",
    }
}

/// Fallible core of [`encode`]: every allocation is reserved with
/// `try_reserve_exact` first and reported as a clean error on failure.
fn encode_fallible(bytes: &[u8], enc: Encoding) -> Result<String, NodeCoreError> {
    match enc {
        Encoding::Utf8 => {
            // Single emitting pass over allocation-free UTF-8 chunks: the
            // exact output length was counted by `utf8_lossy_lengths`
            // (no lossy `String` is ever materialized), reserved exactly,
            // then valid chunks and one U+FFFD per invalid chunk are pushed.
            let (_, out_len) = utf8_lossy_lengths(bytes);
            let mut out = String::new();
            out.try_reserve_exact(out_len)
                .map_err(|_| allocation_failed())?;
            for chunk in bytes.utf8_chunks() {
                out.push_str(chunk.valid());
                if !chunk.invalid().is_empty() {
                    out.push('\u{FFFD}');
                }
            }
            Ok(out)
        }
        Encoding::Hex => {
            let cap = bytes.len().checked_mul(2).ok_or_else(allocation_failed)?;
            let mut out = String::new();
            out.try_reserve_exact(cap)
                .map_err(|_| allocation_failed())?;
            for &b in bytes {
                out.push(char::from(HEX_DIGITS[usize::from(b >> 4)]));
                out.push(char::from(HEX_DIGITS[usize::from(b & 0x0f)]));
            }
            Ok(out)
        }
        Encoding::Base64 | Encoding::Base64Url => {
            let engine = if enc == Encoding::Base64 {
                &STANDARD
            } else {
                &URL_SAFE_NO_PAD
            };
            let cap = encode_output_estimate(bytes.len(), enc);
            let mut buf: Vec<u8> = Vec::new();
            buf.try_reserve_exact(cap)
                .map_err(|_| allocation_failed())?;
            buf.resize(cap, 0);
            let written = engine
                .encode_slice(bytes, &mut buf)
                .map_err(|_| allocation_failed())?;
            buf.truncate(written);
            String::from_utf8(buf).map_err(|_| NodeCoreError::InvalidEncoding {
                reason: "invalid base64 output",
            })
        }
        Encoding::Latin1 | Encoding::Ascii => {
            let mask: u8 = if enc == Encoding::Latin1 { 0xff } else { 0x7f };
            // Exact UTF-8 length: Latin1 bytes >= 0x80 become two-byte
            // chars; ASCII output is always one byte per input byte.
            let cap = if enc == Encoding::Latin1 {
                let high = bytes.iter().filter(|&&b| b >= 0x80).count();
                bytes
                    .len()
                    .checked_add(high)
                    .ok_or_else(allocation_failed)?
            } else {
                bytes.len()
            };
            let mut out = String::new();
            out.try_reserve_exact(cap)
                .map_err(|_| allocation_failed())?;
            for &b in bytes {
                out.push(char::from(b & mask));
            }
            Ok(out)
        }
        Encoding::Utf16Le => {
            let units = utf16le_units(bytes)?;
            // Exact UTF-8 length of the lossy conversion, so the reserve
            // below never needs to grow (or over-reserve by 3x).
            let mut cap = 0usize;
            for decoded in char::decode_utf16(units.iter().copied()) {
                cap += decoded.unwrap_or('\u{FFFD}').len_utf8();
            }
            let mut out = String::new();
            out.try_reserve_exact(cap)
                .map_err(|_| allocation_failed())?;
            for decoded in char::decode_utf16(units.iter().copied()) {
                out.push(decoded.unwrap_or('\u{FFFD}'));
            }
            Ok(out)
        }
    }
}

/// Exact `(UTF-16 code units, UTF-8 bytes)` lengths of the lossy UTF-8
/// conversion of `bytes` (invalid sequences become U+FFFD, exactly like
/// [`encode`]), computed allocation-free via [`[u8]::utf8_chunks`]: each
/// valid chunk contributes its UTF-16 count and byte length, and each
/// non-empty invalid chunk contributes 1 unit and 3 bytes (`U+FFFD`).
///
/// Used as the `MAX_STRING_LENGTH` preflight for UTF-8 *before* allocating
/// the output string: a large input of multi-byte characters can have a
/// byte count above the limit while its code-unit count fits.
#[must_use]
pub fn utf8_lossy_lengths(bytes: &[u8]) -> (usize, usize) {
    let mut units = 0usize;
    let mut out_len = 0usize;
    for chunk in bytes.utf8_chunks() {
        let valid = chunk.valid();
        units = units.saturating_add(valid.encode_utf16().count());
        out_len = out_len.saturating_add(valid.len());
        if !chunk.invalid().is_empty() {
            units = units.saturating_add(1);
            out_len = out_len.saturating_add(3);
        }
    }
    (units, out_len)
}

/// Exact number of UTF-16 code units in the lossy UTF-8 conversion of
/// `bytes`. See [`utf8_lossy_lengths`].
fn utf8_lossy_to_utf16_len(bytes: &[u8]) -> usize {
    utf8_lossy_lengths(bytes).0
}

/// Upper bound on the number of UTF-16 code units [`encode`] would produce
/// for `input_len` bytes under `enc`.
///
/// Used to enforce Node's `MAX_STRING_LENGTH` *before* allocating the output
/// string (and, at the V8 host boundary, before copying the input bytes).
///
/// For [`Encoding::Utf8`] this is only an upper bound (the raw byte count):
/// the exact UTF-16 code-unit count can be smaller for multi-byte input, so
/// [`try_encode`] never rejects UTF-8 input on this estimate alone.
#[must_use]
pub fn encode_output_estimate(input_len: usize, enc: Encoding) -> usize {
    match enc {
        // Each byte becomes two hex characters.
        Encoding::Hex => input_len.saturating_mul(2),
        // Four base64 characters per three input bytes (rounded up).
        Encoding::Base64 | Encoding::Base64Url => input_len.div_ceil(3).saturating_mul(4),
        // One UTF-16 code unit per two input bytes.
        Encoding::Utf16Le => input_len / 2,
        // Upper bound only for UTF-8 (multi-byte scalars are 1-2 units but
        // 2-4 bytes); latin1/ascii output is exactly 1 unit per byte.
        Encoding::Utf8 | Encoding::Latin1 | Encoding::Ascii => input_len,
    }
}

/// Converts little-endian UTF-16LE `bytes` to code units, ignoring any
/// trailing odd byte (matching Node.js `Buffer.toString('utf16le')`).
///
/// Unlike [`encode`] with [`Encoding::Utf16Le`] (which must return a Rust
/// `String` and therefore lossily replaces lone surrogates), the returned
/// units preserve lone surrogates so engine bindings can construct JS
/// strings from them directly.
///
/// Returns a clean [`NodeCoreError`] if the reservation fails; there is no
/// infallible retry.
pub fn utf16le_units(bytes: &[u8]) -> Result<Vec<u16>, NodeCoreError> {
    let (pairs, _) = bytes.as_chunks::<2>();
    let mut units = Vec::new();
    // No infallible fallback: a failed reservation is a clean error, never
    // a retry through `.collect()` (which would abort on OOM).
    units
        .try_reserve_exact(pairs.len())
        .map_err(|_| allocation_failed())?;
    units.extend(pairs.iter().map(|pair| u16::from_le_bytes(*pair)));
    Ok(units)
}

/// Fallible alias of [`utf16le_units`].
pub fn try_utf16le_units(bytes: &[u8]) -> Result<Vec<u16>, NodeCoreError> {
    utf16le_units(bytes)
}

/// Incremental strict UTF-8 validator (rejects overlong forms, UTF-16
/// surrogates, and values above `U+10FFFF`).
///
/// Lets host bindings validate a view in place (chunked or byte-at-a-time)
/// without first copying it into a contiguous Rust buffer.
#[derive(Clone, Copy, Debug, Default)]
pub struct Utf8Validator {
    remaining: u8,
    code: u32,
    min: u32,
}

impl Utf8Validator {
    /// Creates a validator positioned at a character boundary.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            remaining: 0,
            code: 0,
            min: 0,
        }
    }

    /// Feeds one byte. Returns `false` as soon as the stream is definitively
    /// invalid (the validator should then be discarded).
    pub fn feed(&mut self, byte: u8) -> bool {
        if self.remaining == 0 {
            match byte {
                0x00..=0x7f => {
                    self.code = u32::from(byte);
                    true
                }
                0xc2..=0xdf => {
                    self.remaining = 1;
                    self.code = u32::from(byte & 0x1f);
                    self.min = 0x80;
                    true
                }
                0xe0..=0xef => {
                    self.remaining = 2;
                    self.code = u32::from(byte & 0x0f);
                    self.min = 0x800;
                    true
                }
                0xf0..=0xf4 => {
                    self.remaining = 3;
                    self.code = u32::from(byte & 0x07);
                    self.min = 0x1_0000;
                    true
                }
                _ => false,
            }
        } else {
            if byte & 0xc0 != 0x80 {
                return false;
            }
            self.code = (self.code << 6) | u32::from(byte & 0x3f);
            self.remaining -= 1;
            if self.remaining == 0 {
                let code = self.code;
                code >= self.min && code <= 0x10_ffff && !(0xd800..=0xdfff).contains(&code)
            } else {
                true
            }
        }
    }

    /// Returns `true` if the stream is valid UTF-8 *and* ends on a boundary.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.remaining == 0
    }

    /// Feeds a whole slice; returns `false` on the first invalid byte.
    pub fn feed_slice(&mut self, bytes: &[u8]) -> bool {
        bytes.iter().all(|&b| self.feed(b))
    }
}

/// Encodes `bytes` into text according to `enc`, failing closed if the
/// produced string would exceed Node's `MAX_STRING_LENGTH` code units.
pub fn try_encode(bytes: &[u8], enc: Encoding) -> Result<String, NodeCoreError> {
    // Exact UTF-16 code-unit preflight. For UTF-8 the raw byte count is
    // only an upper bound: a large valid multi-byte input whose byte count
    // exceeds the limit can still fit in code units, so count the actual
    // units of the lossy conversion instead of rejecting on `bytes.len()`.
    let output_units = match enc {
        Encoding::Utf8 => utf8_lossy_to_utf16_len(bytes),
        Encoding::Latin1 | Encoding::Ascii => bytes.len(),
        Encoding::Utf16Le => bytes.len() / 2,
        Encoding::Hex | Encoding::Base64 | Encoding::Base64Url => {
            encode_output_estimate(bytes.len(), enc)
        }
    };
    if output_units > MAX_STRING_LENGTH {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_STRING_LENGTH,
            actual: Some(output_units),
        });
    }
    encode_fallible(bytes, enc)
}

/// Decodes `input` into raw bytes according to `enc`.
///
/// Enforces [`MAX_DECODE_INPUT_BYTES`] and fails closed on invalid hex
/// (VaelJS's documented strict-hex policy). Base64/Base64Url decoding is
/// lenient exactly like Node.js: characters outside the alphabet are
/// ignored, both alphabets are accepted in either encoding, decoding stops
/// at the first `=` padding character, and trailing partial quanta are
/// handled the way Node handles them. Latin1/Ascii writes truncate each
/// UTF-16 code *unit* to its low byte (`unit & 0xFF`), matching Node.js for
/// astral input (a surrogate pair produces two bytes).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::buffer::{Encoding, decode, encode};
///
/// let bytes = decode("deadbeef", Encoding::Hex).unwrap();
/// assert_eq!(bytes, vec![0xde, 0xad, 0xbe, 0xef]);
/// assert_eq!(encode(&bytes, Encoding::Hex), "deadbeef");
/// ```
pub fn decode(input: &str, enc: Encoding) -> Result<Vec<u8>, NodeCoreError> {
    if input.len() > MAX_DECODE_INPUT_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_DECODE_INPUT_BYTES,
            actual: Some(input.len()),
        });
    }

    match enc {
        Encoding::Utf8 => {
            let bytes = input.as_bytes();
            let mut out = Vec::new();
            out.try_reserve_exact(bytes.len())
                .map_err(|_| allocation_failed())?;
            out.extend_from_slice(bytes);
            Ok(out)
        }
        Encoding::Hex => decode_hex(input),
        Encoding::Base64 | Encoding::Base64Url => decode_base64_lenient(input),
        Encoding::Latin1 | Encoding::Ascii => {
            // One output byte per UTF-16 code unit, exactly matching
            // `byte_length` below (astral scalars count twice).
            let units = input.encode_utf16().count();
            let mut out = Vec::new();
            out.try_reserve_exact(units)
                .map_err(|_| allocation_failed())?;
            for unit in input.encode_utf16() {
                out.push((unit & 0xff) as u8);
            }
            Ok(out)
        }
        Encoding::Utf16Le => {
            let units = input.encode_utf16().count();
            let cap = units.checked_mul(2).ok_or_else(allocation_failed)?;
            let mut out = Vec::new();
            out.try_reserve_exact(cap)
                .map_err(|_| allocation_failed())?;
            for unit in input.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            Ok(out)
        }
    }
}

/// Computes the byte length of `input` when encoded with `enc`.
///
/// Enforces [`MAX_DECODE_INPUT_BYTES`].
pub fn byte_length(input: &str, enc: Encoding) -> Result<usize, NodeCoreError> {
    if input.len() > MAX_DECODE_INPUT_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_DECODE_INPUT_BYTES,
            actual: Some(input.len()),
        });
    }

    match enc {
        Encoding::Utf8 => Ok(input.len()),
        Encoding::Latin1 | Encoding::Ascii => Ok(input.encode_utf16().count()),
        Encoding::Hex => Ok(input.len() / 2),
        Encoding::Base64 | Encoding::Base64Url => {
            // Node.js measures base64 length from the UTF-16 code-unit
            // length, discounting at most two trailing `=` padding
            // characters and never stripping interior `=`. Every other
            // code unit counts toward a quantum, including characters the
            // lenient decoder would skip. Remainder 1 contributes no byte.
            // (`Buffer.byteLength("YQ==Yg==", "base64") === 4` in Node.js.)
            let units = input.encode_utf16().count();
            let trailing_pad = input
                .chars()
                .rev()
                .take_while(|&ch| ch == '=')
                .count()
                .min(2);
            let effective = units - trailing_pad;
            let full = effective / 4 * 3;
            let tail = match effective % 4 {
                2 => 1,
                3 => 2,
                _ => 0,
            };
            Ok(full + tail)
        }
        Encoding::Utf16Le => Ok(input.encode_utf16().count() * 2),
    }
}

/// Returns `true` if `bytes` is valid UTF-8 (`node:buffer`'s `isUtf8`).
#[must_use]
pub fn is_utf8(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok()
}

/// Returns `true` if every byte in `bytes` is 7-bit ASCII (`<= 0x7F`, `node:buffer`'s `isAscii`).
#[must_use]
pub fn is_ascii(bytes: &[u8]) -> bool {
    bytes.is_ascii()
}

/// Maps a base64 alphabet byte (standard or URL-safe) to its 6-bit value.
fn base64_value(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some(u32::from(byte - b'A')),
        b'a'..=b'z' => Some(u32::from(byte - b'a' + 26)),
        b'0'..=b'9' => Some(u32::from(byte - b'0' + 52)),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    }
}

/// Floor for the host-side bounded-base64 scan budget (UTF-16 code
/// units): a write that needs only a few output bytes may still scan
/// this far past leading junk before the budget trips.
pub const MAX_NONFLAT_SCAN_UNITS_FLOOR: usize = 64 * 1024;

/// Scanned-code-unit budget for the host bounded base64 decode
/// (`Buffer#write` with `base64`): at least
/// [`MAX_NONFLAT_SCAN_UNITS_FLOOR`], and at least twice the requested
/// output size plus a quantum of slack. A valid all-alphabet input
/// needs only `ceil(4/3 * max_bytes)` symbols to fill the output, so
/// legitimate large writes (which scale with `max_bytes`) stay
/// within budget, while a tiny write facing a huge junk prefix on a
/// non-flat (rope/cons) string stops cleanly instead of re-traversing
/// the rope quadratically. V8 158.1.0 exposes no flatness probe or
/// forward cursor on `v8::String`, so both host bindings apply this
/// budget uniformly.
#[must_use]
pub fn base64_bounded_scan_budget(max_bytes: usize) -> usize {
    max_bytes
        .saturating_mul(2)
        .saturating_add(4096)
        .max(MAX_NONFLAT_SCAN_UNITS_FLOOR)
}

/// Incremental, bounded-output lenient base64 decoder.
///
/// Bytes are fed in arbitrary chunks via
/// [`Base64BoundedDecoder::push_bytes`]; decoding stops permanently at
/// the first `=` padding byte or once `max_bytes` output bytes have
/// been produced, whichever comes first. Characters outside both the
/// standard and URL-safe alphabets are ignored, so non-ASCII input
/// bytes (callers may map code units above `0x7F` to a sentinel such
/// as `0xFF`) are simply dropped. Leftover bits at the end of the
/// stream (including a lone trailing symbol's 6 bits and nonzero
/// unused tail bits) are discarded, matching Node.js.
pub struct Base64BoundedDecoder {
    max_bytes: usize,
    out: Vec<u8>,
    acc: u32,
    nbits: u32,
    done: bool,
}

impl Base64BoundedDecoder {
    /// Creates a decoder that produces at most `max_bytes` output bytes.
    #[must_use]
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            out: Vec::new(),
            acc: 0,
            nbits: 0,
            done: max_bytes == 0,
        }
    }

    /// Appends one decoded byte, growing `out` fallibly and
    /// geometrically only when a byte is actually emitted: the new
    /// capacity target doubles from 64 bytes and is strictly capped
    /// at `max_bytes` (`try_reserve_exact(want - len)` reserves to
    /// exactly `want <= max_bytes`). Nothing is ever reserved on
    /// account of unread input (junk or a `=` suffix), so hostile
    /// trailing input cannot force an allocation.
    fn push_out_byte(&mut self, byte: u8) -> Result<(), NodeCoreError> {
        if self.out.len() == self.out.capacity() {
            let want = if self.out.capacity() == 0 {
                64
            } else {
                self.out.capacity().saturating_mul(2)
            }
            .min(self.max_bytes);
            let additional = want.saturating_sub(self.out.len());
            if additional == 0 {
                return Err(allocation_failed());
            }
            self.out
                .try_reserve_exact(additional)
                .map_err(|_| allocation_failed())?;
        }
        self.out.push(byte);
        Ok(())
    }

    /// Feeds one chunk of input bytes. Returns `true` once decoding is
    /// finished (the first `=` was seen or `max_bytes` output bytes were
    /// produced); callers must stop feeding input as soon as this
    /// returns `true`, which is what makes hostile trailing input
    /// unreachable. Feeding a finished decoder is a no-op returning
    /// `true`.
    pub fn push_bytes(&mut self, chunk: &[u8]) -> Result<bool, NodeCoreError> {
        if self.done {
            return Ok(true);
        }
        if chunk.is_empty() {
            return Ok(false);
        }
        for &byte in chunk {
            if byte == b'=' {
                self.done = true;
                break;
            }
            let Some(value) = base64_value(byte) else {
                continue;
            };
            self.acc = (self.acc << 6) | value;
            self.nbits += 6;
            if self.nbits >= 8 {
                self.nbits -= 8;
                self.push_out_byte((self.acc >> self.nbits) as u8)?;
                if self.out.len() >= self.max_bytes {
                    self.done = true;
                    break;
                }
            }
        }
        Ok(self.done)
    }

    /// Returns the decoded bytes collected so far. Any pending
    /// sub-byte bits are discarded (Node.js lenient tail handling).
    pub fn finish(self) -> Result<Vec<u8>, NodeCoreError> {
        Ok(self.out)
    }
}

/// Lenient Node.js-style base64 decoding shared by `base64` and
/// `base64url`: both alphabets are accepted, characters outside the
/// alphabet (including whitespace) are dropped, decoding stops at the
/// first `=` padding character, and a trailing single-character quantum
/// is ignored. Nonzero unused tail bits are accepted, matching Node.js
/// and forgiving `atob()`.
fn decode_base64_lenient(input: &str) -> Result<Vec<u8>, NodeCoreError> {
    decode_base64_bounded(input, usize::MAX)
}

/// Streaming bounded variant of the lenient base64 decoder: decodes at
/// most `max_bytes` output bytes via [`Base64BoundedDecoder`] and never
/// materializes a scratch buffer sized to the raw input. The scan is
/// O(input) only over the prefix that can contribute output — junk
/// after enough symbols (or after `=` / `max_bytes`) is never examined.
pub fn decode_base64_bounded(input: &str, max_bytes: usize) -> Result<Vec<u8>, NodeCoreError> {
    // One streaming pass over the input prefix that can contribute
    // output: [`Base64BoundedDecoder`] stops at the first `=` or at
    // `max_bytes`, so junk after that point is never examined, and a
    // lone trailing symbol's 6 leftover bits are discarded by
    // `finish` exactly like Node.js.
    let mut decoder = Base64BoundedDecoder::new(max_bytes);
    decoder.push_bytes(input.as_bytes())?;
    decoder.finish()
}

fn decode_hex(input: &str) -> Result<Vec<u8>, NodeCoreError> {
    let bytes = input.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(NodeCoreError::InvalidEncoding {
            reason: "hex input must have an even number of digits",
        });
    }
    let mut out = Vec::new();
    out.try_reserve_exact(bytes.len() / 2)
        .map_err(|_| allocation_failed())?;
    let (pairs, _) = bytes.as_chunks::<2>();
    for pair in pairs {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, NodeCoreError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(NodeCoreError::InvalidEncoding {
            reason: "hex input contains non-hexadecimal character",
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::NodeCoreErrorCode;

    #[test]
    fn round_trips_all_encodings() {
        let all_bytes: Vec<u8> = (0..=255).collect();
        for enc in [
            Encoding::Hex,
            Encoding::Base64,
            Encoding::Base64Url,
            Encoding::Latin1,
        ] {
            let encoded = encode(&all_bytes, enc);
            let decoded = decode(&encoded, enc).unwrap();
            assert_eq!(decoded, all_bytes, "round-trip failed for {enc:?}");
        }

        let ascii_bytes: Vec<u8> = (0..=127).collect();
        let ascii_str = encode(&ascii_bytes, Encoding::Ascii);
        assert_eq!(decode(&ascii_str, Encoding::Ascii).unwrap(), ascii_bytes);

        let utf8 = "vaeljs 🚀 node:buffer";
        let utf8_bytes = decode(utf8, Encoding::Utf8).unwrap();
        assert_eq!(encode(&utf8_bytes, Encoding::Utf8), utf8);
    }

    #[test]
    fn rejects_invalid_inputs() {
        // Strict hex remains the documented policy.
        assert_eq!(
            decode("abc", Encoding::Hex).unwrap_err().code(),
            NodeCoreErrorCode::InvalidEncoding
        );
        assert_eq!(
            decode("zzzz", Encoding::Hex).unwrap_err().code(),
            NodeCoreErrorCode::InvalidEncoding
        );
        // Base64 decoding is lenient like Node.js: invalid characters are
        // ignored and both alphabets are accepted in either encoding.
        assert_eq!(decode("!!!", Encoding::Base64).unwrap(), Vec::<u8>::new());
        assert_eq!(
            decode("a+b/", Encoding::Base64Url).unwrap(),
            decode("a+b/", Encoding::Base64).unwrap()
        );
        assert_eq!(decode("aGVs!bG8=", Encoding::Base64).unwrap(), b"hello");
        assert_eq!(decode("Y", Encoding::Base64).unwrap(), Vec::<u8>::new());
        assert_eq!(decode("YQ", Encoding::Base64).unwrap(), b"a");
        // Latin1/Ascii writes truncate each UTF-16 code unit to its low byte.
        assert_eq!(decode("€", Encoding::Latin1).unwrap(), vec![0xac]);
        assert_eq!(decode("é", Encoding::Ascii).unwrap(), vec![0xe9]);
        assert_eq!(byte_length("€", Encoding::Latin1).unwrap(), 1);
        // Astral scalars are surrogate pairs: two code units, two bytes.
        assert_eq!(decode("🚀", Encoding::Latin1).unwrap(), vec![0x3d, 0x80]);
        assert_eq!(decode("🚀", Encoding::Ascii).unwrap(), vec![0x3d, 0x80]);
        assert_eq!(byte_length("🚀", Encoding::Latin1).unwrap(), 2);
        assert_eq!(byte_length("🚀", Encoding::Ascii).unwrap(), 2);
    }

    #[test]
    fn base64_decode_stops_at_first_padding_and_allows_trailing_bits() {
        // Node.js stops at the first `=`, even mid-string.
        assert_eq!(decode("YQ==Yg==", Encoding::Base64).unwrap(), vec![0x61]);
        assert_eq!(
            decode("YWI=YWI=", Encoding::Base64).unwrap(),
            vec![0x61, 0x62]
        );
        assert_eq!(decode("YQ==\nYg==", Encoding::Base64).unwrap(), vec![0x61]);
        // Nonzero unused tail bits are accepted leniently (Node/atob):
        // "YR" carries trailing bits 0001 yet decodes to "a".
        assert_eq!(decode("YR", Encoding::Base64).unwrap(), vec![0x61]);
        assert_eq!(decode("YWI=", Encoding::Base64).unwrap(), vec![0x61, 0x62]);
        // byteLength discounts at most two trailing `=` and counts UTF-16
        // code units (interior `=` counts, astral chars count twice).
        assert_eq!(byte_length("YQ==Yg==", Encoding::Base64).unwrap(), 4);
        assert_eq!(byte_length("YQ===", Encoding::Base64).unwrap(), 2);
        assert_eq!(byte_length("====", Encoding::Base64).unwrap(), 1);
        assert_eq!(byte_length("🚀🚀", Encoding::Base64).unwrap(), 3);
        assert_eq!(byte_length("éééé", Encoding::Base64).unwrap(), 3);
    }

    #[test]
    fn utf8_preflight_counts_utf16_units_not_bytes() {
        // "é" is 2 UTF-8 bytes but 1 UTF-16 unit; "🚀" is 4 bytes, 2 units.
        assert_eq!(utf8_lossy_to_utf16_len("é".as_bytes()), 1);
        assert_eq!(utf8_lossy_to_utf16_len("🚀".as_bytes()), 2);
        assert_eq!(utf8_lossy_to_utf16_len(&[0xff]), 1);
        assert_eq!(utf8_lossy_to_utf16_len(&[0xe0, 0x80]), 2);
        // The JS-visible maximum is a u64; the target-sized one saturates.
        assert_eq!(MAX_LENGTH_U64, 9_007_199_254_740_991);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(MAX_LENGTH, 9_007_199_254_740_991);
        #[cfg(not(target_pointer_width = "64"))]
        assert_eq!(MAX_LENGTH, usize::MAX);
    }

    #[test]
    fn utf8_lossy_lengths_matches_lossy_encode() {
        // (UTF-16 units, UTF-8 bytes) of the lossy conversion, without
        // materializing it: valid chunks count exactly, each invalid
        // chunk counts one U+FFFD (1 unit, 3 bytes).
        assert_eq!(utf8_lossy_lengths(b""), (0, 0));
        assert_eq!(utf8_lossy_lengths("é".as_bytes()), (1, 2));
        assert_eq!(utf8_lossy_lengths("🚀".as_bytes()), (2, 4));
        assert_eq!(utf8_lossy_lengths(&[0xff]), (1, 3));
        assert_eq!(utf8_lossy_lengths(&[0x61, 0xff, 0x62]), (3, 5));
        for bytes in [
            b"hello".as_slice(),
            "héllo 🚀".as_bytes(),
            &[0xe0, 0x80][..],
            &[0xed, 0xa0, 0x80][..],
            &[0xf0, 0x80][..],
        ] {
            let lossy = String::from_utf8_lossy(bytes);
            assert_eq!(
                utf8_lossy_lengths(bytes),
                (lossy.encode_utf16().count(), lossy.len()),
                "case {bytes:?}"
            );
            assert_eq!(encode(bytes, Encoding::Utf8), lossy.as_ref());
        }
    }

    #[test]
    fn base64_bounded_decode_stops_at_max_bytes_and_padding() {
        assert_eq!(decode_base64_bounded("YQ==", 0).unwrap(), Vec::<u8>::new());
        assert_eq!(decode_base64_bounded("YQ==", 1).unwrap(), vec![0x61]);
        // Junk before the needed symbols is skipped; scanning stops as
        // soon as `max_bytes` output bytes are available.
        assert_eq!(
            decode_base64_bounded("!!!!!!!!!!!!!!!!!!!!YQ", 1).unwrap(),
            vec![0x61]
        );
        assert_eq!(
            decode_base64_bounded("YWJjZA==", 2).unwrap(),
            vec![0x61, 0x62]
        );
        assert_eq!(
            decode_base64_bounded("YWJjZA==", 4).unwrap(),
            vec![0x61, 0x62, 0x63, 0x64]
        );
        // Decoding stops at the first `=` even mid-string.
        assert_eq!(decode_base64_bounded("YQ==Yg==", 8).unwrap(), vec![0x61]);
        // Unbounded path is the lenient decoder.
        assert_eq!(decode_base64_lenient("YR").unwrap(), vec![0x61]);
    }

    #[test]
    fn base64_bounded_decoder_streams_across_chunks() {
        // Chunk boundaries may fall anywhere, including inside a
        // quantum and around ignored junk bytes.
        let mut decoder = Base64BoundedDecoder::new(16);
        assert!(!decoder.push_bytes(b"aGV").unwrap());
        assert!(!decoder.push_bytes(b"s!b").unwrap());
        assert!(!decoder.push_bytes(b"G8").unwrap());
        assert!(decoder.push_bytes(b"=trailing junk").unwrap());
        // A finished decoder stays finished.
        assert!(decoder.push_bytes(b"more").unwrap());
        assert_eq!(decoder.finish().unwrap(), b"hello");

        // Stopping at `max_bytes` mid-stream makes later chunks no-ops.
        let mut decoder = Base64BoundedDecoder::new(2);
        assert!(decoder.push_bytes(b"YWJjZA==").unwrap());
        assert_eq!(decoder.finish().unwrap(), b"ab");

        let mut decoder = Base64BoundedDecoder::new(0);
        assert!(decoder.push_bytes(b"YQ==").unwrap());
        assert_eq!(decoder.finish().unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn base64_bounded_decoder_grows_geometrically_on_emit_only() {
        // Nothing is reserved for unread input: a chunk of pure junk
        // or an immediate `=` emits no byte, so capacity stays zero
        // no matter how large the (never-decoded) suffix is.
        let mut decoder = Base64BoundedDecoder::new(16);
        assert!(!decoder.push_bytes(&vec![b'!'; 1024]).unwrap());
        assert_eq!(decoder.out.capacity(), 0);
        assert!(decoder.push_bytes(b"==== trailing junk").unwrap());
        assert_eq!(decoder.out.capacity(), 0);
        assert_eq!(decoder.finish().unwrap(), Vec::<u8>::new());

        // Multi-chunk growth is geometric (64 -> 128 -> 256 -> ...)
        // and the capacity target never exceeds `max_bytes`.
        let payload = vec![0x61u8; 200];
        let encoded = encode(&payload, Encoding::Base64);
        let mut decoder = Base64BoundedDecoder::new(1024);
        for chunk in encoded.as_bytes().chunks(7) {
            let _ = decoder.push_bytes(chunk).unwrap();
            assert!(decoder.out.capacity() <= 1024);
        }
        assert_eq!(decoder.out.len(), 200);
        assert_eq!(decoder.out.capacity(), 256);
        assert_eq!(decoder.finish().unwrap(), payload);

        // With a small allowance the final growth is capped at
        // exactly `max_bytes`, and decoding stops there.
        let mut decoder = Base64BoundedDecoder::new(10);
        assert!(decoder.push_bytes(encoded.as_bytes()).unwrap());
        assert_eq!(decoder.out.len(), 10);
        assert_eq!(decoder.out.capacity(), 10);
        assert_eq!(decoder.finish().unwrap(), vec![0x61u8; 10]);

        // The one-shot bounded helper reserves nothing for a huge
        // padding suffix when the allowance is tiny.
        let padded = format!("YQ=={}", "!".repeat(4096));
        assert_eq!(decode_base64_bounded(&padded, 1).unwrap(), vec![0x61]);
    }

    #[test]
    fn base64_bounded_scan_budget_scales_with_output() {
        assert_eq!(base64_bounded_scan_budget(0), 65_536);
        assert_eq!(base64_bounded_scan_budget(1), 65_536);
        assert_eq!(base64_bounded_scan_budget(16 * 1024 * 1024), 33_558_528);
        assert_eq!(base64_bounded_scan_budget(usize::MAX), usize::MAX);
    }

    #[test]
    fn utf16le_units_is_fallible_and_preserves_surrogates() {
        assert_eq!(utf16le_units(&[0x41, 0x00]).unwrap(), vec![0x0041]);
        assert_eq!(utf16le_units(&[0x3d, 0xd8]).unwrap(), vec![0xd83d]);
        assert_eq!(utf16le_units(&[0x41]).unwrap(), Vec::<u16>::new());
        assert_eq!(try_utf16le_units(&[]).unwrap(), Vec::<u16>::new());
    }

    #[test]
    fn base64_byte_length_matches_node_without_decoding() {
        // Node counts every non-`=` character toward a quantum.
        assert_eq!(byte_length("aGVs!bG8=", Encoding::Base64).unwrap(), 6);
        assert_eq!(byte_length("!!!", Encoding::Base64).unwrap(), 2);
        assert_eq!(byte_length("Y", Encoding::Base64).unwrap(), 0);
        assert_eq!(byte_length("YQ==", Encoding::Base64).unwrap(), 1);
        assert_eq!(byte_length("YWI=", Encoding::Base64).unwrap(), 2);
        assert_eq!(byte_length("YWJj", Encoding::Base64).unwrap(), 3);
        assert_eq!(byte_length("a-b_", Encoding::Base64Url).unwrap(), 3);
        assert_eq!(byte_length("", Encoding::Base64).unwrap(), 0);
    }

    #[test]
    fn encode_output_estimate_and_try_encode_limits() {
        assert_eq!(encode_output_estimate(3, Encoding::Hex), 6);
        assert_eq!(encode_output_estimate(3, Encoding::Base64), 4);
        assert_eq!(encode_output_estimate(4, Encoding::Utf16Le), 2);
        assert_eq!(
            try_encode(&vec![0u8; 70 * 1024 * 1024], Encoding::Base64)
                .unwrap()
                .len(),
            97_867_096
        );
        assert_eq!(
            try_encode(&vec![0u8; MAX_STRING_LENGTH / 2 + 1], Encoding::Hex)
                .unwrap_err()
                .code(),
            NodeCoreErrorCode::InputTooLarge
        );
    }

    #[test]
    fn utf8_validator_matches_strict_utf8() {
        let cases: [&[u8]; 12] = [
            b"",
            b"hello",
            "héllo 🚀".as_bytes(),
            &[0xff],
            &[0xc0, 0xaf],
            &[0xed, 0xa0, 0x80],
            &[0xf4, 0x90, 0x80, 0x80],
            &[0xf5, 0x80, 0x80, 0x80],
            &[0xe2, 0x82],
            &[0xe2, 0x82, 0xac],
            &[0x80],
            &[0xf0, 0x9f, 0x9a, 0x80],
        ];
        for case in cases {
            let mut validator = Utf8Validator::new();
            let streamed = validator.feed_slice(case) && validator.is_complete();
            assert_eq!(streamed, is_utf8(case), "case {case:?}");
            // Byte-at-a-time feeding must agree with slice feeding.
            let mut bytewise = Utf8Validator::new();
            let mut ok = true;
            for &b in case {
                ok = bytewise.feed(b) && ok;
            }
            assert_eq!(
                ok && bytewise.is_complete(),
                is_utf8(case),
                "bytewise {case:?}"
            );
        }
    }

    #[test]
    fn utf16le_handles_bmp_surrogate_pairs_and_odd_length_buffers() {
        assert_eq!(Encoding::parse("utf16le"), Some(Encoding::Utf16Le));
        assert_eq!(Encoding::parse("UTF-16LE"), Some(Encoding::Utf16Le));
        assert_eq!(Encoding::parse("ucs2"), Some(Encoding::Utf16Le));
        assert_eq!(Encoding::parse("ucs-2"), Some(Encoding::Utf16Le));

        let text = "Aé🚀";
        let bytes = decode(text, Encoding::Utf16Le).unwrap();
        // 'A' -> 0x41 0x00, 'é' (U+00E9) -> 0xe9 0x00, '🚀' (U+1F680) -> D83D DE80
        assert_eq!(bytes, vec![0x41, 0x00, 0xe9, 0x00, 0x3d, 0xd8, 0x80, 0xde]);
        assert_eq!(byte_length(text, Encoding::Utf16Le).unwrap(), 8);
        assert_eq!(encode(&bytes, Encoding::Utf16Le), text);

        // Trailing odd byte is truncated on decode-to-string (`Buffer.toString('utf16le')`).
        assert_eq!(encode(&[0x41, 0x00, 0x42], Encoding::Utf16Le), "A");
        assert_eq!(encode(&[0xff], Encoding::Utf16Le), "");
    }

    #[test]
    fn checks_is_utf8_and_is_ascii() {
        assert!(is_utf8(b"hello \xf0\x9f\x9a\x80"));
        assert!(!is_utf8(&[0xff, 0xfe]));
        assert!(is_ascii(b"hello 123\x7f"));
        assert!(!is_ascii(b"hello \x80"));
    }
}
