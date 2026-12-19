use std::borrow::Cow;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fs::error::{FsError, map_getrandom_error, map_io_error};
use crate::fs::types::{
    AtomicWriteOptions, CopyOptions, CpOptions, DirEntry, FileInfo, MkdirOptions, ReadOptions,
    RecursiveDirEntry, RemoveOptions, SymlinkKind, WriteOptions,
};

// Upper bound on the bytes preallocated from a file's metadata length. Large
// enough that a 32 MiB read fits in one allocation, small enough that a huge
// or sparse file cannot turn a small read into an out-of-memory event.
const MAX_PREALLOC_BYTES: usize = 32 * 1024 * 1024;
const MAX_TEMP_ATTEMPTS: usize = 16;
const TEMP_RANDOM_BYTES: usize = 16;

/// `access` flag testing existence (`F_OK`).
pub const F_OK: u32 = 0;
/// `access` flag testing execute permission (`X_OK`).
pub const X_OK: u32 = 1;
/// `access` flag testing write permission (`W_OK`).
pub const W_OK: u32 = 2;
/// `access` flag testing read permission (`R_OK`).
pub const R_OK: u32 = 4;

/// Maximum directory recursion depth permitted by [`cp`].
pub const MAX_CP_DEPTH: usize = 64;
/// Maximum total entries copied by a single [`cp`] call.
pub const MAX_CP_ENTRIES: usize = 100_000;
/// Maximum directory descent depth permitted by [`read_dir_recursive`].
pub const MAX_READDIR_DEPTH: usize = 64;
/// Maximum entries returned by a single [`read_dir_recursive`] call.
pub const MAX_READDIR_ENTRIES: usize = 65_536;

/// RAII guard that removes a newly created temporary or partial destination file
/// on drop unless disarmed after commit.
struct FileCleanupGuard {
    path: PathBuf,
    armed: bool,
}

impl FileCleanupGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for FileCleanupGuard {
    fn drop(&mut self) {
        if self.armed {
            // Best-effort cleanup so a cleanup failure never masks the original error.
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn is_path_sep(byte: u8) -> bool {
    byte == b'/' || (cfg!(windows) && byte == b'\\')
}

pub(crate) fn validate_path(path: &Path) -> Result<(), FsError> {
    let os = path.as_os_str();
    if os.is_empty() {
        return Err(FsError::InvalidPath {
            reason: "path must not be empty",
            source: None,
        });
    }
    // `as_encoded_bytes()` returns raw bytes on Unix and WTF-8 on Windows; 0x00
    // only ever encodes U+0000 NUL in both encodings.
    if os.as_encoded_bytes().contains(&0) {
        return Err(FsError::InvalidPath {
            reason: "path must not contain a NUL byte",
            source: None,
        });
    }
    if os.to_str().is_none() {
        return Err(FsError::InvalidPath {
            reason: "path encoding is invalid",
            source: None,
        });
    }
    Ok(())
}

fn has_trailing_dot_segment(path: &Path) -> bool {
    let mut bytes = path.as_os_str().as_encoded_bytes();
    while bytes.len() > 1 && is_path_sep(bytes[bytes.len() - 1]) {
        bytes = &bytes[..bytes.len() - 1];
    }
    bytes.ends_with(b"/.") || (cfg!(windows) && bytes.ends_with(b"\\."))
}

/// Normalizes a path for `lstat` and `remove` so trailing directory separators
/// do not cause the OS to follow a symbolic link to a directory.
pub(crate) fn normalize_no_follow_path(path: &Path) -> Result<Cow<'_, Path>, FsError> {
    if has_trailing_dot_segment(path) {
        return Err(FsError::InvalidPath {
            reason: "path must not end with a trailing '.' segment",
            source: None,
        });
    }
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.last().copied().is_some_and(is_path_sep) {
        // `Path::components()` strips trailing separators on non-root paths
        // while preserving filesystem roots (`/` on Unix, drive/UNC roots on Windows).
        let normalized: PathBuf = path.components().collect();
        return Ok(Cow::Owned(normalized));
    }
    Ok(Cow::Borrowed(path))
}

pub(crate) fn map_open_file_error(path: &Path, err: io::Error) -> FsError {
    // On Windows, opening a directory as a file (or copying over one) reports
    // `PermissionDenied` rather than `IsADirectory`.
    #[cfg(windows)]
    if err.kind() == io::ErrorKind::PermissionDenied
        && fs::metadata(path).is_ok_and(|meta| meta.is_dir())
    {
        return FsError::IsADirectory {
            source: io::Error::from(io::ErrorKind::IsADirectory),
        };
    }
    #[cfg(not(windows))]
    let _ = path;
    map_io_error(err)
}

#[cfg(unix)]
const fn unix_o_nofollow() -> i32 {
    // Target-exact value from libc (correct per OS and architecture);
    // a hand-rolled table here previously grouped aarch64 with the
    // wrong encoding.
    libc::O_NOFOLLOW
}

pub(crate) fn is_symlink_or_reparse(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// Serialize only exclusive creation, never an open of an existing FIFO.
///
/// `extra_flags` carries the caller's forwarded Unix `O_*` bits (for
/// example `O_NOFOLLOW`); the dangling-symlink fallback below must preserve
/// them instead of replacing the caller's flags with a bare `O_NONBLOCK`.
/// With `O_NOFOLLOW` set, a symlink occupying the name on the `EEXIST` race
/// branch fails with `ELOOP` and is never followed.
pub(crate) fn open_with_creation_gate(
    open: &OpenOptions,
    path: &Path,
    create: bool,
    create_new: bool,
    extra_flags: u32,
) -> io::Result<File> {
    #[cfg(not(unix))]
    let _ = extra_flags;
    if create_new {
        let _gate = super::creation_gate();
        return open.open(path);
    }
    let mut existing = open.clone();
    existing.create(false).create_new(false);
    // A creation race must not spin forever if the name keeps appearing.
    const MAX_CREATE_RACE_RETRIES: u32 = 16;
    let mut retries = 0u32;
    loop {
        if retries >= MAX_CREATE_RACE_RETRIES {
            return Err(io::Error::other("file creation raced more than 16 times"));
        }
        retries += 1;
        match existing.open(path) {
            Err(e) if create && e.kind() == io::ErrorKind::NotFound => {}
            result => return result,
        }
        let result = {
            let _gate = super::creation_gate();
            open.clone().create_new(true).open(path)
        };
        match result {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                // A dangling link occupies the name, but opening its referent
                // still returns NotFound. Preserve create-through-link semantics
                // without spinning or waiting for a FIFO peer under the gate.
                if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        // The caller asked for `O_NOFOLLOW`: a symlink (even
                        // a dangling one) occupying the name is `ELOOP`,
                        // never a symlink-following fallback open.
                        if extra_flags & u32::try_from(libc::O_NOFOLLOW).unwrap_or(0) != 0 {
                            return Err(io::Error::from_raw_os_error(libc::ELOOP));
                        }
                        let extra_i32 = libc::c_int::try_from(extra_flags).unwrap_or(0);
                        let result = {
                            let _gate = super::creation_gate();
                            open.clone()
                                .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | extra_i32)
                                .open(path)
                        };
                        match result {
                            Err(err) if err.raw_os_error() == Some(libc::ENXIO) => continue,
                            Err(err) => return Err(err),
                            // Keep O_NONBLOCK until the caller’s regular-file
                            // fstat gate clears it. Clearing it here would let
                            // a FIFO block before that check.
                            Ok(file) => return Ok(file),
                        }
                    }
                    #[cfg(not(unix))]
                    return open.open(path);
                }
            }
            result => return result,
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn rename_noreplace_windows(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_NOT_SAME_DEVICE,
    };
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let wide = |path: &Path| -> io::Result<Vec<u16>> {
        let mut value: Vec<u16> = path.as_os_str().encode_wide().collect();
        if value.contains(&0) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        value.push(0);
        Ok(value)
    };
    let from = wide(from)?;
    let to = wide(to)?;
    // SAFETY: Both pointers refer to live NUL-terminated UTF-16 buffers.
    // Flags zero forbid replacement atomically; no existence check is involved.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS) => Err(io::ErrorKind::AlreadyExists.into()),
        Some(ERROR_NOT_SAME_DEVICE) => Err(io::ErrorKind::CrossesDevices.into()),
        _ => Err(error),
    }
}

#[cfg(windows)]
pub(crate) fn pin_windows_entry(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_READ_DATA, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };
    // Deny delete sharing while the caller uses the checked name. Open the
    // terminal reparse point itself so the caller can reject or copy the link.
    OpenOptions::new()
        // Attribute-only opens do not enforce sharing modes.
        .access_mode(FILE_READ_DATA | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// One child classified from the parent handle's `FILE_FULL_DIR_INFO`.
#[cfg(windows)]
pub(crate) struct NoFollowChild {
    /// Entry name, excluding `.` and `..`.
    pub name: String,
    /// `FILE_ATTRIBUTE_DIRECTORY` set and the entry is not a reparse point.
    pub is_dir: bool,
    /// Neither a directory nor a reparse point.
    pub is_file: bool,
    /// `FILE_ATTRIBUTE_REPARSE_POINT` set (symlink, junction, or mount point).
    pub is_reparse: bool,
}

/// Names and attributes read from one no-follow directory handle, plus that
/// handle's canonical NT path.
#[cfg(windows)]
pub(crate) struct NoFollowListing {
    /// Children classified from `FILE_FULL_DIR_INFO.FileAttributes`.
    pub children: Vec<NoFollowChild>,
    /// `GetFinalPathNameByHandleW` result (`FILE_NAME_NORMALIZED | VOLUME_NAME_NT`).
    pub nt_final_path: String,
}

/// UTF-16 code units, including the NUL, accepted from `GetFinalPathNameByHandleW`.
#[cfg(windows)]
const MAX_NT_FINAL_PATH_CHARS: u32 = 32 * 1024;

/// Canonical NT path of an open handle.
///
/// The buffer grows until the call succeeds or [`MAX_NT_FINAL_PATH_CHARS`] is
/// exceeded. A zero return is an OS failure, not an empty path.
///
/// # Errors
///
/// Returns [`FsError::TooLarge`] when the required buffer exceeds the cap,
/// [`FsError::InvalidUtf8`] when the path is not Unicode, and [`FsError::Io`]
/// when the Win32 call fails.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn nt_final_path(file: &File) -> Result<String, FsError> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW, VOLUME_NAME_NT,
    };
    let flags = FILE_NAME_NORMALIZED | VOLUME_NAME_NT;
    let mut cap = 512u32;
    loop {
        if cap == 0 || cap > MAX_NT_FINAL_PATH_CHARS {
            return Err(FsError::TooLarge {
                limit: u64::from(MAX_NT_FINAL_PATH_CHARS),
                actual: None,
            });
        }
        let mut buf = vec![0u16; cap as usize];
        // SAFETY: `file` is an open handle. `buf` is writable for `cap` code
        // units. The call does not retain the pointer. `flags` requests a
        // normalized NT path and does not follow the opened reparse point
        // because the handle was opened with `FILE_FLAG_OPEN_REPARSE_POINT`.
        let n = unsafe {
            GetFinalPathNameByHandleW(file.as_raw_handle().cast(), buf.as_mut_ptr(), cap, flags)
        };
        if n == 0 {
            return Err(map_io_error(io::Error::last_os_error()));
        }
        if n >= cap {
            let next = n;
            if next <= cap || next > MAX_NT_FINAL_PATH_CHARS {
                return Err(FsError::TooLarge {
                    limit: u64::from(MAX_NT_FINAL_PATH_CHARS),
                    actual: Some(u64::from(n)),
                });
            }
            cap = next;
            continue;
        }
        let wide = &buf[..n as usize];
        return String::from_utf16(wide).map_err(|_| FsError::InvalidUtf8 {
            reason: "NT final path is not Unicode",
        });
    }
}

/// True when `child_nt` is exactly `parent_nt\child_name`.
///
/// Comparison is case-sensitive. `parent_nt` comes from
/// `GetFinalPathNameByHandleW` and `child_name` from `FILE_FULL_DIR_INFO` on
/// that same parent handle, so both already carry the filesystem's casing.
/// Exact equality holds on case-insensitive and case-sensitive NTFS and does
/// not accept a distinct case-sensitive sibling. A trailing backslash on a
/// volume root is stripped before the separator is added, so
/// `\Device\HarddiskVolume2\` and `\Device\HarddiskVolume2` both parent
/// `child` as `\Device\HarddiskVolume2\child`.
#[cfg(windows)]
fn nt_child_matches(parent_nt: &str, child_name: &str, child_nt: &str) -> bool {
    let parent = parent_nt.trim_end_matches('\\');
    let actual = child_nt.trim_end_matches('\\');
    if child_name.is_empty() || child_name.contains('\\') || child_name.contains('/') {
        return false;
    }
    let mut expected = String::with_capacity(
        parent
            .len()
            .saturating_add(child_name.len())
            .saturating_add(1),
    );
    expected.push_str(parent);
    expected.push('\\');
    expected.push_str(child_name);
    actual == expected
}

/// Enumerates `path` from a no-follow directory handle.
///
/// The directory is opened with `FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT`
/// and rejected unless the opened handle is a real directory. When
/// `parent_nt_path` is set, the handle's NT final path must equal
/// `{parent_nt_path}\{child_name}` before any entry is read, so a junction
/// swapped onto an ancestor cannot redirect the walk. Child kind comes from
/// `FILE_FULL_DIR_INFO.FileAttributes` on that handle, not from a later
/// path-based `symlink_metadata`.
///
/// # Errors
///
/// Returns [`FsError::InvalidPath`] when the opened handle is not a directory,
/// is a reparse point, or its NT path does not match the parent chain,
/// [`FsError::InvalidUtf8`] for a name that is not Unicode, [`FsError::TooLarge`]
/// when `cap`, `max_bytes`, or the NT path cap is exceeded, and [`FsError::Io`]
/// for any other Win32 failure.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) fn readdir_nofollow_handle(
    path: &Path,
    parent_nt_path: Option<&str>,
    child_name: Option<&str>,
    cap: usize,
    max_bytes: usize,
) -> Result<NoFollowListing, FsError> {
    use std::os::windows::ffi::OsStringExt as _;
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Foundation::ERROR_NO_MORE_FILES;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_FULL_DIR_INFO, FileFullDirectoryInfo,
        GetFileInformationByHandleEx,
    };

    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(map_io_error)?;
    let meta = file.metadata().map_err(map_io_error)?;
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        return Err(FsError::InvalidPath {
            reason: "refusing to enumerate a non-directory or reparse point",
            source: None,
        });
    }
    let nt_final_path = nt_final_path(&file)?;
    match (parent_nt_path, child_name) {
        (None, None) => {}
        (Some(parent), Some(name)) if nt_child_matches(parent, name, &nt_final_path) => {}
        _ => {
            return Err(FsError::InvalidPath {
                reason: "directory final path escaped its parent",
                source: None,
            });
        }
    }

    // 8-byte aligned 64 KiB buffer. `FILE_FULL_DIR_INFO` records are 8-aligned.
    let mut buf = [0u64; 8192];
    let buf_bytes = std::mem::size_of_val(&buf);
    let mut children = Vec::new();
    let mut used = 0usize;
    let too_large = |limit: usize| FsError::TooLarge {
        limit: limit as u64,
        actual: None,
    };
    loop {
        // SAFETY: `file` is an open directory handle. `buf` is writable, aligned,
        // and its byte length is passed as the Win32 buffer size. The call does
        // not retain the pointer.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle().cast(),
                FileFullDirectoryInfo,
                buf.as_mut_ptr().cast(),
                buf_bytes as u32,
            )
        };
        if ok == 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                break;
            }
            return Err(map_io_error(err));
        }
        let mut offset = 0usize;
        loop {
            let name_field = core::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
            let header_end = offset.checked_add(name_field).ok_or_else(|| {
                map_io_error(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "directory record truncated",
                ))
            })?;
            // `read_unaligned` copies the one-unit `FileName` placeholder too.
            let header_bytes = offset
                .checked_add(std::mem::size_of::<FILE_FULL_DIR_INFO>())
                .ok_or_else(|| {
                    map_io_error(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "directory record truncated",
                    ))
                })?;
            if header_end > buf_bytes || header_bytes > buf_bytes {
                return Err(map_io_error(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "directory record truncated",
                )));
            }
            // SAFETY: `header_bytes` is inside `buf`, and `offset` addresses the
            // start of a `FILE_FULL_DIR_INFO` written by the call above.
            // `read_unaligned` copies the fixed header without requiring the
            // record's alignment.
            let header = unsafe {
                std::ptr::read_unaligned(
                    buf.as_ptr()
                        .cast::<u8>()
                        .add(offset)
                        .cast::<FILE_FULL_DIR_INFO>(),
                )
            };
            let name_len = header.FileNameLength as usize;
            let name_end =
                header_end
                    .checked_add(name_len)
                    .ok_or_else(|| FsError::InvalidUtf8 {
                        reason: "entry name is not UTF-8",
                    })?;
            if name_len % 2 != 0 || name_end > buf_bytes {
                return Err(FsError::InvalidUtf8 {
                    reason: "entry name is not UTF-8",
                });
            }
            let mut wide = vec![0u16; name_len / 2];
            // SAFETY: `name_end` is inside `buf` and `name_len` is a multiple of 2.
            // The copy does not interpret the bytes as aligned `u16` in place.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    buf.as_ptr().cast::<u8>().add(header_end),
                    wide.as_mut_ptr().cast(),
                    name_len,
                );
            }
            let os_name = std::ffi::OsString::from_wide(&wide);
            let name = match (os_name.into_string(), String::from_utf16(&wide)) {
                (Ok(name), Ok(utf16)) if name == utf16 => name,
                _ => {
                    return Err(FsError::InvalidUtf8 {
                        reason: "entry name is not UTF-8",
                    });
                }
            };
            if name == "." || name == ".." || name.is_empty() {
                // Directory cursors are not entries.
            } else if children.len() >= cap {
                return Err(too_large(cap));
            } else {
                let next = used.saturating_add(name.len());
                if next > max_bytes {
                    return Err(too_large(max_bytes));
                }
                used = next;
                children.try_reserve(1).map_err(|_| too_large(cap))?;
                let is_reparse = (header.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
                let is_dir = (header.FileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0 && !is_reparse;
                let is_file =
                    !is_reparse && (header.FileAttributes & FILE_ATTRIBUTE_DIRECTORY) == 0;
                children.push(NoFollowChild {
                    name,
                    is_dir,
                    is_file,
                    is_reparse,
                });
            }
            if header.NextEntryOffset == 0 {
                break;
            }
            let next = offset
                .checked_add(header.NextEntryOffset as usize)
                .filter(|next| *next > offset && *next < buf_bytes)
                .ok_or_else(|| {
                    map_io_error(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "directory record truncated",
                    ))
                })?;
            offset = next;
        }
    }
    children.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(NoFollowListing {
        children,
        nt_final_path,
    })
}

