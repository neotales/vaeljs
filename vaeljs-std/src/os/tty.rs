//! Terminal queries and raw-mode control backing `node:tty` and
//! `node:process` stdio (`vael:os` subsystem).
//!
//! * **Unix:** `isatty(3)`, `ioctl(TIOCGWINSZ)`, `tcgetattr`/`tcsetattr` with
//!   `cfmakeraw`, `poll(2)` + `read(2)`/`write(2)` on raw descriptors.
//! * **Windows:** standard-handle console mode queries, console screen
//!   buffer window size, `ReadFile`/`WriteFile` on standard handles.
//!
//! Raw mode is refcounted per descriptor: the first [`set_raw_mode`] call
//! for a descriptor stores its original terminal settings (only after the
//! OS raw-mode call succeeds) and each acquire must be matched by a
//! [`release_raw_mode_lease`] call; the saved settings are restored only
//! when the refcount reaches zero. [`restore_raw_mode`] /
//! [`restore_all_raw_modes`] force-restore regardless of refcount. This is
//! the guarantee `tty.ReadStream#setRawMode` needs on process exit, and it
//! keeps one isolate's exit from breaking another isolate's raw mode.

use std::io;

/// Maximum bytes accepted by a single [`read_fd`] / [`write_fd`] burst.
pub const MAX_TTY_IO_BYTES: usize = 1024 * 1024;

/// Returns `true` when `fd` refers to an interactive terminal device.
///
/// Unlike the std-only stdio check, this works for any open descriptor on
/// Unix. On Windows only the standard handles (0/1/2) can be queried.
///
/// # Example
///
/// ```
/// use vaeljs_std::os::tty::isatty_fd;
///
/// assert!(!isatty_fd(-1));
/// ```
#[must_use]
pub fn isatty_fd(fd: i32) -> bool {
    platform::isatty_fd(fd)
}

/// Returns the terminal window size `(columns, rows)` for `fd`, or `None`
/// when the descriptor is not a terminal with a known size.
///
/// # Example
///
/// ```
/// use vaeljs_std::os::tty::window_size;
///
/// assert_eq!(window_size(-1), None);
/// ```
#[must_use]
pub fn window_size(fd: i32) -> Option<(u16, u16)> {
    platform::window_size(fd)
}

/// Puts `fd` into raw terminal mode (`raw = true`) or restores the settings
/// saved by the first raw-mode call for that descriptor (`raw = false`).
///
/// Returns `false` when `fd` is not a terminal or the OS call fails; the
/// saved settings are left untouched on failure.
pub fn set_raw_mode(fd: i32, raw: bool) -> bool {
    platform::set_raw_mode(fd, raw)
}

/// Acquires one raw-mode lease on `fd`.
///
/// The saved terminal settings are recorded only after the underlying
/// `tcsetattr` / `SetConsoleMode` call succeeds, so a failed acquire never
/// leaves stale saved state behind. Each successful acquire must be
/// balanced by [`release_raw_mode_lease`].
pub fn acquire_raw_mode(fd: i32) -> bool {
    platform::set_raw_mode(fd, true)
}

/// Releases one raw-mode lease previously acquired with [`acquire_raw_mode`]
/// (or [`set_raw_mode`] with `raw = true`).
///
/// The saved terminal settings are restored only when the last lease is
/// released. Releasing when no lease is held succeeds idempotently for a
/// genuine terminal (matching Node's `setRawMode(false)`), and fails for
/// non-terminals.
pub fn release_raw_mode_lease(fd: i32) -> bool {
    platform::release_raw_mode_lease(fd)
}

fn not_a_terminal_error() -> io::Error {
    #[cfg(unix)]
    {
        io::Error::from_raw_os_error(libc::ENOTTY)
    }
    #[cfg(not(unix))]
    {
        io::Error::new(io::ErrorKind::InvalidInput, "fd is not a terminal (ENOTTY)")
    }
}

/// Restores the terminal settings saved for `fd` by [`set_raw_mode`].
///
/// Returns `false` when no settings were saved or restoring failed.
pub fn restore_raw_mode(fd: i32) -> bool {
    platform::restore_raw_mode(fd)
}

/// Restores terminal settings for every descriptor currently in raw mode.
///
/// Used on process exit so a script that enabled raw mode (for example for
/// password input) can never leave the host terminal in raw mode.
pub fn restore_all_raw_modes() {
    platform::restore_all_raw_modes();
}

