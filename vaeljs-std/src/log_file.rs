//! Bounded native file sink for the `vael:log/file` module.
//!
//! This is a shared, pure-`std` implementation (used identically by the
//! V8 runtime (`vaeljs-core`) and the QuickJS runtime
//! (`vaeljs-lite-core`) behind the JavaScript `FileProvider` facade).
//! The module is compiled out on `wasm32`, where no filesystem sink
//! exists.
//!
//! Safety properties:
//!
//! * **Symlink refusal.** On Unix, when the `libc` dependency is linked
//!   (any feature that pulls it in), the parent directory is pinned at
//!   open time by walking components with
//!   `openat(..., O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)`,
//!   rejecting any symlink ancestor. The log file itself is opened via
//!   that pinned dirfd with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`
//!   (real `libc::O_NOFOLLOW`, never a hardcoded arch value) and then
//!   verified with `fstat` semantics (`is_file`, not a symlink, single
//!   link). Rotation uses `unlinkat`/`renameat` against the pinned
//!   dirfd and reopens through the exact same verified path. Without
//!   `libc` linked, a path-based fallback performs the same ancestor,
//!   symlink, and regular-file checks before and after opening. On
//!   Windows every ancestor is rejected when it is a reparse point,
//!   the open uses `FILE_FLAG_OPEN_REPARSE_POINT`, and the same
//!   post-open verification runs in both open and rotation reopen.
//! * **Owner-only creation.** New files are created with mode `0o600`
//!   on Unix.
//! * **Bounded handles.** At most `MAX_LOG_FILE_HANDLES` files may be
//!   open in one table; surplus opens fail closed. Handles are closed
//!   by `close`, `close_all`, or table drop (runtime teardown).
//! * **Bounded writes.** Each `write` is capped at
//!   `MAX_LOG_LINE_BYTES` bytes; larger lines are rejected cleanly.
//! * **Bounded rotation.** Optional size-based rotation renames
//!   `path` -> `path.1` -> ... -> `path.N` (`max_bytes` in
//!   `1024..=1 GiB`, `max_files` in `1..=20`). A failed rotation marks
//!   the entry broken: later writes/flushes return an I/O error
//!   instead of panicking.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};

/// Maximum number of simultaneously open log files in one table.
pub const MAX_LOG_FILE_HANDLES: usize = 64;
/// Maximum bytes accepted from one `write` call (rejected beyond this).
pub const MAX_LOG_LINE_BYTES: usize = 64 * 1024;
/// Minimum accepted rotation threshold (`max_bytes`).
pub const MIN_ROTATE_BYTES: u64 = 1024;
/// Maximum accepted rotation threshold (`max_bytes`): 1 GiB.
pub const MAX_ROTATE_BYTES: u64 = 1024 * 1024 * 1024;
/// Maximum accepted rotated generations (`max_files`).
pub const MAX_ROTATE_FILES: u32 = 20;
/// Rotation generations used when `max_files` is `0` but rotation is on.
pub const DEFAULT_ROTATE_FILES: u32 = 5;

/// Failure modes of the log file sink. Messages never embed the target
/// path, so they are safe to surface to guest JavaScript.
#[derive(Debug)]
pub enum LogFileError {
    /// Caller supplied an invalid path or rotation bound.
    InvalidArgument {
        /// Static reason (never contains the path).
        reason: &'static str,
    },
    /// The path (or a rotation source/target) is a symlink/reparse point.
    SymlinkRefused,
    /// The bounded handle table is full.
    TooManyHandles,
    /// No open handle exists for the supplied id.
    UnknownHandle,
    /// Underlying OS I/O failure.
    Io(io::Error),
}

impl LogFileError {
    /// Stable machine-readable code for host bindings.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidArgument { .. } => "VAEL_LOG_FILE_INVALID_ARGUMENT",
            Self::SymlinkRefused => "VAEL_LOG_FILE_SYMLINK_REFUSED",
            Self::TooManyHandles => "VAEL_LOG_FILE_TOO_MANY_HANDLES",
            Self::UnknownHandle => "VAEL_LOG_FILE_UNKNOWN_HANDLE",
            Self::Io(_) => "VAEL_LOG_FILE_IO_ERROR",
        }
    }
}

impl std::fmt::Display for LogFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArgument { reason } => write!(f, "invalid log file argument: {reason}"),
            Self::SymlinkRefused => f.write_str("log file path must not be a symbolic link"),
            Self::TooManyHandles => f.write_str("too many open log files"),
            Self::UnknownHandle => f.write_str("unknown log file handle"),
            Self::Io(err) => write!(f, "log file I/O error: {err}"),
        }
    }
}

impl std::error::Error for LogFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

/// Result alias for sink operations.
pub type Result<T> = std::result::Result<T, LogFileError>;

fn io_invalid(reason: &'static str) -> LogFileError {
    LogFileError::InvalidArgument { reason }
}

fn broken_handle_error() -> LogFileError {
    LogFileError::Io(io::Error::new(
        io::ErrorKind::BrokenPipe,
        "log file handle is unavailable",
    ))
}

/// Options for [`LogFileTable::open`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogFileOptions {
    /// Rotate once the active file reaches this many bytes; `0` disables.
    pub max_bytes: u64,
    /// Rotated generations to keep (`1..=20`); `0` means
    /// [`DEFAULT_ROTATE_FILES`] when rotation is enabled.
    pub max_files: u32,
    /// Append to an existing file instead of truncating it.
    pub append: bool,
}

impl Default for LogFileOptions {
    fn default() -> Self {
        Self {
            max_bytes: 0,
            max_files: 0,
            append: true,
        }
    }
}

impl LogFileOptions {
    /// Validates the rotation bounds, returning the effective options.
    pub fn validated(&self) -> Result<Self> {
        if self.max_bytes != 0 && !(MIN_ROTATE_BYTES..=MAX_ROTATE_BYTES).contains(&self.max_bytes) {
            return Err(io_invalid("maxBytes must be between 1024 and 1073741824"));
        }
        if self.max_files > MAX_ROTATE_FILES {
            return Err(io_invalid("maxFiles must be between 1 and 20"));
        }
        let mut out = *self;
        if out.max_bytes != 0 && out.max_files == 0 {
            out.max_files = DEFAULT_ROTATE_FILES;
        }
        Ok(out)
    }
}

