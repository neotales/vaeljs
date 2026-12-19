//! Engine-neutral core filesystem operations for the `vael:fs` module.
//!
//! This crate provides synchronous, fail-closed, cross-platform filesystem
//! primitives shared by both the V8 runtime (`vaeljs-core`) and the QuickJS
//! runtime (`vaeljs-lite-core`). It carries zero JavaScript engine dependencies
//! and zero network dependencies.
//!
//! # Contract
//!
//! * Every operation validates input paths up front, rejecting empty paths and
//!   paths containing NUL (`\0`) bytes with [`FsErrorCode::InvalidPath`].
//! * Errors are returned via [`FsError`] and never panic. Error messages
//!   describe the cause without echoing caller-supplied paths.
//! * [`read_file`] and [`read_text_file`] enforce optional `max_bytes` limits
//!   via metadata pre-checks and a bounded `take(max_bytes + 1)` stream read.
//! * [`write_file_atomic`] writes to a unique sibling temporary file using
//!   `create_new(true)` and fallible OS entropy from `getrandom`, optionally
//!   syncs, cleans up temporary files on error without masking the original
//!   error, and respects `overwrite: false` without clobbering existing entries.
//! * [`read_dir`] sorts entries deterministically by [`DirEntry::name`] and
//!   fails closed with [`FsErrorCode::InvalidUtf8`] on non-UTF-8 names.
//! * [`read_dir_recursive`] walks subdirectories in sorted lexical order, never
//!   follows directory symbolic links or Windows junctions, checks the entry cap
//!   before materializing a directory, and fails closed past
//!   [`MAX_READDIR_DEPTH`] or [`MAX_READDIR_ENTRIES`].
//! * [`utimes`] uses [`std::fs::File::set_times`], with Windows directory backup
//!   semantics and write-attributes access.
//! * Additive parity DTOs preserve Node's legacy struct literals. Acquire a
//!   [`FileLease`] before scheduling handle work; no table mutex spans I/O.
//! * [`ProcessFsContext`] carries host worker provenance across scheduling.
//!   [`creation_gate`] is the innermost process-wide lock. Other first-party
//!   creation paths must integrate it before exposing process-mask mutation.
//!
//! # Example
//!
//! ```
//! use vaeljs_std::fs::{
//!     AtomicWriteOptions, FsErrorCode, ReadOptions, read_text_file, write_file_atomic,
//! };
//!
//! let dir = tempfile::tempdir().unwrap();
//! let file = dir.path().join("greeting.txt");
//!
//! write_file_atomic(&file, b"hello vael:fs", AtomicWriteOptions::default()).unwrap();
//! assert_eq!(
//!     read_text_file(&file, ReadOptions::default()).unwrap(),
//!     "hello vael:fs"
//! );
//!
//! let err = read_text_file("", ReadOptions::default()).unwrap_err();
//! assert_eq!(err.code(), FsErrorCode::InvalidPath);
//! ```

pub mod acl;
mod checked;
mod error;
mod fd;
mod metadata;
mod ops;
mod parity;
mod process_ctx;
mod resource;
mod types;
mod walk;
mod watch;
pub use parity::{
    copy_file_with_options, read_file_checked_nofollow_cancellable,
    read_file_checked_nofollow_cancellable_with_fifo_guard, read_text_file_cancellable,
    symlink_with_options, write_file_checked_nofollow_cancellable, write_text_file_cancellable,
};

