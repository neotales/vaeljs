//! Option structs and metadata result types for `vael:fs`.

/// Options controlling [`crate::fs::read_file`] and [`crate::fs::read_text_file`].
///
/// By default (`ReadOptions::default()`), `max_bytes` is `None` (no size limit).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReadOptions {
    /// Maximum number of bytes allowed when reading a file.
    ///
    /// When set, files larger than `max_bytes` fail with
    /// [`crate::fs::FsErrorCode::TooLarge`] before allocating the full buffer.
    pub max_bytes: Option<u64>,
}

/// Options controlling [`crate::fs::write_file`] and [`crate::fs::write_text_file`].
///
/// Default values are `create: true`, `create_new: false`, `append: false`,
/// and `truncate: true`, which creates the file if missing and truncates it
/// if it already exists. `create_new` combined with `append` is the
/// exclusive-append combination (`"ax"`) and is permitted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WriteOptions {
    /// Create the file if it does not already exist (default: `true`).
    pub create: bool,
    /// Require exclusive creation and fail with [`crate::fs::FsErrorCode::AlreadyExists`]
    /// if the file already exists (default: `false`).
    pub create_new: bool,
    /// Append writes to the end of the file instead of truncating it (default: `false`).
    pub append: bool,
    /// Truncate an existing regular file to zero bytes before writing
    /// (default: `true`). Ignored when `append` or `create_new` is set.
    pub truncate: bool,
    /// Extra platform `O_*` bits (`O_NOFOLLOW`, `O_DIRECTORY`,
    /// `O_NONBLOCK`, `O_SYNC`, `O_DSYNC`, `O_CLOEXEC`, `O_NOCTTY`, and on
    /// Linux `O_DIRECT`/`O_NOATIME`) forwarded verbatim to the host open
    /// on Unix (default: `0`). Unrecognized bits fail with
    /// [`crate::fs::FsErrorCode::InvalidArgument`] instead of being
    /// silently discarded.
    pub open_flags: u32,
}

impl Default for WriteOptions {
    fn default() -> Self {
        Self {
            create: true,
            create_new: false,
            append: false,
            truncate: true,
            open_flags: 0,
        }
    }
}

/// Options controlling [`crate::fs::write_file_atomic`].
///
/// Default values are `sync: true` and `overwrite: true`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AtomicWriteOptions {
    /// Call `sync_all` on the temporary file before replacing the target
    /// (default: `true`).
    pub sync: bool,
    /// Replace an existing target file if present (default: `true`).
    ///
    /// When `false`, existing files and symlinks are never overwritten and fail
    /// with [`crate::fs::FsErrorCode::AlreadyExists`].
    pub overwrite: bool,
}

impl Default for AtomicWriteOptions {
    fn default() -> Self {
        Self {
            sync: true,
            overwrite: true,
        }
    }
}

/// Options controlling [`crate::fs::mkdir`].
///
/// Default value is `recursive: false`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MkdirOptions {
    /// Create missing parent directories and succeed if the directory already
    /// exists (default: `false`).
    pub recursive: bool,
}

/// Options controlling [`crate::fs::remove`].
///
/// Default value is `recursive: false`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RemoveOptions {
    /// Recursively remove directory contents without following symbolic links
    /// (default: `false`).
    pub recursive: bool,
}

/// Options controlling [`crate::fs::copy_file`].
///
/// Default value is `overwrite: false`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CopyOptions {
    /// Overwrite the destination file if it already exists (default: `false`).
    ///
    /// When `false`, the destination is opened with exclusive creation
    /// (`create_new(true)`) so existing targets fail with
    /// [`crate::fs::FsErrorCode::AlreadyExists`] without TOCTOU clobbering.
    pub overwrite: bool,
}

/// Target kind hint for [`crate::fs::symlink`] (used on Windows; ignored on Unix).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SymlinkKind {
    /// Symlink targeting a file.
    #[default]
    File,
    /// Symlink targeting a directory.
    Dir,
    /// Directory junction / directory symlink on Windows.
    Junction,
}

/// Options controlling recursive copy via [`crate::fs::cp`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CpOptions {
    /// Copy directories recursively (default: `false`).
    pub recursive: bool,
    /// Overwrite existing non-directory targets (default: `true`).
    pub force: bool,
    /// When `force` is `false` and the destination exists, fail with
    /// [`crate::fs::FsErrorCode::AlreadyExists`] (default: `false`).
    pub error_on_exist: bool,
    /// Dereference symbolic links in `src` rather than copying links themselves
    /// (default: `false`).
    pub dereference: bool,
    /// Preserve relative symlink target strings verbatim rather than resolving
    /// them against `src`'s parent directory (default: `false`).
    pub verbatim_symlinks: bool,
    /// Copy access/modification timestamps from each source entry to its
    /// destination (default: `false`).
    pub preserve_timestamps: bool,
}