/// Parent directory pinned at open time (dirfd on the `libc` Unix
/// path, a verified path on the fallback/Windows path).
#[derive(Debug)]
struct PinnedDir {
    /// Parent path used by the fallback/Windows operations.
    parent: PathBuf,
    /// File name component of the log path.
    file_name: std::ffi::OsString,
    /// Pinned directory fd (Unix `libc` path only); closed on drop.
    #[cfg(unix)]
    #[allow(dead_code)]
    dir_fd: Option<std::os::fd::OwnedFd>,
}

#[derive(Debug)]
struct OpenLogFile {
    /// `None` only when broken (a rotation/reopen failed); `broken`
    /// records that state so writes/flushes fail cleanly.
    file: Option<File>,
    broken: bool,
    path: PathBuf,
    pinned: PinnedDir,
    max_bytes: u64,
    max_files: u32,
    written: u64,
}

/// Bounded open-handle table for log files (one per runtime).
///
/// Dropping the table closes every open handle.
#[derive(Debug, Default)]
pub struct LogFileTable {
    handles: HashMap<u32, OpenLogFile>,
    next_id: u32,
}

impl LogFileTable {
    /// Creates an empty table.
    #[must_use]
    pub fn new() -> Self {
        Self {
            handles: HashMap::new(),
            next_id: 1,
        }
    }

    /// Number of currently open handles.
    #[must_use]
    pub fn open_count(&self) -> usize {
        self.handles.len()
    }

    /// Whether the table holds no open handles.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }

    /// Opens `path` symlink-safely and returns its handle id.
    ///
    /// * Rejects empty/NUL paths and non-regular files.
    /// * Refuses symlink/reparse-point targets and symlink ancestors.
    /// * Creates with mode `0o600` on Unix.
    /// * Fails with [`LogFileError::TooManyHandles`] at the bound.
    pub fn open(&mut self, path: &Path, opts: &LogFileOptions) -> Result<u32> {
        let opts = opts.validated()?;
        // Rewrite only macOS's immutable root symlinks (`/var`, `/tmp`,
        // `/etc`) before any ancestor validation; every remaining
        // component is still pinned and verified below.
        let normalized = apply_macos_root_symlink_normalization(path);
        let path: &Path = &normalized;
        validate_path(path)?;
        if self.handles.len() >= MAX_LOG_FILE_HANDLES {
            return Err(LogFileError::TooManyHandles);
        }
        if path_is_symlink(path) {
            return Err(LogFileError::SymlinkRefused);
        }
        let pinned = pin_parent(path)?;
        let (file, written) = open_pinned(&pinned, opts.append)?;
        // Allocate an id that is not already in use (wrap-safe).
        let mut id = self.next_id;
        if id == 0 {
            id = 1;
        }
        while self.handles.contains_key(&id) {
            id = id.wrapping_add(1);
            if id == 0 {
                id = 1;
            }
        }
        self.next_id = id.wrapping_add(1);
        let entry = OpenLogFile {
            file: Some(file),
            broken: false,
            path: path.to_path_buf(),
            pinned,
            max_bytes: opts.max_bytes,
            max_files: opts.max_files,
            written,
        };
        self.handles.insert(id, entry);
        Ok(id)
    }

    /// Writes one (capped) line, rotating first when the size bound
    /// would be crossed. Lines over [`MAX_LOG_LINE_BYTES`] are
    /// rejected cleanly (never sliced mid-line). The line is written
    /// verbatim (callers supply the trailing newline).
    pub fn write(&mut self, id: u32, line: &str) -> Result<()> {
        if line.len() > MAX_LOG_LINE_BYTES {
            return Err(io_invalid("log line exceeds maximum size"));
        }
        let entry = self
            .handles
            .get_mut(&id)
            .ok_or(LogFileError::UnknownHandle)?;
        if entry.broken || entry.file.is_none() {
            return Err(broken_handle_error());
        }
        if entry.max_bytes != 0
            && entry.written > 0
            && entry.written.saturating_add(line.len() as u64) > entry.max_bytes
        {
            rotate(entry)?;
        }
        let file = entry.file.as_mut().ok_or_else(broken_handle_error)?;
        file.write_all(line.as_bytes()).map_err(LogFileError::Io)?;
        entry.written = entry.written.saturating_add(line.len() as u64);
        Ok(())
    }

    /// Flushes the OS buffer for `id` (`sync_data`).
    pub fn flush(&mut self, id: u32) -> Result<()> {
        let entry = self
            .handles
            .get_mut(&id)
            .ok_or(LogFileError::UnknownHandle)?;
        let file = entry.file.as_mut().ok_or_else(broken_handle_error)?;
        file.flush().map_err(LogFileError::Io)?;
        file.sync_data().map_err(LogFileError::Io)
    }

    /// Closes `id`. Unknown ids are accepted (idempotent dispose).
    pub fn close(&mut self, id: u32) -> Result<()> {
        // Dropping the entry closes the file and any pinned dirfd.
        let _ = self.handles.remove(&id);
        Ok(())
    }

    /// Closes every open handle.
    pub fn close_all(&mut self) {
        self.handles.clear();
    }
}

impl Drop for LogFileTable {
    fn drop(&mut self) {
        // Handles close via `File`/`OwnedFd` drop; clear explicitly.
        self.handles.clear();
    }
}

fn validate_path(path: &Path) -> Result<()> {
    let bytes = path.as_os_str().as_encoded_bytes();
    if bytes.is_empty() {
        return Err(io_invalid("path must not be empty"));
    }
    if bytes.contains(&0) {
        return Err(io_invalid("path must not contain NUL bytes"));
    }
    if path.file_name().is_none() {
        return Err(io_invalid("path must name a file"));
    }
    Ok(())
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

fn path_is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| is_symlink_or_reparse(&meta))
}

/// Pure prefix rewrite for macOS's OS-immutable root symlinks.
///
/// Only an absolute path whose first normal component is literally
/// `var`, `tmp`, or `etc` is rewritten (`/<comp>/rest` ->
/// `/private/<comp>/rest`); every other path is returned untouched.
/// This helper performs no filesystem access, so it is unit-testable on
/// any platform; the runtime filesystem check that gates its use on
/// macOS lives in [`apply_macos_root_symlink_normalization`]. No other
/// symlink anywhere in the path is followed or canonicalized here:
/// every component under the rewritten prefix and the final filename
/// are still walked and pinned with strict `O_NOFOLLOW` checks.
#[cfg(any(
    all(test, unix),
    all(
        target_os = "macos",
        any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )
    )
))]
fn normalize_macos_root_symlink(path: &Path) -> Cow<'_, Path> {
    if !path.is_absolute() {
        return Cow::Borrowed(path);
    }
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::RootDir)) {
        return Cow::Borrowed(path);
    }
    let Some(Component::Normal(first)) = components.next() else {
        return Cow::Borrowed(path);
    };
    let Some(first) = first.to_str() else {
        return Cow::Borrowed(path);
    };
    if !matches!(first, "var" | "tmp" | "etc") {
        return Cow::Borrowed(path);
    }
    let rest = path
        .strip_prefix(format!("/{first}"))
        .unwrap_or_else(|_| Path::new(""));
    let mut rewritten = PathBuf::from("/private");
    rewritten.push(first);
    rewritten.push(rest);
    Cow::Owned(rewritten)
}

