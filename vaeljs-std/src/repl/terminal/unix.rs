//! Unix termios raw-mode adapter and bounded descriptor reader.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

/// Outcome of one bounded non-blocking descriptor read.
#[derive(Debug)]
pub(crate) enum ReadOutcome {
    Bytes(usize),
    Timeout,
    Eof,
}

/// RAII Unix raw-mode terminal guard.
pub(crate) struct TerminalGuard {
    active: bool,
    input_fd: i32,
    output_fd: i32,
    original_input: libc::termios,
    original_output: libc::termios,
    bracketed_paste: bool,
    style_used: bool,
}

impl TerminalGuard {
    /// Snapshots input and chosen output modes and enables raw input plus
    /// bracketed paste.
    pub(crate) fn enter(ui_is_stderr: bool) -> io::Result<Self> {
        let input_fd = libc::STDIN_FILENO;
        let output_fd = if ui_is_stderr {
            libc::STDERR_FILENO
        } else {
            libc::STDOUT_FILENO
        };
        let mut original_input = zeroed_termios();
        tcgetattr_retry(input_fd, &mut original_input)?;
        let mut original_output = zeroed_termios();
        tcgetattr_retry(output_fd, &mut original_output)?;
        let mut raw = original_input;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ECHONL | libc::ISIG | libc::IEXTEN);
        raw.c_iflag &= !(libc::IXON
            | libc::ICRNL
            | libc::INLCR
            | libc::IGNCR
            | libc::ISTRIP
            | libc::BRKINT
            | libc::PARMRK);
        raw.c_cflag = (raw.c_cflag & !(libc::CSIZE | libc::PARENB)) | libc::CS8;
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        tcsetattr_retry(input_fd, &raw)?;
        let guard = Self {
            active: true,
            input_fd,
            output_fd,
            original_input,
            original_output,
            bracketed_paste: false,
            style_used: false,
        };
        if let Err(error) = write_ui(output_fd, b"\x1b[?2004h") {
            let mut guard = guard;
            let _ = guard.finish();
            return Err(error);
        }
        let mut guard = guard;
        guard.bracketed_paste = true;
        Ok(guard)
    }

    /// Marks whether styling was emitted so cleanup can reset SGR.
    pub(crate) fn set_style_used(&mut self, used: bool) {
        self.style_used = used;
    }

    /// Restores bracketed paste, cursor visibility, SGR if used, and both modes.
    pub(crate) fn finish(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let mut first_error = None;
        // Restore input first so a blocked output write cannot leave the
        // terminal in raw mode.
        if let Err(error) = tcsetattr_retry(self.input_fd, &self.original_input) {
            first_error.get_or_insert(error);
        }
        if self.bracketed_paste {
            self.bracketed_paste = false;
            if let Err(error) = write_ui(self.output_fd, b"\x1b[?2004l") {
                first_error.get_or_insert(error);
            }
        }
        if let Err(error) = write_ui(self.output_fd, b"\r\x1b[2K\x1b[?25h") {
            first_error.get_or_insert(error);
        }
        if self.style_used
            && let Err(error) = write_ui(self.output_fd, b"\x1b[0m")
        {
            first_error.get_or_insert(error);
        }
        if let Err(error) = tcsetattr_retry(self.output_fd, &self.original_output) {
            first_error.get_or_insert(error);
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = self.finish();
        }
    }
}

fn write_ui(fd: i32, bytes: &[u8]) -> io::Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        // SAFETY: `bytes` and the slice offset are in bounds; `write` is given
        // a valid borrowed standard descriptor owned by the process.
        #[allow(unsafe_code)]
        let written = unsafe {
            libc::write(
                fd,
                bytes[offset..].as_ptr().cast::<libc::c_void>(),
                bytes.len() - offset,
            )
        };
        if written < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if written == 0 {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "terminal write made no progress",
            ));
        }
        offset += written as usize;
    }
    Ok(())
}

fn zeroed_termios() -> libc::termios {
    // SAFETY: `termios` is a plain C struct whose all-zero representation is
    // valid storage for the kernel `tcgetattr` output parameter.
    #[allow(unsafe_code)]
    unsafe {
        std::mem::zeroed()
    }
}

