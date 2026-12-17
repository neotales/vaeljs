//! Engine-neutral environment store, `PATH` manipulation, Bash/Windows
//! expansion, bounded command substitution, and reversible shell diff core for
//! `vael:os/env`.
//!
//! Wraps [`neotales_env`] for process environment access, `PATH` composition,
//! and [`EnvDiff`] rendering while adding:
//!
//! * [`MemoryEnvStore`] for isolated per-runtime environments (`wasm32` and
//!   virtual-fs sandboxes) with platform-aware key casing.
//! * Full Bash parameter expansion (`$VAR`, `${VAR}`, `:-`, `-`, `:=`, `=`,
//!   `:?`, `?`, `:+`, `+`, `\$`, `$$`) plus opt-in `%VAR%` and `$(command)`.
//! * Hardened command substitution with `allowed` executable/prefix checks,
//!   `shell` guard (`allowed` + `shell: true` rejected), `timeout`, and
//!   bounded `maxSize` output reading.

use std::collections::BTreeMap;
use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::io::Read as _;
#[cfg(not(target_arch = "wasm32"))]
use std::process::{Command, Stdio};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Condvar, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

use indexmap::IndexMap;
pub use neotales_env::{EnvDiff, EnvError, Platform, Shell};
use thiserror::Error;

/// Canonical module specifier for `vael:os/env`.
pub const SPECIFIER: &str = "vael:os/env";

/// Default command-substitution output size cap (1 MiB).
pub const DEFAULT_COMMAND_MAX_SIZE: usize = 1024 * 1024;

/// Maximum permitted command-substitution output size cap (64 MiB).
pub const MAX_COMMAND_MAX_SIZE: usize = 64 * 1024 * 1024;

/// Default command-substitution timeout (30 seconds).
pub const DEFAULT_COMMAND_TIMEOUT_MS: u64 = 30_000;

/// Maximum permitted command-substitution timeout (24 hours in milliseconds).
pub const MAX_COMMAND_TIMEOUT_MS: u64 = 86_400_000;

/// Machine-readable error codes for [`StdEnvError`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnvErrorCode {
    /// Invalid environment variable key.
    InvalidKey,
    /// Value contains an embedded NUL byte.
    NulValue,
    /// Malformed expansion syntax.
    Syntax,
    /// Required `${VAR:?message}` / `${VAR?message}` variable is unset/empty.
    Required,
    /// Custom setter failed during `${VAR:=default}` / `${VAR=default}`.
    SetFailed,
    /// Command substitution was rejected by `allowed` policy.
    UnpermittedCommand,
    /// Command exited non-zero or was terminated by signal.
    CommandFailed,
    /// Command substitution exceeded `timeout`.
    CommandTimeout,
    /// Command substitution output exceeded `maxSize`.
    OutputTooLarge,
    /// Feature unsupported on the current platform (e.g. `commands` on `wasm32`).
    UnsupportedPlatform,
    /// Unrecognized shell name for `EnvDiff::render`.
    InvalidShell,
    /// Invalid option value.
    InvalidOption,
}

impl EnvErrorCode {
    /// Returns the stable `VAEL_*` error code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidKey => "VAEL_ENV_INVALID_KEY",
            Self::NulValue => "VAEL_ENV_NUL_VALUE",
            Self::Syntax => "VAEL_ENV_SYNTAX",
            Self::Required => "VAEL_ENV_REQUIRED",
            Self::SetFailed => "VAEL_ENV_SET_FAILED",
            Self::UnpermittedCommand => "VAEL_ENV_UNPERMITTED_COMMAND",
            Self::CommandFailed => "VAEL_ENV_COMMAND_FAILED",
            Self::CommandTimeout => "VAEL_ENV_COMMAND_TIMEOUT",
            Self::OutputTooLarge => "VAEL_ENV_OUTPUT_TOO_LARGE",
            Self::UnsupportedPlatform => "VAEL_UNSUPPORTED_PLATFORM",
            Self::InvalidShell => "VAEL_ENV_INVALID_SHELL",
            Self::InvalidOption => "VAEL_ENV_INVALID_OPTION",
        }
    }
}

/// Errors produced by `vaeljs_std::env`.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum StdEnvError {
    /// Environment variable key is invalid.
    #[error(
        "{key:?} is not an environment variable name: a name starts with an ASCII letter \
         or an underscore and continues with ASCII letters, digits or underscores"
    )]
    InvalidKey {
        /// Rejected key.
        key: String,
    },
    /// Value contains a NUL byte.
    #[error("the value contains a NUL byte, which cannot be stored in the environment")]
    NulValue,
    /// Expansion syntax error.
    #[error("{message}")]
    Syntax {
        /// Description of the syntax error.
        message: String,
    },
    /// `${NAME:?msg}` or `${NAME?msg}` failed because variable was unset/empty.
    #[error("{message}")]
    Required {
        /// Error message from the template or default diagnostic.
        message: String,
    },
    /// `${NAME:=default}` or `${NAME=default}` setter failed.
    #[error("could not set {key:?}: {message}")]
    SetFailed {
        /// Target variable name.
        key: String,
        /// Setter failure text.
        message: String,
    },
    /// Command substitution did not match the `allowed` allowlist.
    ///
    /// Note: `command` is deliberately NOT formatted into `Display` so secrets
    /// in arguments are never leaked in error strings.
    #[error("Command substitution is not permitted.")]
    UnpermittedCommand {
        /// Rejected command string exposed only on the structured error property.
        command: String,
    },
    /// Command exited non-zero or was terminated by a signal.
    #[error("{}", format_command_exit(*code))]
    CommandExit {
        /// Process exit code, or `None` if terminated by signal.
        code: Option<i32>,
    },
    /// Command failed to spawn or read output.
    #[error("Command substitution failed: {reason}")]
    CommandSpawn {
        /// Failure detail.
        reason: String,
    },
    /// Command exceeded its configured timeout.
    #[error("Command substitution timed out.")]
    CommandTimeout,
    /// Command stdout exceeded `maxSize`.
    #[error("Command substitution output exceeded maximum size of {max_size} bytes.")]
    CommandOutputTooLarge {
        /// Configured byte cap.
        max_size: usize,
    },
    /// Operation unsupported on this platform.
    #[error("{message}")]
    UnsupportedPlatform {
        /// Platform limitation detail.
        message: String,
    },
    /// Shell name passed to `EnvDiff::render` is not recognized.
    #[error("unsupported shell {shell:?}")]
    InvalidShell {
        /// Rejected shell identifier.
        shell: String,
    },
    /// Invalid option passed by caller.
    #[error("{message}")]
    InvalidOption {
        /// Option validation detail.
        message: String,
    },
}

fn format_command_exit(code: Option<i32>) -> String {
    match code {
        Some(n) => format!("Command substitution failed with exit code {n}."),
        None => "Command substitution failed (terminated by signal).".to_owned(),
    }
}

impl StdEnvError {
    /// Returns the stable machine-readable [`EnvErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> EnvErrorCode {
        match self {
            Self::InvalidKey { .. } => EnvErrorCode::InvalidKey,
            Self::NulValue => EnvErrorCode::NulValue,
            Self::Syntax { .. } => EnvErrorCode::Syntax,
            Self::Required { .. } => EnvErrorCode::Required,
            Self::SetFailed { .. } => EnvErrorCode::SetFailed,
            Self::UnpermittedCommand { .. } => EnvErrorCode::UnpermittedCommand,
            Self::CommandExit { .. } | Self::CommandSpawn { .. } => EnvErrorCode::CommandFailed,
            Self::CommandTimeout => EnvErrorCode::CommandTimeout,
            Self::CommandOutputTooLarge { .. } => EnvErrorCode::OutputTooLarge,
            Self::UnsupportedPlatform { .. } => EnvErrorCode::UnsupportedPlatform,
            Self::InvalidShell { .. } => EnvErrorCode::InvalidShell,
            Self::InvalidOption { .. } => EnvErrorCode::InvalidOption,
        }
    }
}