#[cfg(unix)]
pub(crate) mod pinned {
    use super::*;
    use rustix::{
        fd::BorrowedFd,
        fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, openat, statat, unlinkat},
        io::Errno,
    };
    use std::os::unix::ffi::OsStrExt;

    pub(crate) fn fs_error(error: Errno) -> FsError {
        map_io_error(error.into())
    }

    pub(crate) fn lstat(parent: BorrowedFd<'_>, name: &Path) -> rustix::io::Result<Stat> {
        statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
    }

    pub(crate) fn open_dir(parent: BorrowedFd<'_>, name: &Path) -> rustix::io::Result<File> {
        openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(File::from)
    }

    pub(crate) fn same_entry(left: &Stat, right: &Stat) -> bool {
        left.st_dev == right.st_dev && left.st_ino == right.st_ino
    }

    pub(crate) fn verify(opened: &Stat, expected: &Stat) -> Result<(), FsError> {
        if !same_entry(opened, expected)
            || FileType::from_raw_mode(opened.st_mode) != FileType::from_raw_mode(expected.st_mode)
        {
            return Err(FsError::InvalidPath {
                reason: "directory entry changed during operation",
                source: None,
            });
        }
        Ok(())
    }

    pub(crate) fn sorted_names(dir: &File, cap: usize) -> Result<Vec<String>, FsError> {
        sorted_names_budget(dir, cap, None)
    }

    /// Like [`sorted_names`], charging each name's bytes before it is retained
    /// or sorted when `max_bytes` is set.
    pub(crate) fn sorted_names_budget(
        dir: &File,
        cap: usize,
        max_bytes: Option<usize>,
    ) -> Result<Vec<String>, FsError> {
        let too_large = || FsError::TooLarge {
            limit: cap as u64,
            actual: None,
        };
        let mut names = Vec::new();
        let mut used = 0usize;
        for item in Dir::read_from(dir).map_err(fs_error)? {
            let item = item.map_err(fs_error)?;
            let name = item.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            if names.len() >= cap {
                return Err(too_large());
            }
            let name = name.to_str().map_err(|_| FsError::InvalidUtf8 {
                reason: "entry name is not UTF-8",
            })?;
            if let Some(limit) = max_bytes {
                let next = used.saturating_add(name.len());
                if next > limit {
                    return Err(FsError::TooLarge {
                        limit: limit as u64,
                        actual: None,
                    });
                }
                used = next;
            }
            names.try_reserve(1).map_err(|_| too_large())?;
            names.push(name.to_owned());
        }
        names.sort_unstable();
        Ok(names)
    }

    pub(crate) fn remove(parent: BorrowedFd<'_>, name: &Path, depth: usize) -> Result<(), FsError> {
        use rustix::fd::AsFd;

        let expected = lstat(parent, name).map_err(fs_error)?;
        if FileType::from_raw_mode(expected.st_mode) != FileType::Directory {
            // unlinkat never follows a terminal link.
            return unlinkat(parent, name, AtFlags::empty()).map_err(fs_error);
        }
        if depth >= MAX_CP_DEPTH {
            return Err(FsError::InvalidArgument {
                reason: "directory removal exceeded maximum depth",
            });
        }
        let dir = open_dir(parent, name).map_err(fs_error)?;
        verify(&fstat(&dir).map_err(fs_error)?, &expected)?;
        for item in Dir::read_from(&dir).map_err(fs_error)? {
            let item = item.map_err(fs_error)?;
            let name = item.file_name().to_bytes();
            if !matches!(name, b"." | b"..") {
                remove(
                    dir.as_fd(),
                    Path::new(std::ffi::OsStr::from_bytes(name)),
                    depth + 1,
                )?;
            }
        }
        verify(&lstat(parent, name).map_err(fs_error)?, &expected)?;
        unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(fs_error)
    }
}

fn map_copy_dest_open_error(to: &Path, err: io::Error) -> FsError {
    if fs::symlink_metadata(to).is_ok_and(|meta| is_symlink_or_reparse(&meta)) {
        return FsError::InvalidPath {
            reason: "copy_file destination must not be a symbolic link",
            source: Some(err),
        };
    }
    map_open_file_error(to, err)
}

fn remove_symlink_entry(path: &Path, file_type: &fs::FileType) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt as _;
        if file_type.is_symlink_dir() {
            return fs::remove_dir(path);
        }
    }
    #[cfg(not(windows))]
    let _ = file_type;
    fs::remove_file(path)
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn windows_by_handle_parts(file: &File) -> io::Result<(u32, u32, u32)> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    // SAFETY: `file` is a live `std::fs::File` whose raw handle remains valid for
    // the duration of this call, and `info.as_mut_ptr()` points to valid writable storage.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), info.as_mut_ptr()) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `GetFileInformationByHandle` succeeded (`ok != 0`) and initialized `info`.
    let info = unsafe { info.assume_init() };
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

/// Volume serial and file index for an open handle.
///
/// Uses stable Win32 `GetFileInformationByHandle` (`BY_HANDLE_FILE_INFORMATION`),
/// not nightly `MetadataExt::volume_serial_number`. The first value is
/// `dwVolumeSerialNumber` widened to `u64`. The second is
/// `(nFileIndexHigh << 32) | nFileIndexLow`, which may be zero when the
/// filesystem does not supply an index. `None` when the query fails.
#[cfg(windows)]
pub(crate) fn windows_file_identity(file: &File) -> Option<(u64, u64)> {
    let (vol, high, low) = windows_by_handle_parts(file).ok()?;
    Some((u64::from(vol), (u64::from(high) << 32) | u64::from(low)))
}

/// Volume serial for `path`, or `None` if the handle cannot be queried.
///
/// Opens with `FILE_READ_ATTRIBUTES` and `FILE_FLAG_BACKUP_SEMANTICS` so
/// directories succeed. When `follow_symlinks` is false, also sets
/// `FILE_FLAG_OPEN_REPARSE_POINT` and reports the terminal link's volume
/// rather than the target's.
#[cfg(windows)]
pub(crate) fn windows_volume_serial(path: &Path, follow_symlinks: bool) -> Option<u64> {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };

    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if !follow_symlinks {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(flags)
        .open(path)
        .ok()?;
    windows_file_identity(&file).map(|(dev, _ino)| dev)
}

#[cfg(windows)]
fn windows_same_file_handles(a: &File, b: &File) -> io::Result<bool> {
    let (vol_a, high_a, low_a) = windows_by_handle_parts(a)?;
    let (vol_b, high_b, low_b) = windows_by_handle_parts(b)?;
    if (high_a | low_a) == 0 || (high_b | low_b) == 0 {
        return Ok(false);
    }
    Ok(vol_a == vol_b && high_a == high_b && low_a == low_b)
}

pub(crate) fn is_same_file(
    from: &Path,
    src_file: Option<&File>,
    src_meta: &Metadata,
    to: &Path,
) -> Result<bool, FsError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = (from, src_file);
        match fs::metadata(to) {
            Ok(dst_meta) => {
                Ok(src_meta.dev() == dst_meta.dev() && src_meta.ino() == dst_meta.ino())
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(map_io_error(err)),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        };

        let mut to_opts = OpenOptions::new();
        to_opts
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
        let to_file = match to_opts.open(to) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(map_io_error(err)),
        };

        if let Some(src) = src_file {
            return windows_same_file_handles(src, &to_file).map_err(map_io_error);
        }

        let mut from_opts = OpenOptions::new();
        let mut from_flags = FILE_FLAG_BACKUP_SEMANTICS;
        if is_symlink_or_reparse(src_meta) {
            from_flags |= FILE_FLAG_OPEN_REPARSE_POINT;
        }
        from_opts
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(from_flags);
        let from_file = match from_opts.open(from) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(map_io_error(err)),
        };

        windows_same_file_handles(&from_file, &to_file).map_err(map_io_error)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (src_file, src_meta);
        match fs::metadata(to) {
            Ok(_) => {
                let canon_from = fs::canonicalize(from).map_err(map_io_error)?;
                let canon_to = fs::canonicalize(to).map_err(map_io_error)?;
                Ok(canon_from == canon_to)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(map_io_error(err)),
        }
    }
}

fn system_time_to_ms(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i64::try_from(duration.as_millis()).ok(),
        Err(err) => {
            let millis = i128::try_from(err.duration().as_millis()).ok()?;
            i64::try_from(-millis).ok()
        }
    }
}

fn system_time_to_ns(time: SystemTime) -> Option<i128> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => i128::try_from(duration.as_nanos()).ok(),
        Err(err) => {
            let ns = i128::try_from(err.duration().as_nanos()).ok()?;
            Some(-ns)
        }
    }
}

fn system_time_to_ms_f64(time: SystemTime) -> Option<f64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => Some(duration.as_secs_f64() * 1000.0),
        Err(err) => Some(-(err.duration().as_secs_f64() * 1000.0)),
    }
}

pub(crate) fn file_info_from_metadata(meta: &Metadata) -> FileInfo {
    let file_type = meta.file_type();
    let modified_ms = meta.modified().ok().and_then(system_time_to_ms);

    #[cfg(unix)]
    let (
        mode,
        ctime_ms,
        is_fifo,
        is_socket,
        is_block_device,
        is_char_device,
        uid,
        gid,
        dev,
        ino,
        nlink,
        rdev,
        blksize,
        blocks,
    ) = {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let ctime_ms =
            Some((meta.ctime() as f64) * 1000.0 + (meta.ctime_nsec() as f64) / 1_000_000.0);
        (
            meta.mode(),
            ctime_ms,
            file_type.is_fifo(),
            file_type.is_socket(),
            file_type.is_block_device(),
            file_type.is_char_device(),
            meta.uid(),
            meta.gid(),
            meta.dev(),
            meta.ino(),
            meta.nlink(),
            meta.rdev(),
            meta.blksize(),
            meta.blocks(),
        )
    };

    #[cfg(not(unix))]
    let (
        mode,
        ctime_ms,
        is_fifo,
        is_socket,
        is_block_device,
        is_char_device,
        uid,
        gid,
        dev,
        ino,
        nlink,
        rdev,
        blksize,
        blocks,
    ) = {
        let readonly = meta.permissions().readonly();
        let base_mode = if file_type.is_dir() {
            if readonly { 0o040_555 } else { 0o040_755 }
        } else if file_type.is_symlink() {
            0o120_777
        } else if readonly {
            0o100_444
        } else {
            0o100_644
        };
        (
            base_mode,
            modified_ms.map(|ms| ms as f64),
            false,
            false,
            false,
            false,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        )
    };

    #[cfg(unix)]
    let ctime_ns = {
        use std::os::unix::fs::MetadataExt;
        Some((meta.ctime() as i128) * 1_000_000_000 + (meta.ctime_nsec() as i128))
    };
    #[cfg(not(unix))]
    let ctime_ns = meta.modified().ok().and_then(system_time_to_ns);

    FileInfo {
        is_file: file_type.is_file(),
        is_directory: file_type.is_dir(),
        is_symlink: file_type.is_symlink(),
        size: meta.len(),
        modified_ms,
        readonly: meta.permissions().readonly(),
        mode,
        atime_ms: meta.accessed().ok().and_then(system_time_to_ms_f64),
        ctime_ms,
        birthtime_ms: meta.created().ok().and_then(system_time_to_ms_f64),
        atime_ns: meta.accessed().ok().and_then(system_time_to_ns),
        mtime_ns: meta.modified().ok().and_then(system_time_to_ns),
        ctime_ns,
        birthtime_ns: meta.created().ok().and_then(system_time_to_ns),
        is_fifo,
        is_socket,
        is_block_device,
        is_char_device,
        uid,
        gid,
        dev,
        ino,
        nlink,
        rdev,
        blksize,
        blocks,
    }
}

