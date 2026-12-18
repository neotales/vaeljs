//! Isolated Windows non-blocking TCP connect helper with bounded 50 ms
//! `WSAPoll` cancellation slices so `pub mod fetch` remains
//! `#![forbid(unsafe_code)]`.

#![allow(unsafe_code)]

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::os::windows::io::{FromRawSocket, RawSocket};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, FIONBIO, INVALID_SOCKET, IPPROTO_TCP, POLLERR, POLLHUP, POLLOUT, SO_ERROR,
    SOCK_STREAM, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6, SOCKET, SOCKET_ERROR, SOL_SOCKET,
    WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED, WSADATA, WSAEINPROGRESS, WSAEINTR,
    WSAEWOULDBLOCK, WSAGetLastError, WSAPOLLFD, WSAPoll, WSASocketW, WSAStartup, closesocket,
    connect, getsockopt, ioctlsocket,
};

const CONNECT_POLL_SLICE: Duration = Duration::from_millis(50);

#[allow(unsafe_code)]
fn ensure_winsock_initialized() -> io::Result<()> {
    static WSA_INIT: OnceLock<Result<(), i32>> = OnceLock::new();
    let res = *WSA_INIT.get_or_init(|| {
        let mut data = WSADATA::default();
        // SAFETY: `data` is a valid zero-initialized `WSADATA` struct on the stack.
        let rc = unsafe { WSAStartup(0x0202, &raw mut data) };
        if rc == 0 { Ok(()) } else { Err(rc) }
    });
    res.map_err(io::Error::from_raw_os_error)
}

struct SocketGuard(Option<SOCKET>);

impl SocketGuard {
    fn take(&mut self) -> Option<SOCKET> {
        self.0.take()
    }
}

impl Drop for SocketGuard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if let Some(sock) = self.0.take() {
            // SAFETY: `sock` is exclusively owned by this guard and not yet transferred to `TcpStream`.
            unsafe {
                let _ = closesocket(sock);
            }
        }
    }
}