impl From<EnvError> for StdEnvError {
    fn from(err: EnvError) -> Self {
        // `neotales-env` 0.1 `EnvError` is `#[non_exhaustive]` with redacted
        // `Display` text and a `Syntax { reason }` payload (no caller text).
        // New variants (`InvalidPathEntry`, `NushellKeyCollision`, `NonUnicode`,
        // `LimitExceeded`) have no `StdEnvError` counterpart; they surface as
        // `InvalidOption` carrying the crate's redacted message.
        let fallback = err.to_string();
        match err {
            EnvError::InvalidKey { key } => Self::InvalidKey { key },
            EnvError::Syntax { .. } => Self::Syntax { message: fallback },
            EnvError::Required { message } => Self::Required { message },
            EnvError::SetFailed { key, message } => Self::SetFailed { key, message },
            EnvError::CommandFailed { message } => Self::CommandSpawn { reason: message },
            EnvError::NulValue => Self::NulValue,
            _ => Self::InvalidOption { message: fallback },
        }
    }
}

/// Validates that `key` is a valid shell/environment variable name
/// (`[A-Za-z_][A-Za-z0-9_]*`).
pub fn validate_key(key: &str) -> Result<(), StdEnvError> {
    let mut bytes = key.bytes();
    let valid = matches!(bytes.next(), Some(b) if b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if valid {
        Ok(())
    } else {
        Err(StdEnvError::InvalidKey {
            key: key.to_owned(),
        })
    }
}

/// Validates that `value` contains no NUL byte.
pub fn validate_value(value: &str) -> Result<(), StdEnvError> {
    if value.as_bytes().contains(&0) {
        return Err(StdEnvError::NulValue);
    }
    Ok(())
}

fn queryable(key: &str) -> bool {
    !key.is_empty() && !key.contains('=') && !key.contains('\0')
}

/// Parses a shell name (`"sh"`, `"bash"`, `"zsh"`, `"fish"`, `"powershell"`,
/// `"pwsh"`, `"nushell"`, `"nu"`) into [`Shell`].
pub fn parse_shell(name: &str) -> Result<Shell, StdEnvError> {
    Shell::parse(name).ok_or_else(|| StdEnvError::InvalidShell {
        shell: name.to_owned(),
    })
}

/// Splits a `PATH`-style string for `platform`, omitting empty segments.
#[must_use]
pub fn split_path_platform(value: &str, platform: Platform) -> Vec<String> {
    value
        .split(platform.path_separator())
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Joins `entries` with `platform`'s `PATH` separator after checking for NULs.
pub fn join_path_platform(entries: &[String], platform: Platform) -> Result<String, StdEnvError> {
    for entry in entries {
        validate_value(entry)?;
    }
    Ok(platform.join_path(entries.iter().map(String::as_str)))
}

fn entries_equal(platform: Platform, left: &str, right: &str) -> bool {
    // `Platform` is `#[non_exhaustive]` in neotales-env 0.1: only Windows
    // gets case-insensitive comparison; any future variant falls back to
    // exact text like Unix.
    if matches!(platform, Platform::Windows) {
        left.to_uppercase() == right.to_uppercase()
    } else {
        left == right
    }
}

fn keys_equal(platform: Platform, left: &str, right: &str) -> bool {
    entries_equal(platform, left, right)
}

fn remove_path_from_str(
    current: Option<&str>,
    entry: &str,
    platform: Platform,
) -> Result<Option<String>, StdEnvError> {
    validate_value(entry)?;
    if entry.is_empty() {
        return Ok(None);
    }
    let Some(curr) = current else {
        return Ok(None);
    };
    let parts: Vec<String> = split_path_platform(curr, platform);
    if !parts.iter().any(|p| entries_equal(platform, p, entry)) {
        return Ok(None);
    }
    let filtered: Vec<&str> = parts
        .iter()
        .map(String::as_str)
        .filter(|p| !entries_equal(platform, p, entry))
        .collect();
    Ok(Some(platform.join_path(filtered)))
}

fn replace_path_from_str(
    current: Option<&str>,
    old_entry: &str,
    new_entry: &str,
    platform: Platform,
) -> Result<Option<String>, StdEnvError> {
    validate_value(old_entry)?;
    validate_value(new_entry)?;
    if old_entry.is_empty() {
        return Ok(None);
    }
    let Some(curr) = current else {
        return Ok(None);
    };
    let parts = split_path_platform(curr, platform);
    if !parts.iter().any(|p| entries_equal(platform, p, old_entry)) {
        return Ok(None);
    }
    let mut updated = Vec::with_capacity(parts.len());
    for part in parts {
        if entries_equal(platform, &part, old_entry) {
            if !new_entry.is_empty() {
                updated.push(new_entry.to_owned());
            }
        } else {
            updated.push(part);
        }
    }
    Ok(Some(platform.join_path(updated.iter().map(String::as_str))))
}

/// Isolated in-memory environment variable store (`wasm32` and virtual-fs
/// runtimes) preserving insertion order and respecting platform key casing.
#[derive(Clone, Debug)]
pub struct MemoryEnvStore {
    platform: Platform,
    vars: IndexMap<String, String>,
}

impl Default for MemoryEnvStore {
    fn default() -> Self {
        Self::new(Platform::host())
    }
}

impl MemoryEnvStore {
    /// Creates an empty in-memory environment store for `platform`.
    #[must_use]
    pub fn new(platform: Platform) -> Self {
        Self {
            platform,
            vars: IndexMap::new(),
        }
    }

    /// Returns the configured [`Platform`] rules.
    #[must_use]
    pub const fn platform(&self) -> Platform {
        self.platform
    }

    /// Reads `key`, returning `None` if unset or unqueryable.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<String> {
        if !queryable(key) {
            return None;
        }
        if matches!(self.platform, Platform::Windows) {
            self.vars
                .iter()
                .find(|(k, _)| keys_equal(self.platform, k, key))
                .map(|(_, v)| v.clone())
        } else {
            self.vars.get(key).cloned()
        }
    }

    /// Returns `true` if `key` exists in this store (even if empty).
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Sets `key` to `value` after validating key name and NUL absence.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), StdEnvError> {
        validate_key(key)?;
        validate_value(value)?;
        if matches!(self.platform, Platform::Windows) {
            if let Some((_, existing_val)) = self
                .vars
                .iter_mut()
                .find(|(k, _)| keys_equal(self.platform, k, key))
            {
                value.clone_into(existing_val);
            } else {
                self.vars.insert(key.to_owned(), value.to_owned());
            }
        } else {
            self.vars.insert(key.to_owned(), value.to_owned());
        }
        Ok(())
    }

    /// Removes `key` from this store after validating key name.
    pub fn remove(&mut self, key: &str) -> Result<(), StdEnvError> {
        validate_key(key)?;
        if matches!(self.platform, Platform::Windows) {
            if let Some(actual) = self
                .vars
                .keys()
                .find(|k| keys_equal(self.platform, k, key))
                .cloned()
            {
                self.vars.shift_remove(&actual);
            }
        } else {
            self.vars.shift_remove(key);
        }
        Ok(())
    }

    /// Returns a snapshot of non-empty variables in insertion order.
    #[must_use]
    pub fn to_object(&self) -> IndexMap<String, String> {
        self.vars
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    /// Returns all stored variables (including empty values) in insertion order.
    #[must_use]
    pub fn entries(&self) -> &IndexMap<String, String> {
        &self.vars
    }

    /// Merges `values` into this store (`None` removes the key).
    pub fn merge(&mut self, values: &[(String, Option<String>)]) -> Result<(), StdEnvError> {
        for (key, val) in values {
            match val {
                Some(v) => self.set(key, v)?,
                None => self.remove(key)?,
            }
        }
        Ok(())
    }

    /// Sets only keys from `values` that are non-`None` and not already present.
    pub fn union(&mut self, values: &[(String, Option<String>)]) -> Result<(), StdEnvError> {
        for (key, val) in values {
            if let Some(v) = val {
                validate_key(key)?;
                validate_value(v)?;
                if !self.has(key) {
                    self.set(key, v)?;
                }
            } else {
                validate_key(key)?;
            }
        }
        Ok(())
    }

    /// Returns the current `PATH` string (or `""` if unset).
    #[must_use]
    pub fn path(&self) -> String {
        self.get(self.platform.path_key()).unwrap_or_default()
    }

    /// Replaces the `PATH` variable with `value`.
    pub fn set_path(&mut self, value: &str) -> Result<(), StdEnvError> {
        self.set(self.platform.path_key(), value)
    }

    /// Splits `value` (or current `PATH`) on this store's separator.
    #[must_use]
    pub fn split_path(&self, value: Option<&str>) -> Vec<String> {
        match value {
            Some(v) => split_path_platform(v, self.platform),
            None => split_path_platform(&self.path(), self.platform),
        }
    }

    /// Joins `entries` with this store's separator.
    pub fn join_path(&self, entries: &[String]) -> Result<String, StdEnvError> {
        join_path_platform(entries, self.platform)
    }

    /// Prepends `entry` to `PATH` unless already first.
    pub fn prepend_path(&mut self, entry: &str) -> Result<(), StdEnvError> {
        validate_value(entry)?;
        if entry.is_empty() {
            return Ok(());
        }
        let key = self.platform.path_key();
        let current = self.get(key);
        let already_first = current.as_deref().is_some_and(|value| {
            value
                .split(self.platform.path_separator())
                .next()
                .is_some_and(|first| entries_equal(self.platform, first, entry))
        });
        if already_first {
            return Ok(());
        }
        let updated = neotales_env::prepend_path_platform(
            current.as_deref(),
            &[entry.to_owned()],
            self.platform,
        );
        self.set(key, &updated)
    }

    /// Appends `entry` to `PATH` unless already last.
    pub fn append_path(&mut self, entry: &str) -> Result<(), StdEnvError> {
        validate_value(entry)?;
        if entry.is_empty() {
            return Ok(());
        }
        let key = self.platform.path_key();
        let current = self.get(key);
        let already_last = current.as_deref().is_some_and(|value| {
            value
                .split(self.platform.path_separator())
                .next_back()
                .is_some_and(|last| entries_equal(self.platform, last, entry))
        });
        if already_last {
            return Ok(());
        }
        let updated = neotales_env::append_path_platform(
            current.as_deref(),
            &[entry.to_owned()],
            self.platform,
        );
        self.set(key, &updated)
    }

    /// Returns `true` if `entry` exists in `PATH`.
    #[must_use]
    pub fn has_path(&self, entry: &str) -> bool {
        let Some(current) = self.get(self.platform.path_key()) else {
            return false;
        };
        current
            .split(self.platform.path_separator())
            .any(|existing| !existing.is_empty() && entries_equal(self.platform, existing, entry))
    }

    /// Removes all matching occurrences of `entry` from `PATH`.
    pub fn remove_path(&mut self, entry: &str) -> Result<(), StdEnvError> {
        let current = self.get(self.platform.path_key());
        if let Some(updated) = remove_path_from_str(current.as_deref(), entry, self.platform)? {
            self.set_path(&updated)?;
        }
        Ok(())
    }

    /// Replaces matching occurrences of `old_entry` with `new_entry` in `PATH`.
    pub fn replace_path(&mut self, old_entry: &str, new_entry: &str) -> Result<(), StdEnvError> {
        let current = self.get(self.platform.path_key());
        if let Some(updated) =
            replace_path_from_str(current.as_deref(), old_entry, new_entry, self.platform)?
        {
            self.set_path(&updated)?;
        }
        Ok(())
    }

    /// Returns the user's home directory from environment variables.
    #[must_use]
    pub fn home(&self) -> Option<String> {
        convenience_home(|k| self.get(k), self.platform)
    }

    /// Returns the host name from environment variables.
    #[must_use]
    pub fn hostname(&self) -> Option<String> {
        convenience_hostname(|k| self.get(k), self.platform)
    }

    /// Returns the user's shell from environment variables.
    #[must_use]
    pub fn shell(&self) -> Option<String> {
        convenience_shell(|k| self.get(k), self.platform)
    }

    /// Returns the OS identifier from environment variables (`OS` / `OSTYPE`).
    #[must_use]
    pub fn os(&self) -> Option<String> {
        convenience_os(|k| self.get(k))
    }

    /// Returns the current user name from environment variables.
    #[must_use]
    pub fn user(&self) -> Option<String> {
        convenience_user(|k| self.get(k), self.platform)
    }
}

fn non_empty(val: Option<String>) -> Option<String> {
    val.filter(|s| !s.is_empty())
}

fn convenience_home(
    mut get: impl FnMut(&str) -> Option<String>,
    platform: Platform,
) -> Option<String> {
    if matches!(platform, Platform::Windows) {
        if let Some(profile) = non_empty(get("USERPROFILE")) {
            return Some(profile);
        }
        if let (Some(drive), Some(path)) = (non_empty(get("HOMEDRIVE")), non_empty(get("HOMEPATH")))
        {
            return Some(format!("{drive}{path}"));
        }
        non_empty(get("HOME"))
    } else {
        non_empty(get("HOME"))
    }
}

fn convenience_hostname(
    mut get: impl FnMut(&str) -> Option<String>,
    platform: Platform,
) -> Option<String> {
    if matches!(platform, Platform::Windows) {
        non_empty(get("COMPUTERNAME"))
            .or_else(|| non_empty(get("HOSTNAME")))
            .or_else(|| non_empty(get("HOST")))
    } else {
        non_empty(get("HOSTNAME"))
            .or_else(|| non_empty(get("HOST")))
            .or_else(|| non_empty(get("COMPUTERNAME")))
    }
}

fn convenience_shell(
    mut get: impl FnMut(&str) -> Option<String>,
    platform: Platform,
) -> Option<String> {
    if matches!(platform, Platform::Windows) {
        non_empty(get("COMSPEC")).or_else(|| non_empty(get("SHELL")))
    } else {
        non_empty(get("SHELL")).or_else(|| non_empty(get("COMSPEC")))
    }
}

fn convenience_os(mut get: impl FnMut(&str) -> Option<String>) -> Option<String> {
    non_empty(get("OS")).or_else(|| non_empty(get("OSTYPE")))
}

fn convenience_user(
    mut get: impl FnMut(&str) -> Option<String>,
    platform: Platform,
) -> Option<String> {
    if matches!(platform, Platform::Windows) {
        non_empty(get("USERNAME"))
            .or_else(|| non_empty(get("USER")))
            .or_else(|| non_empty(get("LOGNAME")))
    } else {
        non_empty(get("USER"))
            .or_else(|| non_empty(get("LOGNAME")))
            .or_else(|| non_empty(get("USERNAME")))
    }
}

/// Process-backed environment operations (native targets).
///
/// `neotales-env` 0.1 is read-only for the host process (`process::get_var`
/// and friends); it deliberately removed process writers. This module is
/// VaelJS's host-only boundary: writes go through validated `std::env`
/// calls, preserving the pre-0.1 observable behavior (validation errors,
/// PATH no-op rules, and the non-empty snapshot filter).
///
/// # Safety contract (writers)
///
/// Every mutating function in this module wraps the edition-2024 `unsafe`
/// `std::env::set_var` / `remove_var`. The host process environment is
/// process-global mutable state with no internal locking in these wrappers, so
/// the mutating functions are `unsafe fn` and callers must uphold the same
/// contract as [`std::env::set_var`]: no other thread may concurrently read or
/// write the process environment (via this module, `std::env`, or libc
/// `getenv` / `setenv` / `unsetenv`) for the duration of the call.
#[cfg(not(target_arch = "wasm32"))]
#[allow(unsafe_code)]
pub mod process {
    use super::*;

    /// Reads `key` from the host process environment.
    #[must_use]
    pub fn get(key: &str) -> Option<String> {
        if !queryable(key) {
            return None;
        }
        neotales_env::process::get_var(key)
    }

    /// Returns `true` if `key` exists in the host process environment.
    #[must_use]
    pub fn has(key: &str) -> bool {
        if !queryable(key) {
            return false;
        }
        neotales_env::process::has_var(key)
    }

    /// Sets `key` in the host process environment.
    ///
    /// # Safety
    ///
    /// Same contract as [`std::env::set_var`]: the caller must guarantee that
    /// no other thread concurrently accesses the process environment (through
    /// this module, `std::env`, or libc `getenv` / `setenv`) for the duration
    /// of the call. The process must be single-threaded with respect to
    /// environment access. Key and value content are validated before the
    /// underlying call.
    pub unsafe fn set(key: &str, value: &str) -> Result<(), StdEnvError> {
        validate_key(key)?;
        validate_value(value)?;
        // SAFETY: the caller upholds the `# Safety` contract above; key and
        // value content were validated (no `=` or NUL in the key, no NUL in
        // the value).
        unsafe { std::env::set_var(key, value) };
        Ok(())
    }

    /// Removes `key` from the host process environment.
    ///
    /// # Safety
    ///
    /// Same contract as [`std::env::remove_var`] and [`set`]: the caller must
    /// guarantee that no other thread concurrently accesses the process
    /// environment for the duration of the call.
    pub unsafe fn remove(key: &str) -> Result<(), StdEnvError> {
        validate_key(key)?;
        // SAFETY: the caller upholds the `# Safety` contract above; the key
        // was validated (no `=` or NUL).
        unsafe { std::env::remove_var(key) };
        Ok(())
    }

    /// Returns non-empty process environment variables in OS order.
    #[must_use]
    pub fn to_object() -> IndexMap<String, String> {
        // Pre-0.1 `vars()` dropped empty values and skipped non-Unicode
        // pairs; `vars_lossy()` keeps that skip behavior, so retain the
        // empty-value filter the JS surface has always exposed.
        neotales_env::process::vars_lossy()
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect()
    }

    /// Merges `values` into the process environment (`None` removes the key).
    ///
    /// # Safety
    ///
    /// Same host-environment concurrency contract as [`set`].
    pub unsafe fn merge(values: &[(String, Option<String>)]) -> Result<(), StdEnvError> {
        for (key, val) in values {
            match val {
                Some(v) => {
                    // SAFETY: the caller upholds this function's `# Safety`
                    // contract for the whole call.
                    unsafe { set(key, v)? };
                }
                None => {
                    // SAFETY: the caller upholds this function's `# Safety`
                    // contract for the whole call.
                    unsafe { remove(key)? };
                }
            }
        }
        Ok(())
    }

    /// Sets only keys from `values` that are non-`None` and not already present.
    ///
    /// # Safety
    ///
    /// Same host-environment concurrency contract as [`set`].
    pub unsafe fn union(values: &[(String, Option<String>)]) -> Result<(), StdEnvError> {
        for (key, val) in values {
            if let Some(v) = val {
                validate_key(key)?;
                validate_value(v)?;
                if !has(key) {
                    // SAFETY: the caller upholds this function's `# Safety`
                    // contract for the whole call.
                    unsafe { set(key, v)? };
                }
            } else {
                validate_key(key)?;
            }
        }
        Ok(())
    }

    /// Returns the host `PATH` value (or `""` if unset).
    #[must_use]
    pub fn path() -> String {
        get(Platform::host().path_key()).unwrap_or_default()
    }

    /// Replaces the host `PATH` value.
    ///
    /// # Safety
    ///
    /// Same host-environment concurrency contract as [`set`].
    pub unsafe fn set_path(value: &str) -> Result<(), StdEnvError> {
        validate_value(value)?;
        // SAFETY: the caller upholds this function's `# Safety` contract.
        unsafe { set(Platform::host().path_key(), value) }
    }

    /// Splits `value` (or host `PATH`) on the host separator.
    #[must_use]
    pub fn split_path(value: Option<&str>) -> Vec<String> {
        let platform = Platform::host();
        match value {
            Some(v) => split_path_platform(v, platform),
            None => split_path_platform(&path(), platform),
        }
    }

    /// Joins `entries` with the host `PATH` separator.
    pub fn join_path(entries: &[String]) -> Result<String, StdEnvError> {
        join_path_platform(entries, Platform::host())
    }

    /// Prepends `entry` to host `PATH` unless already first.
    ///
    /// # Safety
    ///
    /// Same host-environment concurrency contract as [`set`].
    pub unsafe fn prepend_path(entry: &str) -> Result<(), StdEnvError> {
        validate_value(entry)?;
        if entry.is_empty() {
            return Ok(());
        }
        let platform = Platform::host();
        let key = platform.path_key();
        let current = get(key);
        let already_first = current.as_deref().is_some_and(|value| {
            value
                .split(platform.path_separator())
                .next()
                .is_some_and(|first| entries_equal(platform, first, entry))
        });
        if already_first {
            return Ok(());
        }
        let updated =
            neotales_env::prepend_path_platform(current.as_deref(), &[entry.to_owned()], platform);
        // SAFETY: the caller upholds this function's `# Safety` contract.
        unsafe { set(key, &updated) }
    }

    /// Appends `entry` to host `PATH` unless already last.
    ///
    /// # Safety
    ///
    /// Same host-environment concurrency contract as [`set`].
    pub unsafe fn append_path(entry: &str) -> Result<(), StdEnvError> {
        validate_value(entry)?;
        if entry.is_empty() {
            return Ok(());
        }
        let platform = Platform::host();
        let key = platform.path_key();
        let current = get(key);
        let already_last = current.as_deref().is_some_and(|value| {
            value
                .split(platform.path_separator())
                .next_back()
                .is_some_and(|last| entries_equal(platform, last, entry))
        });
        if already_last {
            return Ok(());
        }
        let updated =
            neotales_env::append_path_platform(current.as_deref(), &[entry.to_owned()], platform);
        // SAFETY: the caller upholds this function's `# Safety` contract.
        unsafe { set(key, &updated) }
    }

    /// Returns `true` if `entry` is present in host `PATH`.
    #[must_use]
    pub fn has_path(entry: &str) -> bool {
        neotales_env::process::has_path(entry)
    }

    /// Removes all matching occurrences of `entry` from host `PATH`.
    ///
    /// # Safety
    ///
    /// Same host-environment concurrency contract as [`set`].
    pub unsafe fn remove_path(entry: &str) -> Result<(), StdEnvError> {
        let platform = Platform::host();
        let current = get(platform.path_key());
        if let Some(updated) = remove_path_from_str(current.as_deref(), entry, platform)? {
            // SAFETY: the caller upholds this function's `# Safety` contract.
            unsafe { set_path(&updated)? };
        }
        Ok(())
    }

    /// Replaces matching occurrences of `old_entry` with `new_entry` in host `PATH`.
    ///
    /// # Safety
    ///
    /// Same host-environment concurrency contract as [`set`].
    pub unsafe fn replace_path(old_entry: &str, new_entry: &str) -> Result<(), StdEnvError> {
        let platform = Platform::host();
        let current = get(platform.path_key());
        if let Some(updated) =
            replace_path_from_str(current.as_deref(), old_entry, new_entry, platform)?
        {
            // SAFETY: the caller upholds this function's `# Safety` contract.
            unsafe { set_path(&updated)? };
        }
        Ok(())
    }

    /// Convenience getter for `HOME` / `USERPROFILE`.
    #[must_use]
    pub fn home() -> Option<String> {
        convenience_home(get, Platform::host())
    }

    /// Convenience getter for `HOSTNAME` / `COMPUTERNAME`.
    #[must_use]
    pub fn hostname() -> Option<String> {
        convenience_hostname(get, Platform::host())
    }

    /// Convenience getter for `SHELL` / `COMSPEC`.
    #[must_use]
    pub fn shell() -> Option<String> {
        convenience_shell(get, Platform::host())
    }

    /// Convenience getter for `OS` / `OSTYPE`.
    #[must_use]
    pub fn os() -> Option<String> {
        convenience_os(get)
    }

    /// Convenience getter for `USER` / `USERNAME` / `LOGNAME`.
    #[must_use]
    pub fn user() -> Option<String> {
        convenience_user(get, Platform::host())
    }
}

/// An allowlist rule for command substitution (`commands.allowed`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AllowedCommand {
    /// Matches executable name/path (`argv[0] == prog`).
    Program(String),
    /// Matches initial `argv` tokens (`argv.starts_with(prefix)`).
    Prefix(Vec<String>),
}