fn random_temp_name() -> Result<String, FsError> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut bytes = [0u8; TEMP_RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(map_getrandom_error)?;

    let mut name = String::with_capacity(".vaeljs-tmp-".len() + TEMP_RANDOM_BYTES * 2);
    name.push_str(".vaeljs-tmp-");
    for byte in bytes {
        name.push(char::from(HEX[usize::from(byte >> 4)]));
        name.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    Ok(name)
}

fn create_unique_temp_file(parent: &Path) -> Result<(FileCleanupGuard, File), FsError> {
    for _ in 0..MAX_TEMP_ATTEMPTS {
        let candidate = parent.join(random_temp_name()?);
        let mut open_opts = OpenOptions::new();
        open_opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open_opts.mode(0o600);
        }
        let opened = {
            let _gate = super::creation_gate();
            open_opts.open(&candidate)
        };
        match opened {
            Ok(file) => return Ok((FileCleanupGuard::new(candidate), file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(map_io_error(err)),
        }
    }
    Err(FsError::Io {
        reason: "could not allocate a unique temporary file name".to_owned(),
        source: None,
    })
}

/// Reads the entire file at `path` into memory, optionally enforcing a byte limit.
///
/// Follows symbolic links. Rejects empty paths and paths containing NUL bytes
/// with [`crate::fs::FsErrorCode::InvalidPath`], and directories with
/// [`crate::fs::FsErrorCode::IsADirectory`].
///
/// When [`ReadOptions::max_bytes`] is `Some(limit)`, both file metadata (for
/// regular files) and a bounded `take(limit + 1)` stream read are checked so
/// oversized or growing files fail with [`crate::fs::FsErrorCode::TooLarge`]
/// without unbounded allocation.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{FsErrorCode, ReadOptions, read_file, write_file, WriteOptions};
///
/// let dir = tempfile::tempdir().unwrap();
/// let path = dir.path().join("data.bin");
/// write_file(&path, b"hello", WriteOptions::default()).unwrap();
///
/// let bytes = read_file(&path, ReadOptions { max_bytes: Some(16) }).unwrap();
/// assert_eq!(bytes, b"hello");
///
/// let err = read_file(&path, ReadOptions { max_bytes: Some(4) }).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::TooLarge);
/// ```
pub fn read_file(path: impl AsRef<Path>, options: ReadOptions) -> Result<Vec<u8>, FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    // FS-05: open non-blockingly (Unix) and require a regular file on the
    // opened handle before reading. A FIFO must not block `open`, and a
    // device such as `/dev/zero` must not be read without bound.
    let mut open_opts = OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        open_opts.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = open_opts
        .open(path)
        .map_err(|err| map_open_file_error(path, err))?;
    let meta = file.metadata().map_err(map_io_error)?;
    if meta.is_dir() {
        return Err(FsError::IsADirectory {
            source: io::Error::from(io::ErrorKind::IsADirectory),
        });
    }
    if !meta.is_file() {
        return Err(FsError::InvalidArgument {
            reason: "target path must be a regular file",
        });
    }

    if let Some(max_bytes) = options.max_bytes {
        if meta.is_file() && meta.len() > max_bytes {
            return Err(FsError::TooLarge {
                limit: max_bytes,
                actual: Some(meta.len()),
            });
        }
        let initial_cap = if meta.is_file() {
            usize::try_from(meta.len().min(max_bytes))
                .unwrap_or(0)
                .min(MAX_PREALLOC_BYTES)
                // One spare byte lets the final EOF probe read 0 bytes without
                // growing the buffer (`std::fs::read` uses the same technique).
                .saturating_add(1)
        } else {
            0
        };
        let mut buf = Vec::with_capacity(initial_cap);
        let read_cap = max_bytes.saturating_add(1);
        (&file)
            .take(read_cap)
            .read_to_end(&mut buf)
            .map_err(map_io_error)?;
        let read_len = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        if read_len > max_bytes {
            return Err(FsError::TooLarge {
                limit: max_bytes,
                actual: None,
            });
        }
        Ok(buf)
    } else {
        let initial_cap = if meta.is_file() {
            usize::try_from(meta.len())
                .unwrap_or(0)
                .min(MAX_PREALLOC_BYTES)
                // One spare byte lets the final EOF probe read 0 bytes without
                // growing the buffer (`std::fs::read` uses the same technique).
                .saturating_add(1)
        } else {
            0
        };
        let mut buf = Vec::with_capacity(initial_cap);
        (&file).read_to_end(&mut buf).map_err(map_io_error)?;
        Ok(buf)
    }
}

/// Opens `path` non-blockingly where supported, verifies on the opened handle
/// that the target is a regular file, and reads at most `max_bytes` bytes.
///
/// Avoids path-metadata-then-open TOCTOU races and refuses directories, FIFOs,
/// sockets, and device nodes without blocking on `open`.
pub fn read_regular_file(path: impl AsRef<Path>, max_bytes: usize) -> Result<Vec<u8>, FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    let mut open_opts = OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        open_opts.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = open_opts
        .open(path)
        .map_err(|err| map_open_file_error(path, err))?;
    let meta = file.metadata().map_err(map_io_error)?;
    if meta.is_dir() {
        return Err(FsError::IsADirectory {
            source: io::Error::from(io::ErrorKind::IsADirectory),
        });
    }
    if !meta.is_file() {
        return Err(FsError::InvalidArgument {
            reason: "target path must be a regular file",
        });
    }
    let limit = u64::try_from(max_bytes).unwrap_or(u64::MAX);
    if meta.len() > limit {
        return Err(FsError::TooLarge {
            limit,
            actual: Some(meta.len()),
        });
    }
    let initial_cap = usize::try_from(meta.len().min(limit))
        .unwrap_or(0)
        .min(MAX_PREALLOC_BYTES);
    let mut buf = Vec::with_capacity(initial_cap);
    let read_cap = limit.saturating_add(1);
    (&file)
        .take(read_cap)
        .read_to_end(&mut buf)
        .map_err(map_io_error)?;
    let read_len = u64::try_from(buf.len()).unwrap_or(u64::MAX);
    if read_len > limit {
        return Err(FsError::TooLarge {
            limit,
            actual: None,
        });
    }
    Ok(buf)
}

/// Reads the entire file at `path` and validates it as strict UTF-8.
///
/// Behaves identically to [`read_file`] except that non-UTF-8 byte sequences
/// fail with [`crate::fs::FsErrorCode::InvalidUtf8`] rather than performing lossy
/// replacement.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{
///     FsErrorCode, ReadOptions, WriteOptions, read_text_file, write_file, write_text_file,
/// };
///
/// let dir = tempfile::tempdir().unwrap();
/// let text_path = dir.path().join("hello.txt");
/// write_text_file(&text_path, "hello world", WriteOptions::default()).unwrap();
/// assert_eq!(
///     read_text_file(&text_path, ReadOptions::default()).unwrap(),
///     "hello world"
/// );
///
/// let bin_path = dir.path().join("bad.bin");
/// write_file(&bin_path, [0xff, 0xfe], WriteOptions::default()).unwrap();
/// let err = read_text_file(&bin_path, ReadOptions::default()).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::InvalidUtf8);
/// ```
pub fn read_text_file(path: impl AsRef<Path>, options: ReadOptions) -> Result<String, FsError> {
    let bytes = read_file(path, options)?;
    String::from_utf8(bytes).map_err(|_| FsError::InvalidUtf8 {
        reason: "file contents are not valid UTF-8",
    })
}

/// Writes `bytes` to `path` according to `options`.
///
/// By default (`WriteOptions::default()`), creates the file if missing and
/// truncates any existing file. Rejects empty/NUL paths with
/// [`crate::fs::FsErrorCode::InvalidPath`]. `create_new + append` is the
/// exclusive-append combination and fails with `AlreadyExists` on an
/// existing file.
///
/// This is a direct, non-atomic write: an I/O failure mid-write can leave a
/// truncated or partially written destination file. Use [`write_file_atomic`]
/// when all-or-nothing replacement is required.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{FsErrorCode, ReadOptions, WriteOptions, read_file, write_file};
///
/// let dir = tempfile::tempdir().unwrap();
/// let path = dir.path().join("log.bin");
/// write_file(&path, b"ab", WriteOptions::default()).unwrap();
/// write_file(&path, b"cd", WriteOptions { append: true, ..Default::default() }).unwrap();
/// assert_eq!(read_file(&path, ReadOptions::default()).unwrap(), b"abcd");
///
/// let err = write_file(
///     &path,
///     b"x",
///     WriteOptions { create: true, create_new: true, append: true, ..Default::default() },
/// )
/// .unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::AlreadyExists);
/// ```
pub fn write_file(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
    options: WriteOptions,
) -> Result<(), FsError> {
    write_file_with_creation_mode(path, bytes, options, 0o666)
}

/// Like [`write_file`], with a Unix creation mode filtered by the process umask.
/// An existing file's permissions are not changed; Windows ignores the mode.
pub fn write_file_with_creation_mode(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
    options: WriteOptions,
    mode: u32,
) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    // Forwarded O_* bits must all be recognized on this platform;
    // unknown bits fail instead of being silently dropped (SEC-H4).
    let extra_flags = options.open_flags;
    if extra_flags & !crate::fs::fd::forwardable_open_flags_mask() != 0 {
        return Err(FsError::InvalidArgument {
            reason: "unrecognized file open flag bits",
        });
    }
    #[cfg(not(unix))]
    let _ = extra_flags;

    let mut open_opts = OpenOptions::new();
    open_opts
        .write(true)
        .create(options.create)
        .create_new(options.create_new)
        .append(options.append);
    // Truncate only after the opened fd is known to be a regular file.
    #[cfg(not(unix))]
    {
        open_opts.truncate(options.truncate && !options.append && !options.create_new);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(mode & 0o7777);
        // Always nonblocking+cloexec internally (the regular-file gate
        // below clears NONBLOCK), plus the caller's forwarded O_* bits
        // such as O_NOFOLLOW/O_SYNC/O_DSYNC (SEC-H4).
        let extra_i32 = libc::c_int::try_from(extra_flags).unwrap_or(0);
        open_opts.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | extra_i32);
    }
    #[cfg(not(unix))]
    let _ = mode;

    let mut file = open_with_creation_gate(
        &open_opts,
        path,
        options.create,
        options.create_new,
        extra_flags,
    )
    .map_err(|err| map_open_file_error(path, err))?;
    #[cfg(unix)]
    require_regular_then_prepare(
        &file,
        options.truncate && !options.append && !options.create_new,
    )?;
    file.write_all(bytes.as_ref()).map_err(map_io_error)?;
    Ok(())
}

/// Checked-mode [`read_file`]: identical limits and regular-file gate,
/// but the bytes are read from a handle-relative no-follow open (see
/// [`super::checked::open_checked_nofollow`]) so a symlink swapped in
/// after the caller's path check cannot redirect the read.
pub fn read_file_checked_nofollow(
    path: impl AsRef<Path>,
    options: ReadOptions,
) -> Result<Vec<u8>, FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    let file = super::checked::open_checked_nofollow(
        path,
        &super::checked::CheckedOpenOptions {
            read: true,
            nonblock: true,
            ..super::checked::CheckedOpenOptions::default()
        },
    )?;
    let meta = file.metadata().map_err(map_io_error)?;
    if meta.is_dir() {
        return Err(FsError::IsADirectory {
            source: io::Error::from(io::ErrorKind::IsADirectory),
        });
    }
    if !meta.is_file() {
        return Err(FsError::InvalidArgument {
            reason: "target path must be a regular file",
        });
    }
    clear_nonblock(&file)?;
    if let Some(max_bytes) = options.max_bytes {
        if meta.len() > max_bytes {
            return Err(FsError::TooLarge {
                limit: max_bytes,
                actual: Some(meta.len()),
            });
        }
        let mut buf = Vec::new();
        (&file)
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(map_io_error)?;
        if u64::try_from(buf.len()).unwrap_or(u64::MAX) > max_bytes {
            return Err(FsError::TooLarge {
                limit: max_bytes,
                actual: None,
            });
        }
        Ok(buf)
    } else {
        let mut buf = Vec::new();
        (&file).read_to_end(&mut buf).map_err(map_io_error)?;
        Ok(buf)
    }
}

/// Checked-mode [`write_file_with_creation_mode`]: identical option
/// semantics, but the write goes to a handle-relative no-follow open
/// (see [`super::checked::open_checked_nofollow`]). Truncation happens
/// only after the opened handle is proven a regular file.
pub fn write_file_checked_nofollow(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
    options: WriteOptions,
    mode: u32,
) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    if options.open_flags & !crate::fs::fd::forwardable_open_flags_mask() != 0 {
        return Err(FsError::InvalidArgument {
            reason: "unrecognized file open flag bits",
        });
    }
    let mut file = super::checked::open_checked_nofollow(
        path,
        &super::checked::CheckedOpenOptions {
            write: true,
            append: options.append,
            create: options.create,
            create_new: options.create_new,
            nonblock: cfg!(unix),
            mode: Some(mode),
            extra_flags: options.open_flags,
            ..super::checked::CheckedOpenOptions::default()
        },
    )?;
    require_regular_then_prepare(
        &file,
        options.truncate && !options.append && !options.create_new,
    )?;
    file.write_all(bytes.as_ref()).map_err(map_io_error)?;
    Ok(())
}

/// Writes UTF-8 `text` to `path` according to `options`.
///
/// Delegates to [`write_file`] with `text.as_ref().as_bytes()`.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{ReadOptions, WriteOptions, read_text_file, write_text_file};
///
/// let dir = tempfile::tempdir().unwrap();
/// let path = dir.path().join("note.txt");
/// write_text_file(&path, "vael:fs", WriteOptions::default()).unwrap();
/// assert_eq!(read_text_file(&path, ReadOptions::default()).unwrap(), "vael:fs");
/// ```
pub fn write_text_file(
    path: impl AsRef<Path>,
    text: impl AsRef<str>,
    options: WriteOptions,
) -> Result<(), FsError> {
    write_file(path, text.as_ref().as_bytes(), options)
}

/// Atomically writes `bytes` to `path` via a sibling temporary file.
///
/// Writes to a unique sibling file in `path`'s parent directory created with
/// `create_new(true)` and a random suffix from [`getrandom::fill`] (`0o600` on
/// Unix). Optionally calls `sync_all()` (`options.sync`, plus a best-effort
/// parent directory sync on Unix), closes the handle and unlinks the temporary
/// file via RAII on any failure without masking the original error, and commits
/// the file to `path`.
///
/// Rejects empty/NUL paths, trailing directory separators, `.`, and trailing
/// `/.` (`\.` on Windows) segments with [`crate::fs::FsErrorCode::InvalidPath`].
/// When `options.overwrite` is `false`, any existing entry at `path` (including
/// a symlink) fails with [`crate::fs::FsErrorCode::AlreadyExists`] without
/// clobbering the destination.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{
///     AtomicWriteOptions, FsErrorCode, ReadOptions, read_text_file, write_file_atomic,
/// };
///
/// let dir = tempfile::tempdir().unwrap();
/// let path = dir.path().join("config.json");
/// write_file_atomic(&path, b"{}", AtomicWriteOptions::default()).unwrap();
/// assert_eq!(read_text_file(&path, ReadOptions::default()).unwrap(), "{}");
///
/// let err = write_file_atomic(
///     &path,
///     b"{\"v\":2}",
///     AtomicWriteOptions { sync: true, overwrite: false },
/// )
/// .unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::AlreadyExists);
/// assert_eq!(read_text_file(&path, ReadOptions::default()).unwrap(), "{}");
/// ```
pub fn write_file_atomic(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
    options: AtomicWriteOptions,
) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    let encoded = path.as_os_str().as_encoded_bytes();
    if encoded.last().copied().is_some_and(is_path_sep) {
        return Err(FsError::InvalidPath {
            reason: "target path must not end with a directory separator",
            source: None,
        });
    }
    if encoded == b"." || has_trailing_dot_segment(path) {
        return Err(FsError::InvalidPath {
            reason: "target path must name a file, not '.'",
            source: None,
        });
    }
    if path.file_name().is_none() {
        return Err(FsError::InvalidPath {
            reason: "target path has no file name",
            source: None,
        });
    }

    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };

    if !options.overwrite {
        match fs::symlink_metadata(path) {
            Ok(_) => {
                return Err(FsError::AlreadyExists {
                    source: io::Error::from(io::ErrorKind::AlreadyExists),
                });
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(map_io_error(err)),
        }
    }

    // `guard` is bound before `file` and `file` is scoped below so the OS handle
    // closes before `guard` unlinks the temp file on any error return.
    let (mut guard, file) = create_unique_temp_file(parent)?;
    {
        let mut file = file;
        file.write_all(bytes.as_ref()).map_err(map_io_error)?;
        if options.sync {
            file.sync_all().map_err(map_io_error)?;
        }
    }

    if options.overwrite {
        if let Err(err) = fs::rename(guard.path(), path) {
            #[cfg(windows)]
            if err.kind() == io::ErrorKind::PermissionDenied
                && fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
            {
                return Err(FsError::IsADirectory {
                    source: io::Error::from(io::ErrorKind::IsADirectory),
                });
            }
            return Err(map_io_error(err));
        }
        guard.disarm();
    } else {
        super::parity::publish_exclusive(guard.path(), path)?;
    }

    // FS-10: propagate the directory flush error when `sync: true`.
    #[cfg(unix)]
    if options.sync {
        let dir = File::open(parent).map_err(map_io_error)?;
        dir.sync_all().map_err(map_io_error)?;
    }

    Ok(())
}

