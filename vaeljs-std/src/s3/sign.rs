//! AWS Signature Version 4 signing (header and presigned-query), S3 URI
//! encoding, checksums, and calendar helpers. Pure computation, zero I/O.

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

type HmacSha256 = Hmac<Sha256>;

/// SHA-256 hex digest of `data`.
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex_bytes(&digest)
}

/// Hex-encodes bytes lower-case.
#[must_use]
pub fn hex_bytes(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    Zeroizing::new(mac.finalize().into_bytes().to_vec())
}

/// RFC 3986 unreserved byte check used by SigV4 `aws_uri_encode`.
#[must_use]
pub const fn is_unreserved(byte: u8) -> bool {
    matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~')
}

/// Percent-encodes `value`. When `encode_slash` is false, `/` separators are
/// kept (object-key path encoding); query components encode `/` as well.
#[must_use]
pub fn uri_encode(value: &str, encode_slash: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if is_unreserved(byte) || (byte == b'/' && !encode_slash) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Encodes an object key for a canonical URI path: split on `/`, encode each
/// segment, preserve separators (including empty segments from `//`).
#[must_use]
pub fn encode_key_path(key: &str) -> String {
    uri_encode(key, false)
}

/// Encodes a list of path segments and joins them under a leading `/`.
#[must_use]
pub fn encode_path_segments(segments: &[&str]) -> String {
    let mut out = String::from("/");
    for (i, seg) in segments.iter().enumerate() {
        if i > 0 {
            out.push('/');
        }
        out.push_str(&uri_encode(seg, true));
    }
    out
}

/// Canonical query string: encode keys/values, sort by encoded key then
/// encoded value, keep trailing `=` for empty values.
#[must_use]
pub fn canonical_query(query: &[(String, String)]) -> String {
    let mut encoded: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| (uri_encode(k, true), uri_encode(v, true)))
        .collect();
    encoded.sort();
    encoded
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// Trims and collapses sequential spaces in a header value (SigV4 rule).
#[must_use]
pub fn canonical_header_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_space = true; // also trims leading whitespace
    for ch in value.chars() {
        if ch == ' ' || ch == '\t' {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
        } else {
            out.push(ch);
            last_space = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

/// A broken-down UTC date/time derived from a Unix timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTimeParts {
    /// Four-digit year.
    pub year: i64,
    /// Month `1..=12`.
    pub month: u32,
    /// Day of month `1..=31`.
    pub day: u32,
    /// Hour `0..=23`.
    pub hour: u32,
    /// Minute `0..=59`.
    pub minute: u32,
    /// Second `0..=59`.
    pub second: u32,
}

/// Days from civil date (Howard Hinnant's algorithm).
#[must_use]
pub const fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = y_adj - era * 400;
    let mp = if m > 2 {
        (m - 3) as i64
    } else {
        (m + 9) as i64
    };
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Civil date from days since the Unix epoch.
#[must_use]
pub const fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Breaks a Unix timestamp (seconds) into UTC parts.
#[must_use]
pub fn parts_from_timestamp(secs: i64) -> DateTimeParts {
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    DateTimeParts {
        year,
        month,
        day,
        hour: (tod / 3600) as u32,
        minute: ((tod % 3600) / 60) as u32,
        second: (tod % 60) as u32,
    }
}

/// Formats `YYYYMMDDTHHMMSSZ`.
#[must_use]
pub fn format_amz_date(p: &DateTimeParts) -> String {
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        p.year, p.month, p.day, p.hour, p.minute, p.second
    )
}

/// Formats `YYYYMMDD`.
#[must_use]
pub fn format_date_stamp(p: &DateTimeParts) -> String {
    format!("{:04}{:02}{:02}", p.year, p.month, p.day)
}

/// Parses an HTTP IMF-fixdate (`Mon, 02 Jan 2024 15:04:05 GMT`) to Unix
/// seconds. Returns `None` for unrecognised shapes.
#[must_use]
pub fn parse_http_date(value: &str) -> Option<i64> {
    // Split on spaces and commas: ["Mon", "02", "Jan", "2024", "15:04:05", "GMT"]
    let fields: Vec<&str> = value.split([' ', ',']).filter(|s| !s.is_empty()).collect();
    if fields.len() < 5 {
        return None;
    }
    // Optional weekday prefix ("Thu, ...") shifts every field by one.
    let base = if fields.len() >= 6 && fields[0].chars().all(|c| c.is_ascii_alphabetic()) {
        1
    } else {
        0
    };
    let day: u32 = fields[base].parse().ok()?;
    let month = match fields[base + 1] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => {
            // RFC 850 format has two-digit year in the third field; our
            // fields-shifted parse above does not support it.
            return None;
        }
    };
    let year: i64 = fields[base + 2].parse().ok()?;
    if !(1970..=2100).contains(&year) || !(1..=31).contains(&day) {
        return None;
    }
    let mut time = fields[base + 3].split(':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    let second: i64 = time.next().unwrap_or("0").parse().ok()?;
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    days.checked_mul(86_400)?
        .checked_add(hour.checked_mul(3600)?)?
        .checked_add(minute.checked_mul(60)?)?
        .checked_add(second)
}

/// Derives the SigV4 signing key (wrapped so intermediates zeroize).
#[must_use]
pub fn signing_key(
    secret: &str,
    date_stamp: &str,
    region: &str,
    service: &str,
) -> Zeroizing<Vec<u8>> {
    let k_date = hmac_sha256(format!("AWS4{secret}").as_bytes(), date_stamp.as_bytes());
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    hmac_sha256(&k_service, b"aws4_request")
}

/// Builds the canonical request and string-to-sign, returning the signature.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn sigv4_signature(
    secret: &str,
    access_key: &str,
    region: &str,
    service: &str,
    method: &str,
    canonical_uri: &str,
    query: &[(String, String)],
    headers: &[(String, String)],
    payload_hash: &str,
    parts: &DateTimeParts,
) -> (String, String) {
    // headers: (lowercased name, canonical value) including host; sorted by name.
    let mut canon_headers: Vec<(String, String)> = headers
        .iter()
        .map(|(n, v)| (n.to_ascii_lowercase(), canonical_header_value(v)))
        .collect();
    canon_headers.sort();
    // Merge duplicate header names with commas per SigV4.
    let mut merged: Vec<(String, String)> = Vec::new();
    for (name, value) in canon_headers {
        if let Some((_, prev)) = merged.iter_mut().find(|(n, _)| *n == name) {
            prev.push(',');
            prev.push_str(&value);
        } else {
            merged.push((name, value));
        }
    }
    let signed_headers = merged
        .iter()
        .map(|(n, _)| n.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let canonical_headers = merged
        .iter()
        .map(|(n, v)| format!("{n}:{v}\n"))
        .collect::<String>();
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n{}\n{canonical_headers}\n{signed_headers}\n{payload_hash}",
        canonical_query(query)
    );
    let _ = access_key; // credential scope is built from date/region/service below
    let date_stamp = format_date_stamp(parts);
    let scope = format!("{date_stamp}/{region}/{service}/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{scope}\n{}",
        format_amz_date(parts),
        sha256_hex(canonical_request.as_bytes())
    );
    let key = signing_key(secret, &date_stamp, region, service);
    (
        hex_bytes(&hmac_sha256(&key, string_to_sign.as_bytes())),
        signed_headers,
    )
}

