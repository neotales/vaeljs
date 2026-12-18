//! Windows-specific metadata parsers and Win32 host integration cores.
//!
//! * [`pe`] — Pure-Rust bounded PE `VS_VERSIONINFO` resource reader (available on
//!   all platforms including `wasm32` under `win32-pe`), plus Windows
//!   Authenticode signature verification (`WinVerifyTrust` + `CryptQueryObject`)
//!   under `win32`.
//! * [`cred`] — Windows Credential Manager (`CredReadW`/`CredWriteW`/`CredDeleteW`/`CredEnumerateW`).
//! * [`registry`] — Win32 Registry API (`advapi32`).
//! * [`mod@env`] — Persistent User/Machine environment and `PATH` management.
//! * [`accounts`] — Local Windows users and groups (`NetAPI32`).
//! * [`shortcut`] — `.lnk` shortcut creation and inspection (`IShellLinkW` + `IPersistFile`).
//! * [`service`] — Windows Service Control Manager (`advapi32`).
//! * [`scheduler`] — Windows Task Scheduler management (`schtasks.exe` + XML builder/parser).

#[cfg(feature = "win32")]
use zeroize::Zeroizing;

#[cfg(feature = "win32")]
pub mod accounts;
#[cfg(feature = "win32")]
pub mod cred;
#[cfg(feature = "win32")]
pub mod env;
#[cfg(feature = "win32-pe")]
pub mod pe;
#[cfg(feature = "win32")]
pub mod registry;
#[cfg(feature = "win32")]
pub mod scheduler;
#[cfg(feature = "win32")]
pub mod service;
#[cfg(feature = "win32")]
pub mod shortcut;

#[cfg(feature = "win32-pe")]
pub use pe::{
    PeError, PeStringTable, PeVersionInfo, VsFixedFileInfo, parse_pe_version,
    parse_pe_version as pe_version,
};

/// 100-nanosecond ticks between `1601-01-01T00:00:00Z` and `1970-01-01T00:00:00Z`.
#[cfg(feature = "win32")]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const FILETIME_UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

/// Unified error type returned by `vael:win32/*` operations.
#[cfg(any(feature = "win32", feature = "win32-pe"))]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Win32Error {
    /// Operation requires a Windows host (`VAEL_UNSUPPORTED_PLATFORM`).
    #[error("Win32 operation is not supported on this platform")]
    UnsupportedPlatform,
    /// Caller lacks sufficient privileges (`VAEL_WIN32_ACCESS_DENIED`).
    #[error("access denied")]
    AccessDenied,
    /// Requested credential, key, account, service, task, or file was not found (`VAEL_WIN32_NOT_FOUND`).
    #[error("not found")]
    NotFound,
    /// Caller supplied an invalid argument (`VAEL_WIN32_INVALID_ARGUMENT`).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// Target object already exists (`VAEL_WIN32_ALREADY_EXISTS`).
    #[error("already exists")]
    AlreadyExists,
    /// Buffer or collection exceeded safety bounds (`VAEL_WIN32_LIMIT_EXCEEDED`).
    #[error("limit exceeded: {0}")]
    LimitExceeded(String),
    /// Operation timed out waiting for completion (`VAEL_WIN32_TIMEOUT`).
    #[error("operation timed out")]
    Timeout,
    /// Underlying Win32 or OS API failure (`VAEL_WIN32_SYSTEM`).
    #[error("Win32 error {code}: {message}")]
    System {
        /// Raw Win32 / HRESULT / NetAPI status code.
        code: u32,
        /// Sanitized OS error description (never includes secrets).
        message: String,
    },
}