/// Policy and limits for `$(command)` substitution.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandSubstitutionOptions {
    /// Whether `$(...)` execution is enabled (must be `true` to run commands).
    pub enabled: bool,
    /// Optional allowlist of permitted executables or initial argv prefixes.
    pub allowed: Option<Vec<AllowedCommand>>,
    /// Whether to run commands via the system shell (`sh -c` / `cmd.exe /d /s /c`).
    /// Combining `shell: true` with `allowed: Some(...)` is rejected with an error.
    pub shell: bool,
    /// Timeout in milliseconds (default: [`DEFAULT_COMMAND_TIMEOUT_MS`]).
    pub timeout_ms: u64,
    /// Maximum stdout bytes to read (default: [`DEFAULT_COMMAND_MAX_SIZE`]).
    pub max_size: usize,
}

impl Default for CommandSubstitutionOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            allowed: None,
            shell: false,
            timeout_ms: DEFAULT_COMMAND_TIMEOUT_MS,
            max_size: DEFAULT_COMMAND_MAX_SIZE,
        }
    }
}

impl CommandSubstitutionOptions {
    /// Validates security invariants on these options before any expansion or
    /// process spawn occurs.
    pub fn validate(&self) -> Result<(), StdEnvError> {
        if self.shell && self.allowed.is_some() {
            return Err(StdEnvError::InvalidOption {
                message: "command substitution cannot combine `allowed` with `shell: true`"
                    .to_owned(),
            });
        }
        if self.timeout_ms == 0 || self.timeout_ms > MAX_COMMAND_TIMEOUT_MS {
            return Err(StdEnvError::InvalidOption {
                message: format!(
                    "command substitution timeout must be between 1 and {MAX_COMMAND_TIMEOUT_MS} ms"
                ),
            });
        }
        if self.max_size == 0 || self.max_size > MAX_COMMAND_MAX_SIZE {
            return Err(StdEnvError::InvalidOption {
                message: format!(
                    "command substitution maxSize must be between 1 and {MAX_COMMAND_MAX_SIZE} bytes"
                ),
            });
        }
        Ok(())
    }
}

