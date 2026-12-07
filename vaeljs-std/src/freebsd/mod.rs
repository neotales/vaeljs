//! FreeBSD jail introspection and `rc.d` / `sysrc` service management
//! (`vael:freebsd/*`).
//!
//! On non-FreeBSD targets every submodule compiles cleanly with
//! `is_available()` returning `false` and OS-bound operations returning
//! [`FreeBsdError::UnsupportedPlatform`] (`"VAEL_UNSUPPORTED_PLATFORM"`).

use std::io;

use thiserror::Error;

pub mod jails;
#[forbid(unsafe_code)]
pub mod rc;

/// Machine-readable error codes for [`FreeBsdError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FreeBsdErrorCode {
    /// Operation is not supported on this platform.
    UnsupportedPlatform,
    /// Caller supplied an invalid jail/service/rcvar identifier or argument.
    InvalidInput,
    /// Requested jail, service, or rcvar was not found.
    NotFound,
    /// Operating system denied permission.
    PermissionDenied,
    /// Input, output, or JSON nesting exceeded safety bounds.
    LimitExceeded,
    /// `jls`, `service`, or `sysrc` subprocess failed.
    CommandFailed,
    /// Subprocess timed out.
    Timeout,
    /// Malformed `libxo` JSON or service/rcvar output.
    InvalidFormat,
    /// Underlying FreeBSD syscall or I/O failure.
    System,
}

impl FreeBsdErrorCode {
    /// Returns the stable `VAEL_*` error code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => "VAEL_UNSUPPORTED_PLATFORM",
            Self::InvalidInput => "VAEL_FREEBSD_INVALID_INPUT",
            Self::NotFound => "VAEL_FREEBSD_NOT_FOUND",
            Self::PermissionDenied => "VAEL_FREEBSD_PERMISSION_DENIED",
            Self::LimitExceeded => "VAEL_FREEBSD_LIMIT_EXCEEDED",
            Self::CommandFailed => "VAEL_FREEBSD_COMMAND_FAILED",
            Self::Timeout => "VAEL_FREEBSD_TIMEOUT",
            Self::InvalidFormat => "VAEL_FREEBSD_INVALID_FORMAT",
            Self::System => "VAEL_FREEBSD_SYSTEM",
        }
    }
}

/// Errors produced by `vaeljs_std::freebsd`.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum FreeBsdError {
    /// Operation is unsupported on this platform.
    #[error("freebsd operation is not supported on this platform")]
    UnsupportedPlatform,
    /// Invalid identifier or argument.
    #[error("invalid freebsd argument: {0}")]
    InvalidInput(&'static str),
    /// Jail, service, or rcvar not found.
    #[error("freebsd entity not found")]
    NotFound,
    /// Operating system denied permission.
    #[error("freebsd permission denied: {0}")]
    PermissionDenied(&'static str),
    /// Output or parser depth exceeded safety bounds.
    #[error("freebsd safety limit exceeded: {0}")]
    LimitExceeded(&'static str),
    /// FreeBSD management command failed.
    #[error("freebsd command `{context}` failed (exit code: {exit_code:?})")]
    CommandFailed {
        /// Static operation context.
        context: &'static str,
        /// Process exit code when available.
        exit_code: Option<i32>,
    },
    /// Command timed out.
    #[error("freebsd operation timed out: {0}")]
    Timeout(&'static str),
    /// Malformed JSON or command output.
    #[error("invalid freebsd format: {0}")]
    InvalidFormat(&'static str),
    /// Underlying OS I/O error.
    #[error("freebsd system error: {0}")]
    System(#[from] io::Error),
}

impl FreeBsdError {
    /// Returns the stable [`FreeBsdErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> FreeBsdErrorCode {
        match self {
            Self::UnsupportedPlatform => FreeBsdErrorCode::UnsupportedPlatform,
            Self::InvalidInput(_) => FreeBsdErrorCode::InvalidInput,
            Self::NotFound => FreeBsdErrorCode::NotFound,
            Self::PermissionDenied(_) => FreeBsdErrorCode::PermissionDenied,
            Self::LimitExceeded(_) => FreeBsdErrorCode::LimitExceeded,
            Self::CommandFailed { .. } => FreeBsdErrorCode::CommandFailed,
            Self::Timeout(_) => FreeBsdErrorCode::Timeout,
            Self::InvalidFormat(_) => FreeBsdErrorCode::InvalidFormat,
            Self::System(_) => FreeBsdErrorCode::System,
        }
    }
}
