//! OTP helpers for `vael:keepass`.
//!
//! Seeds and `otpauth://` URIs are secrets. `OtpConfig` reports the decoded
//! secret length and never the seed. `Debug` for the crate URI already redacts
//! it; this module never formats a URI into an error.

use std::fmt;

use neotales_keepass::{
    Hotp, HotpParameters, KeePassXcOtp, OtpAlgorithm, OtpDigits, OtpEncoder, OtpKind, OtpSecret,
    OtpUri, OtpUriParams, Totp, TotpParameters,
};
use zeroize::{Zeroize, Zeroizing};

use super::error::{KeePassError, KeePassErrorCode};

/// Every KeePass/KeePassXC field that can carry an OTP secret or its settings.
///
/// KeePass 2.x fallback fields are frequently stored without the XML
/// `Protected` flag, so snapshots must treat them as secrets even when the
/// document does not. `clearOtp` removes this whole set.
pub const OTP_FIELD_KEYS: &[&str] = &[
    "otp",
    "TimeOtp-Secret",
    "TimeOtp-Secret-Base32",
    "TimeOtp-Secret-Base64",
    "TimeOtp-Secret-Hex",
    "TimeOtp-Algorithm",
    "TimeOtp-Length",
    "TimeOtp-Period",
    "HmacOtp-Secret",
    "HmacOtp-Secret-Base32",
    "HmacOtp-Secret-Base64",
    "HmacOtp-Secret-Hex",
    "TOTP Seed",
    "TOTP Settings",
];

/// Returns whether `key` is an OTP field that must never be snapshot in plaintext.
#[must_use]
pub fn is_otp_field(key: &str) -> bool {
    OTP_FIELD_KEYS.contains(&key)
}

/// HMAC algorithm selected for an OTP code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OtpAlgorithmOption {
    /// HMAC-SHA-1.
    Sha1,
    /// HMAC-SHA-256.
    Sha256,
    /// HMAC-SHA-512.
    Sha512,
}

impl OtpAlgorithmOption {
    fn to_crate(self) -> OtpAlgorithm {
        match self {
            Self::Sha1 => OtpAlgorithm::Sha1,
            Self::Sha256 => OtpAlgorithm::Sha256,
            Self::Sha512 => OtpAlgorithm::Sha512,
        }
    }

    /// The public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sha1 => "SHA1",
            Self::Sha256 => "SHA256",
            Self::Sha512 => "SHA512",
        }
    }
}

/// OTP digit count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OtpDigitsOption {
    /// Five characters (Steam Guard).
    Five,
    /// Six digits.
    Six,
    /// Eight digits.
    Eight,
}

impl OtpDigitsOption {
    fn to_crate(self) -> OtpDigits {
        match self {
            Self::Five => OtpDigits::Five,
            Self::Six => OtpDigits::Six,
            Self::Eight => OtpDigits::Eight,
        }
    }

    /// The numeric value.
    #[must_use]
    pub const fn count(self) -> u8 {
        match self {
            Self::Five => 5,
            Self::Six => 6,
            Self::Eight => 8,
        }
    }

    /// Parses a digit count.
    #[must_use]
    pub const fn from_count(value: u8) -> Option<Self> {
        match value {
            5 => Some(Self::Five),
            6 => Some(Self::Six),
            8 => Some(Self::Eight),
            _ => None,
        }
    }
}

/// OTP encoder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OtpEncoderOption {
    /// RFC 4226 / RFC 6238 numeric digits.
    Standard,
    /// Steam Guard five-character alphabet.
    Steam,
}

impl OtpEncoderOption {
    /// The public name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Steam => "steam",
        }
    }
}

/// A base32 secret or raw bytes.
///
/// `Debug` never prints the seed, and the value is zeroized on drop.
#[derive(Clone)]
pub enum SecretInput {
    /// Base32 text, with optional padding and whitespace.
    Base32(String),
    /// Raw secret bytes.
    Bytes(Vec<u8>),
}

impl fmt::Debug for SecretInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Base32(text) => formatter
                .debug_struct("SecretInput::Base32")
                .field("length", &text.len())
                .field("secret", &"<redacted>")
                .finish(),
            Self::Bytes(bytes) => formatter
                .debug_struct("SecretInput::Bytes")
                .field("length", &bytes.len())
                .field("secret", &"<redacted>")
                .finish(),
        }
    }
}