/// Checks whether `argv` matches at least one rule in `allowed`.
#[must_use]
pub fn is_command_allowed(argv: &[String], allowed: &[AllowedCommand]) -> bool {
    let Some(program) = argv.first() else {
        return false;
    };
    allowed.iter().any(|rule| match rule {
        AllowedCommand::Program(expected) => program == expected,
        AllowedCommand::Prefix(prefix) => {
            !prefix.is_empty() && argv.len() >= prefix.len() && argv[..prefix.len()] == prefix[..]
        }
    })
}

/// Returns `true` if `value` starts with an RFC 3986 URL scheme followed by `"://"`.
#[must_use]
pub fn is_url_like(value: &str) -> bool {
    let Some((scheme, _)) = value.split_once("://") else {
        return false;
    };
    let mut bytes = scheme.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// Parameter expansion operator inside `${...}`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VarOp {
    /// `${NAME}` or `$NAME`.
    Plain,
    /// `${NAME:-default}` / `${NAME:default}` (when unset or empty).
    DefaultIfEmpty,
    /// `${NAME-default}` (when unset only).
    DefaultIfUnset,
    /// `${NAME:=default}` (assign and return when unset or empty).
    AssignIfEmpty,
    /// `${NAME=default}` (assign and return when unset only).
    AssignIfUnset,
    /// `${NAME:?message}` (error when unset or empty).
    ErrorIfEmpty,
    /// `${NAME?message}` (error when unset only).
    ErrorIfUnset,
    /// `${NAME:+alt}` (return `alt` when set and non-empty).
    AltIfNonEmpty,
    /// `${NAME+alt}` (return `alt` when set, even if empty).
    AltIfSet,
}

