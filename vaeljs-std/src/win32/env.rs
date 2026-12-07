//! Persistent Windows User & Machine environment management (`vael:win32/env`).
//!
//! Built on [`crate::win32::registry`], targeting `HKCU\Environment` for
//! [`EnvScope::User`] and
//! `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment` for
//! [`EnvScope::Machine`]. Automatically stores `Path` and values containing
//! unexpanded `%VAR%` references as `REG_EXPAND_SZ`, and supports broadcasting
//! `WM_SETTINGCHANGE` (`"Environment"`) via `SendMessageTimeoutW`.

use std::collections::BTreeMap;

use super::Win32Error;
use super::registry::{self, RegValue, RootKey, Wow64View};

/// Registry subkey for per-user persistent environment variables under `HKCU`.
pub const USER_ENV_SUBKEY: &str = "Environment";
/// Registry subkey for machine-wide persistent environment variables under `HKLM`.
pub const MACHINE_ENV_SUBKEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
/// Default timeout in milliseconds for [`broadcast_change`].
pub const DEFAULT_BROADCAST_TIMEOUT_MS: u32 = 5_000;
/// Maximum timeout accepted by [`broadcast_change`].
pub const MAX_BROADCAST_TIMEOUT_MS: u32 = 60_000;

/// Persistent Windows environment scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnvScope {
    /// Current user's environment (`HKCU\Environment`).
    #[default]
    User,
    /// System-wide machine environment (`HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment`).
    Machine,
}

impl EnvScope {
    /// Returns the registry `(RootKey, subkey)` backing this scope.
    #[must_use]
    pub const fn registry_location(self) -> (RootKey, &'static str) {
        match self {
            Self::User => (RootKey::Hkcu, USER_ENV_SUBKEY),
            Self::Machine => (RootKey::Hklm, MACHINE_ENV_SUBKEY),
        }
    }
}

/// Returns `true` when running on Windows where persistent Registry environment
/// APIs are available.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(target_os = "windows")
}

/// Validates an environment variable name (non-empty, no `=`, no NUL).
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if invalid.
pub fn validate_env_name(name: &str) -> Result<(), Win32Error> {
    if name.is_empty() {
        return Err(Win32Error::InvalidArgument(
            "environment variable name must not be empty".to_owned(),
        ));
    }
    if name.contains('\0') || name.contains('=') {
        return Err(Win32Error::InvalidArgument(
            "environment variable name must not contain '=' or NUL".to_owned(),
        ));
    }
    Ok(())
}

/// Validates an environment variable value (no NUL).
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if `value` contains NUL bytes.
pub fn validate_env_value(value: &str) -> Result<(), Win32Error> {
    if value.contains('\0') {
        return Err(Win32Error::InvalidArgument(
            "environment variable value must not contain NUL".to_owned(),
        ));
    }
    Ok(())
}