/// Applies [`normalize_macos_root_symlink`] only when the injectable
/// `read_link` reports that `/<comp>` is a symlink to `private/<comp>`
/// (written either relative or absolute). A non-symlink (`None`) or a
/// symlink to anywhere else fails closed with the path untouched, so
/// this helper never widens accepted prefixes on its own. Testable on
/// any platform via the closure; production passes
/// `macos_root_read_link`.
#[cfg(any(
    all(test, unix),
    all(
        target_os = "macos",
        any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )
    )
))]
fn normalize_macos_root_symlink_with<F>(path: &Path, mut read_link: F) -> Cow<'_, Path>
where
    F: FnMut(&str) -> Option<PathBuf>,
{
    if !path.is_absolute() {
        return Cow::Borrowed(path);
    }
    let mut components = path.components();
    if !matches!(components.next(), Some(Component::RootDir)) {
        return Cow::Borrowed(path);
    }
    let Some(Component::Normal(first)) = components.next() else {
        return Cow::Borrowed(path);
    };
    let Some(first) = first.to_str() else {
        return Cow::Borrowed(path);
    };
    if !matches!(first, "var" | "tmp" | "etc") {
        return Cow::Borrowed(path);
    }
    match read_link(first) {
        Some(target)
            if target == Path::new(&format!("private/{first}"))
                || target == Path::new(&format!("/private/{first}")) =>
        {
            normalize_macos_root_symlink(path)
        }
        _ => Cow::Borrowed(path),
    }
}

/// Production `read_link` for [`normalize_macos_root_symlink_with`]:
/// `Some(target)` only when `/<comp>` exists and is a symlink,
/// otherwise `None` (missing, unreadable, or not a symlink).
#[cfg(all(
    target_os = "macos",
    any(
        feature = "archive",
        feature = "env",
        feature = "exec",
        feature = "fetch",
        feature = "fs",
        feature = "os",
        feature = "unix",
        feature = "linux",
        feature = "freebsd",
        feature = "darwin-plist",
        feature = "win32-pe",
        feature = "keepass"
    )
))]
fn macos_root_read_link(comp: &str) -> Option<PathBuf> {
    let root = format!("/{comp}");
    let meta = std::fs::symlink_metadata(&root).ok()?;
    if !meta.file_type().is_symlink() {
        return None;
    }
    std::fs::read_link(&root).ok()
}

/// Applies [`normalize_macos_root_symlink`] on macOS only when the
/// first component is verified at runtime to be the OS-immutable root
/// symlink (`/var` -> `/private/var`, `/tmp` -> `/private/tmp`,
/// `/etc` -> `/private/etc`) AND the `libc` dirfd-pinned
/// implementation (`pin_parent_libc`) is compiled in — the exact same
/// `#[cfg(all(target_os = "macos", any(feature = "archive",
/// feature = "env", feature = "exec", feature = "fetch",
/// feature = "fs", feature = "os", feature = "unix",
/// feature = "linux", feature = "freebsd",
/// feature = "darwin-plist", feature = "win32-pe",
/// feature = "keepass")))]` predicate. In macOS builds without
/// `libc` this fails closed (`Cow::Borrowed(path)`) so the
/// path-based fallback never widens accepted prefixes; it is also a
/// no-op on every other platform. The rewrite touches only that root
/// component; all remaining components and the final filename remain
/// subject to strict `O_NOFOLLOW` pinning and post-open verification.
#[allow(unreachable_code)] // macOS+libc builds always take the early return above.
fn apply_macos_root_symlink_normalization(path: &Path) -> Cow<'_, Path> {
    #[cfg(all(
        target_os = "macos",
        any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )
    ))]
    {
        return normalize_macos_root_symlink_with(path, macos_root_read_link);
    }
    Cow::Borrowed(path)
}

/// Post-open verification shared by open and rotation reopen:
/// regular file only, never a symlink/reparse point, single link.
fn verify_opened_file(file: &File) -> Result<Metadata> {
    let meta = file.metadata().map_err(LogFileError::Io)?;
    if is_symlink_or_reparse(&meta) {
        return Err(LogFileError::SymlinkRefused);
    }
    if !meta.is_file() {
        return Err(io_invalid("log path must refer to a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if meta.nlink() != 1 {
            return Err(io_invalid("log path must have a single link"));
        }
    }
    Ok(meta)
}

/// Rejects any symlink/reparse ancestor component of `path`
/// (fallback/Windows pinning and rotation re-verification).
#[cfg(not(all(
    unix,
    any(
        feature = "archive",
        feature = "env",
        feature = "exec",
        feature = "fetch",
        feature = "fs",
        feature = "os",
        feature = "unix",
        feature = "linux",
        feature = "freebsd",
        feature = "darwin-plist",
        feature = "win32-pe",
        feature = "keepass"
    )
)))]
fn verify_ancestors(path: &Path) -> Result<()> {
    let normalized = apply_macos_root_symlink_normalization(path);
    let path: &Path = &normalized;
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let mut current = PathBuf::new();
    for component in parent.components() {
        match component {
            Component::Prefix(prefix) => {
                current.push(prefix.as_os_str());
                continue;
            }
            Component::RootDir => {
                current.push(Component::RootDir.as_os_str());
                continue;
            }
            Component::CurDir => continue,
            component => current.push(component.as_os_str()),
        }
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err(LogFileError::SymlinkRefused);
                }
                if !meta.is_dir() {
                    // A non-directory ancestor makes the open fail
                    // with ENOTDIR; surface it as a plain I/O error.
                    return Err(LogFileError::Io(io::Error::new(
                        io::ErrorKind::NotADirectory,
                        "log parent is not a directory",
                    )));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // Missing ancestor: the subsequent open reports it.
            }
            Err(err) => return Err(LogFileError::Io(err)),
        }
    }
    Ok(())
}