impl VarOp {
    /// Canonical string identifier for serialization to JS bindings.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::DefaultIfEmpty => "defaultIfEmpty",
            Self::DefaultIfUnset => "defaultIfUnset",
            Self::AssignIfEmpty => "assignIfEmpty",
            Self::AssignIfUnset => "assignIfUnset",
            Self::ErrorIfEmpty => "errorIfEmpty",
            Self::ErrorIfUnset => "errorIfUnset",
            Self::AltIfNonEmpty => "altIfNonEmpty",
            Self::AltIfSet => "altIfSet",
        }
    }
}

/// One segment of an argv word inside `$(...)`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CommandSegment {
    /// Literal text (single-quoted or backslash-escaped).
    Literal(String),
    /// Expandable text (unquoted or double-quoted).
    Expandable(Vec<TemplateNode>),
}

/// Parsed AST node in an environment expansion template.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TemplateNode {
    /// Literal text.
    Literal(String),
    /// `$NAME` or `${NAME...}` parameter expansion.
    Var {
        /// Variable name.
        name: String,
        /// Parameter operator.
        op: VarOp,
        /// Parsed operand nodes (empty for [`VarOp::Plain`]).
        operand: Vec<TemplateNode>,
    },
    /// `%NAME%` Windows variable reference.
    WinVar(String),
    /// `$(command)` substitution.
    Command {
        /// Raw command expression inside `$(...)` (for `shell: true`).
        raw: String,
        /// Quote-aware parsed argv words (for `shell: false`).
        words: Vec<Vec<CommandSegment>>,
    },
}

/// Maximum nesting depth for parameter-expansion operands and command
/// substitutions within a template. Bounds the recursive-descent parser so
/// attacker-supplied input cannot overflow the native stack.
const MAX_TEMPLATE_DEPTH: usize = 32;