/// Opens a blocking [`TcpStream`] to `addr` using a non-blocking WinSock
/// `connect` polled in 50 ms `WSAPoll` slices so `cancel` and `deadline`
/// interrupt stalled handshakes promptly.
#[allow(unsafe_code)]
pub(crate) fn connect_nonblocking_windows(
    addr: SocketAddr,
    deadline: Instant,
    cancel: &AtomicBool,
    deadline_hook: Option<&dyn Fn() -> Instant>,
) -> io::Result<TcpStream> {
    let effective = |base: Instant| deadline_hook.map_or(base, |hook| base.min(hook()));
    if cancel.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            "fetch cancelled",
        ));
    }
    if Instant::now() >= effective(deadline) {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "TCP connect timed out",
        ));
    }

    ensure_winsock_initialized()?;

    let af = match addr {
        SocketAddr::V4(_) => i32::from(AF_INET),
        SocketAddr::V6(_) => i32::from(AF_INET6),
    };

    // SAFETY: `WSASocketW` initializes a non-inheritable overlapped TCP socket
    // (required for `SO_RCVTIMEO`/`SO_SNDTIMEO` to apply on connected I/O);
    // wrapped immediately in `SocketGuard`.
    let raw_sock = unsafe {
        WSASocketW(
            af,
            SOCK_STREAM,
            IPPROTO_TCP,
            std::ptr::null(),
            0,
            WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
        )
    };
    if raw_sock == INVALID_SOCKET {
        // SAFETY: Called immediately after WinSock failure on this thread.
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }
    let mut sock_guard = SocketGuard(Some(raw_sock));

    let mut nonblocking: u32 = 1;
    // SAFETY: `raw_sock` is valid and `nonblocking` points to a valid `u32` flag.
    if unsafe { ioctlsocket(raw_sock, FIONBIO, &raw mut nonblocking) } == SOCKET_ERROR {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }

    let connect_rc = match addr {
        SocketAddr::V4(v4) => {
            let mut sa = SOCKADDR_IN {
                sin_family: AF_INET,
                sin_port: v4.port().to_be(),
                ..SOCKADDR_IN::default()
            };
            sa.sin_addr.S_un.S_addr = u32::from_ne_bytes(v4.ip().octets());
            let len = i32::try_from(std::mem::size_of::<SOCKADDR_IN>()).unwrap_or(16);
            // SAFETY: `raw_sock` is open and `&raw const sa` points to a valid `SOCKADDR_IN` of size `len`.
            unsafe { connect(raw_sock, (&raw const sa).cast::<SOCKADDR>(), len) }
        }
        SocketAddr::V6(v6) => {
            let mut sa = SOCKADDR_IN6 {
                sin6_family: AF_INET6,
                sin6_port: v6.port().to_be(),
                sin6_flowinfo: v6.flowinfo(),
                ..SOCKADDR_IN6::default()
            };
            sa.sin6_addr.u.Byte = v6.ip().octets();
            sa.Anonymous.sin6_scope_id = v6.scope_id();
            let len = i32::try_from(std::mem::size_of::<SOCKADDR_IN6>()).unwrap_or(28);
            // SAFETY: `raw_sock` is open and `&raw const sa` points to a valid `SOCKADDR_IN6` of size `len`.
            unsafe { connect(raw_sock, (&raw const sa).cast::<SOCKADDR>(), len) }
        }
    };

    if connect_rc == SOCKET_ERROR {
        // SAFETY: Called immediately after `connect` returned `SOCKET_ERROR`.
        let wsa_err = unsafe { WSAGetLastError() };
        if wsa_err != WSAEWOULDBLOCK && wsa_err != WSAEINPROGRESS {
            return Err(io::Error::from_raw_os_error(wsa_err));
        }

        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "fetch cancelled",
                ));
            }
            let effective_deadline = effective(deadline);
            let Some(remaining) = effective_deadline.checked_duration_since(Instant::now()) else {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "TCP connect timed out",
                ));
            };
            if remaining.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "TCP connect timed out",
                ));
            }

            let slice = remaining.min(CONNECT_POLL_SLICE);
            let timeout_ms = i32::try_from(slice.as_millis().max(1)).unwrap_or(i32::MAX);
            let mut pfd = WSAPOLLFD {
                fd: raw_sock,
                events: POLLOUT,
                revents: 0,
            };
            // SAFETY: `pfd` is a valid stack-allocated `WSAPOLLFD` for open socket `raw_sock`.
            let rc = unsafe { WSAPoll(&raw mut pfd, 1, timeout_ms) };
            if rc == SOCKET_ERROR {
                // SAFETY: Called immediately after `WSAPoll` failed.
                let poll_err = unsafe { WSAGetLastError() };
                if poll_err == WSAEINTR {
                    continue;
                }
                return Err(io::Error::from_raw_os_error(poll_err));
            }
            if cancel.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "fetch cancelled",
                ));
            }
            if rc == 0 {
                continue;
            }

            let mut so_err: i32 = 0;
            let mut optlen = i32::try_from(std::mem::size_of::<i32>()).unwrap_or(4);
            // SAFETY: `raw_sock` is open and `so_err`/`optlen` are valid writable stack locations.
            let grc = unsafe {
                getsockopt(
                    raw_sock,
                    SOL_SOCKET,
                    SO_ERROR,
                    (&raw mut so_err).cast::<u8>(),
                    &raw mut optlen,
                )
            };
            if grc == SOCKET_ERROR {
                return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
            }
            if so_err != 0 {
                return Err(io::Error::from_raw_os_error(so_err));
            }
            if (pfd.revents & (POLLERR | POLLHUP)) != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    "TCP connect failed",
                ));
            }
            if (pfd.revents & POLLOUT) != 0 {
                break;
            }
        }
    }

    let mut blocking: u32 = 0;
    // SAFETY: `raw_sock` is connected and exclusively owned; restore blocking mode before `TcpStream` handoff.
    if unsafe { ioctlsocket(raw_sock, FIONBIO, &raw mut blocking) } == SOCKET_ERROR {
        return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
    }

    let owned_raw = sock_guard
        .take()
        .ok_or_else(|| io::Error::other("socket already consumed"))?;
    // SAFETY: `owned_raw` is an open, connected, blocking WinSock TCP socket exclusively owned here.
    let stream = unsafe { TcpStream::from_raw_socket(owned_raw as RawSocket) };
    Ok(stream)
}

// ---------------------------------------------------------------------------
// Handle-relative anchored download temp files (Batch 3B R5A Medium #6)
//
// The parent directory is anchored as an open handle BEFORE any network
// I/O. Every component after the root is opened with `NtCreateFile`
// (`RootDirectory = parent_handle`, `FILE_OPEN_REPARSE_POINT`) and reparse
// points are rejected on each opened handle, so a swapped symlink/junction
// component can never redirect temp creation or the commit. The temp file
// is created and renamed relative to that anchored handle only; no
// pathname is re-resolved at commit time.
// ---------------------------------------------------------------------------

use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::AsRawHandle as _;

type NtHandle = *mut c_void;
type NtStatus = i32;

const STATUS_SUCCESS_NT: NtStatus = 0;
const STATUS_OBJECT_NAME_NOT_FOUND: NtStatus = 0xC000_0034u32 as NtStatus;
const STATUS_OBJECT_PATH_NOT_FOUND: NtStatus = 0xC000_003Au32 as NtStatus;
const STATUS_OBJECT_NAME_COLLISION: NtStatus = 0xC000_0035u32 as NtStatus;
const STATUS_ACCESS_DENIED_NT: NtStatus = 0xC000_0022u32 as NtStatus;