impl Default for CpOptions {
    fn default() -> Self {
        Self {
            recursive: false,
            force: true,
            error_on_exist: false,
            dereference: false,
            verbatim_symlinks: false,
            preserve_timestamps: false,
        }
    }
}

/// Filesystem statistics returned by [`crate::fs::statfs`], mirroring Node's
/// `fs.statfs` result fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FsStatFs {
    /// Filesystem type ID.
    pub fs_type: u64,
    /// Preferred block size in bytes.
    pub bsize: u64,
    /// Fundamental block size in bytes.
    pub frsize: u64,
    /// Total data blocks.
    pub blocks: u64,
    /// Free blocks.
    pub bfree: u64,
    /// Free blocks available to unprivileged users.
    pub bavail: u64,
    /// Total file nodes.
    pub files: u64,
    /// Free file nodes.
    pub ffree: u64,
}

/// Snapshot metadata returned by [`crate::fs::stat`], [`crate::fs::lstat`], and [`crate::fs::FdTable::fstat`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FileInfo {
    /// Whether the entry is a regular file.
    pub is_file: bool,
    /// Whether the entry is a directory.
    pub is_directory: bool,
    /// Whether the entry is a symbolic link (always `false` for [`crate::fs::stat`]).
    pub is_symlink: bool,
    /// Size of the entry in bytes.
    pub size: u64,
    /// Last modification time in whole milliseconds since the Unix epoch, if
    /// available from the filesystem and representable as `i64`.
    pub modified_ms: Option<i64>,
    /// Whether the entry's permissions mark it as read-only.
    pub readonly: bool,
    /// POSIX mode bits (`st_mode` on Unix, synthesized mode bits on Windows).
    pub mode: u32,
    /// Last access time in milliseconds since the Unix epoch, if available.
    pub atime_ms: Option<f64>,
    /// Last metadata/status change time in milliseconds since the Unix epoch, if available.
    pub ctime_ms: Option<f64>,
    /// Creation/birth time in milliseconds since the Unix epoch, if available.
    pub birthtime_ms: Option<f64>,
    /// Whether the entry is a FIFO (named pipe).
    pub is_fifo: bool,
    /// Whether the entry is a Unix domain socket.
    pub is_socket: bool,
    /// Whether the entry is a block device.
    pub is_block_device: bool,
    /// Whether the entry is a character device.
    pub is_char_device: bool,
    /// Owning user ID on Unix; `0` on Windows (matching Node.js).
    pub uid: u32,
    /// Owning group ID on Unix; `0` on Windows (matching Node.js).
    pub gid: u32,
    /// Device identifier; `0` when unavailable.
    pub dev: u64,
    /// Inode number on Unix; `0` on Windows.
    pub ino: u64,
    /// Hard-link count on Unix; `0` on Windows.
    pub nlink: u64,
    /// Device-special ID on Unix; `0` on Windows.
    pub rdev: u64,
    /// Preferred block size on Unix; `0` on Windows.
    pub blksize: u64,
    /// Allocated block count on Unix; `0` on Windows.
    pub blocks: u64,
    /// Last access time in nanoseconds since the Unix epoch (NFS-20).
    pub atime_ns: Option<i128>,
    /// Last modification time in nanoseconds since the Unix epoch (NFS-20).
    pub mtime_ns: Option<i128>,
    /// Last status-change time in nanoseconds since the Unix epoch (NFS-20).
    pub ctime_ns: Option<i128>,
    /// Creation time in nanoseconds since the Unix epoch (NFS-20).
    pub birthtime_ns: Option<i128>,
}

/// Type alias for [`FileInfo`] for `node:fs` stat/fstat callers.
pub type FsStat = FileInfo;

/// Snapshot directory entry returned in sorted order by [`crate::fs::read_dir`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirEntry {
    /// Single path component name (valid UTF-8).
    pub name: String,
    /// Whether the entry is a regular file (does not follow symlinks).
    pub is_file: bool,
    /// Whether the entry is a directory (does not follow symlinks).
    pub is_directory: bool,
    /// Whether the entry is a symbolic link.
    pub is_symlink: bool,
}

/// One entry from [`crate::fs::read_dir_recursive`].
///
/// `name` is the basename. `relative_path` is relative to the walk root and
/// uses the platform separator. `parent_path` is the directory that contains
/// the entry, also using the platform separator. Directory symbolic links and
/// Windows junctions are listed but never descended into.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecursiveDirEntry {
    /// Basename of the entry, never a relative path.
    pub name: String,
    /// Path relative to the walk root, using [`std::path::MAIN_SEPARATOR`].
    pub relative_path: String,
    /// Directory containing this entry.
    pub parent_path: String,
    /// Whether the entry is a regular file (does not follow symlinks).
    pub is_file: bool,
    /// Whether the entry is a directory (does not follow symlinks).
    pub is_directory: bool,
    /// Whether the entry is a symbolic link.
    pub is_symlink: bool,
}