/// Parses `template` into an AST of [`TemplateNode`]s.
pub fn parse_template(
    template: &str,
    windows_variables: bool,
    commands_enabled: bool,
) -> Result<Vec<TemplateNode>, StdEnvError> {
    let chars: Vec<char> = template.chars().collect();
    parse_chars(&chars, windows_variables, commands_enabled, 0)
}

fn push_literal_node(nodes: &mut Vec<TemplateNode>, ch: char) {
    match nodes.last_mut() {
        Some(TemplateNode::Literal(s)) => s.push(ch),
        _ => nodes.push(TemplateNode::Literal(ch.to_string())),
    }
}

fn parse_chars(
    chars: &[char],
    windows_variables: bool,
    commands_enabled: bool,
    depth: usize,
) -> Result<Vec<TemplateNode>, StdEnvError> {
    if depth > MAX_TEMPLATE_DEPTH {
        return Err(StdEnvError::Syntax {
            message: format!(
                "environment expansion nesting exceeds maximum depth {MAX_TEMPLATE_DEPTH}"
            ),
        });
    }
    let mut nodes = Vec::new();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        let next = chars.get(i + 1).copied();

        if ch == '\\' && next == Some('$') {
            push_literal_node(&mut nodes, '$');
            i += 2;
            continue;
        }

        if ch == '$' {
            if next == Some('$') {
                push_literal_node(&mut nodes, '$');
                i += 2;
                continue;
            }
            if next == Some('(') && commands_enabled {
                let (expr, after) = read_command(chars, i + 2)?;
                if expr.trim().is_empty() {
                    return Err(StdEnvError::Syntax {
                        message: "invalid command substitution: empty expression".to_owned(),
                    });
                }
                let raw_words = command_words(&expr);
                if raw_words.is_empty() {
                    return Err(StdEnvError::Syntax {
                        message: "invalid command substitution: empty command".to_owned(),
                    });
                }
                let mut words = Vec::with_capacity(raw_words.len());
                for word in raw_words {
                    let mut segs = Vec::with_capacity(word.len());
                    for seg in word {
                        match seg {
                            RawSegment::Literal(s) => segs.push(CommandSegment::Literal(s)),
                            RawSegment::Expandable(s) => {
                                let inner_chars: Vec<char> = s.chars().collect();
                                let inner_nodes = parse_chars(
                                    &inner_chars,
                                    windows_variables,
                                    commands_enabled,
                                    depth + 1,
                                )?;
                                segs.push(CommandSegment::Expandable(inner_nodes));
                            }
                        }
                    }
                    words.push(segs);
                }
                nodes.push(TemplateNode::Command { raw: expr, words });
                i = after;
                continue;
            }
            if next == Some('{') {
                let (token, after) = read_braced(chars, i + 2)?;
                nodes.push(parse_braced_token(
                    &token,
                    windows_variables,
                    commands_enabled,
                    depth,
                )?);
                i = after;
                continue;
            }
            if next.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                let start = i + 1;
                let mut end = start;
                while end < chars.len() && (chars[end].is_alphanumeric() || chars[end] == '_') {
                    end += 1;
                }
                let name: String = chars[start..end].iter().collect();
                if !valid_expand_name(&name) {
                    return Err(StdEnvError::Syntax {
                        message: "invalid bash variable syntax: invalid variable name".to_owned(),
                    });
                }
                nodes.push(TemplateNode::Var {
                    name,
                    op: VarOp::Plain,
                    operand: Vec::new(),
                });
                i = end;
                continue;
            }
            push_literal_node(&mut nodes, '$');
            i += 1;
            continue;
        }

        if ch == '%' && windows_variables {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && chars[end] != '%' {
                end += 1;
            }
            if end == chars.len() {
                return Err(StdEnvError::Syntax {
                    message: "invalid windows variable syntax: missing closing percent sign"
                        .to_owned(),
                });
            }
            if end == start {
                return Err(StdEnvError::Syntax {
                    message: "invalid windows variable syntax: empty variable name".to_owned(),
                });
            }
            let name: String = chars[start..end].iter().collect();
            nodes.push(TemplateNode::WinVar(name));
            i = end + 1;
            continue;
        }

        push_literal_node(&mut nodes, ch);
        i += 1;
    }

    Ok(nodes)
}

fn read_braced(chars: &[char], start: usize) -> Result<(String, usize), StdEnvError> {
    let mut depth = 0_usize;
    let mut token = String::new();
    for (offset, &ch) in chars[start..].iter().enumerate() {
        match ch {
            '{' => {
                depth += 1;
                token.push(ch);
            }
            '}' if depth == 0 => {
                if token.is_empty() {
                    return Err(StdEnvError::Syntax {
                        message: "invalid bash variable syntax: empty variable name".to_owned(),
                    });
                }
                return Ok((token, start + offset + 1));
            }
            '}' => {
                depth -= 1;
                token.push(ch);
            }
            _ => token.push(ch),
        }
    }
    Err(StdEnvError::Syntax {
        message: "invalid bash variable syntax: missing closing brace".to_owned(),
    })
}

fn read_command(chars: &[char], start: usize) -> Result<(String, usize), StdEnvError> {
    let mut depth = 0_usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut token = String::new();

    for (offset, &ch) in chars[start..].iter().enumerate() {
        if escaped {
            token.push(ch);
            escaped = false;
            continue;
        }
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
                token.push(ch);
            }
            Some('"') => {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    quote = None;
                }
                token.push(ch);
            }
            Some(_) => unreachable!(),
            None => match ch {
                '\\' => {
                    escaped = true;
                    token.push(ch);
                }
                '\'' | '"' => {
                    quote = Some(ch);
                    token.push(ch);
                }
                '(' => {
                    depth += 1;
                    token.push(ch);
                }
                ')' if depth == 0 => return Ok((token, start + offset + 1)),
                ')' => {
                    depth -= 1;
                    token.push(ch);
                }
                _ => token.push(ch),
            },
        }
    }
    Err(StdEnvError::Syntax {
        message: "invalid command substitution: missing closing parenthesis".to_owned(),
    })
}

fn parse_braced_token(
    token: &str,
    windows_variables: bool,
    commands_enabled: bool,
    depth: usize,
) -> Result<TemplateNode, StdEnvError> {
    let (name, op, raw_operand) = split_braced_token(token);
    if name.is_empty() {
        return Err(StdEnvError::Syntax {
            message: "invalid bash variable syntax: empty variable name".to_owned(),
        });
    }
    if !valid_expand_name(name) {
        return Err(StdEnvError::Syntax {
            message: "invalid bash variable syntax: invalid variable name".to_owned(),
        });
    }
    let operand = if raw_operand.is_empty() {
        Vec::new()
    } else {
        let chars: Vec<char> = raw_operand.chars().collect();
        parse_chars(&chars, windows_variables, commands_enabled, depth + 1)?
    };
    Ok(TemplateNode::Var {
        name: name.to_owned(),
        op,
        operand,
    })
}

