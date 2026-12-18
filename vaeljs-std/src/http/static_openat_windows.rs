//! Handle-relative Windows traversal for the anchored static root.
//!
//! This module is declared from the crate root (like `fetch_socket_windows`)
//! instead of under `mod http`, whose `#[forbid(unsafe_code)]` attribute
//! cannot be overridden, because `NtCreateFile` handle-relative opens are
//! inherently FFI. Every path component after the pinned root handle is
//! opened with `OBJECT_ATTRIBUTES.RootDirectory` set to its parent handle,
//! so no pathname is ever re-resolved during traversal. The `ntdll` /
//! `kernel32` entry points are declared directly (no new dependency); the
//! retained root `File` handle is the anchor and is never reopened by path.

#![allow(unsafe_code)]

use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;

type Handle = *mut c_void;
type NtStatus = i32;

const STATUS_SUCCESS: NtStatus = 0;
const STATUS_OBJECT_NAME_NOT_FOUND: NtStatus = 0xC000_0034u32 as NtStatus;
const STATUS_OBJECT_PATH_NOT_FOUND: NtStatus = 0xC000_003Au32 as NtStatus;
const STATUS_NOT_A_DIRECTORY: NtStatus = 0xC000_0103u32 as NtStatus;
const STATUS_FILE_IS_A_DIRECTORY: NtStatus = 0xC000_00BAu32 as NtStatus;
const STATUS_ACCESS_DENIED: NtStatus = 0xC000_0022u32 as NtStatus;
const STATUS_INVALID_PARAMETER: NtStatus = 0xC000_000Du32 as NtStatus;

const FILE_READ_DATA: u32 = 0x0000_0001;
const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
const FILE_TRAVERSE: u32 = 0x0000_0020;
const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
const SYNCHRONIZE: u32 = 0x0010_0000;

const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;

const FILE_OPEN: u32 = 1;
const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
const FILE_NON_DIRECTORY_FILE: u32 = 0x0000_0040;
const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

const OBJ_CASE_INSENSITIVE: u32 = 0x0000_0040;

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
const FILE_TYPE_DISK: u32 = 1;
const FILE_ATTRIBUTE_TAG_INFO_CLASS: i32 = 9;
/// `VOLUME_NAME_NONE` for `GetFinalPathNameByHandleW`.
const VOLUME_NAME_NONE: u32 = 0x0000_0004;
/// `FILE_NAME_NORMALIZED` for `GetFinalPathNameByHandleW`.
const FILE_NAME_NORMALIZED: u32 = 0x0000_0000;

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root_directory: Handle,
    object_name: *const UnicodeString,
    attributes: u32,
    security_descriptor: *const c_void,
    security_quality_of_service: *const c_void,
}

#[repr(C)]
struct IoStatusBlock {
    status: usize,
    information: usize,
}

#[repr(C)]
#[derive(Default)]
struct FileAttributeTagInfo {
    file_attributes: u32,
    reparse_tag: u32,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateFile(
        file_handle: *mut Handle,
        desired_access: u32,
        object_attributes: *const ObjectAttributes,
        io_status_block: *mut IoStatusBlock,
        allocation_size: *const i64,
        file_attributes: u32,
        share_access: u32,
        create_disposition: u32,
        create_options: u32,
        ea_buffer: *const c_void,
        ea_length: u32,
    ) -> NtStatus;
}

unsafe extern "system" {
    fn GetFileInformationByHandleEx(
        file: Handle,
        info_class: i32,
        info: *mut c_void,
        size: u32,
    ) -> i32;
    fn GetFileType(file: Handle) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
    fn GetFinalPathNameByHandleW(
        file: Handle,
        file_path: *mut u16,
        buffer_length: u32,
        flags: u32,
    ) -> u32;
}

/// A component opened relative to its parent directory handle.
pub(crate) enum OpenedComponent {
    /// A regular file opened with `FILE_NON_DIRECTORY_FILE`.
    File(File),
    /// A directory (the final component asked for a file). Only produced
    /// when the caller allows a directory so it can resolve an index file
    /// beneath this handle.
    Directory(File),
}

fn invalid_component() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "static path component is invalid or is a symlink",
    )
}

fn not_found() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "static file not found")
}