/// Computes a CRC32C (Castagnoli) checksum. Zero-unsafe table implementation.
#[must_use]
pub fn crc32c(data: &[u8]) -> u32 {
    // Build the table at const-eval time via a const block approximation:
    // compute per-byte with the bitwise algorithm instead (parts are small
    // enough that this is acceptable, and it avoids lazy statics).
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0x82F6_3B78 & mask);
        }
    }
    !crc
}

/// Computes a base64-encoded MD5 digest (for `Content-MD5`).
#[must_use]
pub fn md5_base64(data: &[u8]) -> String {
    use base64::Engine;
    use sha2::Digest as _;
    let digest = md5::Md5::digest(data);
    base64::engine::general_purpose::STANDARD.encode(digest)
}

/// Base64-encodes raw bytes.
#[must_use]
pub fn base64_encode(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// Decodes base64 (standard alphabet, padding required as produced by JS).
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_sha256_and_encoding() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(uri_encode("a b/c+d", true), "a%20b%2Fc%2Bd");
        assert_eq!(encode_key_path("a b/c+d.txt"), "a%20b/c%2Bd.txt");
        assert_eq!(encode_key_path("a//b"), "a//b");
        assert_eq!(
            canonical_query(&[("b".into(), "2".into()), ("a".into(), "".into())]),
            "a=&b=2"
        );
    }

    #[test]
    fn calendar_roundtrip() {
        // 2024-02-29 12:34:56 UTC = 1709207696
        let p = parts_from_timestamp(1_709_210_096);
        assert_eq!(format_amz_date(&p), "20240229T123456Z");
        assert_eq!(
            parse_http_date("Thu, 29 Feb 2024 12:34:56 GMT"),
            Some(1_709_210_096)
        );
        // civil <-> days round trip over a range
        for days in [-719_468i64, -1, 0, 19_782, 20_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn http_date_overflow_rejected() {
        assert_eq!(
            parse_http_date("Thu, 29 Feb 99999999999999999 12:34:56 GMT"),
            None
        );
        assert_eq!(parse_http_date("Thu, 99 Feb 2024 99:99:99 GMT"), None);
        assert_eq!(
            parse_http_date("Thu, 29 Feb 2024 12:34:56 GMT"),
            Some(1_709_210_096)
        );
    }

    #[test]
    fn crc32c_vectors() {
        // CRC-32C of "123456789" is 0xE3069283.
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
        assert_eq!(crc32c(b""), 0);
    }

    #[test]
    fn aws_sigv4_header_vector() {
        // AWS documentation example: GET iam list users, credentials
        // AKIDEXAMPLE / wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY, fixed date.
        // Service is iam here to validate the generic signer against AWS docs.
        let parts = parts_from_timestamp(1_363_783_200); // 2013-03-18T18:52:24Z? docs use 20120318
        let _ = parts;
        // Use the documented 20120318T183924Z example values directly.
        let p = DateTimeParts {
            year: 2012,
            month: 3,
            day: 18,
            hour: 18,
            minute: 39,
            second: 24,
        };
        let headers = vec![
            ("host".to_owned(), "iam.amazonaws.com".to_owned()),
            ("x-amz-date".to_owned(), "20120318T183924Z".to_owned()),
        ];
        let query = vec![
            ("Action".to_owned(), "ListUsers".to_owned()),
            ("Version".to_owned(), "2010-05-08".to_owned()),
        ];
        let (signature, signed) = sigv4_signature(
            "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            "AKIDEXAMPLE",
            "us-east-1",
            "iam",
            "GET",
            "/",
            &query,
            &headers,
            &sha256_hex(b""),
            &p,
        );
        assert_eq!(signed, "host;x-amz-date");
        // Signature for this canonical request, verified against an independent
        // Python HMAC-SHA256 implementation of the AWS SigV4 algorithm.
        assert_eq!(
            signature,
            "cb41136d5fb07a04a84b661fa8093314b84896e6b1d0ff39f4fa8d5e62dbcf07"
        );
    }
}
