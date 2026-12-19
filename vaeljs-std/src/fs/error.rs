//! Typed filesystem error codes and error values for `vael:fs`.
//!
//! Error messages describe the programmatic and human cause without echoing
//! caller-supplied filesystem paths, keeping internal directory layouts out of
//! logs and propagated error strings.

use std::fmt;
use std::io;

use thiserror::Error;

/// Stable machine-readable error codes for [`FsError`].
///
/// Bindings expose [`FsErrorCode::as_str`] as the JavaScript error's `code`
/// property. Callers match on the variant or code string rather than parsing
/// human-readable error messages.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum FsErrorCode {
    /// Cancellation observed.
    Aborted,
    /// Closed, foreign, busy, or inappropriate-access resource.
    BadResource,
    /// Capability unavailable on this platform or filesystem.
    Unsupported,
    /// Target file, directory, or path component does not exist.
    NotFound,
    /// Target entry already exists when exclusive creation was requested.
    AlreadyExists,
    /// Operating system denied permission for the operation.
    PermissionDenied,
    /// The runtime permission policy denied the operation before any I/O.
    PolicyDenied,
    /// Target is a directory where a non-directory was required.
    IsADirectory,
    /// A path component is not a directory where a directory was required.
    NotADirectory,
    /// Directory is not empty and recursive removal was not enabled.
    DirectoryNotEmpty,
    /// Supplied path is empty, contains a NUL byte, or is otherwise invalid.
    InvalidPath,
    /// Supplied options or arguments are invalid or contradictory.
    InvalidArgument,
    /// File contents or a directory entry name are not valid UTF-8.
    InvalidUtf8,
    /// File size exceeds the configured `max_bytes` read limit.
    TooLarge,
    /// Cross-device move (`EXDEV`).
    CrossDevice,
    /// No storage space left (`ENOSPC`).
    StorageFull,
    /// Symbolic-link loop (`ELOOP`).
    FilesystemLoop,
    /// File name too long (`ENAMETOOLONG`).
    NameTooLong,
    /// Resource busy or locked (`EBUSY`).
    ResourceBusy,
    /// Read-only filesystem (`EROFS`).
    ReadOnlyFilesystem,
    /// Too many open files (`EMFILE` / `ENFILE`).
    TooManyOpenFiles,
    /// File too large (`EFBIG`).
    FileTooLarge,
    /// Disk quota exceeded (`EDQUOT`).
    QuotaExceeded,
    /// Other operating-system I/O or CSPRNG failure.
    Io,
}

impl FsErrorCode {
    /// Returns the stable `VAEL_FS_*` error code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Aborted => "VAEL_FS_ABORTED",
            Self::BadResource => "VAEL_FS_BAD_RESOURCE",
            Self::Unsupported => "VAEL_FS_UNSUPPORTED",
            Self::NotFound => "VAEL_FS_NOT_FOUND",
            Self::AlreadyExists => "VAEL_FS_ALREADY_EXISTS",
            Self::PermissionDenied => "VAEL_FS_PERMISSION_DENIED",
            Self::PolicyDenied => "VAEL_PERMISSION_DENIED",
            Self::IsADirectory => "VAEL_FS_IS_A_DIRECTORY",
            Self::NotADirectory => "VAEL_FS_NOT_A_DIRECTORY",
            Self::DirectoryNotEmpty => "VAEL_FS_DIRECTORY_NOT_EMPTY",
            Self::InvalidPath => "VAEL_FS_INVALID_PATH",
            Self::InvalidArgument => "VAEL_FS_INVALID_ARGUMENT",
            Self::InvalidUtf8 => "VAEL_FS_INVALID_UTF8",
            Self::TooLarge => "VAEL_FS_TOO_LARGE",
            Self::CrossDevice => "VAEL_FS_CROSS_DEVICE",
            Self::StorageFull => "VAEL_FS_STORAGE_FULL",
            Self::FilesystemLoop => "VAEL_FS_FILESYSTEM_LOOP",
            Self::NameTooLong => "VAEL_FS_NAME_TOO_LONG",
            Self::ResourceBusy => "VAEL_FS_RESOURCE_BUSY",
            Self::ReadOnlyFilesystem => "VAEL_FS_READ_ONLY_FILESYSTEM",
            Self::TooManyOpenFiles => "VAEL_FS_TOO_MANY_OPEN_FILES",
            Self::FileTooLarge => "VAEL_FS_FILE_TOO_LARGE",
            Self::QuotaExceeded => "VAEL_FS_QUOTA_EXCEEDED",
            Self::Io => "VAEL_FS_IO",
        }
    }
}