/// Pins the parent directory of `path` at open time.
fn pin_parent(path: &Path) -> Result<PinnedDir> {
    let normalized = apply_macos_root_symlink_normalization(path);
    let path: &Path = &normalized;
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let parent_path = if parent.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        parent.to_path_buf()
    };
    let file_name = path
        .file_name()
        .map_or_else(std::ffi::OsString::new, std::ffi::OsString::from);

    #[cfg(all(
        unix,
        any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )
    ))]
    {
        let fd = pin_parent_libc(path)?;
        Ok(PinnedDir {
            parent: parent_path,
            file_name,
            dir_fd: Some(fd),
        })
    }
    #[cfg(not(all(
        unix,
        any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )
    )))]
    {
        verify_ancestors(path)?;
        Ok(PinnedDir {
            parent: parent_path,
            file_name,
            #[cfg(unix)]
            dir_fd: None,
        })
    }
}

#[cfg(all(
    unix,
    any(
        feature = "archive",
        feature = "env",
        feature = "exec",
        feature = "fetch",
        feature = "fs",
        feature = "os",
        feature = "unix",
        feature = "linux",
        feature = "freebsd",
        feature = "darwin-plist",
        feature = "win32-pe",
        feature = "keepass"
    )
))]
fn pin_parent_libc(path: &Path) -> Result<std::os::fd::OwnedFd> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::ffi::OsStrExt as _;

    fn cstring(bytes: &[u8]) -> Result<std::ffi::CString> {
        std::ffi::CString::new(bytes).map_err(|_| io_invalid("path must not contain NUL bytes"))
    }
    fn open_dir(at: i32, name: &std::ffi::CString) -> Result<OwnedFd> {
        // SAFETY: `name` is a NUL-terminated CString owned by the
        // caller; `at` is a live dirfd (or AT_FDCWD).
        let fd = unsafe {
            libc::openat(
                at,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ELOOP) {
                return Err(LogFileError::SymlinkRefused);
            }
            // Linux reports ENOTDIR (not ELOOP) for a symlinked
            // directory component under O_DIRECTORY|O_NOFOLLOW;
            // probe the component itself to classify precisely.
            let mut slot = std::mem::MaybeUninit::<libc::stat>::zeroed();
            // SAFETY: `slot` is valid zeroed stat storage; `name` is
            // caller-owned and NUL-terminated.
            let probe = unsafe {
                libc::fstatat(
                    at,
                    name.as_ptr(),
                    slot.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if probe == 0 {
                // SAFETY: `fstatat` succeeded and filled `slot`.
                let mode = unsafe { slot.assume_init() }.st_mode;
                if mode & libc::S_IFMT == libc::S_IFLNK {
                    return Err(LogFileError::SymlinkRefused);
                }
            }
            return Err(LogFileError::Io(err));
        }
        // SAFETY: `fd` is a freshly opened directory descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    let normalized = apply_macos_root_symlink_normalization(path);
    let path: &Path = &normalized;
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let absolute = parent.is_absolute();
    let start = cstring(if absolute { b"/" } else { b"." })?;
    let mut current = open_dir(libc::AT_FDCWD, &start)?;
    for component in parent.components() {
        let name_bytes: &[u8] = match component {
            Component::RootDir | Component::Prefix(_) => continue,
            Component::CurDir => b".",
            Component::ParentDir => b"..",
            Component::Normal(name) => name.as_bytes(),
        };
        let name = cstring(name_bytes)?;
        let next = open_dir(current.as_raw_fd(), &name)?;
        // fstat-verify the new directory via a dup'd File handle.
        // SAFETY: `next` is a live owned directory descriptor.
        let dup_fd = unsafe { libc::fcntl(next.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if dup_fd < 0 {
            return Err(LogFileError::Io(io::Error::last_os_error()));
        }
        // SAFETY: `dup_fd` is a freshly duplicated descriptor.
        let dup_file = unsafe { File::from_raw_fd(dup_fd) };
        let meta = dup_file.metadata().map_err(LogFileError::Io)?;
        if is_symlink_or_reparse(&meta) || !meta.is_dir() {
            return Err(LogFileError::SymlinkRefused);
        }
        current = next;
    }
    Ok(current)
}

/// Opens the log file inside `pinned`. Returns the handle and the
/// byte count already in the file (for append-mode rotation).
fn open_pinned(pinned: &PinnedDir, append: bool) -> Result<(File, u64)> {
    #[cfg(all(
        unix,
        any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )
    ))]
    {
        if let Some(dir_fd) = &pinned.dir_fd {
            return open_pinned_libc(dir_fd, &pinned.file_name, append);
        }
    }
    let full_path = pinned.parent.join(&pinned.file_name);
    open_log_file_fallback(&full_path, append)
}

#[cfg(all(
    unix,
    any(
        feature = "archive",
        feature = "env",
        feature = "exec",
        feature = "fetch",
        feature = "fs",
        feature = "os",
        feature = "unix",
        feature = "linux",
        feature = "freebsd",
        feature = "darwin-plist",
        feature = "win32-pe",
        feature = "keepass"
    )
))]
fn open_pinned_libc(
    dir_fd: &std::os::fd::OwnedFd,
    file_name: &std::ffi::OsStr,
    append: bool,
) -> Result<(File, u64)> {
    use std::os::fd::{AsRawFd as _, FromRawFd as _};
    use std::os::unix::ffi::OsStrExt as _;

    let name = std::ffi::CString::new(file_name.as_bytes())
        .map_err(|_| io_invalid("path must not contain NUL bytes"))?;
    let mut flags =
        libc::O_WRONLY | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    if append {
        flags |= libc::O_APPEND;
    }
    // Deliberately no `O_TRUNC` here: truncation happens only after
    // `verify_opened_file` has rejected hardlinked/non-regular/symlink
    // targets, so a refused open never modifies existing file bytes.
    // SAFETY: `dir_fd` is a live pinned directory descriptor and
    // `name` is a caller-owned NUL-terminated CString.
    let fd = unsafe { libc::openat(dir_fd.as_raw_fd(), name.as_ptr(), flags, 0o600) };
    if fd < 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ELOOP) {
            return Err(LogFileError::SymlinkRefused);
        }
        return Err(LogFileError::Io(err));
    }
    // SAFETY: `fd` is a freshly opened file descriptor transferred
    // to this `File`.
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = verify_opened_file(&file)?;
    if append {
        Ok((file, meta.len()))
    } else {
        file.set_len(0).map_err(LogFileError::Io)?;
        Ok((file, 0))
    }
}