/// Checks whether `path` resolves to an existing filesystem entry.
///
/// Follows symbolic links (`stat` semantics). Returns `Ok(false)` **only** when
/// the operating system reports `NotFound`; permission errors, non-directory
/// intermediate path components, and invalid paths are returned as `Err`
/// instead of being swallowed.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{FsErrorCode, WriteOptions, exists, write_text_file};
///
/// let dir = tempfile::tempdir().unwrap();
/// let path = dir.path().join("present.txt");
/// assert!(!exists(&path).unwrap());
///
/// write_text_file(&path, "ok", WriteOptions::default()).unwrap();
/// assert!(exists(&path).unwrap());
///
/// let err = exists("").unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::InvalidPath);
/// ```
pub fn exists(path: impl AsRef<Path>) -> Result<bool, FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    match fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            // On Windows, traversing through a regular file (e.g. `real.txt\child`)
            // fails with `ERROR_PATH_NOT_FOUND` (`NotFound`) instead of `NotADirectory`.
            // Note: Node's `existsSync` never-throws contract (NFS-25) is
            // enforced at the JS facade, which maps every failure here to
            // `false`; this Rust API keeps surfacing `NotADirectory` /
            // `PermissionDenied` for `vael:fs` callers.
            #[cfg(windows)]
            for anc in path.ancestors().skip(1) {
                if anc.as_os_str().is_empty() {
                    continue;
                }
                match fs::metadata(anc) {
                    Ok(meta) if meta.is_file() => {
                        return Err(FsError::NotADirectory {
                            source: io::Error::from(io::ErrorKind::NotADirectory),
                        });
                    }
                    Ok(_) => break,
                    Err(_) => {}
                }
            }
            Ok(false)
        }
        Err(err) => Err(map_io_error(err)),
    }
}

/// Returns metadata for `path`, following symbolic links.
///
/// Fails with [`crate::fs::FsErrorCode::NotFound`] if `path` or a symbolic link
/// target does not exist.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{FsErrorCode, WriteOptions, stat, write_file};
///
/// let dir = tempfile::tempdir().unwrap();
/// let path = dir.path().join("item.bin");
/// write_file(&path, b"12345", WriteOptions::default()).unwrap();
///
/// let info = stat(&path).unwrap();
/// assert!(info.is_file);
/// assert!(!info.is_symlink);
/// assert_eq!(info.size, 5);
///
/// let err = stat(dir.path().join("missing")).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::NotFound);
/// ```
pub fn stat(path: impl AsRef<Path>) -> Result<FileInfo, FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    let meta = fs::metadata(path).map_err(map_io_error)?;
    Ok(file_info_from_metadata(&meta))
}

/// Returns metadata for `path` without following symbolic links.
///
/// When `path` is a symbolic link (even a dangling one), `info.is_symlink` is
/// `true`. Trailing directory separators on non-root paths are stripped before
/// inspecting metadata so `lstat("link/")` inspects the symlink itself rather
/// than resolving through it, and trailing `/.` (`\.` on Windows) segments are
/// rejected with [`crate::fs::FsErrorCode::InvalidPath`].
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{FsErrorCode, lstat};
///
/// let dir = tempfile::tempdir().unwrap();
/// let info = lstat(dir.path()).unwrap();
/// assert!(info.is_directory);
///
/// let err = lstat(dir.path().join("missing")).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::NotFound);
/// ```
pub fn lstat(path: impl AsRef<Path>) -> Result<FileInfo, FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    let path = normalize_no_follow_path(path)?;

    let meta = fs::symlink_metadata(path.as_ref()).map_err(map_io_error)?;
    Ok(file_info_from_metadata(&meta))
}

/// Classifies a directory entry without following links.
///
/// On Windows, `is_symlink_or_reparse` treats directory junctions and other
/// reparse points as links so recursive walks never descend into them. The
/// metadata read is `symlink_metadata`, matching `cp`, and does not follow the
/// reparse point.
fn dir_entry_from_std(entry: fs::DirEntry) -> Result<DirEntry, FsError> {
    // Node decodes names as UTF-8 with replacement characters; one
    // non-UTF-8 entry must not fail the whole listing (NFS-24).
    let name = entry.file_name().to_string_lossy().into_owned();
    let file_type = entry.file_type().map_err(map_io_error)?;
    let is_link = dir_entry_is_link(&entry, &file_type)?;
    Ok(DirEntry {
        name,
        is_file: !is_link && file_type.is_file(),
        is_directory: !is_link && file_type.is_dir(),
        is_symlink: is_link,
    })
}

fn dir_entry_is_link(entry: &fs::DirEntry, file_type: &fs::FileType) -> Result<bool, FsError> {
    #[cfg(windows)]
    {
        let _ = file_type;
        let meta = fs::symlink_metadata(entry.path()).map_err(map_io_error)?;
        Ok(is_symlink_or_reparse(&meta))
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        Ok(file_type.is_symlink())
    }
}

/// Lists direct entries in the directory at `path` in operating-system
/// order (NFS-09; Node makes no ordering guarantee for `readdir`).
///
/// Does not include `.` or `..` and does not follow symbolic links. On Windows,
/// directory junctions and other reparse points are classified as symbolic links
/// (not directories) via `is_symlink_or_reparse`, so callers do not treat them
/// as descendable directories. Names that are not valid UTF-8 are decoded with
/// U+FFFD replacement characters, matching Node's default string decoding, so
/// one legacy entry does not fail the whole listing (NFS-24).
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{FsErrorCode, WriteOptions, read_dir, write_file};
///
/// let dir = tempfile::tempdir().unwrap();
/// write_file(dir.path().join("b.txt"), b"", WriteOptions::default()).unwrap();
/// write_file(dir.path().join("a.txt"), b"", WriteOptions::default()).unwrap();
///
/// let entries = read_dir(dir.path()).unwrap();
/// let mut names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
/// names.sort_unstable();
/// assert_eq!(names, ["a.txt", "b.txt"]);
///
/// let err = read_dir(dir.path().join("a.txt")).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::NotADirectory);
/// ```
pub fn read_dir(path: impl AsRef<Path>) -> Result<Vec<DirEntry>, FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    let iter = fs::read_dir(path).map_err(map_io_error)?;
    let mut entries = Vec::new();

    for item in iter {
        entries.push(dir_entry_from_std(item.map_err(map_io_error)?)?);
    }

    Ok(entries)
}

fn path_to_utf8(path: &Path) -> Result<String, FsError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(FsError::InvalidUtf8 {
            reason: "path is not valid UTF-8",
        })
}

/// Rewrites `/` to the platform separator on Windows so a root supplied as
/// `foo/bar` cannot later join into mixed `foo/bar\sub`.
fn normalize_separators(path: &str) -> Cow<'_, str> {
    #[cfg(windows)]
    {
        if path.contains('/') {
            Cow::Owned(path.replace('/', "\\"))
        } else {
            Cow::Borrowed(path)
        }
    }
    #[cfg(not(windows))]
    {
        Cow::Borrowed(path)
    }
}

fn join_platform(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        return name.to_owned();
    }
    let parent = normalize_separators(parent);
    let needs_sep = !parent.ends_with('/') && !(cfg!(windows) && parent.ends_with('\\'));
    let mut out = String::with_capacity(parent.len() + usize::from(needs_sep) + name.len());
    out.push_str(&parent);
    if needs_sep {
        out.push(std::path::MAIN_SEPARATOR);
    }
    out.push_str(name);
    out
}

pub(crate) fn system_time_from_unix_secs(secs: f64) -> Result<SystemTime, FsError> {
    if !secs.is_finite() {
        return Err(FsError::InvalidArgument {
            reason: "timestamp must be a finite number of Unix seconds",
        });
    }
    // Well inside `SystemTime` on Unix and Windows, and rejects infinities already.
    const MAX_SECS: f64 = 1e11;
    if secs.abs() > MAX_SECS {
        return Err(FsError::InvalidArgument {
            reason: "timestamp is outside the representable range",
        });
    }
    let negative = secs < 0.0;
    let abs = secs.abs();
    let mut whole = abs.trunc() as u64;
    let mut nanos = (abs.fract() * 1_000_000_000.0).round() as u32;
    if nanos >= 1_000_000_000 {
        nanos -= 1_000_000_000;
        whole = whole.saturating_add(1);
    }
    let duration = Duration::new(whole, nanos);
    let time = if negative {
        UNIX_EPOCH.checked_sub(duration)
    } else {
        UNIX_EPOCH.checked_add(duration)
    };
    time.ok_or(FsError::InvalidArgument {
        reason: "timestamp is outside the representable range",
    })
}

pub(crate) fn open_for_utimes(path: &Path) -> Result<File, FsError> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
        };
        OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .map_err(map_io_error)
    }
    #[cfg(not(windows))]
    match OpenOptions::new().write(true).open(path) {
        Ok(file) => Ok(file),
        Err(err) => {
            // A read-only Unix open still lets futimens succeed for entries
            // owned by this process. Windows uses explicit attribute access above.
            let retry = err.kind() == io::ErrorKind::PermissionDenied
                || err.kind() == io::ErrorKind::IsADirectory
                || fs::symlink_metadata(path)
                    .is_ok_and(|meta| meta.is_dir() || meta.permissions().readonly());
            if retry && let Ok(file) = OpenOptions::new().read(true).open(path) {
                return Ok(file);
            }
            Err(map_open_file_error(path, err))
        }
    }
}

/// Sets the access and modification times of `path`, following symbolic links.
///
/// `atime_secs` and `mtime_secs` are Unix timestamps in seconds. Fractional
/// seconds and pre-epoch (negative) timestamps are accepted. Non-finite values
/// fail with [`crate::fs::FsErrorCode::InvalidArgument`].
///
/// Windows uses write-attributes access and directory backup semantics. Unix
/// retries read-only open for owned directories and readonly files.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{WriteOptions, stat, utimes, write_file};
///
/// let dir = tempfile::tempdir().unwrap();
/// let path = dir.path().join("stamp.txt");
/// write_file(&path, b"x", WriteOptions::default()).unwrap();
/// utimes(&path, 1_700_000_000.0, 1_700_000_000.0).unwrap();
/// let info = stat(&path).unwrap();
/// assert!(info.modified_ms.unwrap() >= 1_699_999_000_000);
/// ```
pub fn utimes(path: impl AsRef<Path>, atime_secs: f64, mtime_secs: f64) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    let atime = system_time_from_unix_secs(atime_secs)?;
    let mtime = system_time_from_unix_secs(mtime_secs)?;
    let file = open_for_utimes(path)?;
    let times = fs::FileTimes::new().set_accessed(atime).set_modified(mtime);
    file.set_times(times).map_err(map_io_error)
}

struct ReadDirBudget {
    max_depth: usize,
    remaining: usize,
}

fn push_recursive_entry(
    out: &mut Vec<RecursiveDirEntry>,
    entry: &DirEntry,
    parent_path: &str,
    rel_parent: &str,
    budget: &mut ReadDirBudget,
) -> Result<(), FsError> {
    if budget.remaining == 0 {
        return Err(FsError::InvalidArgument {
            reason: "readdir recursive exceeded maximum entry count",
        });
    }
    budget.remaining -= 1;
    out.push(RecursiveDirEntry {
        name: entry.name.clone(),
        relative_path: join_platform(rel_parent, &entry.name),
        parent_path: parent_path.to_owned(),
        is_file: entry.is_file,
        is_directory: entry.is_directory,
        is_symlink: entry.is_symlink,
    });
    Ok(())
}

/// Reads one directory without first materializing an unbounded listing.
///
/// The iterator is consumed one entry at a time. As soon as another entry would
/// exceed `remaining`, the walk fails and the extra name is dropped. A directory
/// that fits is sorted before it is returned so emission order stays lexical.
fn read_dir_bounded(dir: &Path, remaining: usize) -> Result<Vec<DirEntry>, FsError> {
    let iter = fs::read_dir(dir).map_err(map_io_error)?;
    let mut entries = Vec::new();
    for item in iter {
        if entries.len() >= remaining {
            return Err(FsError::InvalidArgument {
                reason: "readdir recursive exceeded maximum entry count",
            });
        }
        entries.push(dir_entry_from_std(item.map_err(map_io_error)?)?);
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn walk_dir_recursive(
    dir: &Path,
    parent_display: &str,
    rel_parent: &str,
    depth: usize,
    budget: &mut ReadDirBudget,
    out: &mut Vec<RecursiveDirEntry>,
) -> Result<(), FsError> {
    if depth > budget.max_depth {
        return Err(FsError::InvalidArgument {
            reason: "readdir recursive exceeded maximum directory depth",
        });
    }
    let entries = read_dir_bounded(dir, budget.remaining)?;
    for entry in entries {
        let relative_path = join_platform(rel_parent, &entry.name);
        push_recursive_entry(out, &entry, parent_display, rel_parent, budget)?;
        // Never follow directory symlinks or Windows junctions. `is_symlink` is
        // set from `is_symlink_or_reparse`, so a junction cannot be descended.
        if entry.is_directory && !entry.is_symlink {
            let child = dir.join(&entry.name);
            let child_parent = join_platform(parent_display, &entry.name);
            walk_dir_recursive(
                &child,
                &child_parent,
                &relative_path,
                depth + 1,
                budget,
                out,
            )?;
        }
    }
    Ok(())
}

/// Lists `path` and its subdirectories in sorted lexical order.
///
/// Each directory's entries are emitted before that directory is descended
/// into (pre-order). Directory symbolic links and Windows junctions are included
/// but never followed, so cycles cannot loop. Fails with
/// [`crate::fs::FsErrorCode::InvalidArgument`] if the walk would exceed
/// [`MAX_READDIR_DEPTH`] or [`MAX_READDIR_ENTRIES`]. Relative paths and
/// `parent_path` use the platform separator, including when `path` was supplied
/// with `/` on Windows.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{MkdirOptions, WriteOptions, mkdir, read_dir_recursive, write_file};
///
/// let dir = tempfile::tempdir().unwrap();
/// let sub = dir.path().join("sub");
/// mkdir(&sub, MkdirOptions::default()).unwrap();
/// write_file(sub.join("b.txt"), b"", WriteOptions::default()).unwrap();
/// write_file(dir.path().join("a.txt"), b"", WriteOptions::default()).unwrap();
///
/// let entries = read_dir_recursive(dir.path()).unwrap();
/// let rel: Vec<&str> = entries.iter().map(|e| e.relative_path.as_str()).collect();
/// let nested = format!("sub{}b.txt", std::path::MAIN_SEPARATOR);
/// assert_eq!(rel, ["a.txt", "sub", nested.as_str()]);
/// ```
pub fn read_dir_recursive(path: impl AsRef<Path>) -> Result<Vec<RecursiveDirEntry>, FsError> {
    read_dir_recursive_with_limits(path, MAX_READDIR_DEPTH, MAX_READDIR_ENTRIES)
}

/// Lists `path` with explicit descent and entry caps.
///
/// `max_depth` is the deepest descent permitted below `path`. The listing of
/// `path` itself is depth 0; entering a child is depth 1. `max_entries` is the
/// maximum number of entries returned. Each directory is read incrementally and
/// rejected as soon as another entry would exceed the remaining budget, before
/// that directory is fully materialized. A directory that fits is then sorted by
/// name. Directory symbolic links and Windows junctions are listed and never
/// descended into. `parent_path` uses the platform separator.
///
/// [`read_dir_recursive`] calls this with [`MAX_READDIR_DEPTH`] and
/// [`MAX_READDIR_ENTRIES`].
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{
///     FsErrorCode, MkdirOptions, WriteOptions, mkdir, read_dir_recursive_with_limits, write_file,
/// };
///
/// let dir = tempfile::tempdir().unwrap();
/// write_file(dir.path().join("a.txt"), b"", WriteOptions::default()).unwrap();
/// write_file(dir.path().join("b.txt"), b"", WriteOptions::default()).unwrap();
/// mkdir(dir.path().join("sub"), MkdirOptions::default()).unwrap();
///
/// let entries = read_dir_recursive_with_limits(dir.path(), 2, 8).unwrap();
/// assert_eq!(entries.len(), 3);
///
/// let err = read_dir_recursive_with_limits(dir.path(), 2, 1).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::InvalidArgument);
/// ```
pub fn read_dir_recursive_with_limits(
    path: impl AsRef<Path>,
    max_depth: usize,
    max_entries: usize,
) -> Result<Vec<RecursiveDirEntry>, FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    let root = normalize_separators(&path_to_utf8(path)?).into_owned();
    let mut out = Vec::new();
    let mut budget = ReadDirBudget {
        max_depth,
        remaining: max_entries,
    };
    walk_dir_recursive(path, &root, "", 0, &mut budget, &mut out)?;
    Ok(out)
}

/// Creates a directory at `path`.
///
/// When `options.recursive` is `false`, creates a single directory and fails
/// with [`crate::fs::FsErrorCode::AlreadyExists`] if it already exists or
/// [`crate::fs::FsErrorCode::NotFound`] if its parent is missing. When
/// `options.recursive` is `true`, creates missing parents and succeeds if the
/// directory already exists.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{FsErrorCode, MkdirOptions, exists, mkdir};
///
/// let dir = tempfile::tempdir().unwrap();
/// let nested = dir.path().join("a/b/c");
///
/// let err = mkdir(&nested, MkdirOptions::default()).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::NotFound);
///
/// mkdir(&nested, MkdirOptions { recursive: true }).unwrap();
/// assert!(exists(&nested).unwrap());
/// ```
pub fn mkdir(path: impl AsRef<Path>, options: MkdirOptions) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    let _gate = super::creation_gate();

    if options.recursive {
        fs::create_dir_all(path).map_err(map_io_error)
    } else {
        fs::create_dir(path).map_err(map_io_error)
    }
}

/// Removes a file, symbolic link, or directory at `path`.
///
/// Never follows symbolic links: trailing directory separators on non-root
/// paths are stripped before inspecting metadata so `remove("link/", ...)`
/// unlinks the symlink itself without touching its target, even when
/// `options.recursive` is `true`. Trailing `/.` (`\.` on Windows) segments are
/// rejected with [`crate::fs::FsErrorCode::InvalidPath`].
///
/// When `options.recursive` is `false`, removes files, symlinks, and empty
/// directories; non-empty directories fail with
/// [`crate::fs::FsErrorCode::DirectoryNotEmpty`]. When `options.recursive` is
/// `true`, recursively removes directory trees without following symlinks.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{
///     FsErrorCode, MkdirOptions, RemoveOptions, WriteOptions, exists, mkdir, remove, write_file,
/// };
///
/// let dir = tempfile::tempdir().unwrap();
/// let sub = dir.path().join("sub");
/// mkdir(&sub, MkdirOptions::default()).unwrap();
/// write_file(sub.join("f.txt"), b"x", WriteOptions::default()).unwrap();
///
/// let err = remove(&sub, RemoveOptions::default()).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::DirectoryNotEmpty);
///
/// remove(&sub, RemoveOptions { recursive: true }).unwrap();
/// assert!(!exists(&sub).unwrap());
/// ```
pub fn remove(path: impl AsRef<Path>, options: RemoveOptions) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    let path = normalize_no_follow_path(path)?;
    let path = path.as_ref();

    let meta = fs::symlink_metadata(path).map_err(map_io_error)?;
    let file_type = meta.file_type();

    if file_type.is_symlink() {
        return remove_symlink_entry(path, &file_type).map_err(map_io_error);
    }

    if file_type.is_dir() {
        if options.recursive {
            return fs::remove_dir_all(path).map_err(map_io_error);
        }
        return fs::remove_dir(path).map_err(map_io_error);
    }

    fs::remove_file(path).map_err(map_io_error)
}

