//! Content-Type charset decoding for buffered `vael:fetch` bodies.
//!
//! Absent or `utf-8` charsets stay strict UTF-8. `iso-8859-1` / `latin1` map
//! bytes to Unicode code points. `windows-1252` uses the WHATWG table. No
//! extra crates.

use crate::fetch::error::FetchError;

/// Decodes `bytes` using the charset declared by a `Content-Type` header value.
///
/// The decoded output is capped at `bytes.len() * 3`, which is the maximum
/// UTF-8 expansion of a windows-1252 or latin1 body.
///
/// # Errors
///
/// Returns [`FetchError::InvalidUtf8`] when the charset is absent, `utf-8`, or
/// unrecognized and `bytes` are not strict UTF-8. Returns [`FetchError::Limit`]
/// when the decoded output would exceed the expansion cap.
pub fn decode_body_text(bytes: &[u8], content_type: Option<&str>) -> Result<String, FetchError> {
    decode_body_text_limited(bytes, content_type, bytes.len().saturating_mul(3))
}

/// Decodes `bytes` and refuses to allocate when the worst-case UTF-8 expansion
/// exceeds `max_output_bytes`.
///
/// # Errors
///
/// Returns [`FetchError::Limit`] before allocating when
/// `bytes.len() * 3 > max_output_bytes` for an expanding charset, or when a
/// UTF-8 body is already larger than the cap. Returns [`FetchError::InvalidUtf8`]
/// when strict UTF-8 decoding fails.
pub fn decode_body_text_limited(
    bytes: &[u8],
    content_type: Option<&str>,
    max_output_bytes: usize,
) -> Result<String, FetchError> {
    let kind = charset_kind(content_type);
    let worst = match kind {
        CharsetKind::Utf8 => bytes.len(),
        CharsetKind::Latin1 | CharsetKind::Windows1252 => bytes.len().saturating_mul(3),
    };
    if worst > max_output_bytes {
        return Err(FetchError::Limit);
    }
    match kind {
        CharsetKind::Utf8 => {
            let text = std::str::from_utf8(bytes).map_err(|_| FetchError::InvalidUtf8)?;
            let mut out = String::new();
            out.try_reserve_exact(text.len())
                .map_err(|_| FetchError::Limit)?;
            out.push_str(text);
            Ok(out)
        }
        CharsetKind::Latin1 => {
            // Exact worst-case capacity (`bytes.len() * 3`): every source
            // byte expands to at most one 3-byte UTF-8 scalar, so decoding
            // never reallocates beyond the reserved cap. Allocation failure
            // maps to `FetchError::Limit`, never a panic or I/O error.
            let mut out = String::new();
            out.try_reserve_exact(worst)
                .map_err(|_| FetchError::Limit)?;
            for byte in bytes {
                out.push(char::from(*byte));
            }
            if out.len() > worst {
                return Err(FetchError::Limit);
            }
            Ok(out)
        }
        CharsetKind::Windows1252 => {
            let mut out = String::new();
            out.try_reserve_exact(worst)
                .map_err(|_| FetchError::Limit)?;
            for byte in bytes {
                out.push(windows_1252(*byte));
            }
            if out.len() > worst {
                return Err(FetchError::Limit);
            }
            Ok(out)
        }
    }
}

