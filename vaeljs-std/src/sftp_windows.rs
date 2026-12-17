//! Isolated Windows file-identity helper for the SFTP download anchor so
//! `pub mod ssh` remains `#![forbid(unsafe_code)]`.
//!
//! The identity is the stable Win32 `(VolumeSerialNumber, FileId.Identifier)`
//! pair from `GetFileInformationByHandleEx` with `FileIdInfo`: a 128-bit file
//! ID that stays unique even on ReFS, unlike the 64-bit file index from
//! `GetFileInformationByHandle` which can collide there. Metadata
//! timestamps/`file_attributes` snapshots are unsuitable because they change
//! when a temporary file is created inside the anchored parent directory
//! itself.

use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle as _;

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
};

/// Returns the stable Win32 file identity `(VolumeSerialNumber,
/// FileId.Identifier)` for an open `file` handle.
///
/// # Errors
///
/// Returns the OS error when `GetFileInformationByHandleEx` fails. There is
/// deliberately no fallback to the 64-bit file index: on filesystems where
/// that index is not unique the anchor check would silently weaken, so the
/// caller fails closed instead.
#[allow(unsafe_code)]
pub(crate) fn windows_file_identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: `file` is a live `std::fs::File` whose raw handle remains valid
    // for the duration of this call, and `&mut info` points to writable
    // storage of exactly `size_of::<FILE_ID_INFO>()` bytes.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileIdInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((info.VolumeSerialNumber, info.FileId.Identifier))
}
