//! Bounded binary/text encoding and decoding backing `node:buffer`.
//!
//! Supports `utf8`, `hex`, `base64`, `base64url`, `latin1`, and `ascii`
//! encodings with explicit input length bounds to prevent unbounded allocations.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::alphabet;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::{
    GeneralPurpose, GeneralPurposeConfig, STANDARD, URL_SAFE_NO_PAD,
};

use crate::error::NodeCoreError;

/// Maximum input byte length accepted by [`decode`] (`16 MiB`).
pub const MAX_DECODE_INPUT_BYTES: usize = 16 * 1024 * 1024;

/// Maximum input byte length accepted by [`try_encode`] (`64 MiB`).
pub const MAX_ENCODE_INPUT_BYTES: usize = 64 * 1024 * 1024;

const BASE64_LENIENT_PAD: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

const BASE64URL_LENIENT_PAD: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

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
    match enc {
        Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        Encoding::Hex => {
            let cap = bytes.len().min(MAX_ENCODE_INPUT_BYTES).saturating_mul(2);
            let mut out = String::with_capacity(cap);
            for &b in bytes {
                let _ = write!(out, "{b:02x}");
            }
            out
        }
        Encoding::Base64 => STANDARD.encode(bytes),
        Encoding::Base64Url => URL_SAFE_NO_PAD.encode(bytes),
        Encoding::Latin1 => {
            let mut out = String::with_capacity(bytes.len());
            for &b in bytes {
                out.push(char::from(b));
            }
            out
        }
        Encoding::Ascii => {
            let mut out = String::with_capacity(bytes.len());
            for &b in bytes {
                out.push(char::from(b & 0x7f));
            }
            out
        }
        Encoding::Utf16Le => {
            let (pairs, _) = bytes.as_chunks::<2>();
            let units: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
            String::from_utf16_lossy(&units)
        }
    }
}

/// Encodes `bytes` into text according to `enc`, failing closed if `bytes.len()`
/// exceeds [`MAX_ENCODE_INPUT_BYTES`] (`64 MiB`).
pub fn try_encode(bytes: &[u8], enc: Encoding) -> Result<String, NodeCoreError> {
    if bytes.len() > MAX_ENCODE_INPUT_BYTES {
        return Err(NodeCoreError::InputTooLarge {
            limit: MAX_ENCODE_INPUT_BYTES,
            actual: Some(bytes.len()),
        });
    }
    Ok(encode(bytes, enc))
}

/// Decodes `input` into raw bytes according to `enc`.
///
/// Enforces [`MAX_DECODE_INPUT_BYTES`] and fails closed on invalid hex,
/// malformed Base64/Base64Url, code points above `U+00FF` for [`Encoding::Latin1`],
/// or non-ASCII characters for [`Encoding::Ascii`].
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
        Encoding::Utf8 => Ok(input.as_bytes().to_vec()),
        Encoding::Hex => decode_hex(input),
        Encoding::Base64 => BASE64_LENIENT_PAD.decode(input.as_bytes()).map_err(|_| {
            NodeCoreError::InvalidEncoding {
                reason: "invalid base64 input",
            }
        }),
        Encoding::Base64Url => BASE64URL_LENIENT_PAD.decode(input.as_bytes()).map_err(|_| {
            NodeCoreError::InvalidEncoding {
                reason: "invalid base64url input",
            }
        }),
        Encoding::Latin1 => {
            let mut out = Vec::with_capacity(input.chars().count());
            for ch in input.chars() {
                let code = u32::from(ch);
                if code > 0xff {
                    return Err(NodeCoreError::InvalidEncoding {
                        reason: "latin1 input contains code point above U+00FF",
                    });
                }
                out.push(code as u8);
            }
            Ok(out)
        }
        Encoding::Ascii => {
            if !input.is_ascii() {
                return Err(NodeCoreError::InvalidEncoding {
                    reason: "ascii input contains non-ASCII character",
                });
            }
            Ok(input.as_bytes().to_vec())
        }
        Encoding::Utf16Le => {
            let mut out = Vec::with_capacity(input.len() * 2);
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
        Encoding::Base64 | Encoding::Base64Url => decode(input, enc).map(|v| v.len()),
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

fn decode_hex(input: &str) -> Result<Vec<u8>, NodeCoreError> {
    let bytes = input.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(NodeCoreError::InvalidEncoding {
            reason: "hex input must have an even number of digits",
        });
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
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
        assert_eq!(
            decode("abc", Encoding::Hex).unwrap_err().code(),
            NodeCoreErrorCode::InvalidEncoding
        );
        assert_eq!(
            decode("zzzz", Encoding::Hex).unwrap_err().code(),
            NodeCoreErrorCode::InvalidEncoding
        );
        assert_eq!(
            decode("!!!", Encoding::Base64).unwrap_err().code(),
            NodeCoreErrorCode::InvalidEncoding
        );
        assert_eq!(
            decode("a+b/", Encoding::Base64Url).unwrap_err().code(),
            NodeCoreErrorCode::InvalidEncoding
        );
        assert_eq!(
            decode("€", Encoding::Latin1).unwrap_err().code(),
            NodeCoreErrorCode::InvalidEncoding
        );
        assert_eq!(
            decode("é", Encoding::Ascii).unwrap_err().code(),
            NodeCoreErrorCode::InvalidEncoding
        );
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
