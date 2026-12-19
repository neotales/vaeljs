//! Bounded virtual file descriptor table backing `node:fs` descriptor operations.
//!
//! Virtual descriptors start at [`FIRST_VIRTUAL_FD`] (`3`) so `0`, `1`, and `2`
//! remain reserved for standard I/O streams. All operations use safe Rust
//! (`#![deny(unsafe_code)]`) without any `unsafe` blocks, except the single
//! `#[allow(unsafe_code)]` `fchown` FFI on Unix, whose SAFETY comment states
//! the live-descriptor invariant.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
#[cfg(windows)]
use std::io::{Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::fs::error::{FsError, map_io_error};
use crate::fs::ops::{file_info_from_metadata, map_open_file_error, validate_path};
use crate::fs::types::FsStat;

/// Maximum number of file descriptors allowed open simultaneously in an [`FdTable`].
pub const MAX_OPEN_FDS: usize = 256;

/// Lowest virtual file descriptor number (`0`, `1`, `2` stay reserved for stdio).
pub const FIRST_VIRTUAL_FD: u32 = 3;

#[cfg(windows)]
fn with_preserved_cursor<T>(
    mut file: &File,
    operation: impl FnOnce(&File) -> std::io::Result<T>,
) -> std::io::Result<T> {
    // Windows FileExt position-based operations also move the file cursor.
    // The entry lock held by the caller provides exclusive access during
    // both the I/O and the restore.
    let cursor = file.stream_position()?;
    let result = operation(file);
    let restored = file.seek(SeekFrom::Start(cursor));
    result.and_then(|value| restored.map(|_| value))
}

/// Open for reading only.
pub const O_RDONLY: u32 = 0;
/// Open for writing only.
pub const O_WRONLY: u32 = 1;
/// Open for both reading and writing.
pub const O_RDWR: u32 = 2;
/// Bitmask for the access mode (`O_RDONLY`, `O_WRONLY`, `O_RDWR`).
pub const O_ACCMODE: u32 = 3;

/// Create the file if it does not exist (platform `O_CREAT` value, NFS-02).
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
pub const O_CREAT: u32 = 0x0200;
/// Create the file if it does not exist (platform `O_CREAT` value, NFS-02).
#[cfg(windows)]
pub const O_CREAT: u32 = 0x0100;
/// Create the file if it does not exist (platform `O_CREAT` value, NFS-02).
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    windows
)))]
pub const O_CREAT: u32 = 0x0040;

/// Fail with [`crate::fs::FsErrorCode::AlreadyExists`] if combined with [`O_CREAT`]
/// and the file already exists (platform `O_EXCL` value, NFS-02).
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
pub const O_EXCL: u32 = 0x0800;
/// Fail with [`crate::fs::FsErrorCode::AlreadyExists`] if combined with [`O_CREAT`]
/// and the file already exists (platform `O_EXCL` value, NFS-02).
#[cfg(windows)]
pub const O_EXCL: u32 = 0x0400;
/// Fail with [`crate::fs::FsErrorCode::AlreadyExists`] if combined with [`O_CREAT`]
/// and the file already exists (platform `O_EXCL` value, NFS-02).
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    windows
)))]
pub const O_EXCL: u32 = 0x0080;

/// Truncate an existing regular file to 0 bytes when opened for writing
/// (platform `O_TRUNC` value, NFS-02).
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
pub const O_TRUNC: u32 = 0x0400;
/// Truncate an existing regular file to 0 bytes when opened for writing
/// (platform `O_TRUNC` value, NFS-02).
#[cfg(windows)]
pub const O_TRUNC: u32 = 0x0200;
/// Truncate an existing regular file to 0 bytes when opened for writing
/// (platform `O_TRUNC` value, NFS-02).
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    windows
)))]
pub const O_TRUNC: u32 = 0x0200;

/// Position writes at the end of the file (platform `O_APPEND` value, NFS-02).
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    windows
))]
pub const O_APPEND: u32 = 0x0008;
/// Position writes at the end of the file (platform `O_APPEND` value, NFS-02).
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    windows
)))]
pub const O_APPEND: u32 = 0x0400;

/// Fail if the final component is a symbolic link (platform `O_NOFOLLOW`
/// value from `libc`; `0` on platforms without the flag).
#[cfg(unix)]
pub const O_NOFOLLOW: u32 = libc::O_NOFOLLOW as u32;
/// Fail if the final component is a symbolic link (unsupported platform).
#[cfg(not(unix))]
pub const O_NOFOLLOW: u32 = 0;

