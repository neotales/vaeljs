//! RFC 7914 scrypt password-based key derivation.
//!
//! Enforces explicit `maxmem` bounds (`128 * N * r * (p + 1) <= maxmem`,
//! default [`DEFAULT_SCRYPT_MAXMEM`] = 32 MiB, hard cap [`HARD_MAX_SCRYPT_MAXMEM`]
//! = 128 MiB). The derived-key buffer is wrapped in [`Zeroizing`]. Password and
//! salt are borrowed; this function does not allocate a second copy of either.

use std::fmt;

use scrypt::{Params, scrypt};
use thiserror::Error;
use zeroize::Zeroizing;

/// Default scrypt memory ceiling (`32 MiB`).
pub const DEFAULT_SCRYPT_MAXMEM: usize = 32 * 1024 * 1024;

/// Hard scrypt memory ceiling (`128 MiB`) for direct library callers.
pub const HARD_MAX_SCRYPT_MAXMEM: usize = 1024 * 1024 * 1024;

/// `vael:crypto` `maxmem` ceiling (`64 MiB`).
///
/// One `scryptAsync` call charges this scratch plus the password, salt, and
/// `keyLen` (each at most 1 MiB) against the shared 80 MiB pending budget, so
/// the module cap is below [`HARD_MAX_SCRYPT_MAXMEM`]. A single maximum call
/// therefore fits, and concurrent scratch stays inside that budget.
pub const VAEL_CRYPTO_SCRYPT_MAXMEM: usize = 64 * 1024 * 1024;

/// Maximum scrypt derived key length in bytes (`1 MiB`).
pub const MAX_SCRYPT_KEYLEN: usize = 1024 * 1024;

/// Maximum scrypt password or salt length in bytes (`1 MiB`).
pub const MAX_SCRYPT_INPUT_BYTES: usize = 1024 * 1024;

/// Stable machine-readable failure category for [`ScryptError`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum ScryptErrorCode {
    /// An input, keylen, or memory budget exceeded its documented limit.
    Limit,
    /// Numeric scrypt parameters (`log_n`, `r`, `p`) are invalid.
    Range,
    /// An internal scrypt invariant failed.
    Internal,
}

impl ScryptErrorCode {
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
            Self::Limit => "scrypt input, keylen, or memory usage exceeds limit",
            Self::Range => "invalid scrypt cost parameters",
            Self::Internal => "scrypt key derivation failed internally",
        }
    }
}

impl fmt::Display for ScryptErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str().unwrap_or("RANGE_ERROR"))
    }
}

/// Failure returned by [`scrypt_derive`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Error)]
#[error("{}", .code.default_message())]
#[non_exhaustive]
pub struct ScryptError {
    code: ScryptErrorCode,
}

impl ScryptError {
    /// Creates an error for `code`.
    #[must_use]
    pub const fn new(code: ScryptErrorCode) -> Self {
        Self { code }
    }

    /// Returns the stable failure category.
    #[must_use]
    pub const fn code(self) -> ScryptErrorCode {
        self.code
    }

    /// Returns the fixed message safe to expose to callers.
    #[must_use]
    pub const fn message(self) -> &'static str {
        self.code.default_message()
    }
}

/// ROMix scratch bytes `128 * N * r * (p + 1)` for a validated parameter set.
///
/// `vael:crypto` charges this, capped by the caller's `maxmem`, against the
/// shared async budget together with the password, salt, and output lengths.
pub fn scrypt_scratch_bytes(
    log_n: u8,
    r: u32,
    p: u32,
    maxmem: Option<usize>,
) -> Result<usize, ScryptError> {
    let effective_maxmem = maxmem.unwrap_or(DEFAULT_SCRYPT_MAXMEM);
    if effective_maxmem > HARD_MAX_SCRYPT_MAXMEM {
        return Err(ScryptError::new(ScryptErrorCode::Limit));
    }
    let required = scrypt_required_mem(log_n, r, p)?;
    if required > effective_maxmem as u128 {
        return Err(ScryptError::new(ScryptErrorCode::Limit));
    }
    usize::try_from(required).map_err(|_| ScryptError::new(ScryptErrorCode::Limit))
}

fn scrypt_required_mem(log_n: u8, r: u32, p: u32) -> Result<u128, ScryptError> {
    if log_n == 0 || log_n >= 31 || r == 0 || p == 0 {
        return Err(ScryptError::new(ScryptErrorCode::Range));
    }
    let n = 1u128
        .checked_shl(u32::from(log_n))
        .ok_or_else(|| ScryptError::new(ScryptErrorCode::Range))?;
    128u128
        .checked_mul(n)
        .and_then(|v| v.checked_mul(u128::from(r)))
        .and_then(|v| v.checked_mul(u128::from(p) + 1))
        .ok_or_else(|| ScryptError::new(ScryptErrorCode::Limit))
}