const FILE_GENERIC_WRITE_WIN: u32 = 0x4000_0000;
const FILE_WRITE_ATTRIBUTES_WIN: u32 = 0x0000_0100;
const FILE_READ_ATTRIBUTES_WIN: u32 = 0x0000_0080;
const FILE_DELETE_WIN: u32 = 0x0001_0000;
const FILE_TRAVERSE_WIN: u32 = 0x0000_0020;
const FILE_LIST_DIRECTORY_WIN: u32 = 0x0000_0001;
const FILE_SYNCHRONIZE_WIN: u32 = 0x0010_0000;

const FILE_SHARE_READ_WIN: u32 = 0x0000_0001;
const FILE_SHARE_WRITE_WIN: u32 = 0x0000_0002;
const FILE_SHARE_DELETE_WIN: u32 = 0x0000_0004;

const FILE_OPEN_WIN: u32 = 1;
const FILE_CREATE_WIN: u32 = 2;
const FILE_DIRECTORY_FILE_WIN: u32 = 0x0000_0001;
const FILE_SYNCHRONOUS_IO_NONALERT_WIN: u32 = 0x0000_0020;
const FILE_NON_DIRECTORY_FILE_WIN: u32 = 0x0000_0040;
const FILE_OPEN_REPARSE_POINT_WIN: u32 = 0x0020_0000;

const OBJ_CASE_INSENSITIVE_WIN: u32 = 0x0000_0040;
const FILE_ATTRIBUTE_REPARSE_POINT_WIN: u32 = 0x0000_0400;
const FILE_ATTRIBUTE_TAG_INFO_CLASS_WIN: i32 = 9;
const FILE_TYPE_DISK_WIN: u32 = 1;
/// Native `FILE_INFORMATION_CLASS::FileRenameInformation` value for
/// `NtSetInformationFile`. This is the *native* class enum, distinct
/// from the `FILE_INFO_BY_HANDLE_CLASS::FileRenameInfo` (3) used by
/// the Win32 `SetFileInformationByHandle` wrapper.
const FILE_RENAME_INFORMATION_CLASS_WIN: u32 = 10;
const STATUS_FILE_IS_A_DIRECTORY_NT: NtStatus = 0xC000_00BAu32 as NtStatus;
const FILE_DISPOSITION_INFO_CLASS_WIN: i32 = 4;