/// Require a directory (platform `O_DIRECTORY` value from `libc`).
#[cfg(unix)]
pub const O_DIRECTORY: u32 = libc::O_DIRECTORY as u32;
/// Require a directory (unsupported platform).
#[cfg(not(unix))]
pub const O_DIRECTORY: u32 = 0;

/// Nonblocking open (platform `O_NONBLOCK` value from `libc`).
#[cfg(unix)]
pub const O_NONBLOCK: u32 = libc::O_NONBLOCK as u32;
/// Nonblocking open (unsupported platform).
#[cfg(not(unix))]
pub const O_NONBLOCK: u32 = 0;

/// Synchronize all data and metadata writes (platform `O_SYNC` value).
#[cfg(unix)]
pub const O_SYNC: u32 = libc::O_SYNC as u32;
/// Synchronize all data and metadata writes (unsupported platform).
#[cfg(not(unix))]
pub const O_SYNC: u32 = 0;

/// Synchronize data writes only (platform `O_DSYNC` value from `libc`).
#[cfg(unix)]
pub const O_DSYNC: u32 = libc::O_DSYNC as u32;
/// Synchronize data writes only (unsupported platform).
#[cfg(not(unix))]
pub const O_DSYNC: u32 = 0;

/// Close-on-exec (platform `O_CLOEXEC` value from `libc`).
#[cfg(unix)]
pub const O_CLOEXEC: u32 = libc::O_CLOEXEC as u32;
/// Close-on-exec (unsupported platform).
#[cfg(not(unix))]
pub const O_CLOEXEC: u32 = 0;

/// Ignore controlling terminal (platform `O_NOCTTY` value from `libc`).
#[cfg(unix)]
pub const O_NOCTTY: u32 = libc::O_NOCTTY as u32;
/// Ignore controlling terminal (unsupported platform).
#[cfg(not(unix))]
pub const O_NOCTTY: u32 = 0;

/// Direct I/O (platform `O_DIRECT` value from `libc`; Linux/Android only).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub const O_DIRECT: u32 = libc::O_DIRECT as u32;
/// Direct I/O (unsupported platform).
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub const O_DIRECT: u32 = 0;

/// Do not update access time (platform `O_NOATIME` value; Linux/Android only).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub const O_NOATIME: u32 = libc::O_NOATIME as u32;
/// Do not update access time (unsupported platform).
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub const O_NOATIME: u32 = 0;

/// Every open-flag bit this host recognizes and forwards (target-exact).
#[must_use]
pub const fn known_open_flags_mask() -> u32 {
    O_ACCMODE
        | O_CREAT
        | O_EXCL
        | O_TRUNC
        | O_APPEND
        | O_NOFOLLOW
        | O_DIRECTORY
        | O_NONBLOCK
        | O_SYNC
        | O_DSYNC
        | O_CLOEXEC
        | O_NOCTTY
        | O_DIRECT
        | O_NOATIME
}

/// Extra open flags forwarded verbatim to the host `open(2)` on Unix.
#[must_use]
pub const fn forwardable_open_flags_mask() -> u32 {
    O_NOFOLLOW
        | O_DIRECTORY
        | O_NONBLOCK
        | O_SYNC
        | O_DSYNC
        | O_CLOEXEC
        | O_NOCTTY
        | O_DIRECT
        | O_NOATIME
}

/// Target-exact `O_*` open-flag constants for export to JavaScript.
///
/// Values come from `libc` on Unix (correct per OS *and* architecture —
/// `O_NOFOLLOW` differs between Linux x86_64 and aarch64, for example) and
/// from the Windows CRT encoding on Windows. Only flags the platform
/// actually provides are listed; `O_CLOEXEC` is included for internal
/// validation/forwarding and filtered out of the public `fs.constants`
/// table by the JS layer (Node does not export it).
#[must_use]
#[allow(unused_mut)] // pushes are cfg(unix)-gated; Windows never mutates
pub fn open_flag_constants() -> Vec<(&'static str, u32)> {
    let mut flags = vec![
        ("O_RDONLY", O_RDONLY),
        ("O_WRONLY", O_WRONLY),
        ("O_RDWR", O_RDWR),
        ("O_CREAT", O_CREAT),
        ("O_EXCL", O_EXCL),
        ("O_TRUNC", O_TRUNC),
        ("O_APPEND", O_APPEND),
    ];
    #[cfg(unix)]
    {
        flags.push(("O_NOFOLLOW", O_NOFOLLOW));
        flags.push(("O_DIRECTORY", O_DIRECTORY));
        flags.push(("O_NONBLOCK", O_NONBLOCK));
        flags.push(("O_SYNC", O_SYNC));
        flags.push(("O_DSYNC", O_DSYNC));
        flags.push(("O_CLOEXEC", O_CLOEXEC));
        flags.push(("O_NOCTTY", O_NOCTTY));
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        flags.push(("O_DIRECT", O_DIRECT));
        flags.push(("O_NOATIME", O_NOATIME));
    }
    flags
}