/// Returns `true` when `(name, value)` should be persisted as `REG_EXPAND_SZ`
/// rather than `REG_SZ` (either `name` is `Path` case-insensitively or `value`
/// contains a `%VAR%` reference).
#[must_use]
pub fn should_use_expand_sz(name: &str, value: &str) -> bool {
    if name.eq_ignore_ascii_case("Path") {
        return true;
    }
    let bytes = value.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(end) = bytes[i + 1..].iter().position(|&b| b == b'%')
        {
            if end > 0 {
                return true;
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    false
}

/// Splits a Windows semicolon-delimited `PATH` string into non-empty entries.
#[must_use]
pub fn split_path_entries(raw: &str) -> Vec<String> {
    raw.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn validate_path_entry(entry: &str) -> Result<&str, Win32Error> {
    let trimmed = entry.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains(';') {
        return Err(Win32Error::InvalidArgument(
            "PATH entry must be non-empty without ';' or NUL".to_owned(),
        ));
    }
    Ok(trimmed)
}

/// Appends `entry` to a Windows `PATH` string using case-insensitive
/// deduplication.
///
/// Existing duplicate occurrences are collapsed in first-seen order; if `entry`
/// is not already present (case-insensitively), it is appended at the end.
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if `entry` is empty or contains `;` or NUL.
pub fn merge_path_append(existing: &str, entry: &str) -> Result<(String, Vec<String>), Win32Error> {
    let entry = validate_path_entry(entry)?;
    let mut items = Vec::new();
    let mut seen_entry = false;
    for item in split_path_entries(existing) {
        if items
            .iter()
            .any(|prev: &String| prev.eq_ignore_ascii_case(&item))
        {
            continue;
        }
        if item.eq_ignore_ascii_case(entry) {
            seen_entry = true;
        }
        items.push(item);
    }
    if !seen_entry {
        items.push(entry.to_owned());
    }
    Ok((items.join(";"), items))
}

/// Prepends `entry` to the front of a Windows `PATH` string, removing any
/// case-insensitive duplicate later in the list.
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if `entry` is empty or contains `;` or NUL.
pub fn merge_path_prepend(
    existing: &str,
    entry: &str,
) -> Result<(String, Vec<String>), Win32Error> {
    let entry = validate_path_entry(entry)?;
    let mut items = vec![entry.to_owned()];
    for item in split_path_entries(existing) {
        if items
            .iter()
            .any(|prev: &String| prev.eq_ignore_ascii_case(&item))
        {
            continue;
        }
        items.push(item);
    }
    Ok((items.join(";"), items))
}

/// Removes all case-insensitive occurrences of `entry` from a Windows `PATH`
/// string while deduplicating remaining entries.
///
/// # Errors
///
/// Returns [`Win32Error::InvalidArgument`] if `entry` is empty or contains `;` or NUL.
pub fn merge_path_remove(existing: &str, entry: &str) -> Result<(String, Vec<String>), Win32Error> {
    let entry = validate_path_entry(entry)?;
    let mut items = Vec::new();
    for item in split_path_entries(existing) {
        if item.eq_ignore_ascii_case(entry) {
            continue;
        }
        if items
            .iter()
            .any(|prev: &String| prev.eq_ignore_ascii_case(&item))
        {
            continue;
        }
        items.push(item);
    }
    Ok((items.join(";"), items))
}

/// Reads a single persistent environment variable from `scope`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/registry failure.
pub fn get(scope: EnvScope, name: &str) -> Result<Option<String>, Win32Error> {
    validate_env_name(name)?;
    if !is_available() {
        return Err(Win32Error::UnsupportedPlatform);
    }
    let (root, subkey) = scope.registry_location();
    match registry::get_value(root, subkey, Some(name), Wow64View::Default)? {
        Some(RegValue::Sz(s) | RegValue::ExpandSz(s)) => Ok(Some(s)),
        Some(_) => Err(Win32Error::InvalidArgument(
            "environment registry value is not REG_SZ or REG_EXPAND_SZ".to_owned(),
        )),
        None => Ok(None),
    }
}

/// Sets a persistent environment variable in `scope`, automatically choosing
/// `REG_EXPAND_SZ` for `Path` or values containing `%VAR%` references.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/registry failure.
pub fn set(scope: EnvScope, name: &str, value: &str) -> Result<(), Win32Error> {
    validate_env_name(name)?;
    validate_env_value(value)?;
    if !is_available() {
        return Err(Win32Error::UnsupportedPlatform);
    }
    let (root, subkey) = scope.registry_location();
    let reg_val = if should_use_expand_sz(name, value) {
        RegValue::ExpandSz(value.to_owned())
    } else {
        RegValue::Sz(value.to_owned())
    };
    registry::set_value(root, subkey, Some(name), &reg_val, Wow64View::Default)
}

/// Explicitly sets a persistent environment variable as `REG_EXPAND_SZ`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/registry failure.
pub fn set_expand(scope: EnvScope, name: &str, value: &str) -> Result<(), Win32Error> {
    validate_env_name(name)?;
    validate_env_value(value)?;
    if !is_available() {
        return Err(Win32Error::UnsupportedPlatform);
    }
    let (root, subkey) = scope.registry_location();
    registry::set_value(
        root,
        subkey,
        Some(name),
        &RegValue::ExpandSz(value.to_owned()),
        Wow64View::Default,
    )
}

/// Removes a persistent environment variable from `scope`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on validation/registry failure.
pub fn remove(scope: EnvScope, name: &str) -> Result<bool, Win32Error> {
    validate_env_name(name)?;
    if !is_available() {
        return Err(Win32Error::UnsupportedPlatform);
    }
    let (root, subkey) = scope.registry_location();
    registry::delete_value(root, subkey, Some(name), Wow64View::Default)
}

/// Lists all persistent string environment variables in `scope`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on registry failure.
pub fn list(scope: EnvScope) -> Result<BTreeMap<String, String>, Win32Error> {
    if !is_available() {
        return Err(Win32Error::UnsupportedPlatform);
    }
    let (root, subkey) = scope.registry_location();
    let values = match registry::list_values(root, subkey, Wow64View::Default) {
        Ok(v) => v,
        Err(Win32Error::NotFound) => return Ok(BTreeMap::new()),
        Err(err) => return Err(err),
    };
    let mut out = BTreeMap::new();
    for (k, v) in values {
        if let RegValue::Sz(s) | RegValue::ExpandSz(s) = v {
            out.insert(k, s);
        }
    }
    Ok(out)
}

/// Reads the persistent `Path` entries from `scope`.
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on registry failure.
pub fn get_path(scope: EnvScope) -> Result<Vec<String>, Win32Error> {
    let raw = get(scope, "Path")?.unwrap_or_default();
    Ok(split_path_entries(&raw))
}

/// Appends `entry` to the persistent `Path` in `scope` (deduplicated
/// case-insensitively) and returns the updated entry list.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows, invalid `entry`, or registry failure.
pub fn append_path(scope: EnvScope, entry: &str) -> Result<Vec<String>, Win32Error> {
    let _ = validate_path_entry(entry)?;
    if !is_available() {
        return Err(Win32Error::UnsupportedPlatform);
    }
    let existing = get(scope, "Path")?.unwrap_or_default();
    let (joined, items) = merge_path_append(&existing, entry)?;
    set_expand(scope, "Path", &joined)?;
    Ok(items)
}

/// Prepends `entry` to the persistent `Path` in `scope` (deduplicated
/// case-insensitively) and returns the updated entry list.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows, invalid `entry`, or registry failure.
pub fn prepend_path(scope: EnvScope, entry: &str) -> Result<Vec<String>, Win32Error> {
    let _ = validate_path_entry(entry)?;
    if !is_available() {
        return Err(Win32Error::UnsupportedPlatform);
    }
    let existing = get(scope, "Path")?.unwrap_or_default();
    let (joined, items) = merge_path_prepend(&existing, entry)?;
    set_expand(scope, "Path", &joined)?;
    Ok(items)
}

/// Removes `entry` (case-insensitively) from the persistent `Path` in `scope`
/// and returns the updated entry list.
///
/// # Errors
///
/// Returns [`Win32Error`] on non-Windows, invalid `entry`, or registry failure.
pub fn remove_path(scope: EnvScope, entry: &str) -> Result<Vec<String>, Win32Error> {
    let _ = validate_path_entry(entry)?;
    if !is_available() {
        return Err(Win32Error::UnsupportedPlatform);
    }
    let existing = get(scope, "Path")?.unwrap_or_default();
    let (joined, items) = merge_path_remove(&existing, entry)?;
    set_expand(scope, "Path", &joined)?;
    Ok(items)
}

/// Broadcasts `WM_SETTINGCHANGE` (`"Environment"`) to top-level windows using
/// `SendMessageTimeoutW(..., SMTO_ABORTIFHUNG, timeout_ms, ...)`.
///
/// `timeout_ms` is clamped to `[100, 60_000]` (passing `0` uses
/// [`DEFAULT_BROADCAST_TIMEOUT_MS`]).
///
/// # Errors
///
/// Returns [`Win32Error::UnsupportedPlatform`] on non-Windows hosts or
/// [`Win32Error`] on failure.
pub fn broadcast_change(timeout_ms: u32) -> Result<(), Win32Error> {
    let effective_ms = if timeout_ms == 0 {
        DEFAULT_BROADCAST_TIMEOUT_MS
    } else {
        timeout_ms.clamp(100, MAX_BROADCAST_TIMEOUT_MS)
    };
    #[cfg(target_os = "windows")]
    {
        win_impl::broadcast_change(effective_ms)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = effective_ms;
        Err(Win32Error::UnsupportedPlatform)
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win_impl {
    use windows_sys::Win32::Foundation::{ERROR_TIMEOUT, GetLastError};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };

    use crate::win32::{Win32Error, to_wide_nul};

    pub(super) fn broadcast_change(timeout_ms: u32) -> Result<(), Win32Error> {
        let wide = to_wide_nul("Environment")?;
        let mut result: usize = 0;
        // SAFETY: `wide` is NUL-terminated UTF-16 and lives across `SendMessageTimeoutW`.
        let ok = unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                wide.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                timeout_ms,
                &raw mut result,
            )
        };
        if ok == 0 {
            // SAFETY: Immediate `GetLastError`.
            let err = unsafe { GetLastError() };
            if err == ERROR_TIMEOUT {
                return Err(Win32Error::Timeout);
            }
            if err != 0 {
                return Err(Win32Error::from_win32(err));
            }
        }
        Ok(())
    }
}