#[repr(C)]
struct UnicodeStringWin {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

#[repr(C)]
struct ObjectAttributesWin {
    length: u32,
    root_directory: NtHandle,
    object_name: *const UnicodeStringWin,
    attributes: u32,
    security_descriptor: *const c_void,
    security_quality_of_service: *const c_void,
}

#[repr(C)]
struct IoStatusBlockWin {
    status: usize,
    information: usize,
}

#[repr(C)]
#[derive(Default)]
struct FileAttributeTagInfoWin {
    file_attributes: u32,
    reparse_tag: u32,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSetInformationFile(
        file_handle: NtHandle,
        io_status_block: *mut IoStatusBlockWin,
        file_information: *mut c_void,
        length: u32,
        file_information_class: u32,
    ) -> NtStatus;
    fn NtCreateFile(
        file_handle: *mut NtHandle,
        desired_access: u32,
        object_attributes: *const ObjectAttributesWin,
        io_status_block: *mut IoStatusBlockWin,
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
        file: NtHandle,
        info_class: i32,
        info: *mut c_void,
        size: u32,
    ) -> i32;
    fn GetFileType(file: NtHandle) -> u32;
    fn CloseHandle(handle: NtHandle) -> i32;
    fn SetFileInformationByHandle(
        file: NtHandle,
        info_class: i32,
        info: *const c_void,
        size: u32,
    ) -> i32;
}

fn nt_status_error(status: NtStatus) -> io::Error {
    nt_status_error_named(status, "NtCreateFile")
}

fn nt_status_error_named(status: NtStatus, operation: &str) -> io::Error {
    let kind = match status {
        STATUS_OBJECT_NAME_NOT_FOUND | STATUS_OBJECT_PATH_NOT_FOUND => io::ErrorKind::NotFound,
        STATUS_OBJECT_NAME_COLLISION => io::ErrorKind::AlreadyExists,
        STATUS_ACCESS_DENIED_NT => io::ErrorKind::PermissionDenied,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, format!("{operation} failed: 0x{status:08X}"))
}

fn reject_reparse_handle(file: &File) -> io::Result<()> {
    let mut info = FileAttributeTagInfoWin::default();
    // SAFETY: `info` is a valid writable FILE_ATTRIBUTE_TAG_INFO buffer and
    // `file` is a live handle owned by the caller.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FILE_ATTRIBUTE_TAG_INFO_CLASS_WIN,
            (&raw mut info).cast::<c_void>(),
            u32::try_from(std::mem::size_of::<FileAttributeTagInfoWin>()).unwrap_or(0),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if (info.file_attributes & FILE_ATTRIBUTE_REPARSE_POINT_WIN) != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "destination path must not be a symlink or reparse point",
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn nt_create_relative_shared(
    parent: &File,
    name: &OsStr,
    desired_access: u32,
    disposition: u32,
    create_options: u32,
    share_access: u32,
    check_live: Option<&dyn Fn() -> io::Result<()>>,
) -> io::Result<File> {
    let wide: Vec<u16> = name.encode_wide().collect();
    let byte_len = u16::try_from(wide.len().saturating_mul(2))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path component is too long"))?;
    let mut unicode = UnicodeStringWin {
        length: byte_len,
        maximum_length: byte_len,
        buffer: wide.as_ptr().cast_mut(),
    };
    let attrs = ObjectAttributesWin {
        length: u32::try_from(std::mem::size_of::<ObjectAttributesWin>()).unwrap_or(u32::MAX),
        root_directory: parent.as_raw_handle().cast(),
        object_name: &raw const unicode,
        attributes: OBJ_CASE_INSENSITIVE_WIN,
        security_descriptor: std::ptr::null(),
        security_quality_of_service: std::ptr::null(),
    };
    let mut handle: NtHandle = std::ptr::null_mut();
    let mut io_status = IoStatusBlockWin {
        status: 0,
        information: 0,
    };
    // Liveness re-test AFTER the UTF-16 name/`UNICODE_STRING`/
    // `OBJECT_ATTRIBUTES` preparation above and IMMEDIATELY BEFORE
    // `NtCreateFile`: a download that expired/cancelled during the
    // preparation must create nothing on disk. (Mirror of the Unix
    // pre-creation checks; the caller maps its `FetchError` onto
    // `io::ErrorKind::TimedOut`/`ConnectionAborted` and back, as
    // `rename_temp_relative`'s `pre_commit` already does.)
    if let Some(check_live) = check_live {
        check_live()?;
    }
    // SAFETY: `wide`/`unicode`/`attrs`/`io_status` outlive the call, `handle`
    // receives the opened handle, and `parent` is a live directory handle.
    let status = unsafe {
        NtCreateFile(
            &raw mut handle,
            desired_access,
            &raw const attrs,
            &raw mut io_status,
            std::ptr::null(),
            0,
            share_access,
            disposition,
            create_options,
            std::ptr::null(),
            0,
        )
    };
    let _ = &mut unicode;
    if status != STATUS_SUCCESS_NT {
        if !handle.is_null() {
            // SAFETY: a non-NULL handle returned alongside a failure status
            // is exclusively owned here.
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
        return Err(nt_status_error(status));
    }
    if handle.is_null() {
        return Err(nt_status_error(status));
    }
    use std::os::windows::io::FromRawHandle as _;
    // SAFETY: `handle` is a freshly NtCreateFile-opened handle exclusively
    // owned here; wrapping transfers ownership to `File`.
    let file = unsafe { File::from_raw_handle(handle.cast()) };
    reject_reparse_handle(&file)?;
    Ok(file)
}

fn nt_create_relative(
    parent: &File,
    name: &OsStr,
    desired_access: u32,
    disposition: u32,
    create_options: u32,
) -> io::Result<File> {
    nt_create_relative_shared(
        parent,
        name,
        desired_access,
        disposition,
        create_options,
        FILE_SHARE_READ_WIN | FILE_SHARE_WRITE_WIN | FILE_SHARE_DELETE_WIN,
        None,
    )
}

fn open_child_dir_relative(parent: &File, name: &OsStr) -> io::Result<File> {
    let file = nt_create_relative(
        parent,
        name,
        FILE_LIST_DIRECTORY_WIN
            | FILE_TRAVERSE_WIN
            | FILE_READ_ATTRIBUTES_WIN
            | FILE_SYNCHRONIZE_WIN,
        FILE_OPEN_WIN,
        FILE_DIRECTORY_FILE_WIN | FILE_SYNCHRONOUS_IO_NONALERT_WIN | FILE_OPEN_REPARSE_POINT_WIN,
    )?;
    // SAFETY: `file` is a live handle owned by this function.
    if unsafe { GetFileType(file.as_raw_handle().cast()) } != FILE_TYPE_DISK_WIN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "destination parent directory must be a non-symlink directory",
        ));
    }
    Ok(file)
}