/// Parses a Node.js string open-flag specification (`"r"`, `"r+"`, `"w"`,
/// `"wx"`, `"w+"`, `"wx+"`, `"a"`, `"ax"`, `"a+"`, `"ax+"`, etc.) into the
/// platform numeric bitmask compatible with [`FdTable::open`] (NFS-02).
pub fn parse_open_flags(flags: &str) -> Result<u32, FsError> {
    match flags {
        "r" => Ok(O_RDONLY),
        "rs" | "sr" => Ok(O_RDONLY | O_SYNC),
        "r+" => Ok(O_RDWR),
        "rs+" | "sr+" => Ok(O_RDWR | O_SYNC),
        "w" => Ok(O_WRONLY | O_CREAT | O_TRUNC),
        "wx" | "xw" => Ok(O_WRONLY | O_CREAT | O_EXCL | O_TRUNC),
        "w+" => Ok(O_RDWR | O_CREAT | O_TRUNC),
        "wx+" | "xw+" => Ok(O_RDWR | O_CREAT | O_EXCL | O_TRUNC),
        "a" => Ok(O_WRONLY | O_CREAT | O_APPEND),
        "as" | "sa" => Ok(O_WRONLY | O_CREAT | O_APPEND | O_SYNC),
        "ax" | "xa" => Ok(O_WRONLY | O_CREAT | O_EXCL | O_APPEND),
        "a+" => Ok(O_RDWR | O_CREAT | O_APPEND),
        "as+" | "sa+" => Ok(O_RDWR | O_CREAT | O_APPEND | O_SYNC),
        "ax+" | "xa+" => Ok(O_RDWR | O_CREAT | O_EXCL | O_APPEND),
        _ => Err(FsError::InvalidArgument {
            reason: "unsupported file open flags",
        }),
    }
}

#[derive(Debug)]
struct FdEntry {
    file: File,
    readable: bool,
    writable: bool,
    append: bool,
    /// Anchored path the descriptor was opened on, when known. Used by
    /// embedder permission gates to re-tag retained descriptors.
    path: Option<PathBuf>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Bounded table of open [`std::fs::File`] handles indexed by virtual `u32`
/// descriptors.
///
/// The map lock is held only for slot allocation/removal. Each descriptor
/// has its own entry lock, so a blocking operation on one descriptor (for
/// example opening a FIFO) never stalls unrelated descriptor I/O (NFS-06).
#[derive(Debug)]
pub struct FdTable {
    max_open: usize,
    entries: Mutex<HashMap<u32, Arc<Mutex<FdEntry>>>>,
    next_fd: Mutex<u32>,
}

impl Default for FdTable {
    fn default() -> Self {
        Self::new()
    }
}

impl FdTable {
    /// Creates an empty [`FdTable`] capped at [`MAX_OPEN_FDS`] (`256`).
    #[must_use]
    pub fn new() -> Self {
        Self::with_limit(MAX_OPEN_FDS)
    }

    /// Creates an empty [`FdTable`] with a custom open-descriptor ceiling
    /// (clamped to `1..=MAX_OPEN_FDS`).
    #[must_use]
    pub fn with_limit(max_open: usize) -> Self {
        let clamped = max_open.clamp(1, MAX_OPEN_FDS);
        Self {
            max_open: clamped,
            entries: Mutex::new(HashMap::new()),
            next_fd: Mutex::new(FIRST_VIRTUAL_FD),
        }
    }

    /// Returns the number of currently open descriptors.
    #[must_use]
    pub fn len(&self) -> usize {
        lock(&self.entries).len()
    }

    /// Returns `true` if no descriptors are currently open.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        lock(&self.entries).is_empty()
    }

    /// Returns the tagged `(path, readable, writable)` for `fd` when the
    /// descriptor was opened through [`Self::open`] with a known path.
    #[must_use]
    pub fn path_info(&self, fd: u32) -> Option<(PathBuf, bool, bool)> {
        let entry = self.get_entry(fd).ok()?;
        let entry = lock(&entry);
        entry
            .path
            .clone()
            .map(|path| (path, entry.readable, entry.writable))
    }