pub use metadata::{FsFileInfo, fstat_rich, lstat_rich, stat_rich};
pub use parity::{
    AtomicFileOptions, CopyTreeOptions, MakeTempOptions, MoveOptions, WriteFileOptions, chown,
    copy_entry, empty_dir, ensure_dir, ensure_file, ensure_link, ensure_symlink, isdir, isfile,
    link, mkdir_with_mode, mkdtemp, mktemp, move_entry, read_file_cancellable,
    read_file_cancellable_with_budget, read_file_cancellable_with_fifo_guard, readdir_sorted, rm,
    utime, write_file_atomic_cancellable, write_file_atomic_with_options, write_file_cancellable,
    write_file_with_options, write_text_file_with_options,
};
pub use process_ctx::{ProcessFsContext, creation_gate, cwd, gid, uid, umask};
pub use resource::{
    FileHandleId, FileLease, FileReservation, FileResourceTable, MAX_FILE_RESOURCES,
    MAX_HANDLE_BYTES, OpenHandleOptions,
};
pub use vaeljs_builtins::fs::{JS_EXPORTS, TYPE_EXPORTS};
pub use walk::{NativeWalk, NativeWalkOptions, WalkEntry, WalkError};

pub use checked::{
    CheckedAuthorize, CheckedFsVerb, CheckedOpenOptions, chmod_checked_nofollow,
    chown_checked_nofollow, copy_entry_checked_nofollow, copy_entry_checked_nofollow_authorized,
    copy_file_checked_nofollow, empty_dir_checked_nofollow, empty_dir_checked_nofollow_authorized,
    ensure_dir_checked_nofollow, ensure_file_checked_nofollow, ensure_link_checked_nofollow,
    ensure_symlink_checked_nofollow, link_checked_nofollow, mkdir_checked_nofollow,
    mkdtemp_checked_nofollow, mkdtemp_prefix_checked_nofollow, mkstemp_prefix_checked_nofollow,
    mktemp_checked_nofollow, move_checked_nofollow, move_checked_nofollow_authorized,
    open_checked_nofollow, open_dir_checked_nofollow, open_parent_dir_nofollow,
    read_dir_checked_nofollow, read_dir_recursive_checked_nofollow, readlink_checked_nofollow,
    remove_checked_nofollow, remove_checked_nofollow_authorized, rename_checked_nofollow,
    stat_checked_nofollow, stat_checked_nofollow_rich, strip_windows_verbatim_prefix,
    strip_windows_verbatim_prefix_str, symlink_checked_nofollow, truncate_checked_nofollow,
    unlink_checked_nofollow, utimes_checked_nofollow, walk_checked_nofollow,
    write_file_atomic_checked_nofollow,
};
pub use error::{FsError, FsErrorCode};
pub use fd::{
    FIRST_VIRTUAL_FD, FdTable, MAX_OPEN_FDS, O_ACCMODE, O_APPEND, O_CLOEXEC, O_CREAT, O_DIRECT,
    O_DIRECTORY, O_DSYNC, O_EXCL, O_NOATIME, O_NOCTTY, O_NOFOLLOW, O_NONBLOCK, O_RDONLY, O_RDWR,
    O_SYNC, O_TRUNC, O_WRONLY, forwardable_open_flags_mask, known_open_flags_mask,
    open_flag_constants, parse_open_flags,
};
pub use ops::{
    F_OK, MAX_CP_DEPTH, MAX_CP_ENTRIES, MAX_READDIR_DEPTH, MAX_READDIR_ENTRIES, R_OK, W_OK, X_OK,
    access, chmod, copy_file, cp, exists, lchmod, lchown, lstat, lutimes, mkdir, read_dir,
    read_dir_recursive, read_dir_recursive_with_limits, read_file, read_file_checked_nofollow,
    read_regular_file, read_text_file, readlink, realpath, remove, rename, stat, statfs, symlink,
    truncate, utimes, write_file, write_file_atomic, write_file_checked_nofollow,
    write_file_with_creation_mode, write_text_file,
};
pub use types::{
    AtomicWriteOptions, CopyOptions, CpOptions, DirEntry, FileInfo, FsStat, FsStatFs, MkdirOptions,
    ReadOptions, RecursiveDirEntry, RemoveOptions, SymlinkKind, WriteOptions,
};
pub use watch::{FsNativeWatch, NativeWatchEvent};

/// The canonical `vael:fs` import specifier and module registry key.
pub const SPECIFIER: &str = "vael:fs";

/// The named exports of the `vael:fs` JavaScript module, in property order.
pub const EXPORTS: &[&str] = JS_EXPORTS;