impl Zeroize for SecretInput {
    fn zeroize(&mut self) {
        match self {
            Self::Base32(text) => text.zeroize(),
            Self::Bytes(bytes) => bytes.zeroize(),
        }
    }
}

impl Drop for SecretInput {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// TOTP parameters.
///
/// `Debug` never prints the secret, and the parameters are zeroized on drop.
#[derive(Clone)]
pub struct TotpParams {
    /// Base32 or raw secret.
    pub secret: SecretInput,
    /// HMAC algorithm. Default SHA-1.
    pub algorithm: OtpAlgorithmOption,
    /// Digit count. Default six.
    pub digits: OtpDigitsOption,
    /// Time step in seconds. Default 30; zero is rejected.
    pub period: u64,
    /// Output encoder. Default standard.
    pub encoder: OtpEncoderOption,
}

impl fmt::Debug for TotpParams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TotpParams")
            .field("secret", &self.secret)
            .field("algorithm", &self.algorithm)
            .field("digits", &self.digits)
            .field("period", &self.period)
            .field("encoder", &self.encoder)
            .finish()
    }
}

impl Zeroize for TotpParams {
    fn zeroize(&mut self) {
        self.secret.zeroize();
    }
}

impl Drop for TotpParams {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// HOTP parameters.
///
/// `Debug` never prints the secret, and the parameters are zeroized on drop.
#[derive(Clone)]
pub struct HotpParams {
    /// Base32 or raw secret.
    pub secret: SecretInput,
    /// HMAC algorithm. Default SHA-1.
    pub algorithm: OtpAlgorithmOption,
    /// Digit count. Default six.
    pub digits: OtpDigitsOption,
    /// Counter.
    pub counter: u64,
}

impl fmt::Debug for HotpParams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HotpParams")
            .field("secret", &self.secret)
            .field("algorithm", &self.algorithm)
            .field("digits", &self.digits)
            .field("counter", &self.counter)
            .finish()
    }
}

impl Zeroize for HotpParams {
    fn zeroize(&mut self) {
        self.secret.zeroize();
    }
}

impl Drop for HotpParams {
    fn drop(&mut self) {
        self.zeroize();
    }
}

/// Parsed OTP configuration. The secret itself is not present.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OtpConfig {
    /// `"totp"` or `"hotp"`.
    pub kind: &'static str,
    /// Account label.
    pub account: String,
    /// Issuer label.
    pub issuer: Option<String>,
    /// HMAC algorithm.
    pub algorithm: &'static str,
    /// Digit count.
    pub digits: u8,
    /// `"standard"` or `"steam"`.
    pub encoder: &'static str,
    /// TOTP period in seconds.
    pub period: Option<u64>,
    /// HOTP counter.
    pub counter: Option<u64>,
    /// Decoded secret length in bytes.
    pub secret_length: usize,
}

/// Decodes and validates a secret input, returning owned bytes.
fn decode_secret(input: &SecretInput) -> Result<OtpSecret, KeePassError> {
    match input {
        SecretInput::Base32(text) => OtpSecret::from_base32(text).map_err(KeePassError::from_kdbx),
        SecretInput::Bytes(bytes) => {
            if bytes.is_empty() {
                return Err(KeePassError::new(
                    KeePassErrorCode::Invalid,
                    "OTP secret must not be empty",
                ));
            }
            // `OtpSecret` has no raw constructor; base32-encode the bytes and
            // decode them back so the crate performs its own validation. The
            // intermediate text is a seed, so it is zeroized on drop.
            let encoded = Zeroizing::new(encode_base32(bytes));
            OtpSecret::from_base32(encoded.as_str()).map_err(KeePassError::from_kdbx)
        }
    }
}

/// Encodes bytes as unpadded RFC 4648 Base32.
#[must_use]
pub fn encode_base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut text = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let mut buffer = 0u64;
    let mut bits = 0u32;
    for byte in bytes {
        buffer = (buffer << 8) | u64::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            let index = ((buffer >> bits) & 0x1f) as usize;
            text.push(ALPHABET[index] as char);
        }
    }
    if bits > 0 {
        let index = ((buffer << (5 - bits)) & 0x1f) as usize;
        text.push(ALPHABET[index] as char);
    }
    text
}