/// `O_NOFOLLOW` for the no-`libc`-linked Unix fallback, spelled per
/// OS/arch (Linux/Android `aarch64`/`arm`/`powerpc` differ from
/// `x86_64`); the primary path uses real `libc::O_NOFOLLOW`.
#[cfg(all(
    unix,
    not(any(
        feature = "archive",
        feature = "env",
        feature = "exec",
        feature = "fetch",
        feature = "fs",
        feature = "os",
        feature = "unix",
        feature = "linux",
        feature = "freebsd",
        feature = "darwin-plist",
        feature = "win32-pe",
        feature = "keepass"
    ))
))]
const FALLBACK_O_NOFOLLOW: i32 = {
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "aarch64",
            target_arch = "arm",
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
            target_arch = "aarch64",
            target_arch = "arm",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        ))
    ))]
    {
        0x2_0000
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        0x0100
    }
};

/// `O_NONBLOCK` for the no-`libc`-linked Unix fallback, spelled per
/// OS/arch (Linux MIPS differs from Linux x86/ARM/ARM64/RISC-V/
/// PowerPC; macOS/FreeBSD differ again); the primary path uses real
/// `libc::O_NONBLOCK`.
#[cfg(all(
    unix,
    not(any(
        feature = "archive",
        feature = "env",
        feature = "exec",
        feature = "fetch",
        feature = "fs",
        feature = "os",
        feature = "unix",
        feature = "linux",
        feature = "freebsd",
        feature = "darwin-plist",
        feature = "win32-pe",
        feature = "keepass"
    ))
))]
const FALLBACK_O_NONBLOCK: i32 = {
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "mips", target_arch = "mips64")
    ))]
    {
        0x4000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(target_arch = "mips", target_arch = "mips64"))
    ))]
    {
        0o4000
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        0x0004
    }
};

/// Path-based open for the fallback/Windows path. Pre-checks refuse
/// an existing non-regular file (e.g. a FIFO) before opening, and
/// the opened handle is verified exactly like the `libc` path.
fn open_log_file_fallback(path: &Path, append: bool) -> Result<(File, u64)> {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if is_symlink_or_reparse(&meta) {
            return Err(LogFileError::SymlinkRefused);
        }
        if !meta.is_file() {
            return Err(io_invalid("log path must refer to a regular file"));
        }
    }
    let mut opts = OpenOptions::new();
    opts.write(true).create(true);
    if append {
        opts.append(true);
    }
    // Deliberately no `.truncate(true)` here: truncation happens only
    // after `verify_opened_file` has rejected hardlinked/non-regular/
    // symlink targets, so a refused open never modifies file bytes.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
        #[cfg(not(any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )))]
        opts.custom_flags(FALLBACK_O_NOFOLLOW | FALLBACK_O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path).map_err(|err| {
        if path_is_symlink(path) {
            LogFileError::SymlinkRefused
        } else {
            LogFileError::Io(err)
        }
    })?;
    let meta = verify_opened_file(&file)?;
    if append {
        Ok((file, meta.len()))
    } else {
        file.set_len(0).map_err(LogFileError::Io)?;
        Ok((file, 0))
    }
}

fn rotated_name(file_name: &std::ffi::OsStr, generation: u32) -> std::ffi::OsString {
    let mut name = file_name.to_os_string();
    name.push(format!(".{generation}"));
    name
}

fn rotated_path(path: &Path, generation: u32) -> PathBuf {
    let file_name = path.file_name().unwrap_or_default();
    let rotated = rotated_name(file_name, generation);
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(rotated),
        _ => PathBuf::from(rotated),
    }
}

/// Checks one rotation candidate name/path for symlink-ness.
/// Missing candidates are fine (`Ok`).
fn candidate_is_symlink(
    _pinned: &PinnedDir,
    name: &std::ffi::OsStr,
    full_path: &Path,
) -> Result<bool> {
    #[cfg(all(
        unix,
        any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )
    ))]
    if let Some(dir_fd) = &_pinned.dir_fd {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::ffi::OsStrExt as _;
        let c_name = std::ffi::CString::new(name.as_bytes())
            .map_err(|_| io_invalid("path must not contain NUL bytes"))?;
        let mut slot = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: `slot` is valid zeroed storage for the stat output;
        // `c_name` is caller-owned and NUL-terminated.
        let rc = unsafe {
            libc::fstatat(
                dir_fd.as_raw_fd(),
                c_name.as_ptr(),
                slot.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::NotFound {
                return Ok(false);
            }
            return Err(LogFileError::Io(err));
        }
        // SAFETY: `fstatat` succeeded and filled `slot`.
        let mode = unsafe { slot.assume_init() }.st_mode;
        return Ok(mode & libc::S_IFMT == libc::S_IFLNK);
    }
    let _ = name;
    Ok(path_is_symlink(full_path))
}

/// Unlinks `name` inside the pinned dir; missing names are `Ok`.
fn remove_pinned(_pinned: &PinnedDir, name: &std::ffi::OsStr, full_path: &Path) -> Result<()> {
    #[cfg(all(
        unix,
        any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )
    ))]
    if let Some(dir_fd) = &_pinned.dir_fd {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::ffi::OsStrExt as _;
        let c_name = std::ffi::CString::new(name.as_bytes())
            .map_err(|_| io_invalid("path must not contain NUL bytes"))?;
        // SAFETY: `dir_fd` is live and `c_name` is caller-owned.
        let rc = unsafe { libc::unlinkat(dir_fd.as_raw_fd(), c_name.as_ptr(), 0) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::NotFound {
                return Ok(());
            }
            return Err(LogFileError::Io(err));
        }
        return Ok(());
    }
    let _ = name;
    match std::fs::remove_file(full_path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(LogFileError::Io(err)),
    }
}

/// Renames `src` to `dst` inside the pinned dir; a missing source
/// is `Ok` (its generation simply was never created).
fn rename_pinned(
    _pinned: &PinnedDir,
    src_name: &std::ffi::OsStr,
    dst_name: &std::ffi::OsStr,
    src_path: &Path,
    dst_path: &Path,
) -> Result<()> {
    #[cfg(all(
        unix,
        any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )
    ))]
    if let Some(dir_fd) = &_pinned.dir_fd {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::ffi::OsStrExt as _;
        let c_src = std::ffi::CString::new(src_name.as_bytes())
            .map_err(|_| io_invalid("path must not contain NUL bytes"))?;
        let c_dst = std::ffi::CString::new(dst_name.as_bytes())
            .map_err(|_| io_invalid("path must not contain NUL bytes"))?;
        // SAFETY: `dir_fd` is live and both names are caller-owned.
        let rc = unsafe {
            libc::renameat(
                dir_fd.as_raw_fd(),
                c_src.as_ptr(),
                dir_fd.as_raw_fd(),
                c_dst.as_ptr(),
            )
        };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::NotFound {
                return Ok(());
            }
            return Err(LogFileError::Io(err));
        }
        return Ok(());
    }
    let _ = (src_name, dst_name);
    match std::fs::rename(src_path, dst_path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(LogFileError::Io(err)),
    }
}