fn status_error(status: NtStatus) -> io::Error {
    let kind = match status {
        STATUS_OBJECT_NAME_NOT_FOUND | STATUS_OBJECT_PATH_NOT_FOUND | STATUS_NOT_A_DIRECTORY => {
            io::ErrorKind::NotFound
        }
        STATUS_INVALID_PARAMETER => io::ErrorKind::InvalidInput,
        STATUS_ACCESS_DENIED => io::ErrorKind::PermissionDenied,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, format!("NtCreateFile failed: 0x{status:08X}"))
}

fn wide_name(name: &OsStr) -> Vec<u16> {
    name.encode_wide().collect()
}

/// Opens `name` relative to `parent` (`RootDirectory = parent` handle).
///
/// With `directory: true` the component is opened with
/// `FILE_DIRECTORY_FILE` and traverse/list access so it can anchor the next
/// component; otherwise with `FILE_NON_DIRECTORY_FILE` and read access.
/// Reparse points are rejected on the opened handle via
/// `GetFileInformationByHandleEx(FileAttributeTagInfo)`, and non-directory
/// opens additionally require `GetFileType == FILE_TYPE_DISK`.
#[allow(clippy::too_many_arguments)]
fn open_relative(
    parent: &File,
    name: &str,
    directory: bool,
    allow_dotfiles: bool,
) -> Result<File, (NtStatus, io::Error)> {
    let wide = wide_name(OsStr::new(name));
    let byte_len = u16::try_from(wide.len().saturating_mul(2)).map_err(|_| {
        (
            STATUS_INVALID_PARAMETER,
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "static path component is too long",
            ),
        )
    })?;
    let mut unicode = UnicodeString {
        length: byte_len,
        maximum_length: byte_len,
        buffer: wide.as_ptr().cast_mut(),
    };
    let attrs = ObjectAttributes {
        length: u32::try_from(std::mem::size_of::<ObjectAttributes>()).unwrap_or(u32::MAX),
        root_directory: parent.as_raw_handle().cast(),
        object_name: &raw const unicode,
        attributes: OBJ_CASE_INSENSITIVE,
        security_descriptor: std::ptr::null(),
        security_quality_of_service: std::ptr::null(),
    };
    let (desired_access, create_options) = if directory {
        (
            FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        )
    } else {
        (
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT,
        )
    };
    let mut handle: Handle = std::ptr::null_mut();
    let mut io_status = IoStatusBlock {
        status: 0,
        information: 0,
    };
    // SAFETY: `wide` and `unicode`/`attrs`/`io_status` outlive the call,
    // `handle` receives the opened file handle on success (or stays NULL on
    // failure), and the parent handle is a live directory handle.
    let status = unsafe {
        NtCreateFile(
            &raw mut handle,
            desired_access,
            &raw const attrs,
            &raw mut io_status,
            std::ptr::null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN,
            create_options,
            std::ptr::null(),
            0,
        )
    };
    let _ = &mut unicode;
    if status != STATUS_SUCCESS {
        if !handle.is_null() {
            // SAFETY: a non-NULL handle is returned alongside a failure
            // status and is exclusively owned here.
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
        return Err((status, status_error(status)));
    }
    if handle.is_null() {
        return Err((status, status_error(status)));
    }
    // SAFETY: `handle` is a freshly NtCreateFile-opened handle exclusively
    // owned here; wrapping transfers that ownership to `File`.
    let file = {
        use std::os::windows::io::FromRawHandle as _;
        // SAFETY: as above.
        unsafe {
            File::from_raw_handle(
                handle.cast::<std::ffi::c_void>() as std::os::windows::io::RawHandle
            )
        }
    };
    if let Err(err) = reject_reparse(&file) {
        return Err((STATUS_INVALID_PARAMETER, err));
    }
    if let Err(err) = reject_dotfile_by_handle(&file, allow_dotfiles) {
        return Err((STATUS_INVALID_PARAMETER, err));
    }
    if !directory && unsafe { GetFileType(file.as_raw_handle().cast()) } != FILE_TYPE_DISK {
        return Err((STATUS_INVALID_PARAMETER, not_found()));
    }
    Ok(file)
}