/// Anchors the canonical parent directory: opens the root by path once
/// (with `FILE_OPEN_REPARSE_POINT`) and then walks every remaining
/// component handle-relative, rejecting reparse points throughout.
pub(crate) fn open_parent_dir_anchored(parent_canon: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let mut components = parent_canon.components();
    let mut root = std::path::PathBuf::new();
    let mut first_normal: Option<std::ffi::OsString> = None;
    match components.next() {
        Some(std::path::Component::Prefix(prefix)) => {
            root.push(prefix.as_os_str());
            if matches!(components.next(), Some(std::path::Component::RootDir)) {
                root.push("\\");
            }
        }
        Some(std::path::Component::RootDir) => root.push("\\"),
        Some(std::path::Component::Normal(name)) => {
            root.push(".");
            first_normal = Some(name.to_os_string());
        }
        _ => root.push("."),
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.access_mode(
        FILE_LIST_DIRECTORY_WIN
            | FILE_TRAVERSE_WIN
            | FILE_READ_ATTRIBUTES_WIN
            | FILE_SYNCHRONIZE_WIN,
    )
    .share_mode(FILE_SHARE_READ_WIN | FILE_SHARE_WRITE_WIN | FILE_SHARE_DELETE_WIN)
    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    let mut cur = opts.open(&root)?;
    reject_reparse_handle(&cur)?;
    if let Some(name) = first_normal {
        cur = open_child_dir_relative(&cur, &name)?;
    }
    for component in components {
        match component {
            std::path::Component::Normal(name) => {
                cur = open_child_dir_relative(&cur, name)?;
            }
            std::path::Component::ParentDir => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "destination parent directory must be a non-symlink directory",
                ));
            }
            _ => {}
        }
    }
    Ok(cur)
}

/// Creates the temp file relative to the anchored parent handle with
/// `FILE_CREATE` (fails if the random name already exists), opened with
/// `FILE_GENERIC_WRITE | DELETE` and share mode `0` (`FILE_SHARE_NONE`)
/// from the start, so no other process can open, modify, or replace it
/// between creation and the rename commit on this same handle.
pub(crate) fn create_temp_file_relative(
    parent: &File,
    tmp_name: &str,
    check_live: Option<&dyn Fn() -> io::Result<()>>,
) -> io::Result<File> {
    nt_create_relative_shared(
        parent,
        OsStr::new(tmp_name),
        FILE_GENERIC_WRITE_WIN
            | FILE_WRITE_ATTRIBUTES_WIN
            | FILE_READ_ATTRIBUTES_WIN
            | FILE_DELETE_WIN
            | FILE_SYNCHRONIZE_WIN,
        FILE_CREATE_WIN,
        FILE_NON_DIRECTORY_FILE_WIN
            | FILE_SYNCHRONOUS_IO_NONALERT_WIN
            | FILE_OPEN_REPARSE_POINT_WIN,
        0,
        check_live,
    )
}

fn open_temp_for_rename(parent: &File, tmp_name: &OsStr) -> io::Result<File> {
    nt_create_relative(
        parent,
        tmp_name,
        FILE_DELETE_WIN | FILE_READ_ATTRIBUTES_WIN | FILE_SYNCHRONIZE_WIN,
        FILE_OPEN_WIN,
        FILE_NON_DIRECTORY_FILE_WIN
            | FILE_SYNCHRONOUS_IO_NONALERT_WIN
            | FILE_OPEN_REPARSE_POINT_WIN,
    )
}