impl fmt::Display for FsErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Typed error returned by every fallible operation in [`crate`].
///
/// Each variant maps deterministically to a stable [`FsErrorCode`] via
/// [`FsError::code`], preserves any underlying [`std::io::Error`] via
/// [`std::error::Error::source`], and avoids echoing raw paths in its display
/// string.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum FsError {
    /// Cancellation observed; partial ordinary writes may remain.
    #[error("filesystem operation aborted")]
    Aborted,
    /// Invalid resource state or access.
    #[error("filesystem resource is unavailable")]
    BadResource,
    /// Capability unavailable.
    #[error("filesystem capability unsupported: {reason}")]
    Unsupported {
        /// Static, path-redacted explanation.
        reason: &'static str,
    },
    /// Distinguished high-level directory move refusal.
    #[error("cannot move a directory into itself or its descendant")]
    SubdirectoryMove,
    /// Target file, directory, or parent path was not found.
    #[error("filesystem entry not found")]
    NotFound {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// Target path already exists and overwriting was not permitted.
    #[error("filesystem entry already exists")]
    AlreadyExists {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// Operating system denied permission for the requested operation.
    #[error("permission denied")]
    PermissionDenied {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// The runtime permission policy denied the operation before any I/O.
    #[error("Permission denied: {verb}")]
    PolicyDenied {
        /// Canonical denied verb, for example `fs:write`.
        verb: &'static str,
    },
    /// Target is a directory where a file or non-directory was expected.
    #[error("target path is a directory")]
    IsADirectory {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// A path component is not a directory where a directory was expected.
    #[error("path component is not a directory")]
    NotADirectory {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// Directory is not empty and `recursive` was `false`.
    #[error("directory is not empty")]
    DirectoryNotEmpty {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// Input path failed validation or was rejected by the OS as invalid.
    #[error("invalid filesystem path: {reason}")]
    InvalidPath {
        /// Human-readable reason the path was rejected.
        reason: &'static str,
        /// Underlying OS error when reported by the operating system.
        #[source]
        source: Option<io::Error>,
    },
    /// Options or arguments passed to an operation are invalid or contradictory.
    #[error("invalid argument: {reason}")]
    InvalidArgument {
        /// Human-readable reason the argument combination was rejected.
        reason: &'static str,
    },
    /// File bytes or a directory entry name could not be decoded as valid UTF-8.
    #[error("invalid UTF-8: {reason}")]
    InvalidUtf8 {
        /// Human-readable description of the UTF-8 validation failure.
        reason: &'static str,
    },
    /// File size exceeds the configured `max_bytes` limit.
    #[error("file exceeds maximum size limit of {limit} bytes")]
    TooLarge {
        /// Configured byte limit.
        limit: u64,
        /// Observed size from file metadata when available before streaming.
        actual: Option<u64>,
    },
    /// Cross-device operation (rename across filesystems).
    #[error("cross-device link not permitted")]
    CrossDevice {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// No space left on the device.
    #[error("no space left on device")]
    StorageFull {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// Too many levels of symbolic links.
    #[error("too many levels of symbolic links")]
    FilesystemLoop {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// File name too long.
    #[error("file name too long")]
    NameTooLong {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// Device or resource busy.
    #[error("device or resource busy")]
    ResourceBusy {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// Read-only filesystem.
    #[error("read-only file system")]
    ReadOnlyFilesystem {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// Too many open files in the descriptor table or the process.
    #[error("too many open files")]
    TooManyOpenFiles {
        /// Underlying OS error when reported by the operating system.
        #[source]
        source: Option<io::Error>,
    },
    /// File too large for the filesystem or process limit.
    #[error("file too large")]
    FileTooLarge {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// Disk quota exceeded.
    #[error("disk quota exceeded")]
    QuotaExceeded {
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },
    /// Any other operating-system I/O or entropy failure.
    #[error("filesystem I/O error: {reason}")]
    Io {
        /// Human-readable failure description.
        reason: String,
        /// Underlying OS error when available.
        #[source]
        source: Option<io::Error>,
    },
}

impl FsError {
    /// Returns the stable [`FsErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> FsErrorCode {
        match self {
            Self::Aborted => FsErrorCode::Aborted,
            Self::BadResource => FsErrorCode::BadResource,
            Self::Unsupported { .. } => FsErrorCode::Unsupported,
            Self::SubdirectoryMove => FsErrorCode::InvalidArgument,
            Self::NotFound { .. } => FsErrorCode::NotFound,
            Self::AlreadyExists { .. } => FsErrorCode::AlreadyExists,
            Self::PermissionDenied { .. } => FsErrorCode::PermissionDenied,
            Self::PolicyDenied { .. } => FsErrorCode::PolicyDenied,
            Self::IsADirectory { .. } => FsErrorCode::IsADirectory,
            Self::NotADirectory { .. } => FsErrorCode::NotADirectory,
            Self::DirectoryNotEmpty { .. } => FsErrorCode::DirectoryNotEmpty,
            Self::InvalidPath { .. } => FsErrorCode::InvalidPath,
            Self::InvalidArgument { .. } => FsErrorCode::InvalidArgument,
            Self::InvalidUtf8 { .. } => FsErrorCode::InvalidUtf8,
            Self::TooLarge { .. } => FsErrorCode::TooLarge,
            Self::CrossDevice { .. } => FsErrorCode::CrossDevice,
            Self::StorageFull { .. } => FsErrorCode::StorageFull,
            Self::FilesystemLoop { .. } => FsErrorCode::FilesystemLoop,
            Self::NameTooLong { .. } => FsErrorCode::NameTooLong,
            Self::ResourceBusy { .. } => FsErrorCode::ResourceBusy,
            Self::ReadOnlyFilesystem { .. } => FsErrorCode::ReadOnlyFilesystem,
            Self::TooManyOpenFiles { .. } => FsErrorCode::TooManyOpenFiles,
            Self::FileTooLarge { .. } => FsErrorCode::FileTooLarge,
            Self::QuotaExceeded { .. } => FsErrorCode::QuotaExceeded,
            Self::Io { .. } => FsErrorCode::Io,
        }
    }

    /// Whether the preserved OS cause is EXDEV; never parse public messages.
    pub fn is_cross_device(&self) -> bool {
        matches!(self, Self::CrossDevice { .. })
            || matches!(self, Self::Io { source: Some(error), .. }
                if error.kind() == io::ErrorKind::CrossesDevices)
    }

    /// Constructs a path-redacted capability failure.
    pub const fn unsupported(reason: &'static str) -> Self {
        Self::Unsupported { reason }
    }
}

/// Specific FS error classes distinguished by raw errno (NFS-17).
#[cfg(any(unix, windows))]
#[derive(Clone, Copy)]
#[allow(dead_code)] // several variants are Unix-errno-only (unused on Windows)
enum SpecificKind {
    CrossDevice,
    StorageFull,
    FilesystemLoop,
    NameTooLong,
    ResourceBusy,
    ReadOnlyFilesystem,
    TooManyOpenFiles,
    FileTooLarge,
    QuotaExceeded,
}

#[cfg(any(unix, windows))]
impl SpecificKind {
    fn into_error(self, err: io::Error) -> FsError {
        match self {
            Self::CrossDevice => FsError::CrossDevice { source: err },
            Self::StorageFull => FsError::StorageFull { source: err },
            Self::FilesystemLoop => FsError::FilesystemLoop { source: err },
            Self::NameTooLong => FsError::NameTooLong { source: err },
            Self::ResourceBusy => FsError::ResourceBusy { source: err },
            Self::ReadOnlyFilesystem => FsError::ReadOnlyFilesystem { source: err },
            Self::TooManyOpenFiles => FsError::TooManyOpenFiles { source: Some(err) },
            Self::FileTooLarge => FsError::FileTooLarge { source: err },
            Self::QuotaExceeded => FsError::QuotaExceeded { source: err },
        }
    }
}

/// Maps a raw OS errno to a specific class on Unix, preserving the
/// distinctions `io::ErrorKind` collapses (NFS-17).
#[cfg(unix)]
fn specific_kind_from_unix_errno(code: Option<i32>) -> Option<SpecificKind> {
    match code {
        Some(c) if c == libc::ELOOP => Some(SpecificKind::FilesystemLoop),
        Some(c) if c == libc::ENAMETOOLONG => Some(SpecificKind::NameTooLong),
        Some(c) if c == libc::EBUSY => Some(SpecificKind::ResourceBusy),
        Some(c) if c == libc::EROFS => Some(SpecificKind::ReadOnlyFilesystem),
        Some(c) if c == libc::EMFILE || c == libc::ENFILE => Some(SpecificKind::TooManyOpenFiles),
        Some(c) if c == libc::EFBIG => Some(SpecificKind::FileTooLarge),
        Some(c) if c == libc::EDQUOT => Some(SpecificKind::QuotaExceeded),
        Some(c) if c == libc::EXDEV => Some(SpecificKind::CrossDevice),
        Some(c) if c == libc::ENOSPC => Some(SpecificKind::StorageFull),
        _ => None,
    }
}

/// Maps a raw OS error code to a specific class on Windows.
#[cfg(windows)]
fn specific_kind_from_windows_code(code: Option<i32>) -> Option<SpecificKind> {
    match code {
        // Winsock EMFILE / ENFILE.
        Some(10024 | 10023) => Some(SpecificKind::TooManyOpenFiles),
        // ERROR_NOT_SAME_DEVICE.
        Some(0x0011) => Some(SpecificKind::CrossDevice),
        // ERROR_DISK_FULL / ERROR_HANDLE_DISK_FULL.
        Some(0x0070 | 0x027B) => Some(SpecificKind::StorageFull),
        _ => None,
    }
}

pub(crate) fn map_io_error(err: io::Error) -> FsError {
    #[cfg(unix)]
    if let Some(kind) = specific_kind_from_unix_errno(err.raw_os_error()) {
        return kind.into_error(err);
    }
    #[cfg(windows)]
    if let Some(kind) = specific_kind_from_windows_code(err.raw_os_error()) {
        return kind.into_error(err);
    }
    match err.kind() {
        io::ErrorKind::NotFound => FsError::NotFound { source: err },
        io::ErrorKind::AlreadyExists => FsError::AlreadyExists { source: err },
        io::ErrorKind::PermissionDenied => FsError::PermissionDenied { source: err },
        io::ErrorKind::IsADirectory => FsError::IsADirectory { source: err },
        io::ErrorKind::NotADirectory => FsError::NotADirectory { source: err },
        io::ErrorKind::DirectoryNotEmpty => FsError::DirectoryNotEmpty { source: err },
        io::ErrorKind::CrossesDevices => FsError::CrossDevice { source: err },
        io::ErrorKind::StorageFull => FsError::StorageFull { source: err },
        io::ErrorKind::FileTooLarge => FsError::FileTooLarge { source: err },
        io::ErrorKind::QuotaExceeded => FsError::QuotaExceeded { source: err },
        io::ErrorKind::Unsupported => FsError::unsupported("operating system capability"),
        io::ErrorKind::InvalidFilename => FsError::InvalidPath {
            reason: "invalid filename or path component",
            source: Some(err),
        },
        _ => FsError::Io {
            reason: "operating system operation failed".to_owned(),
            source: Some(err),
        },
    }
}

pub(crate) fn map_getrandom_error(err: getrandom::Error) -> FsError {
    let reason = if err.raw_os_error().is_some() {
        "CSPRNG failed while generating temporary file name".to_owned()
    } else if err == getrandom::Error::UNSUPPORTED {
        "CSPRNG is unsupported on this platform".to_owned()
    } else if err == getrandom::Error::ERRNO_NOT_POSITIVE {
        "CSPRNG failed with non-positive OS error".to_owned()
    } else if err == getrandom::Error::UNEXPECTED {
        "CSPRNG failed unexpectedly".to_owned()
    } else {
        "CSPRNG failed with internal error".to_owned()
    };

    FsError::Io {
        reason,
        source: None,
    }
}
