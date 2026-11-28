//! Typed error codes and error values for `vaeljs-archive-core`.
//!
//! Error messages describe the programmatic and human cause without echoing
//! host filesystem paths, keeping internal directory layouts out of logs and
//! propagated error strings.

use std::fmt;
use std::io;

use thiserror::Error;

/// Stable machine-readable error codes for [`ArchiveError`].
///
/// Bindings expose [`ArchiveErrorCode::as_str`] as the JavaScript error's
/// `code` property so callers can branch programmatically without parsing
/// error messages.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum ArchiveErrorCode {
    /// Archive format name, extension, or magic header is invalid or unsupported.
    InvalidFormat,
    /// Archive payload is malformed, truncated, or fails header/CRC verification.
    InvalidArchive,
    /// Archive entry path or extraction target failed traversal or symlink safety checks.
    UnsafePath,
    /// Archive contains a forbidden or unsupported entry type (symlink, hardlink, FIFO, device).
    UnsupportedEntryType,
    /// Archive contains duplicate entry paths when duplicates are disallowed.
    DuplicateEntry,
    /// Configured entry count, byte size, path length, or depth limit was exceeded.
    LimitExceeded,
    /// Decompression ratio exceeded the configured threshold beyond the 1 MiB floor.
    ZipBombDetected,
    /// Requested entry path was not found in the archive.
    EntryNotFound,
    /// Target file or directory already exists and `overwrite` is `false`.
    AlreadyExists,
    /// Underlying operating-system I/O or entropy failure.
    Io,
}

impl ArchiveErrorCode {
    /// Returns the stable `VAEL_ARCHIVE_*` error code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidFormat => "VAEL_ARCHIVE_INVALID_FORMAT",
            Self::InvalidArchive => "VAEL_ARCHIVE_INVALID_ARCHIVE",
            Self::UnsafePath => "VAEL_ARCHIVE_UNSAFE_PATH",
            Self::UnsupportedEntryType => "VAEL_ARCHIVE_UNSUPPORTED_ENTRY_TYPE",
            Self::DuplicateEntry => "VAEL_ARCHIVE_DUPLICATE_ENTRY",
            Self::LimitExceeded => "VAEL_ARCHIVE_LIMIT_EXCEEDED",
            Self::ZipBombDetected => "VAEL_ARCHIVE_ZIP_BOMB_DETECTED",
            Self::EntryNotFound => "VAEL_ARCHIVE_ENTRY_NOT_FOUND",
            Self::AlreadyExists => "VAEL_ARCHIVE_ALREADY_EXISTS",
            Self::Io => "VAEL_ARCHIVE_IO",
        }
    }
}

impl fmt::Display for ArchiveErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed error returned by every fallible operation in [`crate`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ArchiveError {
    /// Archive format string or magic/path detection could not resolve a supported format.
    #[error("invalid archive format: {reason}")]
    InvalidFormat {
        /// Human-readable reason the format was rejected.
        reason: String,
    },
    /// Archive bytes or structure are corrupt, truncated, or fail checksum/CRC verification.
    #[error("invalid archive: {reason}")]
    InvalidArchive {
        /// Human-readable description of the structural or checksum failure.
        reason: String,
    },
    /// Entry path or destination component violated traversal, prefix, or symlink invariants.
    #[error("unsafe archive path: {reason}")]
    UnsafePath {
        /// Human-readable description of the safety violation.
        reason: String,
    },
    /// Archive entry uses an unsupported or forbidden type (symlink, hardlink, FIFO, device, etc.).
    #[error("unsupported archive entry type: {reason}")]
    UnsupportedEntryType {
        /// Human-readable description of the rejected entry type.
        reason: String,
    },
    /// Archive contains duplicate normalized entry paths when duplicates are disallowed.
    #[error("duplicate archive entry path")]
    DuplicateEntry,
    /// Archive or creation input exceeded a configured [`crate::ArchiveLimits`] bound.
    #[error("archive limit exceeded: {reason}")]
    LimitExceeded {
        /// Human-readable description of the exceeded limit.
        reason: String,
    },
    /// Decompressed byte ratio exceeded [`crate::ArchiveLimits::max_compression_ratio`] after 1 MiB.
    #[error("archive compression bomb detected ({ratio}x exceeds {max_ratio}x limit)")]
    ZipBombDetected {
        /// Observed compression ratio (`decompressed / compressed`).
        ratio: u64,
        /// Configured maximum allowed ratio.
        max_ratio: u32,
    },
    /// Requested entry path does not exist in the archive.
    #[error("archive entry not found")]
    EntryNotFound,
    /// Target path on disk already exists and `overwrite` is `false`.
    #[error("target path already exists")]
    AlreadyExists,
    /// Operating-system I/O or CSPRNG error.
    #[error("archive I/O error: {reason}")]
    Io {
        /// Human-readable error summary without raw host paths.
        reason: String,
        /// Underlying OS error when available.
        #[source]
        source: Option<io::Error>,
    },
}

impl ArchiveError {
    /// Returns the stable [`ArchiveErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> ArchiveErrorCode {
        match self {
            Self::InvalidFormat { .. } => ArchiveErrorCode::InvalidFormat,
            Self::InvalidArchive { .. } => ArchiveErrorCode::InvalidArchive,
            Self::UnsafePath { .. } => ArchiveErrorCode::UnsafePath,
            Self::UnsupportedEntryType { .. } => ArchiveErrorCode::UnsupportedEntryType,
            Self::DuplicateEntry => ArchiveErrorCode::DuplicateEntry,
            Self::LimitExceeded { .. } => ArchiveErrorCode::LimitExceeded,
            Self::ZipBombDetected { .. } => ArchiveErrorCode::ZipBombDetected,
            Self::EntryNotFound => ArchiveErrorCode::EntryNotFound,
            Self::AlreadyExists => ArchiveErrorCode::AlreadyExists,
            Self::Io { .. } => ArchiveErrorCode::Io,
        }
    }
}

pub(crate) fn map_io_error(err: io::Error) -> ArchiveError {
    if err.kind() == io::ErrorKind::AlreadyExists {
        return ArchiveError::AlreadyExists;
    }
    ArchiveError::Io {
        reason: err.to_string(),
        source: Some(err),
    }
}

pub(crate) fn map_getrandom_error(err: getrandom::Error) -> ArchiveError {
    ArchiveError::Io {
        reason: format!("OS CSPRNG failure: {err}"),
        source: None,
    }
}