/// Renames or moves a file or directory from `from` to `to`.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{
///     FsErrorCode, ReadOptions, WriteOptions, exists, read_text_file, rename, write_text_file,
/// };
///
/// let dir = tempfile::tempdir().unwrap();
/// let src = dir.path().join("old.txt");
/// let dst = dir.path().join("new.txt");
/// write_text_file(&src, "moved", WriteOptions::default()).unwrap();
///
/// rename(&src, &dst).unwrap();
/// assert!(!exists(&src).unwrap());
/// assert_eq!(read_text_file(&dst, ReadOptions::default()).unwrap(), "moved");
///
/// let err = rename(&src, &dst).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::NotFound);
/// ```
pub fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> Result<(), FsError> {
    let from = from.as_ref();
    let to = to.as_ref();
    validate_path(from)?;
    validate_path(to)?;

    fs::rename(from, to).map_err(map_io_error)
}

/// Permissions for a copy destination: the source's `0o777` bits only.
///
/// FS-01: setuid/setgid/sticky bits are never propagated to the copy, matching
/// `cp(1)` without `-p` and this crate's archive extractor. The full
/// `Permissions` object carries `S_ISUID`/`S_ISGID` on Unix, so it must be
/// masked before `set_permissions`.
#[cfg(unix)]
fn stripped_copy_permissions(meta: &fs::Metadata) -> fs::Permissions {
    use std::os::unix::fs::PermissionsExt as _;
    fs::Permissions::from_mode(meta.permissions().mode() & 0o777)
}

/// Non-Unix copy permissions (no special bits exist in `Permissions` there).
#[cfg(not(unix))]
fn stripped_copy_permissions(meta: &fs::Metadata) -> fs::Permissions {
    meta.permissions()
}

/// Copies a regular file from `from` to `to` according to `options`.
///
/// Fails with [`crate::fs::FsErrorCode::IsADirectory`] if `from` resolves to a
/// directory.
///
/// * When `options.overwrite` is `false` (the default), opens `to` with
///   `create_new(true)` to prevent TOCTOU clobbering and fails with
///   [`crate::fs::FsErrorCode::AlreadyExists`] if `to` already exists. On Unix,
///   the destination file is created with mode `(src_mode & 0o777) | 0o200`
///   before copying bytes, then updated to `src`'s permissions; on partial
///   write failure the newly created `to` is closed and removed via RAII.
/// * When `options.overwrite` is `true`, if `from` and `to` resolve to the
///   same underlying file (same `(dev, ino)` on Unix, matching volume serial
///   and file index on Windows, or matching canonical paths elsewhere), returns
///   `Ok(())` as a safe no-op without truncating.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{
///     CopyOptions, FsErrorCode, ReadOptions, WriteOptions, copy_file, read_text_file,
///     write_text_file,
/// };
///
/// let dir = tempfile::tempdir().unwrap();
/// let src = dir.path().join("src.txt");
/// let dst = dir.path().join("dst.txt");
/// write_text_file(&src, "v1", WriteOptions::default()).unwrap();
///
/// copy_file(&src, &dst, CopyOptions::default()).unwrap();
/// assert_eq!(read_text_file(&dst, ReadOptions::default()).unwrap(), "v1");
///
/// write_text_file(&src, "v2", WriteOptions::default()).unwrap();
/// let err = copy_file(&src, &dst, CopyOptions::default()).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::AlreadyExists);
///
/// copy_file(&src, &dst, CopyOptions { overwrite: true }).unwrap();
/// assert_eq!(read_text_file(&dst, ReadOptions::default()).unwrap(), "v2");
/// ```
pub fn copy_file(
    from: impl AsRef<Path>,
    to: impl AsRef<Path>,
    options: CopyOptions,
) -> Result<(), FsError> {
    let from = from.as_ref();
    let to = to.as_ref();
    validate_path(from)?;
    validate_path(to)?;

    // FS-05: non-blocking open so a FIFO source is rejected by the
    // regular-file check below instead of blocking in `open(2)`.
    let mut src_opts = OpenOptions::new();
    src_opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        src_opts.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let mut src = src_opts
        .open(from)
        .map_err(|err| map_open_file_error(from, err))?;
    let src_meta = src.metadata().map_err(map_io_error)?;
    if src_meta.is_dir() {
        return Err(FsError::IsADirectory {
            source: io::Error::from(io::ErrorKind::IsADirectory),
        });
    }
    if !src_meta.file_type().is_file() {
        return Err(FsError::InvalidArgument {
            reason: "copy_file only supports regular files",
        });
    }

    if options.overwrite {
        if is_same_file(from, Some(&src), &src_meta, to)? {
            return Ok(());
        }
        let existed = match fs::symlink_metadata(to) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err(FsError::InvalidPath {
                        reason: "copy_file destination must not be a symbolic link",
                        source: None,
                    });
                }
                if meta.is_dir() {
                    return Err(FsError::IsADirectory {
                        source: io::Error::from(io::ErrorKind::IsADirectory),
                    });
                }
                true
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(map_io_error(err)),
        };

        let mut dst_opts = OpenOptions::new();
        dst_opts.write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            dst_opts.mode((src_meta.mode() & 0o777) | 0o200);
            dst_opts.custom_flags(unix_o_nofollow() | libc::O_NONBLOCK | libc::O_CLOEXEC);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES,
            };
            // `File::metadata` calls `GetFileInformationByHandle`, which requires
            // `FILE_READ_ATTRIBUTES` (`0x0080`) on write-only Windows handles.
            dst_opts.access_mode(FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES);
            dst_opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }

        let mut dst = {
            let _gate = super::creation_gate();
            dst_opts
                .open(to)
                .map_err(|err| map_copy_dest_open_error(to, err))?
        };
        let dst_meta = dst.metadata().map_err(map_io_error)?;
        if is_symlink_or_reparse(&dst_meta) {
            return Err(FsError::InvalidPath {
                reason: "copy_file destination must not be a symbolic link",
                source: None,
            });
        }
        if dst_meta.is_dir() {
            return Err(FsError::IsADirectory {
                source: io::Error::from(io::ErrorKind::IsADirectory),
            });
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if src_meta.dev() == dst_meta.dev() && src_meta.ino() == dst_meta.ino() {
                return Ok(());
            }
        }
        #[cfg(windows)]
        if windows_same_file_handles(&src, &dst).map_err(map_io_error)? {
            return Ok(());
        }

        let mut guard = if existed {
            None
        } else {
            Some(FileCleanupGuard::new(to.to_path_buf()))
        };
        dst.set_len(0).map_err(map_io_error)?;
        io::copy(&mut src, &mut dst).map_err(map_io_error)?;
        if let Err(err) = dst.set_permissions(stripped_copy_permissions(&src_meta))
            && err.kind() != io::ErrorKind::Unsupported
        {
            return Err(map_io_error(err));
        }
        if let Some(ref mut g) = guard {
            g.disarm();
        }
        return Ok(());
    }

    let mut dst_opts = OpenOptions::new();
    dst_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        dst_opts.mode((src_meta.mode() & 0o777) | 0o200);
    }

    let dst = {
        let _gate = super::creation_gate();
        dst_opts
            .open(to)
            .map_err(|err| map_open_file_error(to, err))?
    };
    let mut guard = FileCleanupGuard::new(to.to_path_buf());
    {
        let mut dst = dst;
        io::copy(&mut src, &mut dst).map_err(map_io_error)?;
        if let Err(err) = dst.set_permissions(stripped_copy_permissions(&src_meta))
            && err.kind() != io::ErrorKind::Unsupported
        {
            return Err(map_io_error(err));
        }
    }
    guard.disarm();
    Ok(())
}

/// Resolves the canonical, absolute filesystem path for `path`, following all
/// symbolic links and normalizing `.` and `..` components.
///
/// # Example
///
/// ```
/// use vaeljs_std::fs::{FsErrorCode, WriteOptions, realpath, write_file};
///
/// let dir = tempfile::tempdir().unwrap();
/// let file = dir.path().join("target.txt");
/// write_file(&file, b"ok", WriteOptions::default()).unwrap();
///
/// let via_dot = dir.path().join("./target.txt");
/// assert_eq!(realpath(&via_dot).unwrap(), realpath(&file).unwrap());
///
/// let err = realpath(dir.path().join("missing")).unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::NotFound);
/// ```
pub fn realpath(path: impl AsRef<Path>) -> Result<PathBuf, FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    let resolved = fs::canonicalize(path).map_err(map_io_error)?;
    super::parity::path_string(&resolved)?;
    Ok(resolved)
}

/// Checks caller accessibility for `path` against a bitmask of [`F_OK`],
/// [`R_OK`], [`W_OK`], and [`X_OK`].
///
/// On Unix this is the kernel's own `faccessat(AT_EACCESS)` probe (NFS-01),
/// so ownership, group membership, ACLs, and the caller's effective identity
/// are honoured exactly as the OS evaluates them. Other platforms fall back
/// to open-based probes per entry kind.
pub fn access(path: impl AsRef<Path>, mode: u32) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    if (mode & !(F_OK | R_OK | W_OK | X_OK)) != 0 {
        return Err(FsError::InvalidArgument {
            reason: "invalid access mode flags",
        });
    }

    #[cfg(unix)]
    {
        access_unix(path, mode)
    }

    #[cfg(not(unix))]
    access_fallback(path, mode)
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn access_unix(path: &Path, mode: u32) -> Result<(), FsError> {
    use std::os::unix::ffi::OsStrExt;
    let mut bytes = path.as_os_str().as_bytes().to_vec();
    bytes.push(0);
    let c_path = std::ffi::CStr::from_bytes_with_nul(&bytes).map_err(|_| FsError::InvalidPath {
        reason: "path must not contain a NUL byte",
        source: None,
    })?;
    // SAFETY: `c_path` is NUL-terminated for the call and `AT_FDCWD` needs no
    // borrowed descriptor. `faccessat` with `AT_EACCESS` consults the real
    // effective identity, matching `access(2)` semantics in Node/libuv.
    let rc = unsafe {
        libc::faccessat(
            libc::AT_FDCWD,
            c_path.as_ptr(),
            mode as libc::c_int,
            libc::AT_EACCESS,
        )
    };
    if rc != 0 {
        return Err(map_io_error(io::Error::last_os_error()));
    }
    Ok(())
}

#[cfg(not(unix))]
fn access_fallback(path: &Path, mode: u32) -> Result<(), FsError> {
    let meta = fs::metadata(path).map_err(map_io_error)?;
    if mode == F_OK {
        return Ok(());
    }

    if (mode & R_OK) != 0 {
        if meta.is_file() {
            File::open(path).map_err(map_io_error)?;
        } else if meta.is_dir() {
            fs::read_dir(path).map_err(map_io_error)?;
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if (meta.mode() & 0o444) == 0 {
                    return Err(FsError::PermissionDenied {
                        source: io::Error::from(io::ErrorKind::PermissionDenied),
                    });
                }
            }
        }
    }

    if (mode & W_OK) != 0 {
        // Windows (libuv `_waccess` parity): a read-only file fails W_OK
        // even when an elevated caller could still open it for writing.
        if meta.permissions().readonly() {
            return Err(FsError::PermissionDenied {
                source: io::Error::from(io::ErrorKind::PermissionDenied),
            });
        }
        if meta.is_file() {
            OpenOptions::new()
                .write(true)
                .open(path)
                .map_err(map_io_error)?;
        }
    }

    if (mode & X_OK) != 0 {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (meta.mode() & 0o111) == 0 {
                return Err(FsError::PermissionDenied {
                    source: io::Error::from(io::ErrorKind::PermissionDenied),
                });
            }
        }
    }

    Ok(())
}

/// Creates a symbolic link at `link_path` pointing to `target`.
///
/// On Unix, `kind` is ignored and a standard POSIX symlink is created.
/// On Windows, `kind` selects file vs directory symlink creation.
pub fn symlink(
    target: impl AsRef<Path>,
    link_path: impl AsRef<Path>,
    kind: SymlinkKind,
) -> Result<(), FsError> {
    let target = target.as_ref();
    let link_path = link_path.as_ref();
    validate_path(target)?;
    validate_path(link_path)?;
    let _gate = super::creation_gate();

    #[cfg(unix)]
    {
        let _ = kind;
        std::os::unix::fs::symlink(target, link_path).map_err(map_io_error)
    }

    #[cfg(windows)]
    {
        match kind {
            SymlinkKind::File => {
                std::os::windows::fs::symlink_file(target, link_path).map_err(map_io_error)
            }
            SymlinkKind::Dir | SymlinkKind::Junction => {
                std::os::windows::fs::symlink_dir(target, link_path).map_err(map_io_error)
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link_path, kind);
        Err(FsError::unsupported(
            "symbolic links are not supported on this platform",
        ))
    }
}

/// Reads the target of the symbolic link at `path` as a UTF-8 string.
pub fn readlink(path: impl AsRef<Path>) -> Result<String, FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    let target = fs::read_link(path).map_err(map_io_error)?;
    target
        .into_os_string()
        .into_string()
        .map_err(|_| FsError::InvalidUtf8 {
            reason: "symbolic link target is not valid UTF-8",
        })
}