fn split_braced_token(token: &str) -> (&str, VarOp, &str) {
    let Some(idx) = token.find([':', '-', '=', '?', '+']) else {
        return (token, VarOp::Plain, "");
    };
    let name = &token[..idx];
    let ch = token[idx..].chars().next().unwrap_or(':');
    let rest = &token[idx + ch.len_utf8()..];
    match ch {
        ':' => {
            if let Some(op_rest) = rest.strip_prefix('-') {
                (name, VarOp::DefaultIfEmpty, op_rest)
            } else if let Some(op_rest) = rest.strip_prefix('=') {
                (name, VarOp::AssignIfEmpty, op_rest)
            } else if let Some(op_rest) = rest.strip_prefix('?') {
                (name, VarOp::ErrorIfEmpty, op_rest)
            } else if let Some(op_rest) = rest.strip_prefix('+') {
                (name, VarOp::AltIfNonEmpty, op_rest)
            } else {
                (name, VarOp::DefaultIfEmpty, rest)
            }
        }
        '-' => (name, VarOp::DefaultIfUnset, rest),
        '=' => (name, VarOp::AssignIfUnset, rest),
        '?' => (name, VarOp::ErrorIfUnset, rest),
        '+' => (name, VarOp::AltIfSet, rest),
        _ => (token, VarOp::Plain, ""),
    }
}

fn valid_expand_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_alphabetic() && first != '_' {
        return false;
    }
    chars.all(|c| c.is_alphanumeric() || c == '_')
}

enum RawSegment {
    Literal(String),
    Expandable(String),
}

fn command_words(expression: &str) -> Vec<Vec<RawSegment>> {
    let mut words = Vec::new();
    let mut word: Vec<RawSegment> = Vec::new();
    let mut in_word = false;
    let mut quote = None;
    let mut chars = expression.chars();

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    push_raw_literal(&mut word, ch);
                }
            }
            Some('"') => match ch {
                '"' => quote = None,
                '\\' => match chars.next() {
                    Some(escaped @ ('"' | '\\' | '$')) => push_raw_literal(&mut word, escaped),
                    Some(other) => {
                        push_raw_expandable(&mut word, '\\');
                        push_raw_expandable(&mut word, other);
                    }
                    None => push_raw_expandable(&mut word, '\\'),
                },
                _ => push_raw_expandable(&mut word, ch),
            },
            Some(_) => unreachable!(),
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    in_word = true;
                }
                '\\' => {
                    if let Some(escaped) = chars.next() {
                        push_raw_literal(&mut word, escaped);
                    }
                    in_word = true;
                }
                c if c.is_whitespace() => {
                    if in_word {
                        words.push(std::mem::take(&mut word));
                        in_word = false;
                    }
                }
                c => {
                    push_raw_expandable(&mut word, c);
                    in_word = true;
                }
            },
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

fn push_raw_literal(word: &mut Vec<RawSegment>, ch: char) {
    match word.last_mut() {
        Some(RawSegment::Literal(s)) => s.push(ch),
        _ => word.push(RawSegment::Literal(ch.to_string())),
    }
}

fn push_raw_expandable(word: &mut Vec<RawSegment>, ch: char) {
    match word.last_mut() {
        Some(RawSegment::Expandable(s)) => s.push(ch),
        _ => word.push(RawSegment::Expandable(ch.to_string())),
    }
}

/// Executes a command substitution (either argv-only or `shell: true`) with
/// allowlist verification, bounded stdout reading, and timeout enforcement.
pub fn execute_command_substitution(
    argv: &[String],
    raw_expression: &str,
    options: &CommandSubstitutionOptions,
    extra_env: &BTreeMap<String, String>,
) -> Result<String, StdEnvError> {
    execute_command_substitution_impl(argv, raw_expression, options, None, extra_env)
}

/// Executes a command substitution in an environment reset to `base_env` plus
/// `extra_env`, preventing inheritance of the host process environment.
pub fn execute_command_substitution_isolated(
    argv: &[String],
    raw_expression: &str,
    options: &CommandSubstitutionOptions,
    base_env: &BTreeMap<String, String>,
    extra_env: &BTreeMap<String, String>,
) -> Result<String, StdEnvError> {
    execute_command_substitution_impl(argv, raw_expression, options, Some(base_env), extra_env)
}

fn execute_command_substitution_impl(
    argv: &[String],
    raw_expression: &str,
    options: &CommandSubstitutionOptions,
    base_env: Option<&BTreeMap<String, String>>,
    extra_env: &BTreeMap<String, String>,
) -> Result<String, StdEnvError> {
    options.validate()?;
    if !options.enabled {
        return Err(StdEnvError::InvalidOption {
            message: "command substitution is not enabled".to_owned(),
        });
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = (argv, raw_expression, base_env, extra_env);
        Err(StdEnvError::UnsupportedPlatform {
            message: "command substitution is not supported on wasm32".to_owned(),
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(allowed) = &options.allowed
            && !is_command_allowed(argv, allowed)
        {
            return Err(StdEnvError::UnpermittedCommand {
                command: argv.join(" "),
            });
        }

        let mut command = if options.shell {
            #[cfg(windows)]
            {
                let mut cmd = Command::new("cmd.exe");
                cmd.args(["/d", "/s", "/c", raw_expression]);
                cmd
            }
            #[cfg(not(windows))]
            {
                let mut cmd = Command::new("sh");
                cmd.args(["-c", raw_expression]);
                cmd
            }
        } else {
            let Some((program, rest)) = argv.split_first() else {
                return Err(StdEnvError::Syntax {
                    message: "invalid command substitution: empty command".to_owned(),
                });
            };
            let _ = raw_expression;
            let mut cmd = Command::new(program);
            cmd.args(rest);
            cmd
        };

        if let Some(base) = base_env {
            command.env_clear();
            for (k, v) in base {
                command.env(k, v);
            }
        }
        for (k, v) in extra_env {
            command.env(k, v);
        }

        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = command.spawn().map_err(|err| StdEnvError::CommandSpawn {
            reason: format!("{:?}", err.kind()),
        })?;

        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(StdEnvError::CommandSpawn {
                reason: "missing stdout pipe".to_owned(),
            });
        };

        let max_size = options.max_size;
        let oversized = Arc::new(AtomicBool::new(false));
        let oversized_flag = Arc::clone(&oversized);
        let reader_state = Arc::new((Mutex::new(None), Condvar::new()));
        let reader_state_clone = Arc::clone(&reader_state);

        let _reader_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0_u8; 8192];
            let res: Result<Vec<u8>, std::io::Error> = loop {
                match stdout.read(&mut chunk) {
                    Ok(0) => break Ok(buf),
                    Ok(n) => {
                        if buf.len().saturating_add(n) > max_size {
                            oversized_flag.store(true, Ordering::Release);
                            break Ok(Vec::new());
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(err) => break Err(err),
                }
            };
            let (lock, cvar) = &*reader_state_clone;
            let mut guard = lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = Some(res);
            cvar.notify_all();
        });

        let timeout = Duration::from_millis(options.timeout_ms.min(MAX_COMMAND_TIMEOUT_MS));
        let deadline =
            Instant::now()
                .checked_add(timeout)
                .ok_or_else(|| StdEnvError::InvalidOption {
                    message: "command substitution timeout exceeds platform clock range".to_owned(),
                })?;
        let status = loop {
            if oversized.load(Ordering::Acquire) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(StdEnvError::CommandOutputTooLarge { max_size });
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(StdEnvError::CommandTimeout);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(StdEnvError::CommandSpawn {
                        reason: format!("{:?}", err.kind()),
                    });
                }
            }
        };

        let (lock, cvar) = &*reader_state;
        let mut guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while guard.is_none() {
            let now = Instant::now();
            if now >= deadline {
                return Err(StdEnvError::CommandTimeout);
            }
            let (next_guard, wait_res) = cvar
                .wait_timeout(guard, deadline.saturating_duration_since(now))
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard = next_guard;
            if wait_res.timed_out() && guard.is_none() {
                return Err(StdEnvError::CommandTimeout);
            }
        }

        if oversized.load(Ordering::Acquire) {
            return Err(StdEnvError::CommandOutputTooLarge { max_size });
        }

        let bytes = match guard.take() {
            Some(Ok(bytes)) => bytes,
            Some(Err(err)) => {
                return Err(StdEnvError::CommandSpawn {
                    reason: format!("{:?}", err.kind()),
                });
            }
            None => Vec::new(),
        };

        if !status.success() {
            return Err(StdEnvError::CommandExit {
                code: status.code(),
            });
        }

        Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
    }
}