#[cfg(any(feature = "win32", feature = "win32-pe"))]
impl Win32Error {
    /// Returns the stable machine-readable error code string.
    #[must_use]
    pub const fn code_str(&self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => "VAEL_UNSUPPORTED_PLATFORM",
            Self::AccessDenied => "VAEL_WIN32_ACCESS_DENIED",
            Self::NotFound => "VAEL_WIN32_NOT_FOUND",
            Self::InvalidArgument(_) => "VAEL_WIN32_INVALID_ARGUMENT",
            Self::AlreadyExists => "VAEL_WIN32_ALREADY_EXISTS",
            Self::LimitExceeded(_) => "VAEL_WIN32_LIMIT_EXCEEDED",
            Self::Timeout => "VAEL_WIN32_TIMEOUT",
            Self::System { .. } => "VAEL_WIN32_SYSTEM",
        }
    }

    /// Maps a raw Win32 / NetAPI error code to [`Win32Error`].
    #[must_use]
    pub fn from_win32(code: u32) -> Self {
        match code {
            5 => Self::AccessDenied,
            2 | 3 | 1060 | 1168 | 2220 | 2221 => Self::NotFound,
            80 | 183 | 1073 | 2223 | 2224 => Self::AlreadyExists,
            87 => Self::InvalidArgument("invalid Win32 parameter".to_owned()),
            258 | 1460 => Self::Timeout,
            _ => {
                let message = std::io::Error::from_raw_os_error(code as i32).to_string();
                Self::System { code, message }
            }
        }
    }

    /// Maps an `HRESULT` failure value to [`Win32Error`].
    #[cfg(target_os = "windows")]
    #[allow(dead_code)]
    pub(crate) fn from_hresult(hr: i32) -> Self {
        let raw = hr as u32;
        if raw == 0x8007_0005 {
            Self::AccessDenied
        } else if raw == 0x8007_0002 || raw == 0x8007_0003 {
            Self::NotFound
        } else if raw == 0x8007_0057 {
            Self::InvalidArgument("invalid COM/Win32 argument".to_owned())
        } else {
            let message = std::io::Error::from_raw_os_error(hr).to_string();
            Self::System { code: raw, message }
        }
    }
}

/// Encodes a `&str` to NUL-terminated UTF-16, rejecting interior NUL characters.
#[cfg(feature = "win32")]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn to_wide_nul(s: &str) -> Result<Vec<u16>, Win32Error> {
    if s.contains('\0') {
        return Err(Win32Error::InvalidArgument(
            "string must not contain NUL bytes".to_owned(),
        ));
    }
    let mut out: Vec<u16> = s.encode_utf16().collect();
    out.push(0);
    Ok(out)
}

/// Encodes a sensitive `&str` to NUL-terminated UTF-16 wrapped in [`Zeroizing`].
#[cfg(feature = "win32")]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn to_wide_nul_zeroizing(s: &str) -> Result<Zeroizing<Vec<u16>>, Win32Error> {
    if s.contains('\0') {
        return Err(Win32Error::InvalidArgument(
            "secret string must not contain NUL bytes".to_owned(),
        ));
    }
    let mut out: Vec<u16> = s.encode_utf16().collect();
    out.push(0);
    Ok(Zeroizing::new(out))
}

/// Decodes little-endian UTF-16 bytes, rejecting odd byte lengths and stripping
/// any trailing NUL code units.
#[cfg(feature = "win32")]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn decode_utf16_bytes_trimmed(bytes: &[u8]) -> Result<String, Win32Error> {
    let (chunks, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(Win32Error::InvalidArgument(
            "odd byte length for UTF-16 string data".to_owned(),
        ));
    }
    let mut units: Vec<u16> = chunks
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    if let Some(nul_pos) = units.iter().position(|&u| u == 0) {
        units.truncate(nul_pos);
    }
    Ok(String::from_utf16_lossy(&units))
}

/// Maximum elements decoded from a single `REG_MULTI_SZ` value.
#[cfg(feature = "win32")]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) const MAX_MULTI_SZ_ELEMENTS: usize = 16_384;