fn tcgetattr_retry(fd: i32, termios: &mut libc::termios) -> io::Result<()> {
    loop {
        // SAFETY: `termios` is a valid writable pointer for the duration of the
        // call and `fd` is a borrowed standard descriptor.
        #[allow(unsafe_code)]
        let result = unsafe { libc::tcgetattr(fd, termios) };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn tcsetattr_retry(fd: i32, termios: &libc::termios) -> io::Result<()> {
    loop {
        // SAFETY: `termios` points to a fully initialized snapshot and `fd` is
        // a borrowed standard descriptor.
        #[allow(unsafe_code)]
        let result = unsafe { libc::tcsetattr(fd, libc::TCSANOW, termios) };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Queries the visible terminal width using the chosen UI descriptor.
pub(crate) fn terminal_size(ui_is_stderr: bool) -> (usize, usize) {
    let fd = if ui_is_stderr {
        libc::STDERR_FILENO
    } else {
        libc::STDOUT_FILENO
    };
    let mut winsize: libc::winsize = {
        // SAFETY: all-zero winsize is valid output storage for ioctl.
        #[allow(unsafe_code)]
        unsafe {
            std::mem::zeroed()
        }
    };
    // SAFETY: `fd` is a borrowed standard descriptor and `winsize` is a valid
    // writable output buffer.
    #[allow(unsafe_code)]
    let result = unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut winsize) };
    if result == 0 && winsize.ws_col > 0 {
        (winsize.ws_col as usize, winsize.ws_row.max(1) as usize)
    } else {
        (80, 24)
    }
}

/// Per-reader Unix input adapter (stateless; bytes are decoded incrementally
/// by the controller's key decoder).
pub(crate) struct InputReader;

impl InputReader {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn read_input_timeout(
        &mut self,
        buf: &mut [u8],
        timeout_ms: u32,
        stop: &AtomicBool,
    ) -> io::Result<ReadOutcome> {
        read_input_timeout(buf, timeout_ms, stop)
    }
}

/// Reads from standard input with a bounded `poll` timeout.
pub(crate) fn read_input_timeout(
    buf: &mut [u8],
    timeout_ms: u32,
    stop: &AtomicBool,
) -> io::Result<ReadOutcome> {
    if buf.is_empty() {
        return Ok(ReadOutcome::Timeout);
    }
    let mut poll_fd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    // Loop in short slices so the stop flag is observed even on some platforms
    // where poll may be restarted.
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_millis(u64::from(timeout_ms));
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(ReadOutcome::Eof);
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() && timeout_ms > 0 {
            return Ok(ReadOutcome::Timeout);
        }
        let slice_ms = if timeout_ms == 0 {
            0
        } else {
            remaining.as_millis().clamp(1, 50) as i32
        };
        // SAFETY: `poll_fd` is one valid pollfd entry and the timeout is a
        // plain millisecond value.
        #[allow(unsafe_code)]
        let ready = unsafe { libc::poll(&mut poll_fd, 1, slice_ms) };
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if ready == 0 {
            if timeout_ms == 0 || std::time::Instant::now() >= deadline {
                return Ok(ReadOutcome::Timeout);
            }
            continue;
        }
        if poll_fd.revents & (libc::POLLNVAL) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid terminal descriptor",
            ));
        }
        if poll_fd.revents & (libc::POLLIN | libc::POLLPRI) != 0 {
            // SAFETY: `buf` is valid writable storage of the supplied length
            // and stdin is a borrowed standard descriptor.
            #[allow(unsafe_code)]
            let count = unsafe {
                libc::read(
                    libc::STDIN_FILENO,
                    buf.as_mut_ptr().cast::<libc::c_void>(),
                    buf.len(),
                )
            };
            if count > 0 {
                return Ok(ReadOutcome::Bytes(count as usize));
            }
            if count == 0 {
                return Ok(ReadOutcome::Eof);
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        if poll_fd.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
            return Ok(ReadOutcome::Eof);
        }
    }
}