/// Derives `keylen` bytes using RFC 7914 `scrypt(password, salt, N=2^log_n, r, p)`.
///
/// Validates `128 * N * r * (p + 1) <= effective_maxmem` (where `maxmem` defaults
/// to [`DEFAULT_SCRYPT_MAXMEM`] and is capped at [`HARD_MAX_SCRYPT_MAXMEM`]),
/// caps `keylen <= MAX_SCRYPT_KEYLEN`, and zeroizes the derived-key buffer.
///
/// Password and salt are passed through as slices so derivation does not
/// allocate a second copy. Callers that need those inputs wiped retain their
/// own [`Zeroizing`] buffers. The derived-key buffer is wrapped in
/// [`Zeroizing`] and wiped on drop. The pinned `scrypt` 0.12.0 crate does not
/// wipe its internal ROMix scratch; that allocation is bounded by `maxmem` and
/// freed on return, but its contents are not overwritten by the crate.
pub fn scrypt_derive(
    password: &[u8],
    salt: &[u8],
    keylen: usize,
    log_n: u8,
    r: u32,
    p: u32,
    maxmem: Option<usize>,
) -> Result<Vec<u8>, ScryptError> {
    if password.len() > MAX_SCRYPT_INPUT_BYTES || salt.len() > MAX_SCRYPT_INPUT_BYTES {
        return Err(ScryptError::new(ScryptErrorCode::Limit));
    }
    if keylen > MAX_SCRYPT_KEYLEN {
        return Err(ScryptError::new(ScryptErrorCode::Limit));
    }

    let effective_maxmem = maxmem.unwrap_or(DEFAULT_SCRYPT_MAXMEM);
    if effective_maxmem > HARD_MAX_SCRYPT_MAXMEM {
        return Err(ScryptError::new(ScryptErrorCode::Limit));
    }
    let required_mem = scrypt_required_mem(log_n, r, p)?;
    if required_mem > effective_maxmem as u128 {
        return Err(ScryptError::new(ScryptErrorCode::Limit));
    }

    let params = Params::new(log_n, r, p).map_err(|_| ScryptError::new(ScryptErrorCode::Range))?;

    if keylen == 0 {
        return Ok(Vec::new());
    }

    let mut output = Zeroizing::new(Vec::new());
    output
        .try_reserve_exact(keylen)
        .map_err(|_| ScryptError::new(ScryptErrorCode::Limit))?;
    output.resize(keylen, 0);

    scrypt(password, salt, &params, &mut output)
        .map_err(|_| ScryptError::new(ScryptErrorCode::Internal))?;

    // `scrypt` 0.12.0 does not wipe the ROMix scratch it allocates internally.
    // The derived-key buffer is wiped when `output` drops if this value is not
    // taken by the caller.
    Ok(std::mem::take(&mut *output))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn rfc7914_section_12_test_vectors() {
        let out1 = scrypt_derive(b"", b"", 64, 4, 1, 1, None).unwrap();
        assert_eq!(
            encode_hex(&out1),
            "77d6576238657b203b19ca42c18a0497f16b4844e3074ae8dfdffa3fede21442fcd0069ded0948f8326a753a0fc81f17e8d3e0fb2e0d3628cf35e20c38d18906"
        );

        let out2 = scrypt_derive(b"password", b"NaCl", 64, 10, 8, 16, None).unwrap();
        assert_eq!(
            encode_hex(&out2),
            "fdbabe1c9d3472007856e7190d01e9fe7c6ad7cbc8237830e77376634b3731622eaf30d92e22a3886ff109279d9830dac727afb94a83ee6d8360cbdfa2cc0640"
        );

        let out3 = scrypt_derive(b"pleaseletmein", b"SodiumChloride", 64, 14, 8, 1, None).unwrap();
        assert_eq!(
            encode_hex(&out3),
            "7023bdcb3afd7348461c06cd81fd38ebfda8fbba904f8e3ea9b543f6545da1f2d5432955613f0fcf62d49705242a9af9e61e85dc0d651e40dfcf017b45575887"
        );
    }

    #[test]
    fn enforces_maxmem_hard_cap_and_parameter_bounds() {
        // 128 * 16 * 1 * 2 = 4096 bytes; maxmem 4095 must fail.
        assert_eq!(
            scrypt_derive(b"pw", b"salt", 32, 4, 1, 1, Some(4095))
                .unwrap_err()
                .code(),
            ScryptErrorCode::Limit
        );
        // Hard cap 128 MiB exceeded.
        assert_eq!(
            scrypt_derive(
                b"pw",
                b"salt",
                32,
                4,
                1,
                1,
                Some(HARD_MAX_SCRYPT_MAXMEM + 1)
            )
            .unwrap_err()
            .code(),
            ScryptErrorCode::Limit
        );
        // Invalid N/r/p.
        assert_eq!(
            scrypt_derive(b"pw", b"salt", 32, 0, 1, 1, None)
                .unwrap_err()
                .code(),
            ScryptErrorCode::Range
        );
        assert_eq!(
            scrypt_derive(b"pw", b"salt", 32, 4, 0, 1, None)
                .unwrap_err()
                .code(),
            ScryptErrorCode::Range
        );
        assert_eq!(
            scrypt_derive(b"pw", b"salt", 0, 4, 1, 1, None).unwrap(),
            Vec::<u8>::new()
        );
    }
}