/// Reads up to `buf.len()` bytes from `fd` with a single `read(2)` call.
///
/// Returns `Ok(0)` at end of file. A descriptor that would block yields
/// `Err(WouldBlock)`-style errors from the OS; callers that need
/// non-blocking behaviour should gate with [`poll_readable`] first.
///
/// # Errors
///
/// Fails closed with an ENOTTY error when `fd` does not refer
/// to a terminal, so this API can never read arbitrary host descriptors.
///
/// Returns the OS error when the read fails or `fd` is not a readable
/// terminal.
pub fn read_fd(fd: i32, buf: &mut [u8]) -> io::Result<usize> {
    if fd < 0 || !isatty_fd(fd) {
        return Err(not_a_terminal_error());
    }
    platform::read_fd(fd, buf)
}

/// Writes all of `bytes` to `fd`, retrying short writes.
///
/// # Errors
///
/// Fails closed with an ENOTTY error when `fd` does not refer
/// to a terminal, so this API can never write arbitrary host descriptors.
///
/// Returns the OS error when the write fails or `fd` is not a writable
/// terminal.
pub fn write_fd(fd: i32, bytes: &[u8]) -> io::Result<usize> {
    if fd < 0 || !isatty_fd(fd) {
        return Err(not_a_terminal_error());
    }
    platform::write_fd(fd, bytes)
}

/// Returns `true` when `fd` is readable right now (or `timeout_ms` is `0`
/// and no data is available, `false`). A negative timeout waits forever.
///
/// On Windows consoles this is a read-only readiness probe: it inspects
/// queued input with `PeekConsoleInputW` and never consumes input before
/// the subsequent `ReadFile`. Windows `PeekConsoleInputW` has no offset
/// parameter, so inspection always starts at the front of the queue.
/// Destructive draining via `ReadConsoleInputW` is intentionally avoided
/// to prevent TOCTOU keystroke loss against concurrent console readers:
/// records drained here could contain real keystrokes a concurrent reader
/// (or the caller's own later read) was about to consume. Inspection is
/// bounded to `MAX_PEEK_RECORDS` (65,536 records, ~1.28 MiB) so memory
/// stays bounded while exceeding the Windows cooked console line limit
/// (`conhost`'s cooked line buffer limit).
///
/// False-negative limit: readable events queued beyond that 65,536-record
/// prefix are invisible to `PeekConsoleInputW`, which has no offset
/// parameter and intentionally avoids destructive draining, so repeated
/// calls to `poll_readable` will continue returning `false` while the
/// queue prefix remains unchanged.
///
/// # Example
///
/// ```
/// use vaeljs_std::os::tty::poll_readable;
///
/// assert!(!poll_readable(-1, 0));
/// ```
#[must_use]
pub fn poll_readable(fd: i32, timeout_ms: i32) -> bool {
    platform::poll_readable(fd, timeout_ms)
}

/// Polls `fd` with a zero timeout and reads one chunk when data is ready.
///
/// Returns `None` when no data is currently available, `Some(bytes)` when
/// data was read (an empty vector means end of file), and `None` on OS
/// errors other than interruption, which are treated as "no data" so a
/// JS-facing reader can simply retry on the next poll tick.
#[must_use]
pub fn read_fd_polled(fd: i32, max_bytes: usize) -> Option<Vec<u8>> {
    if fd < 0 || max_bytes == 0 || !isatty_fd(fd) {
        return None;
    }
    if !poll_readable(fd, 0) {
        return None;
    }
    let cap = max_bytes.min(MAX_TTY_IO_BYTES);
    let mut buf = vec![0u8; cap];
    match read_fd(fd, &mut buf) {
        Ok(n) => {
            buf.truncate(n);
            Some(buf)
        }
        Err(error) if error.kind() == io::ErrorKind::Interrupted => None,
        Err(_) => None,
    }
}

/// Stack-peek threshold (Windows console [`poll_readable`]): when no
/// more than this many records are queued, peek directly into a stack
/// buffer with zero heap allocation in the common case.
#[cfg(any(windows, test))]
const STACK_PEEK_RECORDS: usize = 256;

/// Hard cap on one peek (Windows console [`poll_readable`]): inspection
/// is bounded to `MAX_PEEK_RECORDS` (65,536 records, ~1.28 MiB) so memory
/// stays bounded while exceeding the Windows cooked console line limit
/// (`conhost`'s cooked line buffer limit).
#[cfg(any(windows, test))]
const MAX_PEEK_RECORDS: usize = 65_536;

/// One classified Windows console input event.
///
/// Only the fields readiness depends on are kept: whether the record is
/// a key event at all, whether it is a key-down, and its character.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ConsoleEvent {
    is_key: bool,
    key_down: bool,
    ch: u16,
}