/// Renames the already-open temp `temp` handle to `final_name` entirely
/// relative to the anchored parent handle via
/// `NtSetInformationFile(FileRenameInformation)` with
/// `RootDirectory = parent` and `ReplaceIfExists = overwrite`, called
/// directly on that same exclusively-held handle — the temp file is never
/// closed and reopened by name before the rename.
///
/// The native call is deliberate: the Win32 wrapper
/// `SetFileInformationByHandle(FileRenameInfo)` (kernelbase) rejects
/// rooted renames with `ERROR_INVALID_PARAMETER` — verified against
/// Windows Server 2025 with every buffer/access variant, while the
/// identical buffer through `NtSetInformationFile` performs the
/// anchored rename (create, replace, and collision cases) correctly.
/// The kernel object-manager path is the one that honours
/// `RootDirectory`, exactly like the `NtCreateFile` calls above.
///
/// Overwrite contract, matched to the Unix commit in
/// `fetch/client.rs` (`commit_temp_file_unix`: `statat(SYMLINK_NOFOLLOW)`
/// rejection, then atomic `renameat` / `linkat` / `renameat2(NOREPLACE)`):
///
/// * `overwrite == false`: no precheck at all. `ReplaceIfExists = FALSE`
///   makes the kernel itself fail with `STATUS_OBJECT_NAME_COLLISION`,
///   the same atomic no-replace guarantee as `linkat` / `RENAME_NOREPLACE`.
/// * `overwrite == true`: the existing destination (if any) is probed
///   handle-relative with `FILE_OPEN_REPARSE_POINT` +
///   `FILE_NON_DIRECTORY_FILE` immediately before the rename syscall
///   and the probe handle is dropped/closed immediately, before
///   `pre_commit` and before the class-10
///   `NtSetInformationFile(FileRenameInformation)` call.
///   `reject_reparse_handle` refuses a symlink/reparse destination
///   and `FILE_NON_DIRECTORY_FILE` refuses a directory, exactly like
///   the Unix `statat` rejection. The probe handle must NOT be held
///   open across the rename: on NTFS an open handle to the existing
///   ordinary destination makes the rename fail with
///   `STATUS_ACCESS_DENIED` even when the probe is opened with
///   `FILE_SHARE_DELETE`, so the probe is check-then-drop and only
///   the `NtSetInformationFile` call itself performs the replace.
///   The kernel additionally refuses a directory destination
///   atomically (`STATUS_FILE_IS_A_DIRECTORY`), so for directories
///   there is no window at all. Windows offers no single rename flag
///   that atomically refuses only a symlink destination while
///   allowing an ordinary file (`FileRenameInformationEx` replace
///   semantics are entry-replacement, like POSIX `rename`). The
///   residual race is parity with Unix `statat` + `renameat`: a
///   symlink swapped into the tiny probe-to-syscall window has its
///   *directory entry* replaced, never followed. The rename is
///   anchored at the parent `RootDirectory` and `final_name` is a
///   validated leaf (no separators, no ADS colon), so no write can
///   ever escape the anchored parent directory regardless of that
///   residue.
pub(crate) fn rename_temp_relative(
    parent: &File,
    temp: &File,
    final_name: &OsStr,
    overwrite: bool,
    pre_commit: Option<&dyn Fn() -> io::Result<()>>,
) -> io::Result<()> {
    let wide: Vec<u16> = final_name.encode_wide().collect();
    // Reject anything that is not an ordinary single leaf component
    // (empty, `.`/`..`, NUL, `/`, `\`, ADS `:`) BEFORE either native
    // call below (`NtCreateFile` probe or `NtSetInformationFile`).
    crate::fetch::rename_leaf::validate_rename_leaf_wide(&wide)?;
    // Typed `FILE_RENAME_INFO` layout via `offset_of!`/`size_of!` — no
    // hardcoded offsets or handle-size assumptions, so this is correct
    // on 32-bit and 64-bit Windows alike. `Vec<usize>` storage
    // guarantees pointer alignment for the struct on both ABIs. All
    // length arithmetic is checked (`checked_mul`/`checked_add`/
    // `u32::try_from` inside `rename_buffer_lengths`): on 64-bit
    // Windows the struct is padded past `offset + name_bytes` for
    // short (1-4 code unit) names, so the length passed to the kernel
    // is raised to at least `size_of::<FILE_RENAME_INFO>()` and the
    // zeroed allocation is at least that long.
    use windows_sys::Win32::Storage::FileSystem::FILE_RENAME_INFO;
    let header_bytes = core::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let struct_size = core::mem::size_of::<FILE_RENAME_INFO>();
    let (file_name_length, length_to_pass, allocation_bytes) =
        crate::fetch::rename_leaf::rename_buffer_lengths(wide.len(), header_bytes, struct_size)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "destination file name is too long",
                )
            })?;
    let words = allocation_bytes
        .div_ceil(core::mem::size_of::<usize>())
        .max(1);
    let mut buf = vec![0usize; words];
    let ptr = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: `buf` is zero-initialized, aligned for `FILE_RENAME_INFO`,
    // and large enough for `allocation_bytes` (header plus `FileName`
    // incl. trailing NUL, raised to the full native struct size).
    unsafe {
        (*ptr).Anonymous.Flags = if overwrite { 1 } else { 0 };
        (*ptr).RootDirectory = parent.as_raw_handle().cast();
        (*ptr).FileNameLength = file_name_length;
        let name_ptr = core::ptr::addr_of_mut!((*ptr).FileName).cast::<u16>();
        core::ptr::copy_nonoverlapping(wide.as_ptr(), name_ptr, wide.len());
        name_ptr.add(wide.len()).write(0);
    }
    // Overwrite-only destination probe, syscall-adjacent (see the doc
    // comment): probe with `FILE_OPEN_REPARSE_POINT` +
    // `FILE_NON_DIRECTORY_FILE` (which runs `reject_reparse_handle`
    // inside `nt_create_relative_shared`), then drop/close the probe
    // handle immediately — before `pre_commit` and before the
    // class-10 `NtSetInformationFile` rename. Holding the probe open
    // across the rename makes NTFS fail replacing an existing
    // ordinary file with `STATUS_ACCESS_DENIED` even with
    // `FILE_SHARE_DELETE`, so the handle is deliberately not held.
    if overwrite {
        match nt_create_relative_shared(
            parent,
            final_name,
            FILE_READ_ATTRIBUTES_WIN | FILE_SYNCHRONIZE_WIN,
            FILE_OPEN_WIN,
            FILE_NON_DIRECTORY_FILE_WIN
                | FILE_SYNCHRONOUS_IO_NONALERT_WIN
                | FILE_OPEN_REPARSE_POINT_WIN,
            FILE_SHARE_READ_WIN | FILE_SHARE_WRITE_WIN | FILE_SHARE_DELETE_WIN,
            None,
        ) {
            Ok(existing) => {
                drop(existing);
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err)
                if err.kind() == io::ErrorKind::Other && err.to_string().contains("0xC00000BA") =>
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "destination path must not be a directory",
                ));
            }
            Err(err) => return Err(err),
        }
    }
    // Liveness gate immediately before the atomic rename syscall, so no
    // filesystem commit runs after expiry/cancellation.
    if let Some(hook) = pre_commit {
        hook()?;
    }
    // SAFETY: `buf` is a live, properly aligned buffer of exactly the
    // declared size and `temp` is a live file handle owned by this
    // function; `io_status` is a live writable status block that
    // outlives the call. Native `NtSetInformationFile` (not the
    // kernelbase `SetFileInformationByHandle` wrapper, which rejects
    // rooted renames — see the doc comment above) performs the rename
    // relative to `RootDirectory = parent` in the buffer.
    let mut io_status = IoStatusBlockWin {
        status: 0,
        information: 0,
    };
    let status = unsafe {
        NtSetInformationFile(
            temp.as_raw_handle().cast(),
            &raw mut io_status,
            buf.as_mut_ptr().cast::<c_void>(),
            length_to_pass,
            FILE_RENAME_INFORMATION_CLASS_WIN,
        )
    };
    match status {
        STATUS_SUCCESS_NT => Ok(()),
        STATUS_OBJECT_NAME_COLLISION => Err(io::ErrorKind::AlreadyExists.into()),
        STATUS_FILE_IS_A_DIRECTORY_NT => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "destination path must not be a directory",
        )),
        other => Err(nt_status_error_named(
            other,
            "NtSetInformationFile(FileRenameInformation)",
        )),
    }
}