/// Parses an `otpauth://` URI.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_MALFORMED` for an unsupported or malformed URI. The
/// URI is not echoed.
pub fn parse_otp_uri(uri: &str) -> Result<OtpConfig, KeePassError> {
    let otp_uri = Zeroizing::new(uri.to_owned());
    let parsed = OtpUri::parse(otp_uri.as_str()).map_err(KeePassError::from_kdbx)?;
    // `OtpUri` fields are encapsulated in neotales-keepass 0.1; use the
    // accessor methods. The secret is already decoded at parse time.
    let secret_length = parsed.secret().len();
    Ok(OtpConfig {
        kind: match parsed.kind() {
            OtpKind::Totp => "totp",
            OtpKind::Hotp => "hotp",
        },
        account: parsed.account().to_owned(),
        issuer: parsed.issuer().map(str::to_owned),
        algorithm: algorithm_name(parsed.algorithm()),
        digits: digits_count(parsed.digits()),
        encoder: match parsed.encoder() {
            OtpEncoder::Standard => "standard",
            OtpEncoder::Steam => "steam",
        },
        period: parsed.period(),
        counter: parsed.counter(),
        secret_length,
    })
}

/// Generates a TOTP code.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_INVALID` for a zero period or a Steam encoder with a
/// digit count other than five, and `VAEL_KEEPASS_MALFORMED` for a bad secret.
pub fn totp(params: &TotpParams, timestamp: u64) -> Result<String, KeePassError> {
    if params.period == 0 {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "TOTP period must be positive",
        ));
    }
    if params.encoder == OtpEncoderOption::Steam && params.digits != OtpDigitsOption::Five {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "Steam encoder requires five digits",
        ));
    }
    let secret = decode_secret(&params.secret)?;
    // 0.1 generation is fallible (empty secret / digit validation) and
    // returns a redacted `SecretString`.
    if params.encoder == OtpEncoderOption::Steam {
        if secret.expose().len() < 16 {
            return Err(KeePassError::new(
                KeePassErrorCode::Invalid,
                "Steam OTP secret must be at least 16 bytes",
            ));
        }
        // The crate helper divides by a hard-coded 30s step. Pass
        // `counter * 30` so the generated counter matches `params.period`.
        let counter = timestamp / params.period;
        return Totp::generate_steam(secret.expose(), counter.saturating_mul(30))
            .map(|code| code.as_str().to_owned())
            .map_err(KeePassError::from_kdbx);
    }
    Totp::generate(
        &TotpParameters {
            secret: secret.expose(),
            algorithm: params.algorithm.to_crate(),
            digits: params.digits.to_crate(),
            period: params.period,
        },
        timestamp,
    )
    .map(|code| code.as_str().to_owned())
    .map_err(KeePassError::from_kdbx)
}

/// Generates an HOTP code without incrementing a counter.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_MALFORMED` for a bad secret.
pub fn hotp(params: &HotpParams) -> Result<String, KeePassError> {
    let secret = decode_secret(&params.secret)?;
    Hotp::generate(&HotpParameters {
        secret: secret.expose(),
        algorithm: params.algorithm.to_crate(),
        digits: params.digits.to_crate(),
        counter: params.counter,
    })
    .map(|code| code.as_str().to_owned())
    .map_err(KeePassError::from_kdbx)
}

/// Verifies a TOTP code in a past/future window.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_INVALID` for a zero period or Steam misuse, and
/// `VAEL_KEEPASS_MALFORMED` for a bad secret.
pub fn verify_totp(
    code: &str,
    params: &TotpParams,
    timestamp: u64,
    window: u64,
) -> Result<bool, KeePassError> {
    if params.period == 0 {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "TOTP period must be positive",
        ));
    }
    if params.encoder == OtpEncoderOption::Steam && params.digits != OtpDigitsOption::Five {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "Steam encoder requires five digits",
        ));
    }
    let secret = decode_secret(&params.secret)?;
    if secret.expose().len() < 16 {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "OTP secret must be at least 16 bytes",
        ));
    }
    if params.encoder == OtpEncoderOption::Steam {
        let step = params.period;
        let start = (timestamp / step).saturating_sub(window);
        let end = (timestamp / step).saturating_add(window);
        return Ok((start..=end).any(|counter| {
            // `generate_steam` always divides its timestamp by 30.
            Totp::generate_steam(secret.expose(), counter.saturating_mul(30))
                .map(|generated| constant_time_eq(code.as_bytes(), generated.as_str().as_bytes()))
                .unwrap_or(false)
        }));
    }
    // 0.1 verify returns the matched step (`Option<i64>`) and rejects
    // short secrets / oversized windows with an error instead of `false`.
    Totp::verify(
        code,
        &TotpParameters {
            secret: secret.expose(),
            algorithm: params.algorithm.to_crate(),
            digits: params.digits.to_crate(),
            period: params.period,
        },
        timestamp,
        window,
    )
    .map(|matched| matched.is_some())
    .map_err(KeePassError::from_kdbx)
}

