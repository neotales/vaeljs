//! Bounded virtual file descriptor table backing `node:fs` descriptor operations.
//!
//! Virtual descriptors start at [`FIRST_VIRTUAL_FD`] (`3`) so `0`, `1`, and `2`
//! remain reserved for standard I/O streams. All operations use safe Rust
//! (`#![deny(unsafe_code)]`) without any `unsafe` blocks.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read as _, Write as _};
#[cfg(windows)]
use std::io::{Seek as _, SeekFrom};
use std::path::Path;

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
    // FdTable has exclusive access to the entry during both the I/O and restore.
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
/// Create the file if it does not exist.
pub const O_CREAT: u32 = 0x0040;
/// Fail with [`crate::fs::FsErrorCode::AlreadyExists`] if combined with [`O_CREAT`]
/// and the file already exists.
pub const O_EXCL: u32 = 0x0080;
/// Truncate an existing regular file to 0 bytes when opened for writing.
pub const O_TRUNC: u32 = 0x0200;
/// Position writes at the end of the file.
pub const O_APPEND: u32 = 0x0400;

/// Parses a Node.js string open-flag specification (`"r"`, `"r+"`, `"w"`,
/// `"wx"`, `"w+"`, `"wx+"`, `"a"`, `"ax"`, `"a+"`, `"ax+"`, etc.) into a
/// portable bitmask compatible with [`FdTable::open`].
pub fn parse_open_flags(flags: &str) -> Result<u32, FsError> {
    match flags {
        "r" | "rs" | "sr" => Ok(O_RDONLY),
        "r+" | "rs+" | "sr+" => Ok(O_RDWR),
        "w" => Ok(O_WRONLY | O_CREAT | O_TRUNC),
        "wx" | "xw" => Ok(O_WRONLY | O_CREAT | O_EXCL | O_TRUNC),
        "w+" => Ok(O_RDWR | O_CREAT | O_TRUNC),
        "wx+" | "xw+" => Ok(O_RDWR | O_CREAT | O_EXCL | O_TRUNC),
        "a" | "as" | "sa" => Ok(O_WRONLY | O_CREAT | O_APPEND),
        "ax" | "xa" => Ok(O_WRONLY | O_CREAT | O_EXCL | O_APPEND),
        "a+" | "as+" | "sa+" => Ok(O_RDWR | O_CREAT | O_APPEND),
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
}

/// Bounded table of open [`std::fs::File`] handles indexed by virtual `u32` descriptors.
#[derive(Debug)]
pub struct FdTable {
    max_open: usize,
    entries: HashMap<u32, FdEntry>,
    next_fd: u32,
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
            entries: HashMap::new(),
            next_fd: FIRST_VIRTUAL_FD,
        }
    }

    /// Returns the number of currently open descriptors.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if no descriptors are currently open.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn allocate_fd(&mut self) -> Option<u32> {
        let start = self.next_fd.max(FIRST_VIRTUAL_FD);
        let mut candidate = start;
        loop {
            if !self.entries.contains_key(&candidate) {
                self.next_fd = if candidate == u32::MAX {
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

    fn get(&self, fd: u32) -> Result<&FdEntry, FsError> {
        self.entries.get(&fd).ok_or(FsError::BadResource)
    }

    fn get_mut(&mut self, fd: u32) -> Result<&mut FdEntry, FsError> {
        self.entries.get_mut(&fd).ok_or(FsError::BadResource)
    }

    /// Opens `path` according to `flags` and `mode` (POSIX creation mode) and
    /// returns a virtual descriptor `>= 3`.
    pub fn open(&mut self, path: impl AsRef<Path>, flags: u32, mode: u32) -> Result<u32, FsError> {
        let path = path.as_ref();
        validate_path(path)?;

        if self.entries.len() >= self.max_open {
            return Err(FsError::TooLarge {
                limit: self.max_open as u64,
                actual: Some(self.entries.len() as u64),
            });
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
        }
        #[cfg(not(unix))]
        let _ = mode;

        let result = if create {
            let _gate = super::creation_gate();
            opts.open(path)
        } else {
            opts.open(path)
        };
        let file = result.map_err(|err| map_open_file_error(path, err))?;

        let fd = self.allocate_fd().ok_or(FsError::TooLarge {
            limit: self.max_open as u64,
            actual: Some(self.entries.len() as u64),
        })?;

        self.entries.insert(
            fd,
            FdEntry {
                file,
                readable,
                writable,
                append,
            },
        );
        Ok(fd)
    }

    /// Reads up to `buf.len()` bytes from `fd`, either at `position` (without
    /// advancing the file cursor) or from the current file offset when `None`.
    pub fn read(
        &mut self,
        fd: u32,
        buf: &mut [u8],
        position: Option<u64>,
    ) -> Result<usize, FsError> {
        let entry = self.get_mut(fd)?;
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
        }
        entry.file.read(buf).map_err(map_io_error)
    }

    /// Writes `data` to `fd`, either at `position` (without advancing the file
    /// cursor, unless opened with [`O_APPEND`]) or at the current offset.
    pub fn write(&mut self, fd: u32, data: &[u8], position: Option<u64>) -> Result<usize, FsError> {
        let entry = self.get_mut(fd)?;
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
        }
        entry.file.write(data).map_err(map_io_error)
    }

    /// Returns metadata ([`FsStat`]) for an open file descriptor `fd`.
    pub fn fstat(&self, fd: u32) -> Result<FsStat, FsError> {
        let entry = self.get(fd)?;
        let meta = entry.file.metadata().map_err(map_io_error)?;
        Ok(file_info_from_metadata(&meta))
    }

    /// Flushes modified data and metadata for `fd` to the underlying storage device.
    pub fn fsync(&self, fd: u32) -> Result<(), FsError> {
        let entry = self.get(fd)?;
        entry.file.sync_all().map_err(map_io_error)
    }

    /// Truncates or extends the file referenced by `fd` to `len` bytes.
    pub fn ftruncate(&mut self, fd: u32, len: u64) -> Result<(), FsError> {
        let entry = self.get_mut(fd)?;
        if !entry.writable {
            return Err(FsError::BadResource);
        }
        entry.file.set_len(len).map_err(map_io_error)
    }

    /// Updates permissions on the open file referenced by `fd` without re-resolving its path.
    pub fn fchmod(&self, fd: u32, mode: u32) -> Result<(), FsError> {
        let entry = self.get(fd)?;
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

    /// Closes `fd` and releases its slot in the descriptor table.
    pub fn close(&mut self, fd: u32) -> Result<(), FsError> {
        if self.entries.remove(&fd).is_none() {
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

        let mut table = FdTable::with_limit(2);
        let fd1 = table.open(&file, O_RDONLY, 0o644).unwrap();
        let fd2 = table.open(&file, O_RDONLY, 0o644).unwrap();
        assert_eq!(fd1, 3);
        assert_eq!(fd2, 4);
        assert_eq!(table.len(), 2);

        let err = table.open(&file, O_RDONLY, 0o644).unwrap_err();
        assert_eq!(err.code(), FsErrorCode::TooLarge);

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

        let mut table = FdTable::new();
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
        let st = table.fstat(fd).unwrap();
        assert!(st.is_file);
        assert_eq!(st.size, 7);

        table.ftruncate(fd, 3).unwrap();
        let st2 = table.fstat(fd).unwrap();
        assert_eq!(st2.size, 3);

        table.close(fd).unwrap();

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

        let mut table = FdTable::new();
        let flags = parse_open_flags("w+").unwrap();
        let fd = table.open(&file, flags, 0o644).unwrap();
        table.fchmod(fd, 0o600).unwrap();
        let st = table.fstat(fd).unwrap();
        assert_eq!(st.mode & 0o777, 0o600);
        let meta = std::fs::metadata(&file).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        table.close(fd).unwrap();
    }
}
