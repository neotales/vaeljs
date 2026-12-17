//! POSIX / Unix user/group/umask, signal table/signaling, and resource limits
//! (`vael:unix/*`).
//!
//! Available on Unix targets (`linux`, `macos`, `freebsd`, etc.). On
//! non-Unix targets every submodule compiles cleanly with `is_available()`
//! returning `false` and OS-bound operations returning
//! [`UnixError::UnsupportedPlatform`] (`"VAEL_UNSUPPORTED_PLATFORM"`).

use std::io;

use thiserror::Error;

pub mod rlimit;
pub mod signals;
pub mod user;

/// Machine-readable error codes for [`UnixError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UnixErrorCode {
    /// Operation is not supported on this platform.
    UnsupportedPlatform,
    /// Caller supplied an invalid argument.
    InvalidInput,
    /// Requested user, group, or process was not found.
    NotFound,
    /// Operating system denied permission.
    PermissionDenied,
    /// Kernel or libc buffer/count exceeded safety bounds.
    LimitExceeded,
    /// Underlying POSIX / libc failure.
    System,
    /// An async OS operation was invoked without a Tokio runtime driver.
    NoRuntime,
}

impl UnixErrorCode {
    /// Returns the stable `VAEL_*` error code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => "VAEL_UNSUPPORTED_PLATFORM",
            Self::InvalidInput => "VAEL_UNIX_INVALID_INPUT",
            Self::NotFound => "VAEL_UNIX_NOT_FOUND",
            Self::PermissionDenied => "VAEL_UNIX_PERMISSION_DENIED",
            Self::LimitExceeded => "VAEL_UNIX_LIMIT_EXCEEDED",
            Self::System => "VAEL_UNIX_SYSTEM",
            Self::NoRuntime => "VAEL_UNIX_NO_RUNTIME",
        }
    }
}

/// Errors produced by `vaeljs_std::unix`.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum UnixError {
    /// Operation is unsupported on the current operating system.
    #[error("unix operation is not supported on this platform")]
    UnsupportedPlatform,
    /// Caller provided an invalid argument or out-of-range value.
    #[error("invalid unix argument: {0}")]
    InvalidInput(&'static str),
    /// Target user, group, or process was not found.
    #[error("unix entity not found")]
    NotFound,
    /// Operating system denied permission for the requested operation.
    #[error("permission denied: {0}")]
    PermissionDenied(#[source] io::Error),
    /// Buffer or entry count exceeded safety bounds.
    #[error("unix query exceeded safety bounds")]
    LimitExceeded,
    /// Underlying operating system error.
    #[error("unix system error: {0}")]
    System(#[from] io::Error),
    /// Async NSS / OS work was requested without a Tokio runtime driver.
    #[error("async OS operation requires a Tokio runtime")]
    NoRuntime,
}

impl UnixError {
    /// Returns the stable [`UnixErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> UnixErrorCode {
        match self {
            Self::UnsupportedPlatform => UnixErrorCode::UnsupportedPlatform,
            Self::InvalidInput(_) => UnixErrorCode::InvalidInput,
            Self::NotFound => UnixErrorCode::NotFound,
            Self::PermissionDenied(_) => UnixErrorCode::PermissionDenied,
            Self::LimitExceeded => UnixErrorCode::LimitExceeded,
            Self::System(_) => UnixErrorCode::System,
            Self::NoRuntime => UnixErrorCode::NoRuntime,
        }
    }
}

#[cfg(unix)]
pub(crate) fn map_io_error(err: io::Error) -> UnixError {
    match err.kind() {
        io::ErrorKind::NotFound => UnixError::NotFound,
        io::ErrorKind::PermissionDenied => UnixError::PermissionDenied(err),
        _ => UnixError::System(err),
    }
}
