//! Additive metadata: legacy Node struct literals remain unchanged.
#![forbid(unsafe_code)]
#[cfg(windows)]
use super::ops::{windows_file_identity, windows_volume_serial};
use super::{
    FsError,
    error::map_io_error,
    ops::{normalize_no_follow_path, validate_path},
};
use std::{
    fs::{File, Metadata},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

/// Full-width native metadata. JS bindings separately range-check integral
/// fields before conversion. Windows Unix-only values are absent, not invented.
#[derive(Clone, Debug, PartialEq)]
pub struct FsFileInfo {
    /// Regular-file type.
    pub is_file: bool,
    /// Directory type.
    pub is_directory: bool,
    /// Terminal link type; false for following stat.
    pub is_symlink: bool,
    /// Full-width length; JS bindings must reject unsafe integers.
    pub size: u64,
    /// Actual modification epoch milliseconds within Date range.
    pub mtime_ms: Option<i64>,
    /// Actual access epoch milliseconds within Date range.
    pub atime_ms: Option<i64>,
    /// Actual creation time, never ctime; None when unavailable.
    pub birthtime_ms: Option<i64>,
    /// Whole epoch milliseconds, alias of mtime_ms.
    pub modified_ms: Option<i64>,
    /// Native readonly flag.
    pub readonly: bool,
    /// Full-width device identity, zero when unavailable.
    pub dev: u64,
    /// Unix inode; absent on Windows.
    pub ino: Option<u64>,
    /// Unix permission/type bits; absent on Windows.
    pub mode: Option<u32>,
    /// Unix hard-link count; absent on Windows.
    pub nlink: Option<u64>,
    /// Unix owning user; absent on Windows.
    pub uid: Option<u32>,
    /// Unix owning group; absent on Windows.
    pub gid: Option<u32>,
    /// Unix device-special identity; absent on Windows.
    pub rdev: Option<u64>,
    /// Unix preferred block size; absent on Windows.
    pub blksize: Option<u64>,
    /// Unix allocated blocks; absent on Windows.
    pub blocks: Option<u64>,
    /// Unix block-device flag; absent on Windows.
    pub is_block_device: Option<bool>,
    /// Unix character-device flag; absent on Windows.
    pub is_char_device: Option<bool>,
    /// Unix FIFO flag; absent on Windows.
    pub is_fifo: Option<bool>,
    /// Unix socket flag; absent on Windows.
    pub is_socket: Option<bool>,
}

fn millis(time: SystemTime) -> Option<i64> {
    let ns = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).ok()?,
        Err(e) => -i128::try_from(e.duration().as_nanos()).ok()?,
    };
    let ms = i64::try_from(ns / 1_000_000).ok()?;
    (ms.unsigned_abs() <= 8_640_000_000_000_000).then_some(ms)
}

pub(crate) fn from_metadata(meta: &Metadata) -> FsFileInfo {
    let mtime_ms = meta.modified().ok().and_then(millis);
    let info = FsFileInfo {
        is_file: meta.is_file(),
        is_directory: meta.is_dir(),
        is_symlink: meta.file_type().is_symlink(),
        size: meta.len(),
        mtime_ms,
        modified_ms: mtime_ms,
        atime_ms: meta.accessed().ok().and_then(millis),
        birthtime_ms: meta.created().ok().and_then(millis),
        readonly: meta.permissions().readonly(),
        dev: 0,
        ino: None,
        mode: None,
        nlink: None,
        uid: None,
        gid: None,
        rdev: None,
        blksize: None,
        blocks: None,
        is_block_device: None,
        is_char_device: None,
        is_fifo: None,
        is_socket: None,
    };
    // Windows `dev` is applied by the stat entry points from stable
    // `GetFileInformationByHandle`. `MetadataExt::volume_serial_number` is
    // nightly-only (`windows_by_handle`) and must not be called here.
    #[cfg(unix)]
    let info = {
        let mut info = info;
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        info.dev = meta.dev();
        info.ino = Some(meta.ino());
        info.mode = Some(meta.mode());
        info.nlink = Some(meta.nlink());
        info.uid = Some(meta.uid());
        info.gid = Some(meta.gid());
        info.rdev = Some(meta.rdev());
        info.blksize = Some(meta.blksize());
        info.blocks = Some(meta.blocks());
        let ft = meta.file_type();
        info.is_block_device = Some(ft.is_block_device());
        info.is_char_device = Some(ft.is_char_device());
        info.is_fifo = Some(ft.is_fifo());
        info.is_socket = Some(ft.is_socket());
        info
    };
    info
}
/// FS-13: Windows `dev` is the volume serial so identities cannot collide
/// across volumes. `ino` stays absent. Non-Windows leaves `info` unchanged.
#[cfg(windows)]
fn apply_volume_serial(mut info: FsFileInfo, dev: Option<u64>) -> FsFileInfo {
    if let Some(dev) = dev {
        info.dev = dev;
    }
    info
}

/// Following metadata snapshot.
///
/// On Windows, `dev` is the volume serial from stable
/// `GetFileInformationByHandle`, so a `dev:ino` identity cannot collide
/// across volumes. `ino` stays absent.
pub fn stat_rich(path: impl AsRef<Path>) -> Result<FsFileInfo, FsError> {
    validate_path(path.as_ref())?;
    let info = from_metadata(&std::fs::metadata(path.as_ref()).map_err(map_io_error)?);
    #[cfg(windows)]
    let info = apply_volume_serial(info, windows_volume_serial(path.as_ref(), true));
    Ok(info)
}
/// No-follow snapshot; terminal separators are stripped, terminal dot rejected.
///
/// On Windows the volume serial is read from the terminal reparse point
/// (`FILE_FLAG_OPEN_REPARSE_POINT`), not from the link target.
pub fn lstat_rich(path: impl AsRef<Path>) -> Result<FsFileInfo, FsError> {
    validate_path(path.as_ref())?;
    let path = normalize_no_follow_path(path.as_ref())?;
    let info = from_metadata(&std::fs::symlink_metadata(path.as_ref()).map_err(map_io_error)?);
    #[cfg(windows)]
    let info = apply_volume_serial(info, windows_volume_serial(path.as_ref(), false));
    Ok(info)
}
/// Snapshot from an already open native file.
///
/// On Windows, `dev` comes from `GetFileInformationByHandle` on `file`.
pub fn fstat_rich(file: &File) -> Result<FsFileInfo, FsError> {
    let info = from_metadata(&file.metadata().map_err(map_io_error)?);
    #[cfg(windows)]
    let info = apply_volume_serial(info, windows_file_identity(file).map(|(dev, _ino)| dev));
    Ok(info)
}