/// Marks the already-open temp handle for deletion on close
/// (`FileDispositionInfo` directly on that handle, never reopened by
/// name). Best-effort: used only from the temp-file guard's `Drop`.
pub(crate) fn delete_open_temp(temp: &File) {
    let delete: i32 = 1;
    // SAFETY: `delete` is a valid FILE_DISPOSITION_INFO buffer and `temp`
    // is a live handle owned by the caller.
    unsafe {
        let _ = SetFileInformationByHandle(
            temp.as_raw_handle().cast(),
            FILE_DISPOSITION_INFO_CLASS_WIN,
            (&raw const delete).cast::<c_void>(),
            u32::try_from(std::mem::size_of::<i32>()).unwrap_or(4),
        );
    }
}

/// Deletes `tmp_name` relative to the anchored parent handle
/// (`FileDispositionInfo` on a handle-relative open). Best-effort fallback
/// used only when no held temp handle is available.
pub(crate) fn delete_temp_relative(parent: &File, tmp_name: &OsStr) {
    let Ok(temp) = open_temp_for_rename(parent, tmp_name) else {
        return;
    };
    let delete: i32 = 1;
    // SAFETY: `delete` is a valid FILE_DISPOSITION_INFO buffer and `temp`
    // is a live handle owned by this function.
    unsafe {
        let _ = SetFileInformationByHandle(
            temp.as_raw_handle().cast(),
            FILE_DISPOSITION_INFO_CLASS_WIN,
            (&raw const delete).cast::<c_void>(),
            u32::try_from(std::mem::size_of::<i32>()).unwrap_or(4),
        );
    }
    drop(temp);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real native struct size/offset (not the synthetic values in
    /// the cross-platform helper tests): short 1-4 code-unit leaves
    /// must still produce a kernel length covering the whole struct.
    #[test]
    fn short_leaf_rename_length_covers_native_struct() {
        use windows_sys::Win32::Storage::FileSystem::FILE_RENAME_INFO;
        let header_bytes = core::mem::offset_of!(FILE_RENAME_INFO, FileName);
        let struct_size = core::mem::size_of::<FILE_RENAME_INFO>();
        for name in ["a", "ab", "abc", "test"] {
            let units: Vec<u16> = name.encode_utf16().collect();
            crate::fetch::rename_leaf::validate_rename_leaf_wide(&units)
                .expect("ordinary short leaf must validate");
            let (file_name_length, length, allocation) =
                crate::fetch::rename_leaf::rename_buffer_lengths(
                    units.len(),
                    header_bytes,
                    struct_size,
                )
                .expect("short leaf lengths must not overflow");
            assert_eq!(file_name_length, u32::try_from(units.len() * 2).unwrap());
            assert!(
                usize::try_from(length).unwrap() >= struct_size,
                "length {length} for {name:?} below native struct size {struct_size}"
            );
            assert!(allocation >= struct_size);
        }
    }

    /// End-to-end NTFS exercise of `rename_temp_relative` on a real
    /// anchored parent directory: create-new, overwrite of an
    /// existing ordinary file with `overwrite == true` (the probe
    /// handle must be dropped before the class-10 rename or NTFS
    /// fails the replace with `STATUS_ACCESS_DENIED`), atomic
    /// no-clobber collision with `overwrite == false`, short
    /// 1/2/3/4-code-unit leaves (`"a"`, `"ab"`, `"abc"`, `"test"`),
    /// and ADS (`foo:bar`) rejection.
    #[test]
    fn rename_temp_relative_end_to_end_on_ntfs() {
        use std::io::Write as _;
        use std::time::{SystemTime, UNIX_EPOCH};

        struct TestDirGuard(std::path::PathBuf);

        impl Drop for TestDirGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        fn commit(
            parent: &File,
            tmp_name: &str,
            contents: &[u8],
            final_name: &str,
            overwrite: bool,
        ) -> io::Result<()> {
            use std::io::Write as _;
            let mut temp = create_temp_file_relative(parent, tmp_name, None)?;
            temp.write_all(contents)?;
            let result =
                rename_temp_relative(parent, &temp, OsStr::new(final_name), overwrite, None);
            // Close the (share-none) temp handle before callers read
            // the committed path back by name.
            drop(temp);
            result
        }

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let mut dir = None;
        for attempt in 0..100u32 {
            let candidate = std::env::temp_dir().join(format!(
                "vaeljs-rename-ntfs-{}-{nanos}-{attempt}",
                std::process::id()
            ));
            match std::fs::create_dir(&candidate) {
                Ok(()) => {
                    dir = Some(candidate);
                    break;
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("create NTFS test dir: {err}"),
            }
        }
        let dir = dir.expect("unique NTFS test dir must be created");
        let _guard = TestDirGuard(dir.clone());
        let canon = std::fs::canonicalize(&dir).expect("canonicalize NTFS test dir");
        let parent = open_parent_dir_anchored(&canon).expect("anchor NTFS test dir");

        // Create a new file (overwrite probe finds no destination).
        commit(&parent, "tmp-created", b"created", "created.bin", true)
            .expect("create-new rename must succeed");
        assert_eq!(
            std::fs::read(dir.join("created.bin"))
                .expect("read created file")
                .as_slice(),
            b"created".as_slice()
        );

        // Overwrite an existing ordinary file. This is the regression
        // case: the probe handle is dropped before the rename, so
        // NTFS replaces the destination instead of failing with
        // `STATUS_ACCESS_DENIED`.
        std::fs::write(dir.join("existing.bin"), b"old").expect("seed existing destination");
        commit(&parent, "tmp-existing", b"new", "existing.bin", true)
            .expect("overwrite-existing rename must succeed");
        assert_eq!(
            std::fs::read(dir.join("existing.bin"))
                .expect("read overwritten file")
                .as_slice(),
            b"new".as_slice()
        );

        // No-clobber: `overwrite == false` must collide atomically
        // and leave the destination untouched.
        let err = commit(&parent, "tmp-collision", b"clobber", "existing.bin", false)
            .expect_err("no-clobber rename onto existing file must fail");
        assert_eq!(
            err.kind(),
            io::ErrorKind::AlreadyExists,
            "collision must be AlreadyExists, got {err:?}"
        );
        assert_eq!(
            std::fs::read(dir.join("existing.bin"))
                .expect("read destination after collision")
                .as_slice(),
            b"new".as_slice()
        );

        // Short leaves: 1, 2, 3, and 4 UTF-16 code units.
        for (index, name) in ["a", "ab", "abc", "test"].iter().enumerate() {
            let tmp_name = format!("tmp-short-{index}");
            commit(&parent, &tmp_name, name.as_bytes(), name, false)
                .unwrap_or_else(|err| panic!("short-leaf rename to {name:?} must succeed: {err}"));
            assert_eq!(
                std::fs::read(dir.join(name))
                    .unwrap_or_else(|err| panic!("read short-leaf file {name:?}: {err}"))
                    .as_slice(),
                name.as_bytes()
            );
        }

        // ADS leaf rejection: validation runs before either native
        // call, so `foo:bar` is refused as `InvalidInput` and no
        // `foo` file or stream is created.
        {
            let mut temp =
                create_temp_file_relative(&parent, "tmp-ads", None).expect("create ADS temp");
            temp.write_all(b"ads").expect("write ADS temp");
            let err = rename_temp_relative(&parent, &temp, OsStr::new("foo:bar"), true, None)
                .expect_err("ADS leaf must be rejected");
            assert_eq!(
                err.kind(),
                io::ErrorKind::InvalidInput,
                "ADS rejection must be InvalidInput, got {err:?}"
            );
        }
        assert!(
            !dir.join("foo").exists(),
            "ADS rejection must not create a foo file"
        );

        drop(parent);
    }
}
