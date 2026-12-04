//! RFC 5869 HMAC-based Extract-and-Expand Key Derivation Function (HKDF).
//!
//! Supports SHA-256, SHA-384, and SHA-512 via [`HashAlgorithm`], wrapping
//! intermediate PRK and output key material in [`Zeroizing`], enforcing
//! `keylen <= 255 * hash_len` and `keylen <= MAX_HKDF_OUTPUT_BYTES`.

use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Sha256, Sha384, Sha512};
use thiserror::Error;
use zeroize::{Zeroize, Zeroizing};

use crate::crypto::hash::HashAlgorithm;

/// Maximum HKDF output key length accepted in bytes (`1 MiB`).
pub const MAX_HKDF_OUTPUT_BYTES: usize = 1024 * 1024;

/// Maximum HKDF input (`ikm`, `salt`, `info`) length accepted in bytes (`1 MiB`).
pub const MAX_HKDF_INPUT_BYTES: usize = 1024 * 1024;

/// Stable machine-readable failure category for [`HkdfError`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum HkdfErrorCode {
    /// An input or output length exceeded its documented limit.
    Limit,
    /// `keylen` exceeded `255 * hash_len`.
    Range,
    /// An internal HMAC invariant failed.
    Internal,
}

impl HkdfErrorCode {
    /// Stable `VAEL_CRYPTO_*` code string, or `None` for range errors.
    #[must_use]
    pub const fn as_str(self) -> Option<&'static str> {
        Some(match self {
            Self::Limit => "VAEL_CRYPTO_LIMIT",
            Self::Internal => "VAEL_CRYPTO_INTERNAL",
            Self::Range => return None,
        })
    }

    /// Fixed human-readable message for this failure category.
    #[must_use]
    pub const fn default_message(self) -> &'static str {
        match self {
            Self::Limit => "input or keylen exceeds the HKDF size limit",
            Self::Range => "keylen exceeds 255 * hash_len for the chosen digest",
            Self::Internal => "HKDF computation failed internally",
        }
    }
}

impl fmt::Display for HkdfErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str().unwrap_or("RANGE_ERROR"))
    }
}

/// Failure returned by [`hkdf`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("{}", .code.default_message())]
#[non_exhaustive]
pub struct HkdfError {
    code: HkdfErrorCode,
}

impl HkdfError {
    /// Creates an error for `code`.
    #[must_use]
    pub const fn new(code: HkdfErrorCode) -> Self {
        Self { code }
    }

    /// Returns the stable failure category.
    #[must_use]
    pub const fn code(self) -> HkdfErrorCode {
        self.code
    }

    /// Returns the fixed message safe to expose to callers.
    #[must_use]
    pub const fn message(self) -> &'static str {
        self.code.default_message()
    }
}

fn hmac_bytes(alg: HashAlgorithm, key: &[u8], data_parts: &[&[u8]]) -> Result<Vec<u8>, HkdfError> {
    let internal = || HkdfError::new(HkdfErrorCode::Internal);
    match alg {
        HashAlgorithm::Sha256 => {
            let mut mac = Hmac::<Sha256>::new_from_slice(key).map_err(|_| internal())?;
            for part in data_parts {
                mac.update(part);
            }
            Ok(mac.finalize().into_bytes().to_vec())
        }
        HashAlgorithm::Sha384 => {
            let mut mac = Hmac::<Sha384>::new_from_slice(key).map_err(|_| internal())?;
            for part in data_parts {
                mac.update(part);
            }
            Ok(mac.finalize().into_bytes().to_vec())
        }
        HashAlgorithm::Sha512 => {
            let mut mac = Hmac::<Sha512>::new_from_slice(key).map_err(|_| internal())?;
            for part in data_parts {
                mac.update(part);
            }
            Ok(mac.finalize().into_bytes().to_vec())
        }
    }
}