/// Changes permissions of `path` to `mode`.
///
/// On Unix, applies `mode & 0o7777`. On Windows, sets or clears the read-only
/// attribute based on owner write permission (`mode & 0o200 == 0`).
pub fn chmod(path: impl AsRef<Path>, mode: u32) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(mode & 0o7777);
        fs::set_permissions(path, perms).map_err(map_io_error)
    }

    #[cfg(not(unix))]
    {
        let mut perms = fs::metadata(path).map_err(map_io_error)?.permissions();
        perms.set_readonly((mode & 0o200) == 0);
        fs::set_permissions(path, perms).map_err(map_io_error)
    }
}

#[allow(dead_code)]
fn path_c_string(path: &Path) -> Result<std::ffi::CString, FsError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| FsError::InvalidPath {
            reason: "path must not contain a NUL byte",
            source: None,
        })
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(FsError::unsupported("byte paths"))
    }
}

/// Changes ownership of the symlink at `path` itself, without following it.
#[allow(unsafe_code)]
pub fn lchown(path: impl AsRef<Path>, uid: Option<u32>, gid: Option<u32>) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    if uid == Some(u32::MAX) || gid == Some(u32::MAX) {
        return Err(FsError::InvalidArgument {
            reason: "ownership ID out of range",
        });
    }
    #[cfg(unix)]
    {
        let c_path = path_c_string(path)?;
        // SAFETY: `c_path` is NUL-terminated for the call; `lchown` never
        // follows the terminal symlink.
        let rc = unsafe {
            libc::lchown(
                c_path.as_ptr(),
                uid.unwrap_or(u32::MAX) as libc::uid_t,
                gid.unwrap_or(u32::MAX) as libc::gid_t,
            )
        };
        if rc != 0 {
            return Err(map_io_error(io::Error::last_os_error()));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (uid, gid);
        if uid.is_none() && gid.is_none() {
            // Confirm the entry exists so missing targets still fail.
            let _gate = fs::symlink_metadata(path).map_err(map_io_error)?;
            Ok(())
        } else {
            Err(FsError::unsupported("ownership"))
        }
    }
}

