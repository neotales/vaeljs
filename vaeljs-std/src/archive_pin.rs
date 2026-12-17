//! Directory-fd pinning for archive extract and create.
//!
//! Unsafe `libc` stays in this module so `archive` can remain `forbid(unsafe_code)`.

#![allow(unsafe_code)]

use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Failure from [`PinnedDir::read_names_charged`].
pub enum ChargedReadError<E> {
    /// `readdir` or `fdopendir` failed, or the entry-count cap was hit.
    Io(io::Error),
    /// The caller's per-name charge rejected this entry before it was stored.
    Charge(E),
}

/// A directory opened with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`.
pub struct PinnedDir {
    fd: OwnedFd,
}

impl PinnedDir {
    /// Open `path` as a directory without following a final symlink.
    ///
    /// Trailing separators are stripped first so `root/` cannot dereference a
    /// symlink named `root`.
    pub fn open_root(path: &Path) -> io::Result<Self> {
        let stripped = strip_trailing(path);
        Self::open_at(libc::AT_FDCWD, stripped.as_os_str(), true)
    }

    pub fn open_child(&self, name: &OsStr) -> io::Result<Self> {
        Self::open_at(self.fd.as_raw_fd(), name, true)
    }

    pub fn mkdir_child(&self, name: &OsStr, mode: u32) -> io::Result<()> {
        let name = cstring(name)?;
        cvt_int(unsafe { libc::mkdirat(self.fd.as_raw_fd(), name.as_ptr(), mode as libc::mode_t) })
            .map(|_| ())
    }

    pub fn create_exclusive(&self, name: &OsStr, mode: u32) -> io::Result<File> {
        self.open_file(
            name,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    }

    /// Open a child regular file without following a symlink.
    ///
    /// The open uses `O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`, rejects
    /// anything `fstat` does not report as a regular file, then clears
    /// `O_NONBLOCK` so later reads block normally.
    pub fn open_regular_read(&self, name: &OsStr) -> io::Result<File> {
        let file = self.open_file(
            name,
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            0,
        )?;
        let stat = fstat_file(&file)?;
        if (stat.st_mode & libc::S_IFMT) != libc::S_IFREG {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pinned source is not a regular file",
            ));
        }
        clear_nonblock(&file)?;
        Ok(file)
    }

    /// Portable metadata for this pinned directory.
    pub fn metadata(&self) -> io::Result<std::fs::Metadata> {
        let file = std::fs::File::from(self.dup()?);
        file.metadata()
    }

    /// Names in this directory, excluding `.` and `..`, without re-resolving the path.
    ///
    /// `charge` runs on the name's byte length before the name is pushed, so a
    /// metadata budget can reject the entry before it is retained. `max_entries`
    /// is the remaining entry budget. The name is copied only after that budget
    /// and `charge` both accept it.
    pub fn read_names_charged<E>(
        &self,
        max_entries: usize,
        mut charge: impl FnMut(usize) -> Result<(), E>,
    ) -> Result<Vec<std::ffi::OsString>, ChargedReadError<E>> {
        let duped = self.dup().map_err(ChargedReadError::Io)?;
        let dir = unsafe { libc::fdopendir(duped.as_raw_fd()) };
        if dir.is_null() {
            return Err(ChargedReadError::Io(io::Error::last_os_error()));
        }
        // `fdopendir` owns the duplicated descriptor.
        std::mem::forget(duped);
        let mut names = Vec::new();
        let result = (|| -> Result<(), ChargedReadError<E>> {
            loop {
                clear_errno();
                let ent = unsafe { libc::readdir(dir) };
                if ent.is_null() {
                    let err = io::Error::last_os_error();
                    if err.raw_os_error().unwrap_or(0) == 0 {
                        return Ok(());
                    }
                    return Err(ChargedReadError::Io(err));
                }
                let name = unsafe { std::ffi::CStr::from_ptr((*ent).d_name.as_ptr()) };
                let bytes = name.to_bytes();
                if bytes == b"." || bytes == b".." {
                    continue;
                }
                if names.len() >= max_entries {
                    return Err(ChargedReadError::Io(io::Error::new(
                        io::ErrorKind::FileTooLarge,
                        "directory entry budget exceeded",
                    )));
                }
                charge(bytes.len()).map_err(ChargedReadError::Charge)?;
                names.push(OsStr::from_bytes(bytes).to_os_string());
            }
        })();
        unsafe { libc::closedir(dir) };
        result?;
        Ok(names)
    }

    pub fn lstat(&self, name: &OsStr) -> io::Result<libc::stat> {
        let name = cstring(name)?;
        let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
        cvt_int(unsafe {
            libc::fstatat(
                self.fd.as_raw_fd(),
                name.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        })?;
        Ok(stat)
    }

    pub fn rename_within(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let from = cstring(from)?;
        let to = cstring(to)?;
        cvt_int(unsafe {
            libc::renameat(
                self.fd.as_raw_fd(),
                from.as_ptr(),
                self.fd.as_raw_fd(),
                to.as_ptr(),
            )
        })
        .map(|_| ())
    }

    pub fn link_within(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let from = cstring(from)?;
        let to = cstring(to)?;
        cvt_int(unsafe {
            libc::linkat(
                self.fd.as_raw_fd(),
                from.as_ptr(),
                self.fd.as_raw_fd(),
                to.as_ptr(),
                0,
            )
        })
        .map(|_| ())
    }

    pub fn unlink(&self, name: &OsStr) -> io::Result<()> {
        let name = cstring(name)?;
        cvt_int(unsafe { libc::unlinkat(self.fd.as_raw_fd(), name.as_ptr(), 0) }).map(|_| ())
    }

    pub fn dup(&self) -> io::Result<OwnedFd> {
        let fd = cvt_int(unsafe { libc::fcntl(self.fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) })?;
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn open_file(&self, name: &OsStr, flags: i32, mode: u32) -> io::Result<File> {
        let name = cstring(name)?;
        let fd = cvt_int(unsafe { libc::openat(self.fd.as_raw_fd(), name.as_ptr(), flags, mode) })?;
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn open_at(dirfd: libc::c_int, name: &OsStr, directory: bool) -> io::Result<Self> {
        let name = cstring(name)?;
        let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        if directory {
            flags |= libc::O_DIRECTORY;
        }
        let fd = cvt_int(unsafe { libc::openat(dirfd, name.as_ptr(), flags) })?;
        Ok(Self {
            fd: unsafe { OwnedFd::from_raw_fd(fd) },
        })
    }
}

pub fn unlink_owned(parent: &std::os::fd::OwnedFd, name: &std::ffi::CStr) {
    let _ = unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) };
}

