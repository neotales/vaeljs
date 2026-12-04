//! Typed error codes and error values for `vael:fs/acl`.
//!
//! Like [`crate::fs::FsError`], [`AclError`] never echoes caller-supplied paths or
//! attribute names in its formatted error strings.

use std::fmt;
use std::io;

use thiserror::Error;

/// Stable machine-readable error codes for [`AclError`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum AclErrorCode {
    /// Target file, directory, path component, or attribute does not exist.
    NotFound,
    /// Operating system denied permission for the ACL or attribute operation.
    PermissionDenied,
    /// Path, mode, principal, attribute name, or option is invalid.
    InvalidArgument,
    /// Operation, ACL scheme, or filesystem feature is unsupported on this target.
    Unsupported,
    /// Operation refused to act on a symbolic link when `follow_symlinks` is `false`.
    SymlinkRefused,
    /// Input or OS response exceeded the configured safety bound.
    LimitExceeded,
    /// Other operating-system I/O failure.
    Io,
}

impl AclErrorCode {
    /// Returns the stable `VAEL_FS_ACL_*` error code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "VAEL_FS_ACL_NOT_FOUND",
            Self::PermissionDenied => "VAEL_FS_ACL_PERMISSION_DENIED",
            Self::InvalidArgument => "VAEL_FS_ACL_INVALID_ARGUMENT",
            Self::Unsupported => "VAEL_FS_ACL_UNSUPPORTED",
            Self::SymlinkRefused => "VAEL_FS_ACL_SYMLINK_REFUSED",
            Self::LimitExceeded => "VAEL_FS_ACL_LIMIT_EXCEEDED",
            Self::Io => "VAEL_FS_ACL_IO",
        }
    }
}

impl fmt::Display for AclErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed error returned by every fallible operation in [`crate::fs::acl`].
///
/// Each variant maps deterministically to an [`AclErrorCode`] via
/// [`AclError::code`] and avoids echoing raw paths in its display output.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum AclError {
    /// Target filesystem entry or extended attribute was not found.
    #[error("ACL target not found: {reason}")]
    NotFound {
        /// Human-readable description without raw paths.
        reason: String,
        /// Underlying OS error when available.
        #[source]
        source: Option<io::Error>,
    },
    /// Operating system denied permission for the requested operation.
    #[error("ACL permission denied: {reason}")]
    PermissionDenied {
        /// Human-readable description without raw paths.
        reason: String,
        /// Underlying OS error when available.
        #[source]
        source: Option<io::Error>,
    },
    /// Supplied path, mode, principal, attribute name, or option was invalid.
    #[error("invalid ACL argument: {reason}")]
    InvalidArgument {
        /// Human-readable validation failure reason.
        reason: String,
    },
    /// Requested operation, ACL scheme, or filesystem capability is unsupported.
    #[error("unsupported ACL operation: {reason}")]
    Unsupported {
        /// Human-readable reason explaining the unsupported capability.
        reason: String,
    },
    /// Operation refused to act on a symbolic link when `follow_symlinks` is `false`.
    #[error("symbolic link refused: {reason}")]
    SymlinkRefused {
        /// Human-readable reason.
        reason: String,
    },
    /// Buffer, attribute size, or entry count exceeded the enforced safety bound.
    #[error("ACL limit exceeded: {reason}")]
    LimitExceeded {
        /// Human-readable bound description.
        reason: String,
    },
    /// Other operating-system I/O failure.
    #[error("ACL I/O error: {reason}")]
    Io {
        /// Human-readable failure description.
        reason: String,
        /// Underlying OS error when available.
        #[source]
        source: Option<io::Error>,
    },
}

impl AclError {
    /// Returns the stable [`AclErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> AclErrorCode {
        match self {
            Self::NotFound { .. } => AclErrorCode::NotFound,
            Self::PermissionDenied { .. } => AclErrorCode::PermissionDenied,
            Self::InvalidArgument { .. } => AclErrorCode::InvalidArgument,
            Self::Unsupported { .. } => AclErrorCode::Unsupported,
            Self::SymlinkRefused { .. } => AclErrorCode::SymlinkRefused,
            Self::LimitExceeded { .. } => AclErrorCode::LimitExceeded,
            Self::Io { .. } => AclErrorCode::Io,
        }
    }

    /// Creates an [`AclError::Unsupported`] error.
    #[must_use]
    pub fn unsupported(reason: impl Into<String>) -> Self {
        Self::Unsupported {
            reason: reason.into(),
        }
    }

    /// Creates an [`AclError::InvalidArgument`] error.
    #[must_use]
    pub fn invalid_argument(reason: impl Into<String>) -> Self {
        Self::InvalidArgument {
            reason: reason.into(),
        }
    }

    /// Creates an [`AclError::SymlinkRefused`] error.
    #[must_use]
    pub fn symlink_refused(reason: impl Into<String>) -> Self {
        Self::SymlinkRefused {
            reason: reason.into(),
        }
    }

    /// Creates an [`AclError::LimitExceeded`] error.
    #[must_use]
    pub fn limit_exceeded(reason: impl Into<String>) -> Self {
        Self::LimitExceeded {
            reason: reason.into(),
        }
    }

    /// Creates an [`AclError::Io`] error.
    #[must_use]
    pub fn io(reason: impl Into<String>, source: Option<io::Error>) -> Self {
        Self::Io {
            reason: reason.into(),
            source,
        }
    }
}

pub(crate) fn map_io_error(err: io::Error) -> AclError {
    #[cfg(unix)]
    if let Some(errno) = err.raw_os_error() {
        if errno == libc::ENOTSUP || errno == libc::EOPNOTSUPP || errno == libc::ENOSYS {
            return AclError::Unsupported {
                reason: err.to_string(),
            };
        }
        if errno == libc::ERANGE || errno == libc::E2BIG {
            return AclError::LimitExceeded {
                reason: err.to_string(),
            };
        }
    }

    match err.kind() {
        io::ErrorKind::NotFound => AclError::NotFound {
            reason: err.to_string(),
            source: Some(err),
        },
        io::ErrorKind::PermissionDenied => AclError::PermissionDenied {
            reason: err.to_string(),
            source: Some(err),
        },
        io::ErrorKind::Unsupported => AclError::Unsupported {
            reason: err.to_string(),
        },
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidFilename => AclError::InvalidArgument {
            reason: err.to_string(),
        },
        _ => AclError::Io {
            reason: err.to_string(),
            source: Some(err),
        },
    }
}
