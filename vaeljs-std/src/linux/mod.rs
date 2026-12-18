//! Linux-specific system integrations (`vael:linux/*`):
//!
//! * [`libsecret`] — freedesktop.org Secret Service via lazy runtime `dlopen`
//!   (`libsecret-1.so.0` + `libglib-2.0.so.0` + `libgio-2.0.so.0` +
//!   `libgobject-2.0.so.0`), zero compile-time C linkage.
//! * [`keyring`] — Linux kernel `keyctl` session/user/process keyring syscalls.
//! * [`systemd`] — pure-Rust `sd_notify` over `$NOTIFY_SOCKET` and fail-closed
//!   argv-only `systemctl` unit management.
//! * [`mounts`] — pure-Rust bounded `/proc/self/mountinfo` parser and lookup.
//!
//! On non-Linux targets every submodule compiles cleanly with `is_available()`
//! returning `false` and OS-bound operations returning
//! [`LinuxError::UnsupportedPlatform`] (`"VAEL_UNSUPPORTED_PLATFORM"`).

use std::io;

use thiserror::Error;

pub mod keyring;
pub mod libsecret;
// Not `#[forbid(unsafe_code)]`: `find_mount` needs `statx` for the
// mount-id lookup. The pure parser keeps its bounds regardless.
pub mod mounts;
// Not `#[forbid(unsafe_code)]`: the private `linux_impl` in
// `systemd.rs` needs `killpg`/`poll`/`fcntl`. The pure submodules
// (`sd_notify`, `units`) keep their own `#[forbid(unsafe_code)]`.
pub mod systemd;

/// Machine-readable error codes for [`LinuxError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LinuxErrorCode {
    /// Operation is not supported on this operating system.
    UnsupportedPlatform,
    /// Required Linux runtime library, daemon, or subsystem is unavailable.
    Unavailable,
    /// Caller supplied an invalid identifier, path, or secret argument.
    InvalidInput,
    /// Requested unit, key, secret, or mount entry was not found.
    NotFound,
    /// Operating system or security policy denied permission.
    PermissionDenied,
    /// Input, buffer, or collection size exceeded safety bounds.
    LimitExceeded,
    /// Subprocess (`systemctl`) exited non-zero or terminated unexpectedly.
    CommandFailed,
    /// Subprocess or IPC operation timed out.
    Timeout,
    /// Malformed kernel/daemon text or UTF-8 format.
    InvalidFormat,
    /// Underlying Linux system / I/O error.
    System,
}

impl LinuxErrorCode {
    /// Returns the stable `VAEL_*` error code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => "VAEL_UNSUPPORTED_PLATFORM",
            Self::Unavailable => "VAEL_LINUX_UNAVAILABLE",
            Self::InvalidInput => "VAEL_LINUX_INVALID_INPUT",
            Self::NotFound => "VAEL_LINUX_NOT_FOUND",
            Self::PermissionDenied => "VAEL_LINUX_PERMISSION_DENIED",
            Self::LimitExceeded => "VAEL_LINUX_LIMIT_EXCEEDED",
            Self::CommandFailed => "VAEL_LINUX_COMMAND_FAILED",
            Self::Timeout => "VAEL_LINUX_TIMEOUT",
            Self::InvalidFormat => "VAEL_LINUX_INVALID_FORMAT",
            Self::System => "VAEL_LINUX_SYSTEM",
        }
    }
}

/// Errors produced by `vaeljs_std::linux`.
///
/// Error messages never echo caller secrets or sensitive input strings.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum LinuxError {
    /// Operation is unsupported on this platform.
    #[error("linux operation is not supported on this platform")]
    UnsupportedPlatform,
    /// Runtime dependency, D-Bus session, or systemd daemon is unavailable.
    #[error("linux subsystem unavailable: {0}")]
    Unavailable(&'static str),
    /// Invalid identifier, argument, or option.
    #[error("invalid linux argument: {0}")]
    InvalidInput(&'static str),
    /// Target unit, key, secret, or mount point was not found.
    #[error("linux entity not found")]
    NotFound,
    /// Operating system denied permission.
    #[error("linux permission denied: {0}")]
    PermissionDenied(&'static str),
    /// Output, payload, or record count exceeded safety bounds.
    #[error("linux safety limit exceeded: {0}")]
    LimitExceeded(&'static str),
    /// External Linux management command failed.
    #[error("linux command `{context}` failed (exit code: {exit_code:?})")]
    CommandFailed {
        /// Static operation context.
        context: &'static str,
        /// Process exit code when available.
        exit_code: Option<i32>,
    },
    /// Operation timed out.
    #[error("linux operation timed out: {0}")]
    Timeout(&'static str),
    /// Malformed output or non-UTF-8 secret string.
    #[error("invalid linux data format: {0}")]
    InvalidFormat(&'static str),
    /// Underlying OS I/O error.
    #[error("linux system error: {0}")]
    System(#[from] io::Error),
}

impl LinuxError {
    /// Returns the stable [`LinuxErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> LinuxErrorCode {
        match self {
            Self::UnsupportedPlatform => LinuxErrorCode::UnsupportedPlatform,
            Self::Unavailable(_) => LinuxErrorCode::Unavailable,
            Self::InvalidInput(_) => LinuxErrorCode::InvalidInput,
            Self::NotFound => LinuxErrorCode::NotFound,
            Self::PermissionDenied(_) => LinuxErrorCode::PermissionDenied,
            Self::LimitExceeded(_) => LinuxErrorCode::LimitExceeded,
            Self::CommandFailed { .. } => LinuxErrorCode::CommandFailed,
            Self::Timeout(_) => LinuxErrorCode::Timeout,
            Self::InvalidFormat(_) => LinuxErrorCode::InvalidFormat,
            Self::System(_) => LinuxErrorCode::System,
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn map_io_error(err: io::Error) -> LinuxError {
    match err.kind() {
        io::ErrorKind::NotFound => LinuxError::NotFound,
        io::ErrorKind::PermissionDenied => LinuxError::PermissionDenied("operation denied by OS"),
        _ => LinuxError::System(err),
    }
}