/// Derives `keylen` bytes using RFC 5869 HKDF-Extract + HKDF-Expand over `alg`.
///
/// Enforces [`MAX_HKDF_INPUT_BYTES`] on `ikm`, `salt`, and `info`, as well as
/// `keylen <= 255 * alg.digest_len()` and `keylen <= MAX_HKDF_OUTPUT_BYTES`.
pub fn hkdf(
    alg: HashAlgorithm,
    ikm: &[u8],
    salt: &[u8],
    info: &[u8],
    keylen: usize,
) -> Result<Vec<u8>, HkdfError> {
    if ikm.len() > MAX_HKDF_INPUT_BYTES
        || salt.len() > MAX_HKDF_INPUT_BYTES
        || info.len() > MAX_HKDF_INPUT_BYTES
    {
        return Err(HkdfError::new(HkdfErrorCode::Limit));
    }

    let hash_len = alg.digest_len();
    let max_rfc_len = 255 * hash_len;
    if keylen > max_rfc_len {
        return Err(HkdfError::new(HkdfErrorCode::Range));
    }
    if keylen > MAX_HKDF_OUTPUT_BYTES {
        return Err(HkdfError::new(HkdfErrorCode::Limit));
    }
    if keylen == 0 {
        return Ok(Vec::new());
    }

    let zero_salt = [0u8; 64];
    let effective_salt = if salt.is_empty() {
        &zero_salt[..hash_len]
    } else {
        salt
    };

    let prk = Zeroizing::new(hmac_bytes(alg, effective_salt, &[ikm])?);

    let blocks = keylen.div_ceil(hash_len);
    let mut okm = Zeroizing::new(Vec::new());
    okm.try_reserve_exact(blocks * hash_len)
        .map_err(|_| HkdfError::new(HkdfErrorCode::Limit))?;

    let mut prev = Zeroizing::new(Vec::<u8>::new());
    for counter in 1..=blocks {
        let ctr = [u8::try_from(counter).map_err(|_| HkdfError::new(HkdfErrorCode::Range))?];
        let block = Zeroizing::new(hmac_bytes(alg, &prk, &[&prev, info, &ctr])?);
        okm.extend_from_slice(&block);
        prev.zeroize();
        *prev = (*block).clone();
    }

    okm.truncate(keylen);
    Ok(std::mem::take(&mut *okm))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn encode_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn rfc5869_appendix_a_test_cases_1_2_3() {
        // Test Case 1
        let ikm1 = vec![0x0bu8; 22];
        let salt1 = decode_hex("000102030405060708090a0b0c");
        let info1 = decode_hex("f0f1f2f3f4f5f6f7f8f9");
        let okm1 = hkdf(HashAlgorithm::Sha256, &ikm1, &salt1, &info1, 42).unwrap();
        assert_eq!(
            encode_hex(&okm1),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );

        // Test Case 2
        let ikm2: Vec<u8> = (0x00u8..=0x4f).collect();
        let salt2: Vec<u8> = (0x60u8..=0xaf).collect();
        let info2: Vec<u8> = (0xb0u8..=0xff).collect();
        let okm2 = hkdf(HashAlgorithm::Sha256, &ikm2, &salt2, &info2, 82).unwrap();
        assert_eq!(
            encode_hex(&okm2),
            "b11e398dc80327a1c8e7f78c596a49344f012eda2d4efad8a050cc4c19afa97c59045a99cac7827271cb41c65e590e09da3275600c2f09b8367793a9aca3db71cc30c58179ec3e87c14c01d5c1f3434f1d87"
        );

        // Test Case 3 (empty salt and info)
        let ikm3 = vec![0x0bu8; 22];
        let okm3 = hkdf(HashAlgorithm::Sha256, &ikm3, b"", b"", 42).unwrap();
        assert_eq!(
            encode_hex(&okm3),
            "8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8"
        );
    }

    #[test]
    fn supports_sha384_sha512_zero_len_and_enforces_255_hash_len_cap() {
        assert_eq!(
            hkdf(HashAlgorithm::Sha256, b"ikm", b"salt", b"info", 0).unwrap(),
            Vec::<u8>::new()
        );
        assert_eq!(
            hkdf(HashAlgorithm::Sha384, b"ikm", b"salt", b"info", 48)
                .unwrap()
                .len(),
            48
        );
        assert_eq!(
            hkdf(HashAlgorithm::Sha512, b"ikm", b"salt", b"info", 64)
                .unwrap()
                .len(),
            64
        );

        assert_eq!(
            hkdf(
                HashAlgorithm::Sha256,
                b"ikm",
                b"salt",
                b"info",
                255 * 32 + 1
            )
            .unwrap_err()
            .code(),
            HkdfErrorCode::Range
        );
        assert_eq!(
            hkdf(
                HashAlgorithm::Sha512,
                b"ikm",
                b"salt",
                b"info",
                255 * 64 + 1
            )
            .unwrap_err()
            .code(),
            HkdfErrorCode::Range
        );
    }
}
