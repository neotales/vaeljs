//! Native file helpers for `vael:keepass`.
//!
//! These helpers are shared by both engine bindings so symlink refusal and the
//! atomic `0o600` write policy are identical. They are unavailable on `wasm32`
//! because that target has no native filesystem.
//!
//! The module does not follow symlinks, does not write through a symlink, and
//! never includes a caller path in an error message.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read};

use super::error::{KeePassError, KeePassErrorCode, KeePassIoReason};
use super::limits::MAX_PATH_BYTES;

fn validate_path(path: &str, allow_trailing_separator: bool) -> Result<(), KeePassError> {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.contains('\0')
        || (!allow_trailing_separator && (path.ends_with('/') || path.ends_with('\\')))
    {
        return Err(KeePassError::new(
            KeePassErrorCode::Invalid,
            "invalid KDBX path",
        ));
    }
    Ok(())
}

fn reason_for(error: &io::Error, fallback: KeePassIoReason) -> KeePassIoReason {
    match error.kind() {
        io::ErrorKind::NotFound => KeePassIoReason::NotFound,
        io::ErrorKind::PermissionDenied => KeePassIoReason::Permission,
        _ => fallback,
    }
}

fn read_reason(error: &io::Error) -> KeePassIoReason {
    reason_for(error, KeePassIoReason::Io)
}

/// Returns whether a metadata entry is a symlink or a Windows reparse point.
fn is_symlink_or_reparse(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

/// Opens a file for reading without following a final-component symlink.
///
/// The security check is the open itself (`O_NOFOLLOW` /
/// `FILE_FLAG_OPEN_REPARSE_POINT`), not a separate `stat`, so a concurrent
/// swap cannot race it. The opened handle's metadata is verified as a regular
/// file afterwards.
fn open_readonly(path: &str, message: &'static str) -> Result<(File, Metadata), KeePassError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    }
    let file = options.open(path).map_err(|error| {
        #[cfg(unix)]
        if error.raw_os_error() == Some(libc::ELOOP) {
            return KeePassError::unsafe_path();
        }
        if fs::symlink_metadata(path).is_ok_and(|metadata| is_symlink_or_reparse(&metadata)) {
            return KeePassError::unsafe_path();
        }
        KeePassError::new(KeePassErrorCode::Io, message).with_reason(read_reason(&error))
    })?;
    // `File::metadata` is `fstat` on the opened descriptor, not a second path lookup.
    let metadata = file.metadata().map_err(|error| {
        KeePassError::new(KeePassErrorCode::Io, message).with_reason(read_reason(&error))
    })?;
    if is_symlink_or_reparse(&metadata) {
        return Err(KeePassError::unsafe_path());
    }
    if metadata.is_dir() {
        return Err(KeePassError::new(KeePassErrorCode::Io, message)
            .with_reason(KeePassIoReason::IsDirectory));
    }
    if !metadata.is_file() {
        return Err(
            KeePassError::new(KeePassErrorCode::Io, message).with_reason(KeePassIoReason::Io)
        );
    }
    Ok((file, metadata))
}

/// Reads a vault file, refusing symlinks and bounding the read.
///
/// The file is opened with `O_NOFOLLOW` / `FILE_FLAG_OPEN_REPARSE_POINT`, so
/// the symlink check is atomic with the open; there is no `stat`-then-open
/// race.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_UNSAFE_PATH` for a symlink, `VAEL_KEEPASS_IO` with a
/// reason for other filesystem failures, or `VAEL_KEEPASS_LIMIT` when the file
/// is larger than `max_bytes`.
pub fn read_vault(path: &str, max_bytes: u64) -> Result<Vec<u8>, KeePassError> {
    validate_path(path, true)?;
    let (file, _) = open_readonly(path, "unable to read KDBX file")?;
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| {
            KeePassError::new(KeePassErrorCode::Io, "unable to read KDBX file")
                .with_reason(read_reason(&error))
        })?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(KeePassError::new(
            KeePassErrorCode::Limit,
            "KDBX input exceeds the configured limit",
        ));
    }
    Ok(bytes)
}

/// Reads a key file, refusing symlinks and enforcing the crate's 64 KiB cap.
///
/// # Errors
///
/// Same as [`read_vault`], with the key-file cap.
pub fn read_key_file(path: &str) -> Result<Vec<u8>, KeePassError> {
    validate_path(path, true)?;
    let (file, _) = open_readonly(path, "unable to read KDBX key file")?;
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take((super::limits::MAX_KEY_FILE_BYTES as u64) + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            KeePassError::new(KeePassErrorCode::Io, "unable to read KDBX key file")
                .with_reason(read_reason(&error))
        })?;
    if bytes.len() > super::limits::MAX_KEY_FILE_BYTES {
        return Err(KeePassError::new(
            KeePassErrorCode::Limit,
            "key file exceeds the configured limit",
        ));
    }
    Ok(std::mem::take(&mut *bytes))
}

fn temporary_name(path: &std::path::Path) -> Result<String, KeePassError> {
    let parent = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("vault");
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(|_| {
        KeePassError::new(
            KeePassErrorCode::Random,
            "operating system random number generator failed",
        )
    })?;
    let mut suffix = String::with_capacity(16);
    for byte in random {
        suffix.push_str(&format!("{byte:02x}"));
    }
    Ok(format!(".{parent}.{suffix}.tmp"))
}