/// Worst-case UTF-8 output length for decoding `byte_len` input bytes under
/// the declared `content_type` charset (exact `byte_len` for strict UTF-8,
/// `byte_len * 3` for expanding single-byte charsets).
#[must_use]
pub fn decode_worst_case_bytes(byte_len: usize, content_type: Option<&str>) -> usize {
    match charset_kind(content_type) {
        CharsetKind::Utf8 => byte_len,
        CharsetKind::Latin1 | CharsetKind::Windows1252 => byte_len.saturating_mul(3),
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum CharsetKind {
    Utf8,
    Latin1,
    Windows1252,
}

fn charset_kind(content_type: Option<&str>) -> CharsetKind {
    let Some(value) = content_type_charset_value(content_type) else {
        return CharsetKind::Utf8;
    };
    if param_value_matches(value, "iso-8859-1")
        || param_value_matches(value, "iso8859-1")
        || param_value_matches(value, "latin1")
        || param_value_matches(value, "latin-1")
    {
        return CharsetKind::Latin1;
    }
    if param_value_matches(value, "windows-1252") || param_value_matches(value, "cp1252") {
        return CharsetKind::Windows1252;
    }
    CharsetKind::Utf8
}

/// Case-insensitive ASCII match of a (possibly quoted) parameter value slice
/// against `target` without allocating: the value is inspected in place, so
/// no heap copy happens before the caller's bounds checks.
///
/// Per RFC 9110 §5.6.2 / §5.6.4, `quoted-pair` (`\x`) is only legal inside a
/// `quoted-string` (`"..."`), never inside an unquoted `token`: backslash
/// unescaping applies strictly to quoted values, while unquoted values must
/// consist solely of valid HTTP `tchar` bytes (which exclude `\`) and are
/// compared literally.
fn param_value_matches(value: &str, target: &str) -> bool {
    let quoted = value.len() >= 2 && value.starts_with('"') && value.ends_with('"');
    let inner = unquoted_slice(value);
    if !quoted {
        // Unquoted token: every byte must be a `tchar` (RFC 9110 §5.6.2) —
        // a backslash (or any other separator/control/non-ASCII byte) makes
        // the value an invalid token that can never select a decoder, and
        // no unescaping is performed.
        if !inner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            return false;
        }
        return inner.eq_ignore_ascii_case(target);
    }
    let mut target_chars = target.chars();
    let mut chars = inner.chars();
    loop {
        let next = chars.next();
        let want = target_chars.next();
        match (next, want) {
            (None, None) => return true,
            (None, Some(_)) | (Some(_), None) => return false,
            (Some('\\'), Some(want)) => match chars.next() {
                Some(escaped) => {
                    if !escaped.eq_ignore_ascii_case(&want) {
                        return false;
                    }
                }
                None => return false,
            },
            (Some(got), Some(want)) => {
                if !got.eq_ignore_ascii_case(&want) {
                    return false;
                }
            }
        }
    }
}

fn unquoted_slice(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"' {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

/// RFC 9110 `Content-Type` `charset` parameter.
///
/// Parameters are split on `;` outside quoted strings. Optional whitespace
/// around `=` is ignored. The parameter name must be exactly `charset`
/// (case-insensitive). Quoted values are unquoted, including backslash escapes.
fn content_type_charset_value(content_type: Option<&str>) -> Option<&str> {
    let raw = content_type?;
    let mut parts = split_media_type_parameters(raw);
    let _media = parts.next();
    for part in parts {
        let part = trim_ows(part);
        if part.is_empty() {
            continue;
        }
        let Some((name, value)) = split_parameter(part) else {
            continue;
        };
        if !trim_ows(name).eq_ignore_ascii_case("charset") {
            continue;
        }
        return Some(trim_ows(value));
    }
    None
}

fn split_media_type_parameters(raw: &str) -> impl Iterator<Item = &str> {
    MediaTypeParts { rest: raw }
}

struct MediaTypeParts<'a> {
    rest: &'a str,
}

impl<'a> Iterator for MediaTypeParts<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let bytes = self.rest.as_bytes();
        let mut quoted = false;
        let mut escaped = false;
        for (idx, &byte) in bytes.iter().enumerate() {
            if escaped {
                escaped = false;
                continue;
            }
            if quoted && byte == b'\\' {
                escaped = true;
                continue;
            }
            if byte == b'"' {
                quoted = !quoted;
                continue;
            }
            if byte == b';' && !quoted {
                let part = &self.rest[..idx];
                self.rest = &self.rest[idx + 1..];
                return Some(part);
            }
        }
        let part = self.rest;
        self.rest = "";
        Some(part)
    }
}

fn split_parameter(part: &str) -> Option<(&str, &str)> {
    let bytes = part.as_bytes();
    let mut quoted = false;
    let mut escaped = false;
    for (idx, &byte) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if quoted && byte == b'\\' {
            escaped = true;
            continue;
        }
        if byte == b'"' {
            quoted = !quoted;
            continue;
        }
        if byte == b'=' && !quoted {
            return Some((&part[..idx], &part[idx + 1..]));
        }
    }
    None
}

fn trim_ows(value: &str) -> &str {
    value.trim_matches(|c: char| c == ' ' || c == '\t')
}

fn windows_1252(byte: u8) -> char {
    const SPECIAL: [char; 32] = [
        '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}',
        '\u{017D}', '\u{008F}', '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}',
        '\u{2022}', '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}',
        '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
    ];
    if (0x80..0xA0).contains(&byte) {
        SPECIAL[(byte - 0x80) as usize]
    } else {
        char::from(byte)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latin1_and_windows_1252_round_trip_known_bytes() {
        let euro = decode_body_text(&[0x80], Some("text/plain; charset=windows-1252")).unwrap();
        assert_eq!(euro, "€");
        let latin = decode_body_text(&[0xE9], Some("text/plain; charset=ISO-8859-1")).unwrap();
        assert_eq!(latin, "é");
        assert!(decode_body_text(&[0xFF], Some("text/plain; charset=utf-8")).is_err());
        assert_eq!(decode_body_text(b"ok", None).unwrap(), "ok");
        let quoted = decode_body_text(
            &[0xE9],
            Some("text/plain; charset=\"ISO-8859-1\"; boundary=\"a;b\""),
        )
        .unwrap();
        assert_eq!(quoted, "é");
        assert!(
            decode_body_text_limited(&[0x80], Some("text/plain; charset=windows-1252"), 2).is_err()
        );
    }

    #[test]
    fn unquoted_backslash_escape_does_not_select_a_legacy_decoder() {
        // RFC 9110: `quoted-pair` is legal only inside a quoted-string. An
        // unquoted `win\dows-1252` (literal backslash) is not a valid token,
        // so it must NOT be unescaped to `windows-1252` — the strict UTF-8
        // fallback rejects the lone `0x80` byte instead of decoding `€`.
        assert!(decode_body_text(&[0x80], Some("text/plain; charset=win\\dows-1252")).is_err());
        // Same for `u\tf-8`: no unescaping to `utf-8` (behaviorally the
        // strict-UTF-8 fallback either way, but the token is invalid).
        assert!(decode_body_text(&[0xFF], Some("text/plain; charset=u\\tf-8")).is_err());
        assert_eq!(
            decode_body_text(b"ok", Some("text/plain; charset=u\\tf-8")).unwrap(),
            "ok"
        );
        // Inside a quoted-string the escape IS legal and still selects the
        // decoder.
        let quoted =
            decode_body_text(&[0x80], Some("text/plain; charset=\"win\\dows-1252\"")).unwrap();
        assert_eq!(quoted, "€");
    }
}