/// Decodes `REG_MULTI_SZ` little-endian UTF-16 bytes into a list of strings.
///
/// The decoded budget is charged INCREMENTALLY per element —
/// each element's `String` descriptor (`size_of::<String>()`) plus
/// its UTF-8 bytes plus terminator — BEFORE that element's string
/// is allocated, against `MAX_REG_VALUE_BYTES`, and the element
/// count is capped at [`MAX_MULTI_SZ_ELEMENTS`]. A payload of many
/// tiny elements therefore cannot amplify past the cap through
/// per-element allocation overhead.
#[cfg(feature = "win32")]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn decode_multi_sz_bytes(bytes: &[u8]) -> Result<Vec<String>, Win32Error> {
    let (chunks, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(Win32Error::InvalidArgument(
            "odd byte length for REG_MULTI_SZ data".to_owned(),
        ));
    }
    let units: Vec<u16> = chunks
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let mut out = Vec::new();
    let mut decoded_bytes: usize = 1; // final empty-string terminator
    let mut start = 0usize;
    // Charges one element whose UTF-16 units are `units[start..end]`
    // against the running decoded budget BEFORE allocating it:
    // worst-case UTF-8 expansion is 3 bytes per UTF-16 unit.
    let charge_element =
        |decoded_bytes: &mut usize, out_len: usize, unit_count: usize| -> Result<(), Win32Error> {
            if out_len >= MAX_MULTI_SZ_ELEMENTS {
                return Err(Win32Error::LimitExceeded(
                    "REG_MULTI_SZ element count exceeds limit".to_owned(),
                ));
            }
            let worst_case = std::mem::size_of::<String>()
                .saturating_add(unit_count.saturating_mul(3))
                .saturating_add(1);
            *decoded_bytes = decoded_bytes.saturating_add(worst_case);
            if *decoded_bytes > crate::win32::registry::MAX_REG_VALUE_BYTES {
                return Err(Win32Error::LimitExceeded(
                    "REG_MULTI_SZ decoded size exceeds limit".to_owned(),
                ));
            }
            Ok(())
        };
    for (idx, &u) in units.iter().enumerate() {
        if u == 0 {
            if idx == start {
                return Ok(out);
            }
            charge_element(&mut decoded_bytes, out.len(), idx - start)?;
            out.push(String::from_utf16_lossy(&units[start..idx]));
            start = idx + 1;
        }
    }
    if start < units.len() {
        charge_element(&mut decoded_bytes, out.len(), units.len() - start)?;
        out.push(String::from_utf16_lossy(&units[start..]));
    }
    Ok(out)
}

/// Decoded in-memory size charged for a decoded `REG_MULTI_SZ` list:
/// per element, its `String` descriptor (`size_of::<String>()`)
/// plus the UTF-8 length plus its NUL terminator, plus the final
/// empty-string terminator. Listing budgets charge this decoded
/// size, not the raw registry byte size, because UTF-8 expansion
/// can make the Rust representation larger than the raw UTF-16
/// payload and per-element descriptors dominate tiny-element lists.
#[cfg(feature = "win32")]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn decoded_multi_sz_utf8_len(items: &[String]) -> usize {
    items.iter().fold(1usize, |acc, s| {
        acc.saturating_add(std::mem::size_of::<String>())
            .saturating_add(s.len().saturating_add(1))
    })
}

/// Upper bound on the decoded size of one raw registry value,
/// computed from the still-encoded bytes BEFORE decoding allocates
/// anything: worst-case UTF-8 expansion of UTF-16 text (3 bytes per
/// code unit), plus per-element `String` descriptors for
/// `REG_MULTI_SZ` (counted from the raw NUL separators).
#[cfg(all(feature = "win32", target_os = "windows"))]
#[allow(dead_code)]
pub(crate) fn decoded_len_upper_bound(raw_type: u32, bytes: &[u8]) -> usize {
    // REG_SZ=1, REG_EXPAND_SZ=2, REG_MULTI_SZ=7 (winreg type ids).
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const REG_MULTI_SZ: u32 = 7;
    match raw_type {
        REG_SZ | REG_EXPAND_SZ => bytes.len().saturating_mul(3) / 2,
        REG_MULTI_SZ => {
            let units = bytes.len() / 2;
            let separators = bytes
                .chunks_exact(2)
                .filter(|pair| pair[0] == 0 && pair[1] == 0)
                .count();
            bytes
                .len()
                .saturating_mul(3)
                .div_ceil(2)
                .saturating_add(separators.saturating_mul(std::mem::size_of::<String>()))
                .saturating_add(units)
        }
        3 => bytes.len(), // REG_BINARY: byte-exact
        4 => 4,           // REG_DWORD
        11 => 8,          // REG_QWORD
        _ => bytes.len(),
    }
}