    fn allocate_fd(&self, entries: &HashMap<u32, Arc<Mutex<FdEntry>>>) -> Option<u32> {
        let mut next = lock(&self.next_fd);
        let start = (*next).max(FIRST_VIRTUAL_FD);
        let mut candidate = start;
        loop {
            if !entries.contains_key(&candidate) {
                *next = if candidate == u32::MAX {
                    FIRST_VIRTUAL_FD
                } else {
                    candidate + 1
                };
                return Some(candidate);
            }
            candidate = if candidate == u32::MAX {
                FIRST_VIRTUAL_FD
            } else {
                candidate + 1
            };
            if candidate == start {
                return None;
            }
        }
    }

    fn get_entry(&self, fd: u32) -> Result<Arc<Mutex<FdEntry>>, FsError> {
        lock(&self.entries)
            .get(&fd)
            .cloned()
            .ok_or(FsError::BadResource)
    }

    fn too_many_open_files(&self) -> FsError {
        FsError::TooManyOpenFiles { source: None }
    }

    /// Opens `path` according to `flags` and `mode` (POSIX creation mode) and
    /// returns a virtual descriptor `>= 3`.
    pub fn open(&self, path: impl AsRef<Path>, flags: u32, mode: u32) -> Result<u32, FsError> {
        let path = path.as_ref();
        validate_path(path)?;

        if self.len() >= self.max_open {
            return Err(self.too_many_open_files());
        }

        let accmode = flags & O_ACCMODE;
        let (readable, writable) = match accmode {
            O_RDONLY => (true, false),
            O_WRONLY => (false, true),
            O_RDWR => (true, true),
            _ => {
                return Err(FsError::InvalidArgument {
                    reason: "invalid file open access mode",
                });
            }
        };

        let create = (flags & O_CREAT) != 0;
        let excl = (flags & O_EXCL) != 0;
        let trunc = (flags & O_TRUNC) != 0;
        let append = (flags & O_APPEND) != 0;

        if trunc && !writable {
            return Err(FsError::InvalidArgument {
                reason: "O_TRUNC requires write access",
            });
        }

        // Reject unrecognized flag bits instead of silently discarding
        // them: a caller passing a bogus bit would otherwise get a plain
        // open with different semantics than requested (SEC-H4).
        if flags & !known_open_flags_mask() != 0 {
            return Err(FsError::InvalidArgument {
                reason: "unrecognized file open flag bits",
            });
        }
        let extra_flags = flags & forwardable_open_flags_mask();
        #[cfg(not(unix))]
        let _ = extra_flags;

        let mut opts = OpenOptions::new();
        opts.read(readable);
        if append {
            opts.append(true);
        } else {
            opts.write(writable);
        }
        if create && excl {
            opts.create_new(true);
        } else if create {
            opts.create(true);
        }
        if trunc && !append {
            opts.truncate(true);
        }

        #[cfg(windows)]
        if !readable && writable {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_WRITE_DATA,
            };
            // `fstat` and `fchmod` call `File::metadata` (`GetFileInformationByHandle`),
            // which requires `FILE_READ_ATTRIBUTES` (`0x0080`) on `O_WRONLY` handles.
            let write_mask = if append {
                FILE_GENERIC_WRITE & !FILE_WRITE_DATA
            } else {
                FILE_GENERIC_WRITE
            };
            opts.access_mode(write_mask | FILE_READ_ATTRIBUTES);
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode & 0o7777);
            // Forward O_NOFOLLOW/O_DIRECTORY/O_NONBLOCK/O_SYNC/O_DSYNC/
            // O_NOCTTY (and O_DIRECT/O_NOATIME on Linux) verbatim, and
            // always keep close-on-exec (SEC-H4).
            let extra_i32 = libc::c_int::try_from(extra_flags).unwrap_or(0);
            opts.custom_flags(libc::O_CLOEXEC | extra_i32);
        }
        #[cfg(not(unix))]
        let _ = mode;

        // Open without holding the table lock: opening a FIFO blocks until a
        // peer appears and must not stall unrelated descriptor operations.
        let result = if create {
            let _gate = super::creation_gate();
            opts.open(path)
        } else {
            opts.open(path)
        };
        let file = result.map_err(|err| map_open_file_error(path, err))?;

        let mut entries = lock(&self.entries);
        if entries.len() >= self.max_open {
            return Err(self.too_many_open_files());
        }
        let fd = self
            .allocate_fd(&entries)
            .ok_or_else(|| self.too_many_open_files())?;
        entries.insert(
            fd,
            Arc::new(Mutex::new(FdEntry {
                file,
                readable,
                writable,
                append,
                path: Some(path.to_path_buf()),
            })),
        );
        Ok(fd)
    }

    /// Reads up to `buf.len()` bytes from `fd`, either at `position` (without
    /// advancing the file cursor) or from the current file offset when `None`.
    pub fn read(&self, fd: u32, buf: &mut [u8], position: Option<u64>) -> Result<usize, FsError> {
        let entry = self.get_entry(fd)?;
        let mut entry = lock(&entry);
        if !entry.readable {
            return Err(FsError::BadResource);
        }
        if let Some(pos) = position {
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileExt;
                return entry.file.read_at(buf, pos).map_err(map_io_error);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::FileExt;
                return with_preserved_cursor(&entry.file, |file| file.seek_read(buf, pos))
                    .map_err(map_io_error);
            }
            #[cfg(not(any(unix, windows)))]
            let _ = pos;
        }
        entry.file.read(buf).map_err(map_io_error)
    }

    /// Writes `data` to `fd`, either at `position` (without advancing the file
    /// cursor, unless opened with [`O_APPEND`]) or at the current offset.
    pub fn write(&self, fd: u32, data: &[u8], position: Option<u64>) -> Result<usize, FsError> {
        let entry = self.get_entry(fd)?;
        let mut entry = lock(&entry);
        if !entry.writable {
            return Err(FsError::BadResource);
        }
        if let Some(pos) = position
            && !entry.append
        {
            #[cfg(unix)]
            {
                use std::os::unix::fs::FileExt;
                return entry.file.write_at(data, pos).map_err(map_io_error);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::FileExt;
                return with_preserved_cursor(&entry.file, |file| file.seek_write(data, pos))
                    .map_err(map_io_error);
            }
            #[cfg(not(any(unix, windows)))]
            let _ = pos;
        }
        entry.file.write(data).map_err(map_io_error)
    }

    /// Returns metadata ([`FsStat`]) for an open file descriptor `fd`.
    pub fn fstat(&self, fd: u32) -> Result<FsStat, FsError> {
        let entry = self.get_entry(fd)?;
        let entry = lock(&entry);
        let meta = entry.file.metadata().map_err(map_io_error)?;
        Ok(file_info_from_metadata(&meta))
    }

    /// Flushes modified data and metadata for `fd` to the underlying storage device.
    pub fn fsync(&self, fd: u32) -> Result<(), FsError> {
        let entry = self.get_entry(fd)?;
        let entry = lock(&entry);
        entry.file.sync_all().map_err(map_io_error)
    }

    /// Flushes modified data for `fd` without forcing metadata synchronization.
    pub fn fdatasync(&self, fd: u32) -> Result<(), FsError> {
        let entry = self.get_entry(fd)?;
        let entry = lock(&entry);
        entry.file.sync_data().map_err(map_io_error)
    }

    /// Truncates or extends the file referenced by `fd` to `len` bytes.
    pub fn ftruncate(&self, fd: u32, len: u64) -> Result<(), FsError> {
        let entry = self.get_entry(fd)?;
        let entry = lock(&entry);
        if !entry.writable {
            return Err(FsError::BadResource);
        }
        entry.file.set_len(len).map_err(map_io_error)
    }

    /// Updates permissions on the open file referenced by `fd` without re-resolving its path.
    pub fn fchmod(&self, fd: u32, mode: u32) -> Result<(), FsError> {
        let entry = self.get_entry(fd)?;
        let entry = lock(&entry);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let perms = std::fs::Permissions::from_mode(mode & 0o7777);
            entry.file.set_permissions(perms).map_err(map_io_error)
        }
        #[cfg(not(unix))]
        {
            let mut perms = entry.file.metadata().map_err(map_io_error)?.permissions();
            perms.set_readonly((mode & 0o222) == 0);
            entry.file.set_permissions(perms).map_err(map_io_error)
        }
    }

    /// Updates ownership of the open file referenced by `fd`; neither ID
    /// changes for `None`.
    #[allow(unsafe_code)]
    pub fn fchown(&self, fd: u32, uid: Option<u32>, gid: Option<u32>) -> Result<(), FsError> {
        if uid == Some(u32::MAX) || gid == Some(u32::MAX) {
            return Err(FsError::InvalidArgument {
                reason: "ownership ID out of range",
            });
        }
        let entry = self.get_entry(fd)?;
        let entry = lock(&entry);
        #[cfg(not(unix))]
        let _ = &entry;
        #[cfg(unix)]
        {
            use std::os::fd::{AsFd, AsRawFd};
            let raw_fd = entry.file.as_fd().as_raw_fd();
            // SAFETY: `raw_fd` is borrowed from the `File` owned by this entry;
            // the entry lock is held for the whole call, so the descriptor
            // cannot close or be reused while `fchown` runs.
            let rc = unsafe {
                libc::fchown(
                    raw_fd,
                    uid.unwrap_or(u32::MAX) as libc::uid_t,
                    gid.unwrap_or(u32::MAX) as libc::gid_t,
                )
            };
            if rc != 0 {
                return Err(map_io_error(std::io::Error::last_os_error()));
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = (uid, gid);
            if uid.is_none() && gid.is_none() {
                Ok(())
            } else {
                Err(FsError::unsupported("ownership"))
            }
        }
    }

    /// Registers an already-opened file under a fresh virtual descriptor.
    ///
    /// Used by `mkstemp`, which creates its file with exclusive,
    /// no-follow semantics itself and then hands ownership to the table.
    pub fn register_file(
        &self,
        file: File,
        readable: bool,
        writable: bool,
        append: bool,
    ) -> Result<u32, FsError> {
        self.register_file_with_path(file, readable, writable, append, None)
    }

    /// Registers an already-opened file under a fresh virtual descriptor,
    /// tagging it with its canonical path so checked-mode descriptor
    /// operations can re-authorize against the live permission engine.
    ///
    /// Used by `mkstemp`, whose created path must be recorded or its
    /// descriptor would bypass revocation checks in checked mode.
    pub fn register_file_with_path(
        &self,
        file: File,
        readable: bool,
        writable: bool,
        append: bool,
        path: Option<PathBuf>,
    ) -> Result<u32, FsError> {
        let mut entries = lock(&self.entries);
        if entries.len() >= self.max_open {
            return Err(self.too_many_open_files());
        }
        let fd = self
            .allocate_fd(&entries)
            .ok_or_else(|| self.too_many_open_files())?;
        entries.insert(
            fd,
            Arc::new(Mutex::new(FdEntry {
                file,
                readable,
                writable,
                append,
                path,
            })),
        );
        Ok(fd)
    }

    /// Checked-mode [`Self::open`]: opens `path` through the
    /// handle-relative no-follow helper (see
    /// [`super::checked::open_checked_nofollow`]) and tags the descriptor
    /// with the anchored `path` for later revocation rechecks. Flag
    /// validation mirrors [`Self::open`] exactly.
    pub fn open_checked_nofollow(
        &self,
        path: impl AsRef<Path>,
        flags: u32,
        mode: u32,
    ) -> Result<u32, FsError> {
        let path = path.as_ref();
        validate_path(path)?;

        if self.len() >= self.max_open {
            return Err(self.too_many_open_files());
        }

        let accmode = flags & O_ACCMODE;
        let (readable, writable) = match accmode {
            O_RDONLY => (true, false),
            O_WRONLY => (false, true),
            O_RDWR => (true, true),
            _ => {
                return Err(FsError::InvalidArgument {
                    reason: "invalid file open access mode",
                });
            }
        };

        let create = (flags & O_CREAT) != 0;
        let excl = (flags & O_EXCL) != 0;
        let trunc = (flags & O_TRUNC) != 0;
        let append = (flags & O_APPEND) != 0;

        if trunc && !writable {
            return Err(FsError::InvalidArgument {
                reason: "O_TRUNC requires write access",
            });
        }
        if flags & !known_open_flags_mask() != 0 {
            return Err(FsError::InvalidArgument {
                reason: "unrecognized file open flag bits",
            });
        }
        let extra_flags = flags & forwardable_open_flags_mask();

        let options = super::checked::CheckedOpenOptions {
            read: readable,
            write: writable,
            append,
            truncate: trunc,
            create,
            create_new: create && excl,
            directory: (flags & O_DIRECTORY) != 0,
            nonblock: (flags & O_NONBLOCK) != 0,
            mode: Some(mode),
            extra_flags,
        };
        // Creation takes the process-wide creation gate, mirroring
        // `open` above; the guard is held across the helper open.
        let _gate = if create {
            Some(super::creation_gate())
        } else {
            None
        };
        let file = super::checked::open_checked_nofollow(path, &options)?;
        drop(_gate);

        let mut entries = lock(&self.entries);
        if entries.len() >= self.max_open {
            return Err(self.too_many_open_files());
        }
        let fd = self
            .allocate_fd(&entries)
            .ok_or_else(|| self.too_many_open_files())?;
        entries.insert(
            fd,
            Arc::new(Mutex::new(FdEntry {
                file,
                readable,
                writable,
                append,
                path: Some(path.to_path_buf()),
            })),
        );
        Ok(fd)
    }

    /// Sets access/modification times on the open file referenced by `fd`
    /// (Node `fs.futimesSync`). Times are Unix seconds.
    #[allow(unsafe_code)]
    pub fn futimes(&self, fd: u32, atime_secs: f64, mtime_secs: f64) -> Result<(), FsError> {
        // Validate on every platform first: the Unix `to_timespec` cast
        // would wrap extreme values and the Windows `from_secs_f64` path
        // would panic, so non-finite or out-of-range input must fail
        // cleanly with InvalidArgument (SEC-M7).
        crate::fs::ops::system_time_from_unix_secs(atime_secs)?;
        crate::fs::ops::system_time_from_unix_secs(mtime_secs)?;
        let entry = self.get_entry(fd)?;
        let entry = lock(&entry);
        #[cfg(unix)]
        {
            use std::os::fd::{AsFd, AsRawFd};
            fn to_timespec(secs: f64) -> libc::timespec {
                let whole = secs.trunc() as libc::time_t;
                let frac = secs - whole as f64;
                let mut nsec = (frac * 1_000_000_000.0).round() as libc::c_long;
                let mut sec = whole;
                if nsec >= 1_000_000_000 {
                    nsec -= 1_000_000_000;
                    sec += 1;
                } else if nsec < 0 && frac != 0.0 {
                    // Negative fractional seconds: `trunc` already moved
                    // toward zero, so a negative remainder is the correct
                    // pre-epoch representation with positive nsec adjust.
                    sec -= 1;
                    nsec += 1_000_000_000;
                }
                libc::timespec {
                    tv_sec: sec,
                    tv_nsec: nsec,
                }
            }
            let times = [to_timespec(atime_secs), to_timespec(mtime_secs)];
            let raw_fd = entry.file.as_fd().as_raw_fd();
            // SAFETY: `raw_fd` is borrowed from the entry's `File` under its
            // lock; `times` outlives the call.
            let rc = unsafe { libc::futimens(raw_fd, times.as_ptr()) };
            if rc != 0 {
                return Err(map_io_error(std::io::Error::last_os_error()));
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            fn to_system_time(secs: f64) -> Result<std::time::SystemTime, FsError> {
                use std::time::{Duration, UNIX_EPOCH};
                if secs >= 0.0 {
                    Ok(UNIX_EPOCH + Duration::from_secs_f64(secs))
                } else {
                    UNIX_EPOCH
                        .checked_sub(Duration::from_secs_f64(-secs))
                        .ok_or(FsError::InvalidArgument {
                            reason: "time out of range",
                        })
                }
            }
            let times = std::fs::FileTimes::new()
                .set_accessed(to_system_time(atime_secs)?)
                .set_modified(to_system_time(mtime_secs)?);
            entry.file.set_times(times).map_err(map_io_error)
        }
    }

    /// Closes `fd` and releases its slot in the descriptor table. In-flight
    /// operations that already resolved the entry finish on the underlying
    /// file; new lookups fail immediately.
    pub fn close(&self, fd: u32) -> Result<(), FsError> {
        if lock(&self.entries).remove(&fd).is_none() {
            return Err(FsError::BadResource);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::FsErrorCode;

    #[test]
    fn fd_table_starts_at_three_and_enforces_open_limit() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("item.txt");
        std::fs::write(&file, b"hello").unwrap();

        let table = FdTable::with_limit(2);
        let fd1 = table.open(&file, O_RDONLY, 0o644).unwrap();
        let fd2 = table.open(&file, O_RDONLY, 0o644).unwrap();
        assert_eq!(fd1, 3);
        assert_eq!(fd2, 4);
        assert_eq!(table.len(), 2);

        let err = table.open(&file, O_RDONLY, 0o644).unwrap_err();
        assert_eq!(err.code(), FsErrorCode::TooManyOpenFiles);

        table.close(fd1).unwrap();
        assert_eq!(table.len(), 1);
        let fd3 = table.open(&file, O_RDONLY, 0o644).unwrap();
        assert!(fd3 >= FIRST_VIRTUAL_FD);
        table.close(fd2).unwrap();
        table.close(fd3).unwrap();
        assert!(table.is_empty());

        assert_eq!(
            table.close(fd3).unwrap_err().code(),
            FsErrorCode::BadResource
        );
    }

    #[test]
    fn fd_table_read_write_positional_fstat_fsync_ftruncate() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rw.bin");

        let table = FdTable::new();
        let flags = parse_open_flags("w+").unwrap();
        let fd = table.open(&file, flags, 0o600).unwrap();

        assert_eq!(table.write(fd, b"abcdef", None).unwrap(), 6);
        assert_eq!(table.write(fd, b"XY", Some(2)).unwrap(), 2);
        assert_eq!(table.write(fd, b"g", None).unwrap(), 1);

        let mut buf = [0u8; 7];
        let n = table.read(fd, &mut buf, Some(0)).unwrap();
        assert_eq!(n, 7);
        assert_eq!(&buf, b"abXYefg");
        assert_eq!(table.read(fd, &mut buf, None).unwrap(), 0);

        table.fsync(fd).unwrap();
        table.fdatasync(fd).unwrap();
        let st = table.fstat(fd).unwrap();
        assert!(st.is_file);
        assert_eq!(st.size, 7);

        table.ftruncate(fd, 3).unwrap();
        let st2 = table.fstat(fd).unwrap();
        assert_eq!(st2.size, 3);

        table.close(fd).unwrap();

        // Out-of-range futimes values fail cleanly instead of wrapping
        // (Unix cast) or panicking (Windows conversion) (SEC-M7).
        let rfd = table.open(&file, O_RDONLY, 0).unwrap();
        for bad in [1e20_f64, -1e20, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                table.futimes(rfd, bad, 0.0).unwrap_err().code(),
                FsErrorCode::InvalidArgument,
                "atime {bad}"
            );
            assert_eq!(
                table.futimes(rfd, 0.0, bad).unwrap_err().code(),
                FsErrorCode::InvalidArgument,
                "mtime {bad}"
            );
        }
        table.close(rfd).unwrap();

        // Closed and wrong-access descriptors use the same error class.
        assert_eq!(
            table.read(fd, &mut buf, None).unwrap_err().code(),
            FsErrorCode::BadResource
        );
        let rfd = table.open(&file, O_RDONLY, 0).unwrap();
        assert_eq!(
            table.write(rfd, b"z", None).unwrap_err().code(),
            FsErrorCode::BadResource
        );
        assert_eq!(
            table.ftruncate(rfd, 1).unwrap_err().code(),
            FsErrorCode::BadResource
        );
        table.close(rfd).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fd_table_fchmod_updates_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("chmod.bin");

        let table = FdTable::new();
        let flags = parse_open_flags("w+").unwrap();
        let fd = table.open(&file, flags, 0o644).unwrap();
        table.fchmod(fd, 0o600).unwrap();
        let st = table.fstat(fd).unwrap();
        assert_eq!(st.mode & 0o777, 0o600);
        let meta = std::fs::metadata(&file).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        table.fchown(fd, None, None).unwrap();
        assert_eq!(
            table.fchown(fd, Some(u32::MAX), None).unwrap_err().code(),
            FsErrorCode::InvalidArgument
        );
        table.close(fd).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fd_open_forwards_nofollow_and_rejects_unknown_bits() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.txt");
        std::fs::write(&target, b"data").unwrap();
        let link = dir.path().join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let table = FdTable::new();
        // O_NOFOLLOW on a symlink fails with ELOOP (SEC-H4).
        assert_eq!(
            table
                .open(&link, O_RDONLY | O_NOFOLLOW, 0)
                .unwrap_err()
                .code(),
            FsErrorCode::FilesystemLoop
        );
        // Without O_NOFOLLOW the same link opens normally.
        let fd = table.open(&link, O_RDONLY, 0).unwrap();
        table.close(fd).unwrap();
        // O_DIRECTORY on a regular file fails with ENOTDIR class (Io on
        // some libcs maps to InvalidArgument/NotADirectory; just error).
        assert!(table.open(&target, O_RDONLY | O_DIRECTORY, 0).is_err());
        // An unrecognized bit is rejected, never silently discarded.
        assert_eq!(
            table
                .open(&target, O_RDONLY | (1 << 30), 0)
                .unwrap_err()
                .code(),
            FsErrorCode::InvalidArgument
        );
    }
}