fn reject_reparse(file: &File) -> io::Result<()> {
    let mut info = FileAttributeTagInfo::default();
    // SAFETY: `info` is a valid writable `FILE_ATTRIBUTE_TAG_INFO` buffer and
    // `file` is a live handle owned by the caller.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FILE_ATTRIBUTE_TAG_INFO_CLASS,
            (&raw mut info).cast::<c_void>(),
            u32::try_from(std::mem::size_of::<FileAttributeTagInfo>()).unwrap_or(0),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if (info.file_attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err(invalid_component());
    }
    Ok(())
}

/// Queries the normalized (long) final path from an opened handle via
/// `GetFinalPathNameByHandleW(..., VOLUME_NAME_NONE | FILE_NAME_NORMALIZED)`
/// and returns its final component. Fails closed on any query error.
fn normalized_final_component(file: &File) -> io::Result<String> {
    let mut size: u32 = 1024;
    loop {
        let mut buffer = vec![0_u16; size as usize];
        // SAFETY: `buffer` is a writable UTF-16 buffer of `size` units,
        // `file` is a live handle owned by the caller, and the flags select
        // the normalized long name with no volume prefix.
        let written = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle().cast(),
                buffer.as_mut_ptr(),
                size,
                VOLUME_NAME_NONE | FILE_NAME_NORMALIZED,
            )
        };
        if written == 0 {
            return Err(io::Error::last_os_error());
        }
        if written < size {
            let used = written as usize;
            buffer.truncate(used);
            let full = String::from_utf16_lossy(&buffer);
            let component = full
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(full.as_str())
                .to_owned();
            return Ok(component);
        }
        // `written >= size`: the buffer was too small; grow and retry.
        size = written.saturating_add(1);
        if size > 32_768 {
            return Err(invalid_component());
        }
    }
}

/// Rejects a just-opened component whose canonical/long name (read back
/// from the opened handle, never from the requested spelling) is a dotfile
/// when dotfiles are denied. `GetFinalPathNameByHandleW` with
/// `FILE_NAME_NORMALIZED` already resolves 8.3 short names (`ENV~1`) to
/// their true long name (`.env`), so rejecting only normalized components
/// starting with `.` blocks every 8.3 dotfile alias while allowing
/// legitimate filenames like `notes~1.txt`. Each component is opened (and
/// checked) stepwise, so each component relative to the root is verified.
/// Fails closed when the normalized name cannot be obtained.
fn reject_dotfile_by_handle(file: &File, allow_dotfiles: bool) -> io::Result<()> {
    if allow_dotfiles {
        return Ok(());
    }
    let component = normalized_final_component(file)?;
    if component.starts_with('.') {
        return Err(invalid_component());
    }
    Ok(())
}

/// Opens an intermediate directory component relative to `parent`.
pub(crate) fn open_child_dir(parent: &File, name: &str, allow_dotfiles: bool) -> io::Result<File> {
    open_relative(parent, name, true, allow_dotfiles).map_err(|(_status, err)| err)
}

/// Opens a final regular-file component relative to `parent`.
pub(crate) fn open_child_file(parent: &File, name: &str, allow_dotfiles: bool) -> io::Result<File> {
    open_relative(parent, name, false, allow_dotfiles).map_err(|(_status, err)| err)
}

/// Opens the final component relative to `parent`, probing whether it is a
/// directory: first with `FILE_NON_DIRECTORY_FILE`, and on
/// `STATUS_FILE_IS_A_DIRECTORY` again with `FILE_DIRECTORY_FILE`.
pub(crate) fn open_component(
    parent: &File,
    name: &str,
    allow_dotfiles: bool,
) -> io::Result<OpenedComponent> {
    match open_relative(parent, name, false, allow_dotfiles) {
        Ok(file) => Ok(OpenedComponent::File(file)),
        Err((STATUS_FILE_IS_A_DIRECTORY, _)) => {
            let dir = open_child_dir(parent, name, allow_dotfiles)?;
            Ok(OpenedComponent::Directory(dir))
        }
        Err((_status, err)) => Err(err),
    }
}

/// Opens the pinned root directory by its canonical (absolute) path once, at
/// registration time, with traverse-capable access. Later components are
/// opened relative to this handle and never re-resolve this pathname.
pub(crate) fn open_root_handle(canonical: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let mut opts = std::fs::OpenOptions::new();
    opts.access_mode(FILE_LIST_DIRECTORY | FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    opts.open(canonical)
}