/// Converts a Windows `FILETIME` pair (`dwLowDateTime`, `dwHighDateTime`) to
/// Unix epoch milliseconds when representable.
#[cfg(feature = "win32")]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[must_use]
pub(crate) const fn filetime_to_unix_ms(low: u32, high: u32) -> Option<u64> {
    let ticks = ((high as u64) << 32) | (low as u64);
    if ticks < FILETIME_UNIX_EPOCH_TICKS {
        None
    } else {
        Some((ticks - FILETIME_UNIX_EPOCH_TICKS) / 10_000)
    }
}

/// Reads a NUL-terminated UTF-16 string from a raw Win32 pointer bounded by
/// `max_units` code units.
///
/// # Safety
///
/// If `ptr` is non-null, it must point to valid readable memory containing
/// either a NUL code unit within `max_units` `u16` elements or at least
/// `max_units` readable `u16` elements.
#[cfg(all(feature = "win32", target_os = "windows"))]
#[allow(unsafe_code)]
pub(crate) unsafe fn from_wide_ptr(ptr: *const u16, max_units: usize) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while len < max_units {
        // SAFETY: Caller guarantees readable memory up to NUL or `max_units`.
        if unsafe { *ptr.add(len) } == 0 {
            break;
        }
        len += 1;
    }
    // SAFETY: `len <= max_units` code units are readable.
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf16_lossy(slice)
}

/// Reads an optional NUL-terminated UTF-16 string from a raw Win32 pointer.
///
/// # Safety
///
/// Same requirements as [`from_wide_ptr`].
#[cfg(all(feature = "win32", target_os = "windows"))]
#[allow(unsafe_code)]
pub(crate) unsafe fn opt_from_wide_ptr(ptr: *const u16, max_units: usize) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees pointer validity.
    let s = unsafe { from_wide_ptr(ptr, max_units) };
    if s.is_empty() { None } else { Some(s) }
}

#[cfg(all(test, feature = "win32"))]
mod tests {
    use super::*;

    #[test]
    fn wide_and_utf16_helpers_validate_bounds() {
        assert_eq!(
            to_wide_nul("ok").unwrap(),
            vec![b'o' as u16, b'k' as u16, 0]
        );
        assert!(to_wide_nul("bad\0str").is_err());
        assert!(to_wide_nul_zeroizing("bad\0pw").is_err());
        assert_eq!(
            to_wide_nul_zeroizing("pw").unwrap().as_slice(),
            &[b'p' as u16, b'w' as u16, 0]
        );

        // Odd byte length rejected
        assert!(decode_utf16_bytes_trimmed(&[0x41, 0x00, 0x42]).is_err());
        assert_eq!(
            decode_utf16_bytes_trimmed(&[0x41, 0x00, 0x42, 0x00, 0x00, 0x00]).unwrap(),
            "AB"
        );

        assert!(decode_multi_sz_bytes(&[0x41]).is_err());
        assert_eq!(
            decode_multi_sz_bytes(&[b'a', 0, 0, 0, b'b', 0, 0, 0, 0, 0]).unwrap(),
            vec!["a", "b"]
        );

        assert_eq!(filetime_to_unix_ms(0, 0), None);
        // 1970-01-01T00:00:01Z = FILETIME_UNIX_EPOCH_TICKS + 10_000_000
        let t = FILETIME_UNIX_EPOCH_TICKS + 10_000_000;
        assert_eq!(filetime_to_unix_ms(t as u32, (t >> 32) as u32), Some(1000));
    }
}