/// Lookup callback type used by [`ExpandOptions`].
pub type EnvLookupFn<'a> = Box<dyn FnMut(&str) -> Option<String> + 'a>;

/// Assignment callback type used by [`ExpandOptions`].
pub type EnvAssignFn<'a> = Box<dyn FnMut(&str, &str) -> Result<(), String> + 'a>;

/// Synchronous expansion options for pure-Rust callers (`vaeljs-std` tests).
pub struct ExpandOptions<'a> {
    /// Lookup callback for `$VAR` / `${VAR}` / `%VAR%`.
    pub get: EnvLookupFn<'a>,
    /// Assignment callback for `${VAR:=default}` / `${VAR=default}`.
    pub set: EnvAssignFn<'a>,
    /// Enable `%VAR%` Windows syntax (default `false`).
    pub windows_variables: bool,
    /// Enable `${VAR:=default}` / `${VAR=default}` store writes (default `true`).
    pub unix_assignment: bool,
    /// Command substitution options.
    pub commands: CommandSubstitutionOptions,
}

impl fmt::Debug for ExpandOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExpandOptions")
            .field("windows_variables", &self.windows_variables)
            .field("unix_assignment", &self.unix_assignment)
            .field("commands", &self.commands)
            .finish_non_exhaustive()
    }
}

impl<'a> ExpandOptions<'a> {
    /// Creates options backed by a custom lookup and no-op setter.
    #[must_use]
    pub fn with_get(get: impl FnMut(&str) -> Option<String> + 'a) -> Self {
        Self {
            get: Box::new(get),
            set: Box::new(|_, _| Ok(())),
            windows_variables: false,
            unix_assignment: true,
            commands: CommandSubstitutionOptions::default(),
        }
    }

    /// Creates options backed by the host process environment for lookup only.
    ///
    /// Assignment operators (`${VAR:=default}` / `${VAR=default}`) are disabled
    /// (`unix_assignment` is `false`) and the setter rejects writes, so these
    /// options never mutate the host process environment.
    ///
    /// Use [`ExpandOptions::with_get`] with a custom setter when assignment
    /// operators must update an in-memory store.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn process() -> Self {
        Self {
            get: Box::new(process::get),
            set: Box::new(|_, _| Err("host process environment is read-only".to_owned())),
            windows_variables: false,
            unix_assignment: false,
            commands: CommandSubstitutionOptions::default(),
        }
    }
}

/// Expands `template` synchronously using `options`.
pub fn expand(template: &str, options: &mut ExpandOptions<'_>) -> Result<String, StdEnvError> {
    options.commands.validate()?;
    let nodes = parse_template(
        template,
        options.windows_variables,
        options.commands.enabled,
    )?;
    let mut extra_env = BTreeMap::new();
    eval_nodes(&nodes, options, &mut extra_env, 0)
}

fn eval_nodes(
    nodes: &[TemplateNode],
    options: &mut ExpandOptions<'_>,
    extra_env: &mut BTreeMap<String, String>,
    depth: usize,
) -> Result<String, StdEnvError> {
    if depth > MAX_TEMPLATE_DEPTH {
        return Err(StdEnvError::Syntax {
            message: format!(
                "template expansion nesting exceeds maximum depth of {MAX_TEMPLATE_DEPTH}"
            ),
        });
    }
    let mut out = String::new();
    for node in nodes {
        match node {
            TemplateNode::Literal(s) => out.push_str(s),
            TemplateNode::WinVar(name) => {
                if let Some(val) = (options.get)(name) {
                    out.push_str(&val);
                }
            }
            TemplateNode::Var { name, op, operand } => {
                let val = (options.get)(name);
                match op {
                    VarOp::Plain => {
                        if let Some(v) = val {
                            out.push_str(&v);
                        }
                    }
                    VarOp::DefaultIfEmpty => match val {
                        Some(v) if !v.is_empty() => out.push_str(&v),
                        _ => out.push_str(&eval_nodes(operand, options, extra_env, depth + 1)?),
                    },
                    VarOp::DefaultIfUnset => match val {
                        Some(v) => out.push_str(&v),
                        None => out.push_str(&eval_nodes(operand, options, extra_env, depth + 1)?),
                    },
                    VarOp::AssignIfEmpty => match val {
                        Some(v) if !v.is_empty() => out.push_str(&v),
                        _ => {
                            let resolved = eval_nodes(operand, options, extra_env, depth + 1)?;
                            if options.unix_assignment {
                                (options.set)(name, &resolved).map_err(|message| {
                                    StdEnvError::SetFailed {
                                        key: name.clone(),
                                        message,
                                    }
                                })?;
                                extra_env.insert(name.clone(), resolved.clone());
                            }
                            out.push_str(&resolved);
                        }
                    },
                    VarOp::AssignIfUnset => match val {
                        Some(v) => out.push_str(&v),
                        None => {
                            let resolved = eval_nodes(operand, options, extra_env, depth + 1)?;
                            if options.unix_assignment {
                                (options.set)(name, &resolved).map_err(|message| {
                                    StdEnvError::SetFailed {
                                        key: name.clone(),
                                        message,
                                    }
                                })?;
                                extra_env.insert(name.clone(), resolved.clone());
                            }
                            out.push_str(&resolved);
                        }
                    },
                    VarOp::ErrorIfEmpty => match val {
                        Some(v) if !v.is_empty() => out.push_str(&v),
                        _ => {
                            let msg = eval_nodes(operand, options, extra_env, depth + 1)?;
                            let message = if msg.is_empty() {
                                format!("{name}: parameter null or not set")
                            } else {
                                msg
                            };
                            return Err(StdEnvError::Required { message });
                        }
                    },
                    VarOp::ErrorIfUnset => match val {
                        Some(v) => out.push_str(&v),
                        None => {
                            let msg = eval_nodes(operand, options, extra_env, depth + 1)?;
                            let message = if msg.is_empty() {
                                format!("{name}: parameter not set")
                            } else {
                                msg
                            };
                            return Err(StdEnvError::Required { message });
                        }
                    },
                    VarOp::AltIfNonEmpty => match val {
                        Some(v) if !v.is_empty() => {
                            out.push_str(&eval_nodes(operand, options, extra_env, depth + 1)?);
                        }
                        _ => {}
                    },
                    VarOp::AltIfSet => {
                        if val.is_some() {
                            out.push_str(&eval_nodes(operand, options, extra_env, depth + 1)?);
                        }
                    }
                }
            }
            TemplateNode::Command { raw, words } => {
                let argv = if options.commands.shell {
                    Vec::new()
                } else {
                    let mut argv = Vec::with_capacity(words.len());
                    for word in words {
                        let mut text = String::new();
                        for seg in word {
                            match seg {
                                CommandSegment::Literal(s) => text.push_str(s),
                                CommandSegment::Expandable(inner) => {
                                    text.push_str(&eval_nodes(
                                        inner,
                                        options,
                                        extra_env,
                                        depth + 1,
                                    )?);
                                }
                            }
                        }
                        argv.push(text);
                    }
                    argv
                };
                let result =
                    execute_command_substitution(&argv, raw, &options.commands, extra_env)?;
                out.push_str(&result);
            }
        }
    }
    Ok(out)
}