pub fn fchmod(file: &File, mode: u32) -> io::Result<()> {
    cvt_int(unsafe { libc::fchmod(file.as_raw_fd(), mode as libc::mode_t) }).map(|_| ())
}

pub fn futimens_mtime(file: &File, secs: u64) -> io::Result<()> {
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: i64::try_from(secs)
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
            tv_nsec: 0,
        },
    ];
    cvt_int(unsafe { libc::futimens(file.as_raw_fd(), times.as_ptr()) }).map(|_| ())
}

pub fn finish_regular_read(file: &File) -> io::Result<()> {
    let stat = fstat_file(file)?;
    if (stat.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "opened archive source is not a regular file",
        ));
    }
    clear_nonblock(file)
}

pub fn open_regular_nonblock(path: &Path) -> io::Result<File> {
    let path = cstring(strip_trailing(path).as_os_str())?;
    let fd = cvt_int(unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    })?;
    let file = unsafe { File::from_raw_fd(fd) };
    let stat = fstat_file(&file)?;
    if (stat.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "archive input is not a regular file",
        ));
    }
    clear_nonblock(&file)?;
    Ok(file)
}

pub fn is_dir_mode(mode: libc::mode_t) -> bool {
    (mode & libc::S_IFMT) == libc::S_IFDIR
}

pub fn is_lnk_mode(mode: libc::mode_t) -> bool {
    (mode & libc::S_IFMT) == libc::S_IFLNK
}

fn fstat_file(file: &File) -> io::Result<libc::stat> {
    let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
    cvt_int(unsafe { libc::fstat(file.as_raw_fd(), &mut stat) })?;
    Ok(stat)
}

fn clear_nonblock(file: &File) -> io::Result<()> {
    let flags = cvt_int(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) })?;
    cvt_int(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, flags & !libc::O_NONBLOCK) })
        .map(|_| ())
}

fn strip_trailing(path: &Path) -> &Path {
    // `'\\'` is a legal Unix filename byte. Strip only `'/'`, and keep the
    // filesystem root (`"/"`) intact.
    let bytes = path.as_os_str().as_encoded_bytes();
    let end = bytes
        .iter()
        .rposition(|b| *b != b'/')
        .map(|i| i + 1)
        .unwrap_or(0);
    if end == 0 {
        return Path::new("/");
    }
    if end == bytes.len() {
        path
    } else {
        Path::new(OsStr::from_bytes(&bytes[..end]))
    }
}

fn cstring(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

fn clear_errno() {
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "illumos"))]
    unsafe {
        *libc::__errno_location() = 0;
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "dragonfly"
    ))]
    unsafe {
        *libc::__error() = 0;
    }
    #[cfg(any(target_os = "openbsd", target_os = "netbsd"))]
    unsafe {
        *libc::__errno() = 0;
    }
}

fn cvt_int(rc: libc::c_int) -> io::Result<libc::c_int> {
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc)
    }
}