/// Atomically replaces a vault file with `bytes`.
///
/// The temporary file is created sibling to the destination, written, synced,
/// and renamed. On Unix the temporary file and the destination are `0o600`.
/// On Windows the file inherits the parent directory's DACL; an embedder that
/// needs a stricter ACL should apply one with `vael:fs/acl`.
///
/// # Errors
///
/// Returns `VAEL_KEEPASS_UNSAFE_PATH` for a symlink destination,
/// `VAEL_KEEPASS_IO` (with `is-directory` when applicable) for filesystem
/// failures, `VAEL_KEEPASS_RANDOM` when the temporary-name entropy fails, or
/// `VAEL_KEEPASS_INVALID` for a bad path.
pub fn write_vault(path: &str, bytes: &[u8]) -> Result<(), KeePassError> {
    validate_path(path, false)?;
    let destination = std::path::Path::new(path);
    match fs::symlink_metadata(destination) {
        Ok(metadata) => {
            if is_symlink_or_reparse(&metadata) {
                return Err(KeePassError::unsafe_path());
            }
            if metadata.is_dir() {
                return Err(
                    KeePassError::new(KeePassErrorCode::Io, "unable to write KDBX file")
                        .with_reason(KeePassIoReason::IsDirectory),
                );
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(
                KeePassError::new(KeePassErrorCode::Io, "unable to write KDBX file")
                    .with_reason(read_reason(&error)),
            );
        }
    }
    let parent = match destination.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => std::path::PathBuf::from("."),
    };
    write_anchored(&parent, destination, bytes)
}

fn io_error(error: &std::io::Error) -> KeePassError {
    KeePassError::new(KeePassErrorCode::Io, "unable to write KDBX file")
        .with_reason(read_reason(error))
}

/// Rejects when `parent` or any existing ancestor is a symlink or a
/// Windows reparse point (junction).
///
/// The non-Unix write path creates its temporary file by path inside the
/// parent directory, so a junctioned parent would redirect the write
/// outside the directory the caller named. Walking every existing
/// ancestor with `symlink_metadata` (which reports
/// `FILE_ATTRIBUTE_REPARSE_POINT` on Windows) closes that hole; the
/// anchored Unix path is unaffected and keeps its `O_NOFOLLOW` opens.
#[cfg(not(unix))]
fn ensure_parent_not_reparse(parent: &std::path::Path) -> Result<(), KeePassError> {
    for ancestor in parent.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) => {
                if is_symlink_or_reparse(&metadata) {
                    return Err(KeePassError::unsafe_path());
                }
            }
            // A missing ancestor means the temporary creation below will
            // fail with an ordinary I/O error; higher existing ancestors
            // are still walked by `ancestors()`.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(&error)),
        }
    }
    Ok(())
}

fn write_anchored(
    parent: &std::path::Path,
    destination: &std::path::Path,
    bytes: &[u8],
) -> Result<(), KeePassError> {
    let file_name = destination
        .file_name()
        .ok_or_else(|| KeePassError::new(KeePassErrorCode::Invalid, "KDBX path is invalid"))?;
    #[cfg(not(unix))]
    let _ = file_name;
    #[cfg(unix)]
    {
        use rustix::fs::{AtFlags, Mode, OFlags, fstat, open, openat, renameat};
        use std::io::Write;
        use std::os::fd::AsFd as _;
        use std::os::unix::fs::MetadataExt as _;
        let parent_meta = fs::symlink_metadata(parent).map_err(|error| io_error(&error))?;
        if parent_meta.file_type().is_symlink() {
            return Err(KeePassError::unsafe_path());
        }
        let dir = std::fs::File::from(
            open(
                parent,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|error| io_error(&std::io::Error::from(error)))?,
        );
        let before = fstat(dir.as_fd()).map_err(|error| io_error(&std::io::Error::from(error)))?;
        if (before.st_dev, before.st_ino) != (parent_meta.dev() as _, parent_meta.ino() as _) {
            return Err(KeePassError::unsafe_path());
        }
        let temporary_name = temporary_name(destination)?;
        let temp = std::fs::File::from(
            openat(
                dir.as_fd(),
                temporary_name.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            )
            .map_err(|error| io_error(&std::io::Error::from(error)))?,
        );
        let mut temp = temp;
        let write_result = (|| {
            temp.write_all(bytes).map_err(|error| io_error(&error))?;
            temp.sync_all().map_err(|error| io_error(&error))?;
            drop(temp);
            let after =
                fstat(dir.as_fd()).map_err(|error| io_error(&std::io::Error::from(error)))?;
            if (after.st_dev, after.st_ino) != (before.st_dev, before.st_ino) {
                return Err(KeePassError::unsafe_path());
            }
            renameat(dir.as_fd(), temporary_name.as_str(), dir.as_fd(), file_name)
                .map_err(|error| io_error(&std::io::Error::from(error)))?;
            match dir.sync_all() {
                Ok(()) => Ok(()),
                Err(error) if matches!(error.raw_os_error(), Some(22 | 30)) => Ok(()),
                Err(error) => Err(io_error(&error)),
            }
        })();
        if write_result.is_err() {
            let _ = rustix::fs::unlinkat(dir.as_fd(), temporary_name.as_str(), AtFlags::empty());
        }
        write_result
    }
    #[cfg(not(unix))]
    {
        ensure_parent_not_reparse(parent)?;
        let temporary = parent.join(temporary_name(destination)?);
        let result = (|| {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            let mut file = options.open(&temporary).map_err(|error| io_error(&error))?;
            use std::io::Write;
            file.write_all(bytes).map_err(|error| io_error(&error))?;
            file.sync_all().map_err(|error| io_error(&error))?;
            drop(file);
            fs::rename(&temporary, destination).map_err(|error| io_error(&error))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}