/// Changes permissions of the symlink at `path` itself, without following it.
/// Linux reports `ENOSYS` for symlinks, matching libuv.
#[allow(unsafe_code)]
pub fn lchmod(path: impl AsRef<Path>, mode: u32) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    #[cfg(unix)]
    {
        let c_path = path_c_string(path)?;
        // SAFETY: `c_path` is NUL-terminated for the call; the
        // `AT_SYMLINK_NOFOLLOW` flag targets the link itself.
        let rc = unsafe {
            libc::fchmodat(
                libc::AT_FDCWD,
                c_path.as_ptr(),
                (mode & 0o7777) as libc::mode_t,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 {
            return Err(map_io_error(io::Error::last_os_error()));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        Err(FsError::unsupported("lchmod"))
    }
}

/// Sets access/modification times of the symlink at `path` itself, without
/// following it. Times are Unix seconds (fractional and pre-epoch allowed).
#[allow(unsafe_code)]
pub fn lutimes(path: impl AsRef<Path>, atime_secs: f64, mtime_secs: f64) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    #[cfg(unix)]
    {
        let atime = system_time_from_unix_secs(atime_secs)?;
        let mtime = system_time_from_unix_secs(mtime_secs)?;
        fn to_timespec(t: std::time::SystemTime) -> libc::timespec {
            match t.duration_since(std::time::UNIX_EPOCH) {
                Ok(d) => libc::timespec {
                    tv_sec: d.as_secs() as libc::time_t,
                    tv_nsec: d.subsec_nanos() as libc::c_long,
                },
                Err(e) => {
                    let d = e.duration();
                    let secs = d.as_secs() as libc::time_t;
                    let nsec = d.subsec_nanos() as libc::c_long;
                    if nsec == 0 {
                        libc::timespec {
                            tv_sec: -secs,
                            tv_nsec: 0,
                        }
                    } else {
                        libc::timespec {
                            tv_sec: -secs - 1,
                            tv_nsec: 1_000_000_000 - nsec,
                        }
                    }
                }
            }
        }
        let c_path = path_c_string(path)?;
        let times = [to_timespec(atime), to_timespec(mtime)];
        // SAFETY: `c_path` is NUL-terminated and `times` outlives the call.
        let rc = unsafe {
            libc::utimensat(
                libc::AT_FDCWD,
                c_path.as_ptr(),
                times.as_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 {
            return Err(map_io_error(io::Error::last_os_error()));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (atime_secs, mtime_secs);
        Err(FsError::unsupported("lutimes"))
    }
}

/// Filesystem type ID from a `statfs` result.
///
/// `f_type` is a plain integer only on Linux and macOS/iOS; the BSDs
/// carry a type *name* string there, so they report `0` (unknown).
#[cfg(unix)]
const fn statfs_f_type(st: &libc::statfs) -> u64 {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
    {
        st.f_type as u64
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios")))]
    {
        let _ = st;
        0
    }
}

/// Returns filesystem statistics for `path`, mirroring Node's `fs.statfs`.
#[allow(unsafe_code)]
pub fn statfs(path: impl AsRef<Path>) -> Result<crate::fs::FsStatFs, FsError> {
    let path = path.as_ref();
    validate_path(path)?;
    #[cfg(unix)]
    {
        let c_path = path_c_string(path)?;
        // Sizes come from `statvfs` (portable); the type ID comes from
        // `statfs`, because `statvfs` has no `f_type` field on
        // macOS/BSD (E0609 there) — see `statfs_f_type`.
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c_path` is NUL-terminated and `st` is a valid out-pointer.
        let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut st) };
        if rc != 0 {
            return Err(map_io_error(io::Error::last_os_error()));
        }
        let fs_type = {
            let mut fst: libc::statfs = unsafe { std::mem::zeroed() };
            // SAFETY: `c_path` is NUL-terminated and `fst` is a valid out-pointer.
            let rc2 = unsafe { libc::statfs(c_path.as_ptr(), &mut fst) };
            if rc2 == 0 { statfs_f_type(&fst) } else { 0 }
        };
        Ok(crate::fs::FsStatFs {
            fs_type,
            bsize: st.f_bsize as u64,
            frsize: st.f_frsize as u64,
            blocks: st.f_blocks as u64,
            bfree: st.f_bfree as u64,
            bavail: st.f_bavail as u64,
            files: st.f_files as u64,
            ffree: st.f_ffree as u64,
        })
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            GetDiskFreeSpaceExW, GetDiskFreeSpaceW, GetVolumePathNameW,
        };
        let text = path.to_str().ok_or(FsError::InvalidPath {
            reason: "path encoding is invalid",
            source: None,
        })?;
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        wide.push(0);
        let (mut total, mut free_avail, mut total_free) = (0u64, 0u64, 0u64);
        // SAFETY: `wide` is NUL-terminated for the call and the three
        // out-pointers address live `u64` locals.
        let ok = unsafe {
            GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free)
        };
        if ok == 0 {
            return Err(map_io_error(io::Error::last_os_error()));
        }
        // `GetDiskFreeSpaceExW` reports byte counts; convert to blocks of
        // the volume's allocation-unit size (sectors × bytes/sector) so
        // `bsize`/`frsize` are non-zero and `blocks` counts blocks, like
        // the Unix `statvfs` result. Fall back to a 4 KiB unit if the
        // geometry probe fails.
        let (mut sectors_per_cluster, mut bytes_per_sector) = (0u32, 0u32);
        let (mut free_clusters, mut total_clusters) = (0u32, 0u32);
        // `GetDiskFreeSpaceW` requires a volume root path (e.g. `C:\` or
        // `\\server\share\`), not an arbitrary subdirectory/file path, so
        // resolve `wide` to its volume mount root first. This handles
        // drive roots, mounted volumes, and UNC shares cleanly.
        let mut vol_buf = vec![0u16; wide.len().max(260) + 16];
        // SAFETY: `wide` is NUL-terminated and `vol_buf` is a valid,
        // writable buffer of `vol_buf.len()` wide chars.
        let vol_ok = unsafe {
            GetVolumePathNameW(wide.as_ptr(), vol_buf.as_mut_ptr(), vol_buf.len() as u32)
        };
        // SAFETY: on success `vol_buf` is NUL-terminated and the
        // out-pointers address live `u32` locals. On failure skip the
        // probe and fall back to a 4 KiB unit below.
        let geom_ok = if vol_ok != 0 {
            unsafe {
                GetDiskFreeSpaceW(
                    vol_buf.as_ptr(),
                    &mut sectors_per_cluster,
                    &mut bytes_per_sector,
                    &mut free_clusters,
                    &mut total_clusters,
                )
            }
        } else {
            0
        };
        let _ = (free_clusters, total_clusters);
        let cluster_bytes = if geom_ok != 0 {
            u64::from(sectors_per_cluster) * u64::from(bytes_per_sector)
        } else {
            0
        };
        let bsize = if cluster_bytes > 0 {
            cluster_bytes
        } else {
            4096
        };
        Ok(crate::fs::FsStatFs {
            fs_type: 0,
            bsize,
            frsize: bsize,
            blocks: total / bsize,
            bfree: total_free / bsize,
            bavail: free_avail / bsize,
            files: 0,
            ffree: 0,
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(FsError::unsupported("statfs"))
    }
}

/// Truncates or extends the regular file at `path` to `len` bytes.
pub fn truncate(path: impl AsRef<Path>, len: u64) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    let mut opts = OpenOptions::new();
    opts.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES};
        opts.access_mode(FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES);
    }
    let file = opts
        .open(path)
        .map_err(|err| map_open_file_error(path, err))?;
    require_regular_then_prepare(&file, false)?;
    file.set_len(len).map_err(map_io_error)
}

/// True for a FIFO. Device nodes and sockets stay rejected.
#[cfg(unix)]
pub(crate) fn is_fifo(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt as _;
    meta.file_type().is_fifo()
}

/// Reject directories, sockets, and device nodes on the opened fd.
///
/// Regular files and FIFOs are accepted. FIFOs are how cancellable native
/// writes reach a peer without blocking `open`; devices such as `/dev/zero`
/// are still refused. Optionally truncate regular files, then clear
/// `O_NONBLOCK` so later I/O is not stuck in nonblocking mode.
pub(crate) fn require_regular_then_prepare(file: &File, truncate: bool) -> Result<(), FsError> {
    let meta = file.metadata().map_err(map_io_error)?;
    if meta.is_dir() {
        return Err(FsError::IsADirectory {
            source: io::Error::from(io::ErrorKind::IsADirectory),
        });
    }
    #[cfg(unix)]
    let fifo = is_fifo(&meta);
    #[cfg(not(unix))]
    let fifo = false;
    if !meta.is_file() && !fifo {
        return Err(FsError::InvalidArgument {
            reason: "target path must be a regular file",
        });
    }
    if truncate && !fifo {
        file.set_len(0).map_err(map_io_error)?;
    }
    clear_nonblock(file)
}

/// Clear `O_NONBLOCK` so later reads of a regular file do not return `EAGAIN`.
pub(crate) fn clear_nonblock(file: &File) -> Result<(), FsError> {
    #[cfg(unix)]
    {
        use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
        let mut flags = fcntl_getfl(file).map_err(|err| map_io_error(err.into()))?;
        flags.remove(OFlags::NONBLOCK);
        fcntl_setfl(file, flags).map_err(|err| map_io_error(err.into()))?;
    }
    #[cfg(not(unix))]
    let _ = file;
    Ok(())
}

/// Result of a short `poll(POLLIN)` on an already-opened descriptor.
#[cfg(unix)]
pub(crate) enum PollIn {
    /// The timeout elapsed with no readability and no hangup.
    Timeout,
    /// `POLLIN` is set. `hangup` is also set when the peer has closed.
    Readable { hangup: bool },
    /// Hangup, error, or invalid fd, with no buffered input.
    Hangup,
}

/// Wait up to `timeout` for `file` to become readable.
///
/// `EINTR` is retried. The caller checks cancellation between slices so a
/// writerless FIFO never sits in an uninterruptible `open` or `read`.
#[cfg(unix)]
#[allow(unsafe_code)]
pub(crate) fn poll_read(file: &File, timeout: std::time::Duration) -> io::Result<PollIn> {
    use std::os::fd::AsRawFd;
    let mut pfd = libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let timeout_ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
    loop {
        // SAFETY: `pfd` is a live stack `pollfd` and `nfds` is 1.
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if rc == 0 {
            return Ok(PollIn::Timeout);
        }
        let rev = pfd.revents;
        let readable = rev & libc::POLLIN != 0;
        let hangup = rev & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0;
        if readable {
            return Ok(PollIn::Readable { hangup });
        }
        if hangup {
            return Ok(PollIn::Hangup);
        }
        return Ok(PollIn::Timeout);
    }
}

pub(crate) fn resolve_path_for_descendant_check(path: &Path) -> Result<PathBuf, FsError> {
    use std::path::Component;
    let absolute = std::path::absolute(path).map_err(map_io_error)?;
    let mut out = PathBuf::new();
    // Resolve each existing component BEFORE processing a following "..".
    // Lexically collapsing "alias/.." first can miss a directory descendant.
    for comp in absolute.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => {
                out.push(other.as_os_str());
                match fs::canonicalize(&out) {
                    Ok(resolved) => out = resolved,
                    // A missing tail (including a terminal dangling link) can
                    // still be replaced no-follow; existing ancestors resolved.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(map_io_error(e)),
                }
            }
        }
    }
    Ok(out)
}

/// Copies a file, symbolic link, or directory tree from `src` to `dest`
/// according to `options`.
///
/// Enforces [`MAX_CP_DEPTH`] (`64`) and [`MAX_CP_ENTRIES`] (`100_000`), and
/// refuses copying a directory into itself or any of its own descendants.
pub fn cp(
    src: impl AsRef<Path>,
    dest: impl AsRef<Path>,
    options: &CpOptions,
) -> Result<(), FsError> {
    let src = src.as_ref();
    let dest = dest.as_ref();
    validate_path(src)?;
    validate_path(dest)?;

    let src_meta = if options.dereference {
        fs::metadata(src)
    } else {
        fs::symlink_metadata(src)
    }
    .map_err(map_io_error)?;

    if src_meta.is_dir() {
        if !options.recursive {
            return Err(FsError::IsADirectory {
                source: io::Error::from(io::ErrorKind::IsADirectory),
            });
        }
        let src_canon = fs::canonicalize(src).map_err(map_io_error)?;
        let dest_resolved = resolve_path_for_descendant_check(dest)?;
        if dest_resolved == src_canon || dest_resolved.starts_with(&src_canon) {
            return Err(FsError::InvalidArgument {
                reason: "cannot copy a directory into itself or its own descendant",
            });
        }
    } else if let Ok(dest_meta) = fs::symlink_metadata(dest)
        && !dest_meta.file_type().is_symlink()
        && is_same_file(src, None, &src_meta, dest)?
    {
        return Err(FsError::InvalidArgument {
            reason: "cannot copy an entry onto itself",
        });
    }

    // Pinned openat descent: no path is re-resolved after the root
    // parents are opened, so an entry swapped mid-copy cannot
    // redirect reads, writes, chmod, or utimes (SEC-M8). Roots with
    // no final component (`.`, `..`, `/`) take the same pinned path
    // via `cp_pinned_root`'s direct root-descriptor opening instead
    // of falling back to the unpinned walker.
    #[cfg(unix)]
    return cp_pinned_root(src, dest, options);
    #[cfg(not(unix))]
    {
        let mut entries = 0usize;
        let mut active_dirs = std::collections::HashSet::new();
        cp_recursive(src, dest, options, 0, &mut entries, &mut active_dirs)
    }
}

#[cfg(not(unix))]
fn cp_recursive(
    src: &Path,
    dest: &Path,
    options: &CpOptions,
    depth: usize,
    entries: &mut usize,
    active_dirs: &mut std::collections::HashSet<PathBuf>,
) -> Result<(), FsError> {
    if depth > MAX_CP_DEPTH {
        return Err(FsError::InvalidArgument {
            reason: "cp exceeded maximum directory depth",
        });
    }
    *entries = entries.saturating_add(1);
    if *entries > MAX_CP_ENTRIES {
        return Err(FsError::TooLarge {
            limit: MAX_CP_ENTRIES as u64,
            actual: Some(*entries as u64),
        });
    }

    let src_meta = if options.dereference {
        fs::metadata(src)
    } else {
        fs::symlink_metadata(src)
    }
    .map_err(map_io_error)?;

    let src_ft = src_meta.file_type();

    if src_ft.is_symlink() {
        return cp_symlink(src, dest, options, &src_meta);
    }

    if src_ft.is_dir() {
        if !options.recursive {
            return Err(FsError::IsADirectory {
                source: io::Error::from(io::ErrorKind::IsADirectory),
            });
        }
        let canon_dir = if options.dereference {
            let canon = fs::canonicalize(src).map_err(map_io_error)?;
            if !active_dirs.insert(canon.clone()) {
                return Err(FsError::InvalidArgument {
                    reason: "cp detected directory symlink cycle",
                });
            }
            Some(canon)
        } else {
            None
        };
        let copy_res = (|| -> Result<(), FsError> {
            match fs::symlink_metadata(dest) {
                Ok(dest_meta) => {
                    if !dest_meta.is_dir() {
                        if !options.force {
                            if options.error_on_exist {
                                return Err(FsError::AlreadyExists {
                                    source: io::Error::from(io::ErrorKind::AlreadyExists),
                                });
                            }
                            return Ok(());
                        }
                        if dest_meta.file_type().is_symlink() {
                            remove_symlink_entry(dest, &dest_meta.file_type())
                                .map_err(map_io_error)?;
                        } else {
                            fs::remove_file(dest).map_err(map_io_error)?;
                        }
                        mkdir(dest, MkdirOptions::default())?;
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    mkdir(dest, MkdirOptions::default())?;
                }
                Err(err) => return Err(map_io_error(err)),
            }

            for name in cp_dir_child_names(src, options.dereference)? {
                cp_recursive(
                    &src.join(&name),
                    &dest.join(&name),
                    options,
                    depth + 1,
                    entries,
                    active_dirs,
                )?;
            }
            // Match the source directory mode (after copying children, so
            // a read-only source mode cannot block the copy itself).
            fs::set_permissions(dest, src_meta.permissions()).map_err(map_io_error)?;
            if options.preserve_timestamps {
                apply_preserved_times(dest, &src_meta)?;
            }
            Ok(())
        })();
        if let Some(canon) = canon_dir {
            active_dirs.remove(&canon);
        }
        return copy_res;
    }

    if !src_ft.is_file() {
        return Err(FsError::InvalidArgument {
            reason: "cp only supports regular files, directories, and symbolic links",
        });
    }

    match fs::symlink_metadata(dest) {
        Ok(dest_meta) => {
            if dest_meta.is_dir() {
                return Err(FsError::IsADirectory {
                    source: io::Error::from(io::ErrorKind::IsADirectory),
                });
            }
            if !options.force {
                if options.error_on_exist {
                    return Err(FsError::AlreadyExists {
                        source: io::Error::from(io::ErrorKind::AlreadyExists),
                    });
                }
                return Ok(());
            }
            if dest_meta.file_type().is_symlink() {
                remove_symlink_entry(dest, &dest_meta.file_type()).map_err(map_io_error)?;
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(map_io_error(err)),
    }

    copy_file(
        src,
        dest,
        CopyOptions {
            overwrite: options.force,
        },
    )?;
    if options.preserve_timestamps {
        apply_preserved_times(dest, &src_meta)?;
    }
    Ok(())
}

/// Converts a `stat` seconds+nanoseconds pair to a [`SystemTime`].
///
/// Extreme inode timestamps must never panic: the addition/subtraction is
/// checked and falls back to `UNIX_EPOCH` when the result is out of range
/// for `SystemTime`.
#[cfg(unix)]
fn stat_time(sec: i64, nsec: u32) -> SystemTime {
    let total = i128::from(sec) * 1_000_000_000 + i128::from(nsec);
    if total >= 0 {
        let secs = u64::try_from(total / 1_000_000_000).unwrap_or(u64::MAX);
        let nanos = u32::try_from(total % 1_000_000_000).unwrap_or(0);
        UNIX_EPOCH
            .checked_add(Duration::new(secs, nanos))
            .unwrap_or(UNIX_EPOCH)
    } else {
        let abs = -total;
        let secs = u64::try_from(abs / 1_000_000_000).unwrap_or(u64::MAX);
        let nanos = u32::try_from(abs % 1_000_000_000).unwrap_or(0);
        UNIX_EPOCH
            .checked_sub(Duration::new(secs, nanos))
            .unwrap_or(UNIX_EPOCH)
    }
}

/// Sets access/modification times on an already-open file (pinned copy).
#[cfg(unix)]
fn set_times_from_stat(file: &File, st: &rustix::fs::Stat) -> Result<(), FsError> {
    let times = fs::FileTimes::new()
        .set_accessed(stat_time(st.st_atime, st.st_atime_nsec as u32))
        .set_modified(stat_time(st.st_mtime, st.st_mtime_nsec as u32));
    file.set_times(times).map_err(map_io_error)
}

/// Sets times on a symlink relative to a pinned parent directory.
#[cfg(unix)]
#[allow(unsafe_code)]
fn lutimes_pinned(parent: &File, name: &Path, st: &rustix::fs::Stat) -> Result<(), FsError> {
    use std::os::fd::{AsFd, AsRawFd};
    fn to_timespec(t: SystemTime) -> libc::timespec {
        match t.duration_since(UNIX_EPOCH) {
            Ok(d) => libc::timespec {
                tv_sec: d.as_secs() as libc::time_t,
                tv_nsec: d.subsec_nanos() as libc::c_long,
            },
            Err(e) => {
                let d = e.duration();
                let secs = d.as_secs() as libc::time_t;
                let nsec = d.subsec_nanos() as libc::c_long;
                if nsec == 0 {
                    libc::timespec {
                        tv_sec: -secs,
                        tv_nsec: 0,
                    }
                } else {
                    libc::timespec {
                        tv_sec: -secs - 1,
                        tv_nsec: 1_000_000_000 - nsec,
                    }
                }
            }
        }
    }
    let c_name = path_c_string(name)?;
    let times = [
        to_timespec(stat_time(st.st_atime, st.st_atime_nsec as u32)),
        to_timespec(stat_time(st.st_mtime, st.st_mtime_nsec as u32)),
    ];
    // SAFETY: `c_name` is NUL-terminated single component, `parent` is a
    // live directory fd, and `times` outlives the call.
    let rc = unsafe {
        libc::utimensat(
            parent.as_fd().as_raw_fd(),
            c_name.as_ptr(),
            times.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        return Err(map_io_error(io::Error::last_os_error()));
    }
    Ok(())
}

/// Opens (creating when needed) the destination directory for a pinned
/// copy. Returns `Ok(None)` when `force` is false and a non-directory
/// destination already exists (existing-walker skip semantics).
#[cfg(unix)]
fn cp_dest_open_dir(
    dst_parent: &File,
    dst_name: &Path,
    options: &CpOptions,
) -> Result<Option<File>, FsError> {
    use rustix::fd::AsFd;
    use rustix::fs::{AtFlags, FileType, Mode, mkdirat, unlinkat};
    match pinned::lstat(dst_parent.as_fd(), dst_name) {
        Ok(dm) => {
            if FileType::from_raw_mode(dm.st_mode) == FileType::Directory {
                let file =
                    pinned::open_dir(dst_parent.as_fd(), dst_name).map_err(pinned::fs_error)?;
                pinned::verify(&rustix::fs::fstat(&file).map_err(pinned::fs_error)?, &dm)?;
                return Ok(Some(file));
            }
            if !options.force {
                if options.error_on_exist {
                    return Err(FsError::AlreadyExists {
                        source: io::Error::from(io::ErrorKind::AlreadyExists),
                    });
                }
                return Ok(None);
            }
            unlinkat(dst_parent.as_fd(), dst_name, AtFlags::empty()).map_err(pinned::fs_error)?;
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(pinned::fs_error(err)),
    }
    mkdirat(dst_parent.as_fd(), dst_name, Mode::from_raw_mode(0o777)).map_err(pinned::fs_error)?;
    let file = pinned::open_dir(dst_parent.as_fd(), dst_name).map_err(pinned::fs_error)?;
    Ok(Some(file))
}

/// Pinned-`openat` recursive copy (Unix). Parents are opened once by
/// [`cp_pinned_root`]; every entry below is reached relative to a live
/// directory descriptor and verified against its classified stat.
#[cfg(unix)]
fn cp_pinned_root(src: &Path, dest: &Path, options: &CpOptions) -> Result<(), FsError> {
    use rustix::fs::{CWD, Mode, OFlags, openat};
    use std::os::unix::fs::OpenOptionsExt as _;
    let open_dir = |p: &Path| -> Result<File, FsError> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(p)
            .map_err(map_io_error)
    };
    // Pin one end of the copy. A path with a final component is reached
    // from its opened parent; a root path without one (`.`, `..`, `/`)
    // is itself opened as the pinned directory and reached as `.`
    // relative to that descriptor, so the pinned walker covers it
    // instead of falling back to an unpinned path walk.
    let pin_end = |path: &Path| -> Result<(File, std::ffi::OsString, PathBuf), FsError> {
        match path.file_name() {
            Some(name) => {
                let parent_path = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new("."))
                    .to_path_buf();
                let parent = open_dir(&parent_path)?;
                Ok((parent, name.to_os_string(), parent_path))
            }
            None => {
                let root: File = openat(
                    CWD,
                    path,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(pinned::fs_error)?
                .into();
                Ok((root, std::ffi::OsString::from("."), path.to_path_buf()))
            }
        }
    };
    let (src_parent, src_name, src_parent_path) = pin_end(src)?;
    let (dst_parent, dst_name, _dst_parent_path) = pin_end(dest)?;
    let mut entries = 0usize;
    let mut active_dirs = std::collections::HashSet::new();
    cp_pinned(
        &src_parent,
        &src_name,
        &src_parent_path,
        &dst_parent,
        &dst_name,
        options,
        0,
        &mut entries,
        &mut active_dirs,
    )
}

/// One pinned copy step; see [`cp_pinned_root`] for the invariant.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
#[allow(clippy::useless_conversion)] // stat field widths differ per-target (dev/mode)
fn cp_pinned(
    src_parent: &File,
    src_name: &std::ffi::OsStr,
    src_parent_path: &Path,
    dst_parent: &File,
    dst_name: &std::ffi::OsStr,
    options: &CpOptions,
    depth: usize,
    entries: &mut usize,
    active_dirs: &mut std::collections::HashSet<(u64, u64)>,
) -> Result<(), FsError> {
    use rustix::fd::AsFd;
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, fstat, openat, statat, unlinkat};
    use std::os::unix::ffi::OsStringExt as _;
    use std::os::unix::fs::PermissionsExt as _;

    if depth > MAX_CP_DEPTH {
        return Err(FsError::InvalidArgument {
            reason: "cp exceeded maximum directory depth",
        });
    }
    *entries = entries.saturating_add(1);
    if *entries > MAX_CP_ENTRIES {
        return Err(FsError::TooLarge {
            limit: MAX_CP_ENTRIES as u64,
            actual: Some(*entries as u64),
        });
    }
    let src_rel = Path::new(src_name);
    let dst_rel = Path::new(dst_name);
    let mut expected = pinned::lstat(src_parent.as_fd(), src_rel).map_err(pinned::fs_error)?;
    let mut ft = FileType::from_raw_mode(expected.st_mode);
    let follow_link = options.dereference && ft == FileType::Symlink;
    if follow_link {
        expected =
            statat(src_parent.as_fd(), src_rel, AtFlags::empty()).map_err(pinned::fs_error)?;
        ft = FileType::from_raw_mode(expected.st_mode);
    }

    if ft == FileType::Symlink {
        return cp_symlink_pinned(
            src_parent,
            src_rel,
            src_parent_path,
            dst_parent,
            dst_rel,
            options,
            &expected,
        );
    }

    if ft == FileType::Directory {
        if !options.recursive {
            return Err(FsError::IsADirectory {
                source: io::Error::from(io::ErrorKind::IsADirectory),
            });
        }
        let active_key = if options.dereference {
            let key = (
                u64::try_from(expected.st_dev).unwrap_or(u64::MAX),
                expected.st_ino,
            );
            if !active_dirs.insert(key) {
                return Err(FsError::InvalidArgument {
                    reason: "cp detected directory symlink cycle",
                });
            }
            Some(key)
        } else {
            None
        };
        let result = (|| -> Result<(), FsError> {
            let src_dir: File = if follow_link || options.dereference {
                openat(
                    src_parent.as_fd(),
                    src_rel,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                    Mode::empty(),
                )
                .map_err(pinned::fs_error)?
                .into()
            } else {
                pinned::open_dir(src_parent.as_fd(), src_rel).map_err(pinned::fs_error)?
            };
            pinned::verify(&fstat(&src_dir).map_err(pinned::fs_error)?, &expected)?;
            let Some(dst_dir) = cp_dest_open_dir(dst_parent, dst_rel, options)? else {
                return Ok(());
            };
            let src_child_parent = src_parent_path.join(src_rel);
            // Stream entries one at a time against the remaining
            // `MAX_CP_ENTRIES` budget instead of collecting the whole
            // directory first: a directory with unboundedly many
            // entries can never force an unbounded allocation before
            // the budget check in the recursive call fires.
            for item in rustix::fs::Dir::read_from(&src_dir).map_err(pinned::fs_error)? {
                let item = item.map_err(pinned::fs_error)?;
                let raw = item.file_name();
                if matches!(raw.to_bytes(), b"." | b"..") {
                    continue;
                }
                if *entries >= MAX_CP_ENTRIES {
                    return Err(FsError::TooLarge {
                        limit: MAX_CP_ENTRIES as u64,
                        actual: Some((*entries + 1) as u64),
                    });
                }
                let name = std::ffi::OsString::from_vec(raw.to_bytes().to_vec());
                cp_pinned(
                    &src_dir,
                    &name,
                    &src_child_parent,
                    &dst_dir,
                    &name,
                    options,
                    depth + 1,
                    entries,
                    active_dirs,
                )?;
            }
            dst_dir
                .set_permissions(fs::Permissions::from_mode(
                    u32::try_from(expected.st_mode).unwrap_or(0) & 0o777,
                ))
                .map_err(map_io_error)?;
            if options.preserve_timestamps {
                set_times_from_stat(&dst_dir, &expected)?;
            }
            Ok(())
        })();
        if let Some(key) = active_key {
            active_dirs.remove(&key);
        }
        return result;
    }

    if ft != FileType::RegularFile {
        return Err(FsError::InvalidArgument {
            reason: "cp only supports regular files, directories, and symbolic links",
        });
    }

    // Copy contents from a pinned descriptor: with `!dereference` the
    // source is opened O_NOFOLLOW relative to the pinned parent, so a
    // swapped-in symlink is never followed (ELOOP instead).
    let mut src_flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK;
    if !follow_link && !options.dereference {
        src_flags |= OFlags::NOFOLLOW;
    }
    let mut src_file: File = openat(src_parent.as_fd(), src_rel, src_flags, Mode::empty())
        .map_err(pinned::fs_error)?
        .into();
    pinned::verify(&fstat(&src_file).map_err(pinned::fs_error)?, &expected)?;

    match pinned::lstat(dst_parent.as_fd(), dst_rel) {
        Ok(dm) => {
            let dft = FileType::from_raw_mode(dm.st_mode);
            if dft == FileType::Directory {
                return Err(FsError::IsADirectory {
                    source: io::Error::from(io::ErrorKind::IsADirectory),
                });
            }
            if !options.force {
                if options.error_on_exist {
                    return Err(FsError::AlreadyExists {
                        source: io::Error::from(io::ErrorKind::AlreadyExists),
                    });
                }
                return Ok(());
            }
            if pinned::same_entry(&dm, &expected) {
                return Err(FsError::InvalidArgument {
                    reason: "cannot copy an entry onto itself",
                });
            }
            if dft == FileType::Symlink {
                unlinkat(dst_parent.as_fd(), dst_rel, AtFlags::empty())
                    .map_err(pinned::fs_error)?;
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(pinned::fs_error(err)),
    }

    // Destination writes go through a pinned O_NOFOLLOW descriptor, so
    // swapping the destination entry to a symlink can never redirect
    // the write (or the chmod/utimes below) into the link target.
    // Opened without `O_TRUNC` and with `O_NONBLOCK`: truncation only
    // happens after the opened descriptor is verified to be a regular
    // file other than the source itself, so a swapped-in FIFO or the
    // source entry can never be truncated or written through.
    let mut dst_flags =
        OFlags::WRONLY | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    if !options.force {
        dst_flags |= OFlags::EXCL;
    }
    let mut dst_file: File = openat(
        dst_parent.as_fd(),
        dst_rel,
        dst_flags,
        Mode::from_raw_mode((expected.st_mode & 0o777) | 0o200),
    )
    .map_err(pinned::fs_error)?
    .into();
    let dst_meta = fstat(&dst_file).map_err(pinned::fs_error)?;
    if FileType::from_raw_mode(dst_meta.st_mode) != FileType::RegularFile {
        return Err(FsError::InvalidArgument {
            reason: "cp destination is not a regular file",
        });
    }
    if pinned::same_entry(&dst_meta, &expected) {
        return Err(FsError::InvalidArgument {
            reason: "cannot copy an entry onto itself",
        });
    }
    if options.force {
        dst_file.set_len(0).map_err(map_io_error)?;
    }
    clear_nonblock(&dst_file)?;
    io::copy(&mut src_file, &mut dst_file).map_err(map_io_error)?;
    dst_file
        .set_permissions(fs::Permissions::from_mode(
            u32::try_from(expected.st_mode).unwrap_or(0) & 0o777,
        ))
        .map_err(map_io_error)?;
    if options.preserve_timestamps {
        set_times_from_stat(&dst_file, &expected)?;
    }
    Ok(())
}

/// Pinned symlink copy: target read and link creation are relative to
/// pinned parent descriptors.
#[cfg(unix)]
fn cp_symlink_pinned(
    src_parent: &File,
    src_rel: &Path,
    src_parent_path: &Path,
    dst_parent: &File,
    dst_rel: &Path,
    options: &CpOptions,
    expected: &rustix::fs::Stat,
) -> Result<(), FsError> {
    use rustix::fd::AsFd;
    use rustix::fs::{AtFlags, FileType, symlinkat, unlinkat};
    use std::os::unix::ffi::OsStringExt as _;
    match pinned::lstat(dst_parent.as_fd(), dst_rel) {
        Ok(dm) => {
            if FileType::from_raw_mode(dm.st_mode) == FileType::Directory {
                return Err(FsError::IsADirectory {
                    source: io::Error::from(io::ErrorKind::IsADirectory),
                });
            }
            if !options.force {
                if options.error_on_exist {
                    return Err(FsError::AlreadyExists {
                        source: io::Error::from(io::ErrorKind::AlreadyExists),
                    });
                }
                return Ok(());
            }
            unlinkat(dst_parent.as_fd(), dst_rel, AtFlags::empty()).map_err(pinned::fs_error)?;
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(pinned::fs_error(err)),
    }
    let raw_c = rustix::fs::readlinkat(src_parent.as_fd(), src_rel, Vec::new())
        .map_err(pinned::fs_error)?;
    let raw_target = Path::new(&std::ffi::OsString::from_vec(raw_c.into_bytes())).to_path_buf();
    let target = if !options.verbatim_symlinks && raw_target.is_relative() {
        std::path::absolute(src_parent_path.join(&raw_target)).map_err(map_io_error)?
    } else {
        raw_target
    };
    symlinkat(&target, dst_parent.as_fd(), dst_rel).map_err(pinned::fs_error)?;
    if options.preserve_timestamps {
        lutimes_pinned(dst_parent, dst_rel, expected)?;
    }
    Ok(())
}

/// Applies the source entry's access/modification times to a copied
/// file or directory destination (NFS-22).
#[cfg(not(unix))]
fn apply_preserved_times(dest: &Path, meta: &Metadata) -> Result<(), FsError> {
    let mut times = fs::FileTimes::new();
    if let Ok(atime) = meta.accessed() {
        times = times.set_accessed(atime);
    }
    if let Ok(mtime) = meta.modified() {
        times = times.set_modified(mtime);
    }
    let file = open_for_utimes(dest)?;
    file.set_times(times).map_err(map_io_error)
}

/// Lists child names of `src` (NFS-03).
///
/// On Unix with `dereference == false` the directory is opened once with
/// `O_NOFOLLOW|O_DIRECTORY` and its identity is verified against a fresh
/// `lstat`, so a symlink swapped in after classification is never descended.
/// Listing reads from the pinned descriptor.
#[cfg(unix)]
#[allow(dead_code)]
fn cp_dir_child_names(src: &Path, dereference: bool) -> Result<Vec<std::ffi::OsString>, FsError> {
    use std::os::unix::ffi::OsStringExt as _;
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
    let expected = if dereference {
        fs::metadata(src).map_err(map_io_error)?
    } else {
        fs::symlink_metadata(src).map_err(map_io_error)?
    };
    let mut flags = libc::O_DIRECTORY | libc::O_CLOEXEC;
    if !dereference {
        flags |= libc::O_NOFOLLOW;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(src)
        .map_err(map_io_error)?;
    let opened = file.metadata().map_err(map_io_error)?;
    if opened.dev() != expected.dev()
        || opened.ino() != expected.ino()
        || opened.file_type() != expected.file_type()
    {
        return Err(FsError::InvalidPath {
            reason: "directory entry changed during copy",
            source: None,
        });
    }
    let mut names = Vec::new();
    for item in rustix::fs::Dir::read_from(&file).map_err(pinned::fs_error)? {
        let item = item.map_err(pinned::fs_error)?;
        let name = item.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        names.push(std::ffi::OsString::from_vec(name.to_bytes().to_vec()));
    }
    Ok(names)
}

#[cfg(not(unix))]
fn cp_dir_child_names(src: &Path, _dereference: bool) -> Result<Vec<std::ffi::OsString>, FsError> {
    let mut names = Vec::new();
    for item in fs::read_dir(src).map_err(map_io_error)? {
        let item = item.map_err(map_io_error)?;
        names.push(item.file_name());
    }
    Ok(names)
}

#[cfg(not(unix))]
fn cp_symlink(
    src: &Path,
    dest: &Path,
    options: &CpOptions,
    src_meta: &Metadata,
) -> Result<(), FsError> {
    match fs::symlink_metadata(dest) {
        Ok(dest_meta) => {
            if dest_meta.is_dir() {
                return Err(FsError::IsADirectory {
                    source: io::Error::from(io::ErrorKind::IsADirectory),
                });
            }
            if !options.force {
                if options.error_on_exist {
                    return Err(FsError::AlreadyExists {
                        source: io::Error::from(io::ErrorKind::AlreadyExists),
                    });
                }
                return Ok(());
            }
            if dest_meta.file_type().is_symlink() {
                remove_symlink_entry(dest, &dest_meta.file_type()).map_err(map_io_error)?;
            } else {
                fs::remove_file(dest).map_err(map_io_error)?;
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(map_io_error(err)),
    }

    let raw_target = fs::read_link(src).map_err(map_io_error)?;
    let target = if !options.verbatim_symlinks && raw_target.is_relative() {
        let parent = src.parent().unwrap_or_else(|| Path::new("."));
        std::path::absolute(parent.join(&raw_target)).map_err(map_io_error)?
    } else {
        raw_target
    };
    let kind = if fs::metadata(src).is_ok_and(|m| m.is_dir()) {
        SymlinkKind::Dir
    } else {
        SymlinkKind::File
    };
    symlink(target, dest, kind)?;
    if options.preserve_timestamps {
        apply_preserved_times_no_follow(dest, src_meta)?;
    }
    Ok(())
}

/// Applies source times to a copied symlink itself (never its target) on
/// Unix; other platforms leave link times unchanged.
#[cfg(unix)]
#[allow(dead_code)]
fn apply_preserved_times_no_follow(dest: &Path, meta: &Metadata) -> Result<(), FsError> {
    let atime = meta.accessed().map_err(map_io_error)?;
    let mtime = meta.modified().map_err(map_io_error)?;
    fn secs(t: std::time::SystemTime) -> f64 {
        match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_secs_f64(),
            Err(e) => -(e.duration().as_secs_f64()),
        }
    }
    lutimes(dest, secs(atime), secs(mtime))
}

#[cfg(not(unix))]
fn apply_preserved_times_no_follow(_dest: &Path, _meta: &Metadata) -> Result<(), FsError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::FsErrorCode;

    #[test]
    fn access_chmod_truncate_symlink_and_readlink_work() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sample.txt");
        fs::write(&file, b"hello world").unwrap();

        access(&file, F_OK).unwrap();
        access(&file, R_OK | W_OK).unwrap();

        chmod(&file, 0o444).unwrap();
        let err = access(&file, W_OK).unwrap_err();
        assert_eq!(err.code(), FsErrorCode::PermissionDenied);

        chmod(&file, 0o644).unwrap();
        access(&file, W_OK).unwrap();

        truncate(&file, 5).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"hello");

        let link = dir.path().join("sample.link");
        symlink(&file, &link, SymlinkKind::File).unwrap();
        assert_eq!(readlink(&link).unwrap(), file.to_string_lossy());
        let st = stat(&link).unwrap();
        assert!(st.is_file);
        assert!(!st.is_symlink);
        assert_eq!(st.size, 5);
        assert!(st.atime_ms.is_some());
        assert!(st.ctime_ms.is_some());
    }

    #[test]
    fn cp_copies_trees_and_refuses_descendant_loops() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let sub = src.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(src.join("a.txt"), b"alpha").unwrap();
        fs::write(sub.join("b.txt"), b"beta").unwrap();

        // Non-recursive copy of a directory fails cleanly.
        assert_eq!(
            cp(&src, dir.path().join("dst_fail"), &CpOptions::default())
                .unwrap_err()
                .code(),
            FsErrorCode::IsADirectory
        );

        let dst = dir.path().join("dst");
        cp(
            &src,
            &dst,
            &CpOptions {
                recursive: true,
                ..CpOptions::default()
            },
        )
        .unwrap();
        assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"alpha");
        assert_eq!(fs::read(dst.join("sub/b.txt")).unwrap(), b"beta");

        // Copying a directory into its own descendant or onto itself must fail.
        let descendant = src.join("sub/nested_copy");
        assert_eq!(
            cp(
                &src,
                &descendant,
                &CpOptions {
                    recursive: true,
                    ..CpOptions::default()
                },
            )
            .unwrap_err()
            .code(),
            FsErrorCode::InvalidArgument
        );
        assert_eq!(
            cp(
                &src,
                &src,
                &CpOptions {
                    recursive: true,
                    ..CpOptions::default()
                },
            )
            .unwrap_err()
            .code(),
            FsErrorCode::InvalidArgument
        );

        // error_on_exist with force = false fails when target exists.
        let file_src = dir.path().join("one.txt");
        let file_dst = dir.path().join("two.txt");
        fs::write(&file_src, b"1").unwrap();
        fs::write(&file_dst, b"2").unwrap();
        assert_eq!(
            cp(
                &file_src,
                &file_dst,
                &CpOptions {
                    force: false,
                    error_on_exist: true,
                    ..CpOptions::default()
                },
            )
            .unwrap_err()
            .code(),
            FsErrorCode::AlreadyExists
        );
    }

    #[test]
    fn cp_force_overwrites_directory_symlinks_without_touching_targets() {
        let dir = tempfile::tempdir().unwrap();
        let target_dir = dir.path().join("target-dir");
        fs::create_dir(&target_dir).unwrap();
        let target_keep = target_dir.join("keep.txt");
        fs::write(&target_keep, b"untouched").unwrap();

        let dir_link = dir.path().join("dir-link");
        if let Err(err) = symlink(&target_dir, &dir_link, SymlinkKind::Dir) {
            if cfg!(windows) && err.code() == FsErrorCode::PermissionDenied {
                return;
            }
            panic!("unexpected symlink error: {err}");
        }

        // 1. Overwrite a directory symlink with a regular file.
        let src_file = dir.path().join("src.txt");
        fs::write(&src_file, b"replaced").unwrap();
        cp(
            &src_file,
            &dir_link,
            &CpOptions {
                force: true,
                ..CpOptions::default()
            },
        )
        .unwrap();
        assert_eq!(fs::read(&dir_link).unwrap(), b"replaced");
        assert_eq!(fs::read(&target_keep).unwrap(), b"untouched");

        // 2. Overwrite a directory symlink with a copied directory.
        fs::remove_file(&dir_link).unwrap();
        symlink(&target_dir, &dir_link, SymlinkKind::Dir).unwrap();
        let src_dir = dir.path().join("src-dir");
        fs::create_dir(&src_dir).unwrap();
        fs::write(src_dir.join("new.txt"), b"fresh").unwrap();
        cp(
            &src_dir,
            &dir_link,
            &CpOptions {
                recursive: true,
                force: true,
                ..CpOptions::default()
            },
        )
        .unwrap();
        assert!(
            !fs::symlink_metadata(&dir_link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(dir_link.join("new.txt")).unwrap(), b"fresh");
        assert_eq!(fs::read(&target_keep).unwrap(), b"untouched");

        // 3. Overwrite a directory symlink with another symlink.
        fs::remove_dir_all(&dir_link).unwrap();
        symlink(&target_dir, &dir_link, SymlinkKind::Dir).unwrap();
        let other_link = dir.path().join("other-link");
        symlink(&src_file, &other_link, SymlinkKind::File).unwrap();
        cp(
            &other_link,
            &dir_link,
            &CpOptions {
                force: true,
                ..CpOptions::default()
            },
        )
        .unwrap();
        assert!(
            fs::symlink_metadata(&dir_link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read(&dir_link).unwrap(), b"replaced");
        assert_eq!(fs::read(&target_keep).unwrap(), b"untouched");
    }

    #[cfg(unix)]
    #[test]
    fn write_file_with_o_nofollow_rejects_dangling_symlink_without_creating_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("missing-target.txt");
        let link = dir.path().join("dangling.txt");
        symlink(&target, &link, SymlinkKind::File).unwrap();
        let err = write_file_with_creation_mode(
            &link,
            b"payload",
            WriteOptions {
                open_flags: u32::try_from(libc::O_NOFOLLOW).unwrap_or(0),
                ..WriteOptions::default()
            },
            0o666,
        )
        .unwrap_err();
        assert_eq!(err.code(), FsErrorCode::FilesystemLoop);
        assert!(
            !target.exists(),
            "the dangling symlink target must not be created"
        );
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn join_platform_does_not_mix_separators() {
        let joined = join_platform("foo/bar", "sub");
        if cfg!(windows) {
            assert_eq!(joined, "foo\\bar\\sub");
            assert!(!joined.contains('/'));
        } else {
            assert_eq!(joined, "foo/bar/sub");
        }
        assert_eq!(
            join_platform("", "only"),
            "only",
            "an empty parent must not gain a separator"
        );
    }

    #[test]
    fn read_file_reads_large_files_exactly_and_enforces_max_bytes() {
        // Unit test (critical hot path): the preallocation decision is internal
        // capacity behaviour, so the only observable contract is exact bytes
        // and the `max_bytes` boundary. A 2 MiB file exceeds the old 1 MiB
        // preallocation cap, exercising the growth path this change removes.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.bin");
        let len = 2 * 1024 * 1024 + 7;
        let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        fs::write(&path, &data).unwrap();

        let bytes = read_file(&path, ReadOptions::default()).unwrap();
        assert_eq!(bytes, data);

        // Exactly `len` bytes is allowed; one byte less must fail.
        let exact = read_file(
            &path,
            ReadOptions {
                max_bytes: Some(len as u64),
            },
        )
        .unwrap();
        assert_eq!(exact, data);

        let over = read_file(
            &path,
            ReadOptions {
                max_bytes: Some(len as u64 - 1),
            },
        )
        .unwrap_err();
        assert_eq!(over.code(), FsErrorCode::TooLarge);
    }
}
