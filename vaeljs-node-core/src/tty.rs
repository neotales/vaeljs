//! Terminal detection and control helpers backing `node:tty`.
//!
//! Uses `vaeljs-std`'s safe terminal wrappers (no `unsafe` code here):
//! arbitrary-descriptor `isatty`, `TIOCGWINSZ` window size, termios raw
//! mode with save/restore, and polled descriptor reads.

use std::io::IsTerminal as _;

/// Returns `true` if `fd` refers to an interactive terminal.
///
/// Standard descriptors (0/1/2) delegate to [`std::io::IsTerminal`];
/// other descriptors use the platform `isatty` query. Negative values
/// and values above `i32::MAX` are never terminals (the JS layer also
/// validates this range before calling).
///
/// # Example
///
/// ```
/// use vaeljs_node_core::tty::isatty;
///
/// assert!(!isatty(-1));
/// assert!(!isatty(i64::from(i32::MAX) + 1));
/// ```
#[must_use]
pub fn isatty(fd: i64) -> bool {
    if !(0..=i64::from(i32::MAX)).contains(&fd) {
        return false;
    }
    let fd = fd as i32;
    match fd {
        0 if cfg!(not(target_arch = "wasm32")) => {
            std::io::stdin().is_terminal() || vaeljs_std::os::tty::isatty_fd(fd)
        }
        1 if cfg!(not(target_arch = "wasm32")) => {
            std::io::stdout().is_terminal() || vaeljs_std::os::tty::isatty_fd(fd)
        }
        2 if cfg!(not(target_arch = "wasm32")) => {
            std::io::stderr().is_terminal() || vaeljs_std::os::tty::isatty_fd(fd)
        }
        _ => vaeljs_std::os::tty::isatty_fd(fd),
    }
}

/// Returns the terminal `(columns, rows)` for `fd`, or `None` when the
/// descriptor has no known window size.
///
/// # Example
///
/// ```
/// use vaeljs_node_core::tty::window_size;
///
/// assert_eq!(window_size(-1), None);
/// ```
#[must_use]
pub fn window_size(fd: i64) -> Option<(u16, u16)> {
    if !(0..=i64::from(i32::MAX)).contains(&fd) {
        return None;
    }
    vaeljs_std::os::tty::window_size(fd as i32)
}

/// Enables (`raw = true`) or disables raw terminal mode for `fd`.
///
/// The original terminal settings are saved on the first raw-mode call
/// and restored by `raw = false`, [`restore_raw_mode`], or
/// [`restore_all_raw_modes`]. Returns `false` when `fd` is not a
/// terminal or the OS call fails.
pub fn set_raw_mode(fd: i32, raw: bool) -> bool {
    if fd < 0 {
        return false;
    }
    vaeljs_std::os::tty::set_raw_mode(fd, raw)
}

/// Acquires one raw-mode lease on `fd` (see vaeljs-std lease semantics).
pub fn acquire_raw_mode(fd: i32) -> bool {
    if fd < 0 {
        return false;
    }
    vaeljs_std::os::tty::acquire_raw_mode(fd)
}

/// Releases one raw-mode lease on `fd`, restoring the saved terminal
/// settings only when the last lease is released.
pub fn release_raw_mode_lease(fd: i32) -> bool {
    if fd < 0 {
        return false;
    }
    vaeljs_std::os::tty::release_raw_mode_lease(fd)
}

/// Restores the settings saved for `fd` by [`set_raw_mode`], regardless of
/// outstanding leases.
pub fn restore_raw_mode(fd: i32) -> bool {
    if fd < 0 {
        return false;
    }
    vaeljs_std::os::tty::restore_raw_mode(fd)
}

/// Restores terminal settings for every descriptor in raw mode.
///
/// Called on process exit so raw mode can never leak past the process.
pub fn restore_all_raw_modes() {
    vaeljs_std::os::tty::restore_all_raw_modes();
}

/// Returns `true` when `fd` is readable right now (zero-timeout poll).
/// On Windows consoles, readable events beyond the 65,536-record peek
/// prefix are invisible, so this can return `false` repeatedly while the
/// queue prefix is unchanged.
#[must_use]
pub fn poll_readable(fd: i32, timeout_ms: i32) -> bool {
    if fd < 0 {
        return false;
    }
    vaeljs_std::os::tty::poll_readable(fd, timeout_ms)
}

/// Polls `fd` once (zero timeout) and returns one chunk of available
/// bytes, `Some(empty)` at end of file, or `None` when no data is ready.
#[must_use]
pub fn read_fd_polled(fd: i32, max_bytes: usize) -> Option<Vec<u8>> {
    if fd < 0 {
        return None;
    }
    vaeljs_std::os::tty::read_fd_polled(fd, max_bytes)
}

/// Writes all `bytes` to `fd`.
///
/// # Errors
///
/// Returns the OS error when the write fails.
pub fn write_fd(fd: i32, bytes: &[u8]) -> Result<usize, crate::error::NodeCoreError> {
    vaeljs_std::os::tty::write_fd(fd, bytes)
        .map_err(|err| crate::error::map_io_error("write to terminal", err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_range_fds_are_never_tty() {
        assert!(!isatty(-1));
        assert!(!isatty(-100));
        assert!(!isatty(i64::from(i32::MAX) + 1));
        assert!(!isatty(1i64 << 53));
        assert_eq!(window_size(-1), None);
        assert_eq!(window_size(1i64 << 40), None);
        assert!(!set_raw_mode(-1, true));
        assert_eq!(read_fd_polled(-1, 16), None);
    }

    #[test]
    fn invalid_fds_have_no_window_size_or_raw_mode() {
        assert_eq!(window_size(8192), None);
        assert!(!set_raw_mode(8192, true));
        assert!(!restore_raw_mode(8192));
        restore_all_raw_modes();
    }
}