/// Rotates `entry` through its generation chain and reopens a fresh
/// file. Every source and destination is verified non-symlink
/// before anything is renamed. On any failure the entry is marked
/// broken (never left in a panicking half-state) and the error is
/// returned to the caller.
fn rotate(entry: &mut OpenLogFile) -> Result<()> {
    let generations = entry.max_files.max(1);
    let result = rotate_inner(entry, generations);
    match result {
        Ok(()) => Ok(()),
        Err(err) => {
            entry.broken = true;
            entry.file = None;
            Err(err)
        }
    }
}

fn rotate_inner(entry: &mut OpenLogFile, generations: u32) -> Result<()> {
    // Fallback/Windows paths re-verify ancestors at rotation time;
    // the pinned dirfd path cannot be redirected by construction.
    #[cfg(not(all(
        unix,
        any(
            feature = "archive",
            feature = "env",
            feature = "exec",
            feature = "fetch",
            feature = "fs",
            feature = "os",
            feature = "unix",
            feature = "linux",
            feature = "freebsd",
            feature = "darwin-plist",
            feature = "win32-pe",
            feature = "keepass"
        )
    )))]
    verify_ancestors(&entry.path)?;

    let base_name = entry.pinned.file_name.clone();
    for generation in 0..=generations {
        let name = if generation == 0 {
            base_name.clone()
        } else {
            rotated_name(&base_name, generation)
        };
        let full_path = if generation == 0 {
            entry.path.clone()
        } else {
            rotated_path(&entry.path, generation)
        };
        if candidate_is_symlink(&entry.pinned, &name, &full_path)? {
            return Err(LogFileError::SymlinkRefused);
        }
    }
    // Close the active handle before renaming it.
    drop(entry.file.take());
    let last_name = rotated_name(&base_name, generations);
    let last_path = rotated_path(&entry.path, generations);
    remove_pinned(&entry.pinned, &last_name, &last_path)?;
    for generation in (1..generations).rev() {
        let src_name = rotated_name(&base_name, generation);
        let dst_name = rotated_name(&base_name, generation + 1);
        let src_path = rotated_path(&entry.path, generation);
        let dst_path = rotated_path(&entry.path, generation + 1);
        rename_pinned(&entry.pinned, &src_name, &dst_name, &src_path, &dst_path)?;
    }
    let first_name = rotated_name(&base_name, 1);
    rename_pinned(
        &entry.pinned,
        &base_name,
        &first_name,
        &entry.path.clone(),
        &rotated_path(&entry.path, 1),
    )?;
    let (file, _) = open_pinned(&entry.pinned, false)?;
    entry.file = Some(file);
    entry.written = 0;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |dur| dur.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "vael-log-file-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    #[test]
    fn write_flush_close_round_trip() {
        let dir = scratch_dir("round-trip");
        let path = dir.join("app.log");
        let mut table = LogFileTable::new();
        let opts = LogFileOptions {
            append: false,
            ..Default::default()
        };
        let id = table.open(&path, &opts).expect("open");
        table.write(id, "hello\n").expect("write");
        table.flush(id).expect("flush");
        table.close(id).expect("close");
        assert!(table.is_empty());
        let text = std::fs::read_to_string(&path).expect("read back");
        assert_eq!(text, "hello\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "created owner-only");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn append_false_truncates_existing() {
        let dir = scratch_dir("truncate");
        let path = dir.join("app.log");
        std::fs::write(&path, "old contents here\n").expect("seed");
        let mut table = LogFileTable::new();
        let id = table
            .open(
                &path,
                &LogFileOptions {
                    append: false,
                    ..Default::default()
                },
            )
            .expect("open");
        table.write(id, "new\n").expect("write");
        table.close(id).expect("close");
        assert_eq!(std::fs::read_to_string(&path).expect("read back"), "new\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn hardlinked_target_is_not_truncated_on_refused_open() {
        let dir = scratch_dir("hardlink");
        let path = dir.join("app.log");
        std::fs::write(&path, "secret data\n").expect("seed");
        let alias = dir.join("alias.log");
        std::fs::hard_link(&path, &alias).expect("create hardlink");
        let mut table = LogFileTable::new();
        let err = table
            .open(
                &path,
                &LogFileOptions {
                    append: false,
                    ..Default::default()
                },
            )
            .expect_err("hardlinked target (nlink == 2) must be refused");
        assert!(
            matches!(err, LogFileError::InvalidArgument { .. }),
            "got {err:?}"
        );
        // The refused open must not have truncated either name.
        assert_eq!(
            std::fs::read_to_string(&path).expect("read back"),
            "secret data\n"
        );
        assert_eq!(
            std::fs::read_to_string(&alias).expect("read alias"),
            "secret data\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_target_is_refused() {
        let dir = scratch_dir("symlink");
        let target = dir.join("real.log");
        std::fs::write(&target, "secret\n").expect("seed target");
        let link = dir.join("link.log");
        std::os::unix::fs::symlink(&target, &link).expect("create symlink");
        let mut table = LogFileTable::new();
        let err = table
            .open(&link, &LogFileOptions::default())
            .expect_err("symlink must be refused");
        assert!(matches!(err, LogFileError::SymlinkRefused));
        assert_eq!(err.code(), "VAEL_LOG_FILE_SYMLINK_REFUSED");
        assert_eq!(
            std::fs::read_to_string(&target).expect("target intact"),
            "secret\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_ancestor_is_refused() {
        let dir = scratch_dir("symlink-ancestor");
        let real = dir.join("real");
        std::fs::create_dir(&real).expect("create real dir");
        let link_dir = dir.join("linkdir");
        std::os::unix::fs::symlink(&real, &link_dir).expect("create dir symlink");
        let mut table = LogFileTable::new();
        let err = table
            .open(&link_dir.join("app.log"), &LogFileOptions::default())
            .expect_err("symlink ancestor must be refused");
        assert!(matches!(err, LogFileError::SymlinkRefused));
        assert!(
            !real.join("app.log").exists(),
            "no file created through the link"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn fifo_target_is_refused_without_blocking() {
        let dir = scratch_dir("fifo");
        let path = dir.join("pipe.log");
        let status = std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .expect("run mkfifo");
        assert!(status.success(), "mkfifo succeeds");
        let mut table = LogFileTable::new();
        let err = table
            .open(&path, &LogFileOptions::default())
            .expect_err("fifo must be refused");
        assert!(matches!(
            err,
            LogFileError::InvalidArgument { .. } | LogFileError::Io(_)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotation_keeps_bounded_generations() {
        let dir = scratch_dir("rotation");
        let path = dir.join("app.log");
        let mut table = LogFileTable::new();
        let opts = LogFileOptions {
            max_bytes: MIN_ROTATE_BYTES,
            max_files: 2,
            append: false,
        };
        let id = table.open(&path, &opts).expect("open");
        let line_a = format!("{}\n", "a".repeat(600));
        let line_b = format!("{}\n", "b".repeat(600));
        let line_c = format!("{}\n", "c".repeat(600));
        table.write(id, &line_a).expect("write a");
        table.write(id, &line_b).expect("write b rotates a to .1");
        table
            .write(id, &line_c)
            .expect("write c rotates b to .1, a to .2");
        table.close(id).expect("close");
        assert_eq!(std::fs::read_to_string(&path).expect("current"), line_c);
        assert_eq!(
            std::fs::read_to_string(rotated_path(&path, 1)).expect("gen1"),
            line_b
        );
        assert_eq!(
            std::fs::read_to_string(rotated_path(&path, 2)).expect("gen2"),
            line_a
        );
        assert!(!rotated_path(&path, 3).exists(), "no third generation");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotation_failure_is_clean_and_never_panics() {
        let dir = scratch_dir("rotation-failure");
        let path = dir.join("app.log");
        // A pre-created directory where the oldest rotation
        // generation belongs makes rotation fail (EISDIR on unlink).
        std::fs::create_dir(rotated_path(&path, 2)).expect("create blocking dir");
        let mut table = LogFileTable::new();
        let opts = LogFileOptions {
            max_bytes: MIN_ROTATE_BYTES,
            max_files: 2,
            append: false,
        };
        let id = table.open(&path, &opts).expect("open");
        let line = format!("{}\n", "a".repeat(600));
        table.write(id, &line).expect("write a");
        let err = table
            .write(id, &line)
            .expect_err("rotation must fail cleanly, not panic");
        assert!(matches!(err, LogFileError::Io(_)), "got {err:?}");
        // Subsequent writes/flushes report the broken handle cleanly.
        assert!(matches!(table.write(id, &line), Err(LogFileError::Io(_))));
        assert!(matches!(table.flush(id), Err(LogFileError::Io(_))));
        table.close(id).expect("close broken handle");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_rotation_generation_is_refused() {
        let dir = scratch_dir("rotation-symlink");
        let path = dir.join("app.log");
        let target = dir.join("real.log");
        std::fs::write(&target, "secret\n").expect("seed target");
        std::os::unix::fs::symlink(&target, rotated_path(&path, 1))
            .expect("create generation symlink");
        let mut table = LogFileTable::new();
        let opts = LogFileOptions {
            max_bytes: MIN_ROTATE_BYTES,
            max_files: 2,
            append: false,
        };
        let id = table.open(&path, &opts).expect("open");
        let line = format!("{}\n", "a".repeat(600));
        table.write(id, &line).expect("write a");
        let err = table
            .write(id, &line)
            .expect_err("symlink generation must be refused");
        assert!(matches!(err, LogFileError::SymlinkRefused), "got {err:?}");
        assert_eq!(
            std::fs::read_to_string(&target).expect("target intact"),
            "secret\n"
        );
        assert!(matches!(table.flush(id), Err(LogFileError::Io(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handle_table_is_bounded_and_close_is_idempotent() {
        let dir = scratch_dir("bounded");
        let mut table = LogFileTable::new();
        let mut ids = Vec::new();
        for i in 0..MAX_LOG_FILE_HANDLES {
            let id = table
                .open(&dir.join(format!("f{i}.log")), &LogFileOptions::default())
                .expect("open within bound");
            ids.push(id);
        }
        let err = table
            .open(&dir.join("overflow.log"), &LogFileOptions::default())
            .expect_err("overflow must fail closed");
        assert!(matches!(err, LogFileError::TooManyHandles));
        for id in &ids {
            table.close(*id).expect("close");
        }
        table.close(ids[0]).expect("double close is idempotent");
        table.close(999_999).expect("double close is idempotent");
        assert!(matches!(
            table.write(999_999, "x\n"),
            Err(LogFileError::UnknownHandle)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_over_cap_are_rejected_not_sliced() {
        let dir = scratch_dir("cap");
        let path = dir.join("app.log");
        let mut table = LogFileTable::new();
        let id = table.open(&path, &LogFileOptions::default()).expect("open");
        let big = "x".repeat(100 * 1024);
        let err = table
            .write(id, &big)
            .expect_err("oversized line must be rejected");
        assert!(matches!(err, LogFileError::InvalidArgument { .. }));
        table.write(id, "ok\n").expect("write after rejected line");
        table.close(id).expect("close");
        assert_eq!(std::fs::read_to_string(&path).expect("read back"), "ok\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_rotation_bounds_are_rejected() {
        let dir = scratch_dir("bounds");
        let mut table = LogFileTable::new();
        let bad_bytes = LogFileOptions {
            max_bytes: 512,
            max_files: 2,
            ..Default::default()
        };
        assert!(matches!(
            table.open(&dir.join("a.log"), &bad_bytes),
            Err(LogFileError::InvalidArgument { .. })
        ));
        let bad_files = LogFileOptions {
            max_bytes: MIN_ROTATE_BYTES,
            max_files: 21,
            ..Default::default()
        };
        assert!(matches!(
            table.open(&dir.join("b.log"), &bad_files),
            Err(LogFileError::InvalidArgument { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn macos_root_symlink_prefix_rewrite() {
        // Only a leading `var`/`tmp`/`etc` component is rewritten.
        assert_eq!(
            normalize_macos_root_symlink(Path::new("/var/folders/x/app.log")).into_owned(),
            PathBuf::from("/private/var/folders/x/app.log")
        );
        assert_eq!(
            normalize_macos_root_symlink(Path::new("/tmp/app.log")).into_owned(),
            PathBuf::from("/private/tmp/app.log")
        );
        assert_eq!(
            normalize_macos_root_symlink(Path::new("/etc/app.log")).into_owned(),
            PathBuf::from("/private/etc/app.log")
        );
        // Already-private, non-root, relative, and lookalike prefixes
        // are left untouched.
        for untouched in [
            "/private/var/app.log",
            "/users/var/app.log",
            "var/app.log",
            "/var2/app.log",
        ] {
            assert_eq!(
                normalize_macos_root_symlink(Path::new(untouched)).into_owned(),
                PathBuf::from(untouched),
                "{untouched} must not be rewritten"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn macos_root_symlink_prefix_edge_cases() {
        // A bare root component or a trailing slash rewrites cleanly
        // to `/private/<comp>` without panicking (no file component is
        // invented and no `..`/empty component leaks through).
        for (input, expected) in [
            ("/var", "/private/var"),
            ("/var/", "/private/var"),
            ("/tmp", "/private/tmp"),
            ("/tmp/", "/private/tmp"),
            ("/etc", "/private/etc"),
            ("/etc/", "/private/etc"),
        ] {
            assert_eq!(
                normalize_macos_root_symlink(Path::new(input)).into_owned(),
                PathBuf::from(expected),
                "{input} must rewrite cleanly to {expected}"
            );
            assert_eq!(
                normalize_macos_root_symlink_with(Path::new(input), |root| {
                    Some(PathBuf::from(format!("private/{root}")))
                })
                .into_owned(),
                PathBuf::from(expected),
                "{input} through the gate must rewrite cleanly to {expected}"
            );
        }
        // Directory targets are rejected cleanly, never panicked on:
        // `validate_path` refuses a path naming no file, and `open`
        // refuses the rewritten root directories themselves (they are
        // directories on macOS and absent-as-files elsewhere).
        assert!(matches!(
            validate_path(Path::new("/")),
            Err(LogFileError::InvalidArgument { .. })
        ));
        let mut table = LogFileTable::new();
        for input in ["/var", "/var/", "/tmp/", "/etc/"] {
            let normalized = normalize_macos_root_symlink(Path::new(input));
            let err = table
                .open(&normalized, &LogFileOptions::default())
                .expect_err("rewritten root directory target must be rejected cleanly");
            assert!(
                matches!(
                    err,
                    LogFileError::InvalidArgument { .. } | LogFileError::Io(_)
                ),
                "{input} -> {} must fail cleanly, got {err:?}",
                normalized.display()
            );
        }
        // A plain temporary directory used as the log path is likewise
        // rejected cleanly by `open`.
        let dir = scratch_dir("dir-target-edge");
        let err = table
            .open(&dir, &LogFileOptions::default())
            .expect_err("directory target must be rejected cleanly");
        assert!(
            matches!(
                err,
                LogFileError::InvalidArgument { .. } | LogFileError::Io(_)
            ),
            "got {err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert!(table.is_empty(), "rejected opens must not leak handles");
    }

    #[cfg(unix)]
    #[test]
    fn macos_root_symlink_gate_requires_os_symlink_target() {
        let path = Path::new("/var/folders/x/app.log");
        // (a) Symlink to `private/var` (relative or absolute) rewrites.
        for target in ["private/var", "/private/var"] {
            assert_eq!(
                normalize_macos_root_symlink_with(path, |root| {
                    assert_eq!(root, "var");
                    Some(PathBuf::from(target))
                })
                .into_owned(),
                PathBuf::from("/private/var/folders/x/app.log"),
                "symlink to {target} must rewrite"
            );
        }
        // The gated helper also honours the other root components.
        assert_eq!(
            normalize_macos_root_symlink_with(Path::new("/tmp/app.log"), |root| {
                assert_eq!(root, "tmp");
                Some(PathBuf::from(format!("private/{root}")))
            })
            .into_owned(),
            PathBuf::from("/private/tmp/app.log")
        );
        // (b) Non-symlink (`None`) does NOT rewrite: fail closed.
        assert_eq!(
            normalize_macos_root_symlink_with(path, |_| None).into_owned(),
            PathBuf::from("/var/folders/x/app.log"),
            "non-symlink root must not be rewritten"
        );
        // (c) Symlink pointing elsewhere does NOT rewrite, even when
        // the target merely ends in the same component name.
        for target in [
            "attacker/var",
            "/private/attacker",
            "private/tmp",
            "../private/var",
            "var",
        ] {
            assert_eq!(
                normalize_macos_root_symlink_with(path, |_| Some(PathBuf::from(target)))
                    .into_owned(),
                PathBuf::from("/var/folders/x/app.log"),
                "symlink to {target} must not be rewritten"
            );
        }
        // A non-root component is never rewritten, whatever the
        // injected read_link reports.
        assert_eq!(
            normalize_macos_root_symlink_with(Path::new("/users/var/app.log"), |_| Some(
                PathBuf::from("private/users")
            ))
            .into_owned(),
            PathBuf::from("/users/var/app.log")
        );
    }

    #[cfg(unix)]
    #[test]
    fn user_symlink_inside_temp_dir_is_refused_on_open() {
        // `scratch_dir` lives under `std::env::temp_dir()` — on macOS
        // that is `/var/folders/...`, which the gate rewrites to
        // `/private/var/folders/...` before pinning. A user-created
        // symlink directory or leaf symlink *inside* that (rewritten)
        // tree must still fail with `SymlinkRefused`: only the
        // immutable root component is exempted, nothing beneath it.
        let dir = scratch_dir("temp-symlink-guard");
        let real = dir.join("real");
        std::fs::create_dir(&real).expect("create real dir");
        let target = dir.join("real.log");
        std::fs::write(&target, "secret\n").expect("seed target");
        let mut table = LogFileTable::new();
        // Leaf symlink inside the temp dir.
        let leaf = dir.join("leaf.log");
        std::os::unix::fs::symlink(&target, &leaf).expect("create leaf symlink");
        let err = table
            .open(&leaf, &LogFileOptions::default())
            .expect_err("leaf symlink in temp dir must be refused");
        assert!(matches!(err, LogFileError::SymlinkRefused), "got {err:?}");
        // Symlink-directory ancestor inside the temp dir.
        let link_dir = dir.join("linkdir");
        std::os::unix::fs::symlink(&real, &link_dir).expect("create dir symlink");
        let err = table
            .open(&link_dir.join("app.log"), &LogFileOptions::default())
            .expect_err("symlink ancestor in temp dir must be refused");
        assert!(matches!(err, LogFileError::SymlinkRefused), "got {err:?}");
        assert!(
            !real.join("app.log").exists(),
            "no file created through the symlinked dir"
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("target intact"),
            "secret\n"
        );
        assert!(table.is_empty(), "refused opens must not leak handles");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
