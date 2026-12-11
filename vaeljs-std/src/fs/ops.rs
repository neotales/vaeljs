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
fn normalize_no_follow_path(path: &Path) -> Result<Cow<'_, Path>, FsError> {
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
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        ))
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0x20000
    }
}

fn is_symlink_or_reparse(meta: &Metadata) -> bool {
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
fn windows_file_identity(file: &File) -> io::Result<(u32, u32, u32)> {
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

#[cfg(windows)]
fn windows_same_file_handles(a: &File, b: &File) -> io::Result<bool> {
    let (vol_a, high_a, low_a) = windows_file_identity(a)?;
    let (vol_b, high_b, low_b) = windows_file_identity(b)?;
    if (high_a | low_a) == 0 || (high_b | low_b) == 0 {
        return Ok(false);
    }
    Ok(vol_a == vol_b && high_a == high_b && low_a == low_b)
}

fn is_same_file(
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
    let (mode, ctime_ms, is_fifo, is_socket, is_block_device, is_char_device) = {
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
        )
    };

    #[cfg(not(unix))]
    let (mode, ctime_ms, is_fifo, is_socket, is_block_device, is_char_device) = {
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
        )
    };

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
        is_fifo,
        is_socket,
        is_block_device,
        is_char_device,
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
        match open_opts.open(&candidate) {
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

    let file = File::open(path).map_err(|err| map_open_file_error(path, err))?;
    let meta = file.metadata().map_err(map_io_error)?;
    if meta.is_dir() {
        return Err(FsError::IsADirectory {
            source: io::Error::from(io::ErrorKind::IsADirectory),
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
/// [`crate::fs::FsErrorCode::InvalidPath`] and rejects conflicting
/// `create_new + append` options with [`crate::fs::FsErrorCode::InvalidArgument`].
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
///     WriteOptions { create: true, create_new: true, append: true },
/// )
/// .unwrap_err();
/// assert_eq!(err.code(), FsErrorCode::InvalidArgument);
/// ```
pub fn write_file(
    path: impl AsRef<Path>,
    bytes: impl AsRef<[u8]>,
    options: WriteOptions,
) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    if options.create_new && options.append {
        return Err(FsError::InvalidArgument {
            reason: "create_new and append cannot both be enabled",
        });
    }

    let mut open_opts = OpenOptions::new();
    open_opts
        .write(true)
        .create(options.create)
        .create_new(options.create_new)
        .append(options.append)
        .truncate(!options.append && !options.create_new);

    let mut file = open_opts
        .open(path)
        .map_err(|err| map_open_file_error(path, err))?;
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
        match fs::hard_link(guard.path(), path) {
            Ok(()) => {
                let _ = fs::remove_file(guard.path());
                guard.disarm();
            }
            Err(err) if err.kind() == io::ErrorKind::Unsupported => {
                match fs::symlink_metadata(path) {
                    Ok(_) => {
                        return Err(FsError::AlreadyExists {
                            source: io::Error::from(io::ErrorKind::AlreadyExists),
                        });
                    }
                    Err(meta_err) if meta_err.kind() == io::ErrorKind::NotFound => {
                        fs::rename(guard.path(), path).map_err(map_io_error)?;
                        guard.disarm();
                    }
                    Err(meta_err) => return Err(map_io_error(meta_err)),
                }
            }
            Err(err) => return Err(map_io_error(err)),
        }
    }

    #[cfg(unix)]
    if options.sync
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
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
    let name = entry
        .file_name()
        .into_string()
        .map_err(|_| FsError::InvalidUtf8 {
            reason: "directory entry name is not valid UTF-8",
        })?;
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

/// Lists direct entries in the directory at `path`, sorted deterministically by
/// [`DirEntry::name`].
///
/// Does not include `.` or `..` and does not follow symbolic links. On Windows,
/// directory junctions and other reparse points are classified as symbolic links
/// (not directories) via `is_symlink_or_reparse`, so callers do not treat them
/// as descendable directories. Fails closed with
/// [`crate::fs::FsErrorCode::InvalidUtf8`] if any entry name is not valid UTF-8.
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
/// let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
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

    entries.sort_by(|a, b| a.name.cmp(&b.name));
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

fn system_time_from_unix_secs(secs: f64) -> Result<SystemTime, FsError> {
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

fn open_for_utimes(path: &Path) -> Result<File, FsError> {
    match OpenOptions::new().write(true).open(path) {
        Ok(file) => Ok(file),
        Err(err) => {
            // Windows `File::set_times` needs `FILE_WRITE_ATTRIBUTES`, which
            // `write(true)` grants for regular files. Directories and read-only
            // files often refuse that open. A read-only open still lets Unix
            // `futimens` succeed for entries the process owns. Windows
            // directories still fail: opening them needs
            // `FILE_FLAG_BACKUP_SEMANTICS`, which std does not expose without
            // unsafe.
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
/// Regular files are opened with [`OpenOptions::write`] so Windows receives
/// `FILE_WRITE_ATTRIBUTES`. Directories fall back to a read-only open. That
/// succeeds on Unix for directories the process owns. On Windows, directory
/// timestamps may fail with [`crate::fs::FsErrorCode::PermissionDenied`]
/// because `std` cannot set `FILE_FLAG_BACKUP_SEMANTICS` without `unsafe`.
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

    let mut src = File::open(from).map_err(|err| map_open_file_error(from, err))?;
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
            dst_opts.custom_flags(unix_o_nofollow());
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

        let mut dst = dst_opts
            .open(to)
            .map_err(|err| map_copy_dest_open_error(to, err))?;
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
        if let Err(err) = dst.set_permissions(src_meta.permissions())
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

    let dst = dst_opts
        .open(to)
        .map_err(|err| map_open_file_error(to, err))?;
    let mut guard = FileCleanupGuard::new(to.to_path_buf());
    {
        let mut dst = dst;
        io::copy(&mut src, &mut dst).map_err(map_io_error)?;
        if let Err(err) = dst.set_permissions(src_meta.permissions())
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

    fs::canonicalize(path).map_err(map_io_error)
}

/// Checks caller accessibility for `path` against a bitmask of [`F_OK`],
/// [`R_OK`], [`W_OK`], and [`X_OK`] without using `unsafe`.
pub fn access(path: impl AsRef<Path>, mode: u32) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    if (mode & !(F_OK | R_OK | W_OK | X_OK)) != 0 {
        return Err(FsError::InvalidArgument {
            reason: "invalid access mode flags",
        });
    }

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
        if meta.is_file() {
            OpenOptions::new()
                .write(true)
                .open(path)
                .map_err(map_io_error)?;
        } else if meta.permissions().readonly() {
            return Err(FsError::PermissionDenied {
                source: io::Error::from(io::ErrorKind::PermissionDenied),
            });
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

/// Truncates or extends the regular file at `path` to `len` bytes.
pub fn truncate(path: impl AsRef<Path>, len: u64) -> Result<(), FsError> {
    let path = path.as_ref();
    validate_path(path)?;

    let mut opts = OpenOptions::new();
    opts.write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES};
        opts.access_mode(FILE_GENERIC_WRITE | FILE_READ_ATTRIBUTES);
    }
    let file = opts
        .open(path)
        .map_err(|err| map_open_file_error(path, err))?;
    if file.metadata().map_err(map_io_error)?.is_dir() {
        return Err(FsError::IsADirectory {
            source: io::Error::from(io::ErrorKind::IsADirectory),
        });
    }
    file.set_len(len).map_err(map_io_error)
}

fn lexical_normalize_abs(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn resolve_path_for_descendant_check(path: &Path) -> Result<PathBuf, FsError> {
    let abs = lexical_normalize_abs(&std::path::absolute(path).map_err(map_io_error)?);
    let mut probe = abs.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();

    loop {
        match fs::symlink_metadata(probe) {
            Ok(_) => {
                let mut resolved = fs::canonicalize(probe).map_err(map_io_error)?;
                for component in tail.into_iter().rev() {
                    if component == ".." {
                        resolved.pop();
                    } else if component != "." {
                        resolved.push(component);
                    }
                }
                return Ok(resolved);
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let Some(name) = probe.file_name() else {
                    let mut resolved = abs.clone();
                    for component in tail.into_iter().rev() {
                        if component == ".." {
                            resolved.pop();
                        } else if component != "." {
                            resolved.push(component);
                        }
                    }
                    return Ok(resolved);
                };
                tail.push(name.to_os_string());
                let Some(parent) = probe.parent() else {
                    return Ok(abs);
                };
                probe = parent;
            }
            Err(err) => return Err(map_io_error(err)),
        }
    }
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

    let mut entries = 0usize;
    let mut active_dirs = std::collections::HashSet::new();
    cp_recursive(src, dest, options, 0, &mut entries, &mut active_dirs)
}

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
        return cp_symlink(src, dest, options);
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
                        fs::create_dir(dest).map_err(map_io_error)?;
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(dest).map_err(map_io_error)?;
                }
                Err(err) => return Err(map_io_error(err)),
            }

            for item in fs::read_dir(src).map_err(map_io_error)? {
                let item = item.map_err(map_io_error)?;
                let name = item.file_name();
                cp_recursive(
                    &src.join(&name),
                    &dest.join(&name),
                    options,
                    depth + 1,
                    entries,
                    active_dirs,
                )?;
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
    )
}

fn cp_symlink(src: &Path, dest: &Path, options: &CpOptions) -> Result<(), FsError> {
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
    symlink(target, dest, kind)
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