/// Pure, non-destructive readiness scan over peeked console events.
///
/// Takes an immutable borrowed slice and never mutates it (or the
/// underlying console queue): the caller subsequently performs the real
/// read. In cooked (line-input) mode the console is readable iff a
/// `KEY_EVENT` key-down with character CR, LF or Ctrl-Z is present,
/// because `ReadFile` blocks until a terminator arrives. In raw mode
/// any `KEY_EVENT` key-down with a non-zero character is readable.
#[cfg(any(windows, test))]
fn console_events_readable(events: &[ConsoleEvent], line_input: bool) -> bool {
    if line_input {
        events
            .iter()
            .any(|e| e.is_key && e.key_down && matches!(e.ch, 0x0D | 0x0A | 0x1A))
    } else {
        events.iter().any(|e| e.is_key && e.key_down && e.ch != 0)
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod platform {
    use std::collections::HashMap;
    use std::io;
    use std::mem::MaybeUninit;
    use std::sync::Mutex;

    type SavedTermios = libc::termios;

    /// Saved terminal settings plus the number of live raw-mode leases.
    /// The settings are restored only when the lease count reaches zero.
    struct RawEntry {
        saved: SavedTermios,
        leases: usize,
    }

    static SAVED_TERMIOS: Mutex<Option<HashMap<i32, RawEntry>>> = Mutex::new(None);

    fn saved_map() -> std::sync::MutexGuard<'static, Option<HashMap<i32, RawEntry>>> {
        SAVED_TERMIOS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn isatty_fd(fd: i32) -> bool {
        if fd < 0 {
            return false;
        }
        // SAFETY: `isatty` only inspects the descriptor.
        unsafe { libc::isatty(fd) == 1 }
    }

    pub(super) fn window_size(fd: i32) -> Option<(u16, u16)> {
        if fd < 0 {
            return None;
        }
        let mut ws: libc::winsize = unsafe { MaybeUninit::zeroed().assume_init() };
        // SAFETY: `ws` is a valid writable `winsize` for the TIOCGWINSZ ioctl.
        let rc = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &raw mut ws) };
        if rc != 0 || ws.ws_col == 0 || ws.ws_row == 0 {
            return None;
        }
        Some((ws.ws_col, ws.ws_row))
    }

    pub(super) fn set_raw_mode(fd: i32, raw: bool) -> bool {
        if fd < 0 {
            return false;
        }
        if !raw {
            return release_raw_mode_lease(fd);
        }
        if !isatty_fd(fd) {
            return false;
        }
        // Hold the mutex across tcgetattr + tcsetattr and the map mutation
        // (SEC-M1) so a concurrent isolate can never interleave by reading
        // already-raw settings as the "saved" ones.
        let mut guard = saved_map();
        let mut current: SavedTermios = unsafe { MaybeUninit::zeroed().assume_init() };
        // SAFETY: `current` is a valid writable termios for tcgetattr.
        if unsafe { libc::tcgetattr(fd, &raw mut current) } != 0 {
            return false;
        }
        let mut next = current;
        // SAFETY: `next` is a fully initialized termios.
        unsafe { libc::cfmakeraw(&raw mut next) };
        // SAFETY: `next` is a valid termios for tcsetattr.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw const next) } != 0 {
            return false;
        }
        // Record/increment the lease only after tcsetattr succeeded, so a
        // failed acquire never leaves stale saved state behind.
        let map = guard.get_or_insert_with(HashMap::new);
        let entry = map.entry(fd).or_insert(RawEntry {
            saved: current,
            leases: 0,
        });
        entry.leases = entry.leases.saturating_add(1);
        true
    }

    pub(super) fn release_raw_mode_lease(fd: i32) -> bool {
        if fd < 0 {
            return false;
        }
        // Hold the mutex across the lookup/decrement and any tcsetattr
        // restore (SEC-M1) so a concurrent acquire cannot interleave.
        let mut guard = saved_map();
        let Some(map) = guard.as_mut() else {
            return isatty_fd(fd);
        };
        let Some(entry) = map.get_mut(&fd) else {
            return isatty_fd(fd);
        };
        if entry.leases > 1 {
            entry.leases -= 1;
            return true;
        }
        let saved = entry.saved;
        // SAFETY: `saved` was produced by a successful tcgetattr on this fd.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw const saved) } != 0 {
            return false;
        }
        if let Some(map) = guard.as_mut() {
            map.remove(&fd);
        }
        true
    }

    pub(super) fn restore_raw_mode(fd: i32) -> bool {
        // Hold the mutex across tcsetattr so a concurrent acquire can never
        // read raw settings before the restore completes.
        let mut guard = saved_map();
        let Some(saved) = guard
            .as_ref()
            .and_then(|map| map.get(&fd))
            .map(|entry| entry.saved)
        else {
            return false;
        };
        // SAFETY: `saved` was produced by a successful tcgetattr on this fd.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw const saved) } != 0 {
            return false;
        }
        if let Some(map) = guard.as_mut() {
            map.remove(&fd);
        }
        true
    }

    pub(super) fn restore_all_raw_modes() {
        // Hold the mutex across every tcsetattr so a concurrent acquire can
        // never read raw settings before the restore completes.
        let mut guard = saved_map();
        let saved: Vec<(i32, SavedTermios)> = match guard.as_mut() {
            Some(map) => map.drain().map(|(fd, entry)| (fd, entry.saved)).collect(),
            None => Vec::new(),
        };
        for (fd, termios) in saved {
            // SAFETY: each termios was produced by tcgetattr on its fd.
            unsafe {
                libc::tcsetattr(fd, libc::TCSANOW, &raw const termios);
            }
        }
    }

    pub(super) fn read_fd(fd: i32, buf: &mut [u8]) -> io::Result<usize> {
        if fd < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "negative file descriptor",
            ));
        }
        // SAFETY: `buf` is a writable slice for the duration of the call.
        let rc = unsafe { libc::read(fd, buf.as_mut_ptr().cast::<libc::c_void>(), buf.len()) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(rc as usize)
        }
    }

    pub(super) fn write_fd(fd: i32, bytes: &[u8]) -> io::Result<usize> {
        if fd < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "negative file descriptor",
            ));
        }
        let mut written = 0usize;
        while written < bytes.len() {
            // SAFETY: the tail slice is valid readable memory.
            let rc = unsafe {
                libc::write(
                    fd,
                    bytes[written..].as_ptr().cast::<libc::c_void>(),
                    bytes.len() - written,
                )
            };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if rc == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "tty write accepted no bytes",
                ));
            }
            written += rc as usize;
        }
        Ok(written)
    }

    pub(super) fn poll_readable(fd: i32, timeout_ms: i32) -> bool {
        if fd < 0 {
            return false;
        }
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid one-element pollfd array.
        let rc = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
        rc > 0 && (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod platform {
    use std::collections::HashMap;
    use std::io;
    use std::sync::Mutex;

    use windows_sys::Win32::Foundation::{
        ERROR_BROKEN_PIPE, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType,
    };

    // `ReadFile`/`WriteFile` need the windows-sys `Win32_System_IO` feature
    // and `PeekNamedPipe` the `Win32_System_Pipes` feature; neither is
    // enabled in vaeljs-std's Cargo.toml, so declare them directly.
    unsafe extern "system" {
        fn ReadFile(
            file: HANDLE,
            buffer: *mut u8,
            bytes_to_read: u32,
            bytes_read: *mut u32,
            overlapped: *mut core::ffi::c_void,
        ) -> i32;
        fn WriteFile(
            file: HANDLE,
            buffer: *const u8,
            bytes_to_write: u32,
            bytes_written: *mut u32,
            overlapped: *mut core::ffi::c_void,
        ) -> i32;
        fn PeekNamedPipe(
            pipe: HANDLE,
            buffer: *mut core::ffi::c_void,
            buffer_size: u32,
            bytes_read: *mut u32,
            bytes_available: *mut u32,
            bytes_left_this_message: *mut u32,
        ) -> i32;
    }
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
        GetConsoleMode, GetConsoleScreenBufferInfo, GetNumberOfConsoleInputEvents, GetStdHandle,
        INPUT_RECORD, KEY_EVENT, PeekConsoleInputW, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
        STD_OUTPUT_HANDLE, SetConsoleMode,
    };

    use super::{ConsoleEvent, MAX_PEEK_RECORDS, STACK_PEEK_RECORDS, console_events_readable};

    /// Saved console mode plus the number of live raw-mode leases.
    struct RawEntry {
        saved: u32,
        leases: usize,
    }

    static SAVED_MODES: Mutex<Option<HashMap<i32, RawEntry>>> = Mutex::new(None);

    fn saved_modes() -> std::sync::MutexGuard<'static, Option<HashMap<i32, RawEntry>>> {
        SAVED_MODES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn std_handle(fd: i32) -> HANDLE {
        // SAFETY: GetStdHandle takes a documented standard-handle selector.
        unsafe {
            match fd {
                0 => GetStdHandle(STD_INPUT_HANDLE),
                1 => GetStdHandle(STD_OUTPUT_HANDLE),
                2 => GetStdHandle(STD_ERROR_HANDLE),
                _ => INVALID_HANDLE_VALUE,
            }
        }
    }

    fn usable_handle(fd: i32) -> Option<HANDLE> {
        let handle = std_handle(fd);
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(handle)
        }
    }

    pub(super) fn isatty_fd(fd: i32) -> bool {
        let Some(handle) = usable_handle(fd) else {
            return false;
        };
        let mut mode: u32 = 0;
        // SAFETY: `handle` is a live standard handle and `mode` is writable.
        unsafe { GetConsoleMode(handle, &raw mut mode) != 0 }
    }

    pub(super) fn window_size(fd: i32) -> Option<(u16, u16)> {
        let handle = usable_handle(fd)?;
        let mut info: CONSOLE_SCREEN_BUFFER_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is a valid writable console info struct.
        if unsafe { GetConsoleScreenBufferInfo(handle, &raw mut info) } == 0 {
            return None;
        }
        let span = |hi: i16, lo: i16| -> Option<u16> {
            let width = i32::from(hi).checked_sub(i32::from(lo))?.checked_add(1)?;
            u16::try_from(width).ok().filter(|v| *v > 0)
        };
        match (
            span(info.srWindow.Right, info.srWindow.Left),
            span(info.srWindow.Bottom, info.srWindow.Top),
        ) {
            (Some(cols), Some(rows)) => Some((cols, rows)),
            _ => None,
        }
    }

    pub(super) fn set_raw_mode(fd: i32, raw: bool) -> bool {
        if !raw {
            return release_raw_mode_lease(fd);
        }
        let Some(handle) = usable_handle(fd) else {
            return false;
        };
        // Hold the mutex across GetConsoleMode + SetConsoleMode and the map
        // mutation (SEC-M1) so concurrent isolates cannot interleave.
        let mut guard = saved_modes();
        let mut mode: u32 = 0;
        // SAFETY: `handle` is live and `mode` is writable.
        if unsafe { GetConsoleMode(handle, &raw mut mode) } == 0 {
            return false;
        }
        let raw_mode = mode & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT);
        // SAFETY: `handle` is live and `raw_mode` is a plain mode bitmask.
        if unsafe { SetConsoleMode(handle, raw_mode) } == 0 {
            return false;
        }
        // Record/increment the lease only after SetConsoleMode succeeded.
        let entry = guard
            .get_or_insert_with(HashMap::new)
            .entry(fd)
            .or_insert(RawEntry {
                saved: mode,
                leases: 0,
            });
        entry.leases = entry.leases.saturating_add(1);
        true
    }

    pub(super) fn release_raw_mode_lease(fd: i32) -> bool {
        // Hold the mutex across lookup/decrement and any SetConsoleMode
        // restore (SEC-M1).
        let mut guard = saved_modes();
        let Some(map) = guard.as_mut() else {
            return isatty_fd(fd);
        };
        let Some(entry) = map.get_mut(&fd) else {
            return isatty_fd(fd);
        };
        if entry.leases > 1 {
            entry.leases -= 1;
            return true;
        }
        let saved = entry.saved;
        let Some(handle) = usable_handle(fd) else {
            return false;
        };
        // SAFETY: `handle` is live and `saved` came from GetConsoleMode.
        if unsafe { SetConsoleMode(handle, saved) } == 0 {
            return false;
        }
        if let Some(map) = guard.as_mut() {
            map.remove(&fd);
        }
        true
    }

    pub(super) fn restore_raw_mode(fd: i32) -> bool {
        // Hold the mutex across SetConsoleMode so a concurrent acquire can
        // never read raw settings before the restore completes.
        let mut guard = saved_modes();
        let Some(saved) = guard
            .as_ref()
            .and_then(|map| map.get(&fd))
            .map(|entry| entry.saved)
        else {
            return false;
        };
        let Some(handle) = usable_handle(fd) else {
            return false;
        };
        // SAFETY: `handle` is live and `saved` came from GetConsoleMode.
        if unsafe { SetConsoleMode(handle, saved) } == 0 {
            return false;
        }
        if let Some(map) = guard.as_mut() {
            map.remove(&fd);
        }
        true
    }

    pub(super) fn restore_all_raw_modes() {
        // Hold the mutex across every SetConsoleMode so a concurrent acquire
        // can never read raw settings before the restore completes.
        let mut guard = saved_modes();
        let saved: Vec<(i32, u32)> = match guard.as_mut() {
            Some(map) => map.drain().map(|(fd, entry)| (fd, entry.saved)).collect(),
            None => Vec::new(),
        };
        for (fd, mode) in saved {
            if let Some(handle) = usable_handle(fd) {
                // SAFETY: each mode came from GetConsoleMode on its handle.
                unsafe {
                    SetConsoleMode(handle, mode);
                }
            }
        }
    }

    pub(super) fn read_fd(fd: i32, buf: &mut [u8]) -> io::Result<usize> {
        let Some(handle) = usable_handle(fd) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "only standard handles are readable on Windows",
            ));
        };
        let mut read_back: u32 = 0;
        // SAFETY: `buf` is writable for `buf.len()` bytes; the count out-param is valid.
        let rc = unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                buf.len().min(u32::MAX as usize) as u32,
                &raw mut read_back,
                std::ptr::null_mut(),
            )
        };
        if rc == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(read_back as usize)
        }
    }

    pub(super) fn write_fd(fd: i32, bytes: &[u8]) -> io::Result<usize> {
        let Some(handle) = usable_handle(fd) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "only standard handles are writable on Windows",
            ));
        };
        let mut total = 0usize;
        while total < bytes.len() {
            let mut written: u32 = 0;
            let chunk = &bytes[total..];
            // SAFETY: `chunk` is readable for its length; the count out-param is valid.
            let rc = unsafe {
                WriteFile(
                    handle,
                    chunk.as_ptr(),
                    chunk.len().min(u32::MAX as usize) as u32,
                    &raw mut written,
                    std::ptr::null_mut(),
                )
            };
            if rc == 0 {
                return Err(io::Error::last_os_error());
            }
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "tty write accepted no bytes",
                ));
            }
            total += written as usize;
        }
        Ok(total)
    }

    /// Classifies one peeked `INPUT_RECORD` for [`console_events_readable`].
    fn classify_record(record: &INPUT_RECORD) -> ConsoleEvent {
        if record.EventType != KEY_EVENT as u16 {
            return ConsoleEvent {
                is_key: false,
                key_down: false,
                ch: 0,
            };
        }
        // SAFETY: EventType identifies the key-event union variant.
        let key = unsafe { record.Event.KeyEvent };
        // SAFETY: the UnicodeChar variant is the text field of a
        // genuine key event record.
        let ch = unsafe { key.uChar.UnicodeChar };
        ConsoleEvent {
            is_key: true,
            key_down: key.bKeyDown != 0,
            ch,
        }
    }

    /// Windows console readiness probe for [`poll_readable`].
    ///
    /// Windows `PeekConsoleInputW` has no offset parameter, so inspection
    /// always starts at the front of the queue and is bounded to
    /// `MAX_PEEK_RECORDS` (65,536 records, ~1.28 MiB) in a single peek:
    /// memory stays bounded while the cap exceeds the Windows cooked
    /// console line limit (`conhost`'s cooked line buffer limit).
    /// Destructive draining via `ReadConsoleInputW` is intentionally
    /// avoided to prevent TOCTOU keystroke loss against concurrent
    /// console readers — this probe runs before the caller's
    /// `std::io::stdin().read()` / `ReadFile` and must consume nothing.
    pub(super) fn poll_readable(fd: i32, _timeout_ms: i32) -> bool {
        let Some(handle) = usable_handle(fd) else {
            return false;
        };
        // Console handles: readable only when a queued key-down event with
        // a character is present (SEC-L1). Fail closed on any OS error so
        // the caller never blocks in ReadFile on mouse/resize/focus events.
        let mut mode: u32 = 0;
        if unsafe { GetConsoleMode(handle, &raw mut mode) } != 0 {
            let line_input = (mode & ENABLE_LINE_INPUT) != 0;
            // Non-destructive inspection only. Windows `PeekConsoleInputW`
            // has no offset parameter, so we cannot skip ahead; instead
            // destructive draining via `ReadConsoleInputW` is intentionally
            // avoided to prevent TOCTOU keystroke loss against concurrent
            // console readers (any record drained here could be a real
            // keystroke another reader — or our own later `ReadFile` —
            // was about to consume). Inspection is bounded to
            // `MAX_PEEK_RECORDS` (65,536 records, ~1.28 MiB) so memory
            // stays bounded while exceeding the Windows cooked console
            // line limit.
            let mut total: u32 = 0;
            if unsafe { GetNumberOfConsoleInputEvents(handle, &raw mut total) } == 0 || total == 0 {
                return false;
            }
            if (total as usize) <= STACK_PEEK_RECORDS {
                // Common case: peek directly into a stack buffer — zero
                // heap allocation.
                let mut records: [INPUT_RECORD; STACK_PEEK_RECORDS] =
                    std::array::from_fn(|_| INPUT_RECORD::default());
                let mut peeked: u32 = 0;
                // SAFETY: `records` is writable storage for peeked records and
                // `peeked` is a valid out-param; peeking removes nothing.
                let rc = unsafe {
                    PeekConsoleInputW(
                        handle,
                        records.as_mut_ptr(),
                        records.len() as u32,
                        &raw mut peeked,
                    )
                };
                if rc == 0 {
                    return false;
                }
                let peeked = (peeked as usize).min(records.len());
                let mut events: [ConsoleEvent; STACK_PEEK_RECORDS] =
                    std::array::from_fn(|_| ConsoleEvent {
                        is_key: false,
                        key_down: false,
                        ch: 0,
                    });
                for (event, record) in events.iter_mut().zip(records.iter().take(peeked)) {
                    *event = classify_record(record);
                }
                return console_events_readable(&events[..peeked], line_input);
            }
            // Deep queue: peek up to the cap in a single call.
            let peek_count = (total as usize).min(MAX_PEEK_RECORDS);
            let mut records = vec![INPUT_RECORD::default(); peek_count];
            let mut peeked: u32 = 0;
            // SAFETY: `records` is writable storage for peeked records and
            // `peeked` is a valid out-param; peeking removes nothing.
            let rc = unsafe {
                PeekConsoleInputW(
                    handle,
                    records.as_mut_ptr(),
                    records.len() as u32,
                    &raw mut peeked,
                )
            };
            if rc == 0 {
                return false;
            }
            let peeked = (peeked as usize).min(records.len());
            let events: Vec<ConsoleEvent> =
                records.iter().take(peeked).map(classify_record).collect();
            return console_events_readable(&events, line_input);
        }
        // SAFETY: `handle` is a live standard handle.
        let file_type = unsafe { GetFileType(handle) };
        if file_type == FILE_TYPE_DISK {
            return true;
        }
        if file_type == FILE_TYPE_PIPE {
            let mut available: u32 = 0;
            // SAFETY: null buffers with a valid count out-param are the
            // documented PeekNamedPipe availability probe.
            let rc = unsafe {
                PeekNamedPipe(
                    handle,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &raw mut available,
                    std::ptr::null_mut(),
                )
            };
            if rc != 0 {
                return available > 0;
            }
            // A broken pipe reads as immediate EOF, i.e. "readable".
            return unsafe { GetLastError() } == ERROR_BROKEN_PIPE;
        }
        // Character devices such as NUL never block a read indefinitely.
        file_type == FILE_TYPE_CHAR
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    use std::io;

    pub(super) fn isatty_fd(_fd: i32) -> bool {
        false
    }

    pub(super) fn window_size(_fd: i32) -> Option<(u16, u16)> {
        None
    }

    pub(super) fn set_raw_mode(_fd: i32, _raw: bool) -> bool {
        false
    }

    pub(super) fn release_raw_mode_lease(_fd: i32) -> bool {
        false
    }

    pub(super) fn restore_raw_mode(_fd: i32) -> bool {
        false
    }

    pub(super) fn restore_all_raw_modes() {}

    pub(super) fn read_fd(_fd: i32, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "tty descriptors are not supported on this platform",
        ))
    }

    pub(super) fn write_fd(_fd: i32, _bytes: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "tty descriptors are not supported on this platform",
        ))
    }

    pub(super) fn poll_readable(_fd: i32, _timeout_ms: i32) -> bool {
        false
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
    use super::*;

    #[test]
    fn invalid_descriptors_are_inert() {
        assert!(!isatty_fd(-1));
        assert_eq!(window_size(-1), None);
        assert!(!set_raw_mode(-1, true));
        assert!(!restore_raw_mode(-1));
        assert!(!poll_readable(-1, 0));
        assert_eq!(read_fd_polled(-1, 16), None);
        restore_all_raw_modes();
    }

    #[test]
    fn non_terminal_fds_fail_closed_for_io() {
        // 99 is never an open terminal descriptor in these tests, and
        // /dev/null is never a terminal on Unix.
        #[cfg(unix)]
        {
            let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDWR) };
            if fd >= 0 {
                let mut buf = [0u8; 4];
                assert_eq!(
                    read_fd(fd, &mut buf).map_err(|e| e.raw_os_error()),
                    Err(Some(libc::ENOTTY))
                );
                assert_eq!(
                    write_fd(fd, b"x").map_err(|e| e.raw_os_error()),
                    Err(Some(libc::ENOTTY))
                );
                assert_eq!(read_fd_polled(fd, 4), None);
                assert!(!release_raw_mode_lease(fd));
                // SAFETY: `fd` was opened by this test and closed here.
                unsafe { libc::close(fd) };
            }
        }
        #[cfg(not(unix))]
        {
            let mut buf = [0u8; 4];
            assert!(read_fd(99, &mut buf).is_err());
            assert!(write_fd(99, b"x").is_err());
            assert_eq!(read_fd_polled(99, 4), None);
        }
    }

    fn leading_irrelevant(count: usize) -> Vec<ConsoleEvent> {
        // Rotate mouse/focus-style non-key records, key-ups and dead
        // keys: none of these alone makes the console readable.
        let kinds = [
            ConsoleEvent {
                is_key: false,
                key_down: false,
                ch: 0,
            },
            ConsoleEvent {
                is_key: true,
                key_down: false,
                ch: u16::from(b'a'),
            },
            ConsoleEvent {
                is_key: true,
                key_down: true,
                ch: 0,
            },
        ];
        (0..count).map(|i| kinds[i % kinds.len()]).collect()
    }

    fn real_char(ch: char) -> ConsoleEvent {
        ConsoleEvent {
            is_key: true,
            key_down: true,
            ch: u16::try_from(ch).expect("test char fits u16"),
        }
    }

    #[test]
    fn console_events_readable_small_prefixes() {
        assert!(!console_events_readable(&[], false));
        assert!(!console_events_readable(&[], true));
        // Raw: any key-down character is readable.
        assert!(console_events_readable(&[real_char('a')], false));
        // Cooked: a non-terminator character alone is not readable.
        assert!(!console_events_readable(&[real_char('a')], true));
        assert!(console_events_readable(&[real_char('\r')], true));
        assert!(console_events_readable(&[real_char('\n')], true));
        assert!(console_events_readable(&[real_char('\u{1a}')], true));
        let mouse = ConsoleEvent {
            is_key: false,
            key_down: false,
            ch: 0,
        };
        assert!(console_events_readable(&[mouse, real_char('a')], false));
        assert!(!console_events_readable(&[mouse], false));
        assert!(!console_events_readable(&[mouse], true));
        // Key-up and dead-key (key-down, no character) are not readable.
        let key_up = ConsoleEvent {
            is_key: true,
            key_down: false,
            ch: u16::from(b'\r'),
        };
        let dead_key = ConsoleEvent {
            is_key: true,
            key_down: true,
            ch: 0,
        };
        assert!(!console_events_readable(&[key_up], false));
        assert!(!console_events_readable(&[key_up], true));
        assert!(!console_events_readable(&[dead_key], false));
        assert!(!console_events_readable(&[dead_key], true));
    }

    #[test]
    fn console_events_readable_raw_char_behind_4096_irrelevant() {
        let mut events = leading_irrelevant(5000);
        events.push(real_char('x'));
        assert!(console_events_readable(&events, false));
    }

    #[test]
    fn console_events_readable_cooked_terminators_behind_4096_irrelevant() {
        for terminator in ['\r', '\n', '\u{1a}'] {
            let mut events = leading_irrelevant(5000);
            events.push(real_char(terminator));
            assert!(console_events_readable(&events, true), "{terminator:?}");
        }
    }

    #[test]
    fn console_events_readable_cooked_enter_behind_4096_real_chars() {
        let mut events: Vec<ConsoleEvent> = std::iter::repeat_n(real_char('a'), 5000).collect();
        events.push(real_char('\r'));
        assert!(console_events_readable(&events, true));
    }

    #[test]
    fn console_events_readable_max_peek_records_without_terminator_is_false() {
        assert_eq!(STACK_PEEK_RECORDS, 256);
        const _: () = assert!(STACK_PEEK_RECORDS < MAX_PEEK_RECORDS);
        // MAX_PEEK_RECORDS non-readable records, no terminator: in cooked
        // mode use real non-Enter characters; irrelevant records are
        // non-readable in both modes.
        let cooked: Vec<ConsoleEvent> =
            std::iter::repeat_n(real_char('a'), MAX_PEEK_RECORDS).collect();
        assert_eq!(cooked.len(), MAX_PEEK_RECORDS);
        assert!(!console_events_readable(&cooked, true));
        let irrelevant = leading_irrelevant(MAX_PEEK_RECORDS);
        assert_eq!(irrelevant.len(), MAX_PEEK_RECORDS);
        assert!(!console_events_readable(&irrelevant, false));
        assert!(!console_events_readable(&irrelevant, true));
        // >4096 non-readable records with no terminator is also false.
        let mut events = leading_irrelevant(5000);
        assert!(!console_events_readable(&events, false));
        assert!(!console_events_readable(&events, true));
        events = std::iter::repeat_n(real_char('a'), 5000).collect();
        assert!(!console_events_readable(&events, true));
    }

    #[test]
    fn console_events_readable_is_pure_non_destructive_inspection() {
        // The helper takes an immutable borrowed `&[ConsoleEvent]` slice:
        // inspection cannot consume or mutate the peeked records.
        let mut events = leading_irrelevant(5000);
        events.push(real_char('\r'));
        let snapshot = events.clone();
        assert!(console_events_readable(&events, true));
        assert!(console_events_readable(&events, false));
        assert_eq!(events, snapshot);
        assert_eq!(events.len(), 5001);
    }

    #[test]
    fn non_terminal_window_size_is_none() {
        // /dev/null is never a terminal on Unix; on Windows fd 99 is invalid.
        #[cfg(unix)]
        {
            let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY) };
            if fd >= 0 {
                assert_eq!(window_size(fd), None);
                assert!(!isatty_fd(fd));
                assert!(!set_raw_mode(fd, true));
                // SAFETY: `fd` was opened by this test and closed here.
                unsafe { libc::close(fd) };
            }
        }
        #[cfg(not(unix))]
        assert_eq!(window_size(99), None);
    }
}
