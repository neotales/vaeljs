//! UUID parsing and formatting for `vael:keepass`.
//!
//! The public form is lowercase hex without dashes. Input also accepts dashed
//! hex and KeePass standard Base64. A random id is drawn with `getrandom`;
//! `KdbxUuid::new_random` is never called because it panics when entropy fails.

use neotales_keepass::KdbxUuid;

use super::error::{KeePassError, KeePassErrorCode};

/// Parses a 32-character hex UUID in either case, with or without dashes.
fn parse_hex(text: &str) -> Option<[u8; 16]> {
    let mut bytes = [0u8; 16];
    let mut index = 0usize;
    let mut high: Option<u8> = None;
    for character in text.bytes() {
        if character == b'-' {
            continue;
        }
        let digit = match character {
            b'0'..=b'9' => character - b'0',
            b'a'..=b'f' => character - b'a' + 10,
            b'A'..=b'F' => character - b'A' + 10,
            _ => return None,
        };
        match high.take() {
            Some(upper) => {
                if index >= 16 {
                    return None;
                }
                bytes[index] = (upper << 4) | digit;
                index += 1;
            }
            None => high = Some(digit),
        }
    }
    (high.is_none() && index == 16).then_some(bytes)
}

/// Parses a caller-supplied UUID.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_INVALID` when the text is neither 32 hex characters
/// (optionally dashed) nor KeePass standard Base64 for exactly 16 bytes.
pub fn parse(value: &str) -> Result<KdbxUuid, KeePassError> {
    if let Some(bytes) = parse_hex(value) {
        return Ok(KdbxUuid::from_bytes(bytes));
    }
    KdbxUuid::from_base64(value)
        .map_err(|_| KeePassError::new(KeePassErrorCode::Invalid, "invalid KDBX UUID"))
}

/// Formats a UUID as lowercase hex without dashes.
#[must_use]
pub fn format(uuid: &KdbxUuid) -> String {
    let mut text = String::with_capacity(32);
    for byte in uuid.as_bytes() {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// Formats an optional UUID, returning `None` for the all-zero sentinel.
#[must_use]
pub fn format_optional(uuid: KdbxUuid) -> Option<String> {
    if uuid.is_zero() {
        None
    } else {
        Some(format(&uuid))
    }
}

/// Draws a fresh UUID from operating-system entropy.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_RANDOM` when the entropy source fails.
pub fn random() -> Result<KdbxUuid, KeePassError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| {
        KeePassError::new(
            KeePassErrorCode::Random,
            "operating system random number generator failed",
        )
    })?;
    Ok(KdbxUuid::from_bytes(bytes))
}