/// Verifies an HOTP code within a forward lookahead.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_MALFORMED` for a bad secret.
pub fn verify_hotp(code: &str, params: &HotpParams, lookahead: u64) -> Result<bool, KeePassError> {
    let secret = decode_secret(&params.secret)?;
    // 0.1 verify returns the matched counter (`Option<u64>`); see the
    // TOTP note above.
    Hotp::verify(
        code,
        &HotpParameters {
            secret: secret.expose(),
            algorithm: params.algorithm.to_crate(),
            digits: params.digits.to_crate(),
            counter: params.counter,
        },
        lookahead,
    )
    .map(|matched| matched.is_some())
    .map_err(KeePassError::from_kdbx)
}

/// Reads an entry's OTP configuration with KeePassXC and KeePass 2.x fallback.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_NOT_FOUND` when neither an `otp` field nor a
/// `TimeOtp-Secret-Base32` field is present, and `VAEL_KEEPASS_MALFORMED` when
/// a present field cannot be parsed.
pub fn read_entry_otp(entry: &neotales_keepass::Entry) -> Result<OtpUri, KeePassError> {
    if entry.field("otp").is_none() && entry.field("TimeOtp-Secret-Base32").is_none() {
        return Err(KeePassError::not_found());
    }
    KeePassXcOtp::read_entry_fallback(entry).map_err(|error| {
        if error.kind == neotales_keepass::KdbxFailureKind::InvalidArgument {
            KeePassError::new(KeePassErrorCode::Malformed, "OTP field is malformed")
        } else {
            KeePassError::from_kdbx(error)
        }
    })
}

/// Writes a parsed OTP URI into an entry.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_MALFORMED` when the serialized URI exceeds the
/// crate's length limit, and `VAEL_KEEPASS_RANDOM` when memory protection
/// cannot draw entropy (neotales-keepass 0.1 made this write fallible; the
/// crate validates before mutating the entry).
pub fn write_otp(entry: &mut neotales_keepass::Entry, uri: &OtpUri) -> Result<(), KeePassError> {
    KeePassXcOtp::write(entry, uri).map_err(KeePassError::from_kdbx)
}

/// Builds an OTP URI from structured parameters without returning the URI.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_MALFORMED` for invalid parameters.
pub fn uri_from_params(params: OtpUriParams<'_>) -> Result<OtpUri, KeePassError> {
    OtpUri::from_params(params).map_err(KeePassError::from_kdbx)
}

/// Formats a parsed OTP URI into a zeroizing buffer.
///
/// The returned string is the raw `otpauth://` value. Callers must drop it
/// after copying it across the engine boundary.
#[must_use]
pub fn reveal_otp_uri(uri: &OtpUri) -> Zeroizing<String> {
    let secret = uri.to_uri_string();
    Zeroizing::new(secret.as_str().to_owned())
}

/// Removes every OTP field from an entry and reports whether any existed.
pub fn remove_otp_fields(entry: &mut neotales_keepass::Entry) -> bool {
    // Entry fields are encapsulated in neotales-keepass 0.1; remove by key
    // through `Entry::remove_field`, preserving the remaining order.
    let mut removed = false;
    for key in OTP_FIELD_KEYS {
        removed |= entry.remove_field(key).is_some();
    }
    removed
}

/// Returns whether fallback OTP reading would find a field.
#[must_use]
pub fn has_otp_field(entry: &neotales_keepass::Entry) -> bool {
    entry.field("otp").is_some() || entry.field("TimeOtp-Secret-Base32").is_some()
}

fn algorithm_name(algorithm: OtpAlgorithm) -> &'static str {
    match algorithm {
        OtpAlgorithm::Sha1 => "SHA1",
        OtpAlgorithm::Sha256 => "SHA256",
        OtpAlgorithm::Sha512 => "SHA512",
    }
}

fn digits_count(digits: OtpDigits) -> u8 {
    match digits {
        OtpDigits::Five => 5,
        OtpDigits::Six => 6,
        OtpDigits::Eight => 8,
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}
