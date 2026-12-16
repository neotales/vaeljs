//! Platform terminal adapters and RAII mode restoration for the REPL editor.

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::io;
use std::sync::atomic::AtomicBool;

#[cfg(unix)]
pub(crate) use unix::terminal_size;
#[cfg(unix)]
use unix::{InputReader as PlatformInputReader, ReadOutcome, TerminalGuard};
#[cfg(windows)]
pub(crate) use windows::terminal_size;
#[cfg(windows)]
use windows::{InputReader as PlatformInputReader, ReadOutcome, TerminalGuard};

/// Returns whether a platform raw terminal is available for this build.
pub(crate) const fn supported() -> bool {
    cfg!(any(unix, windows))
}

/// Local terminal state for the full TTY mode.
pub(crate) struct TerminalState {
    guard: Option<TerminalGuard>,
    ui_is_stderr: bool,
    style_used: bool,
}

impl TerminalState {
    /// Attempts to enter raw mode; falls back to cooked mode on failure.
    pub(crate) fn enter(ui_is_stderr: bool) -> io::Result<Self> {
        let guard = TerminalGuard::enter(ui_is_stderr)?;
        Ok(Self {
            guard: Some(guard),
            ui_is_stderr,
            style_used: false,
        })
    }

    /// Marks that styling was emitted so cleanup can reset SGR.
    pub(crate) fn mark_style_used(&mut self) {
        self.style_used = true;
    }

    /// Returns the current terminal dimensions (columns, rows).
    pub(crate) fn size(&self) -> (usize, usize) {
        terminal_size(self.ui_is_stderr)
    }

    /// Explicitly restores terminal state and returns the first error.
    pub(crate) fn finish(&mut self) -> io::Result<()> {
        if let Some(mut guard) = self.guard.take() {
            guard.set_style_used(self.style_used);
            guard.finish()?;
        }
        Ok(())
    }
}

impl Drop for TerminalState {
    fn drop(&mut self) {
        if let Some(mut guard) = self.guard.take() {
            guard.set_style_used(self.style_used);
            let _ = guard.finish();
        }
    }
}

/// Result of one platform read attempt in the raw input thread.
pub(crate) enum ReadEvent {
    Bytes(Vec<u8>),
    Timeout,
    Eof,
    Error,
}

/// Reader-owned platform input adapter retaining any partial input between
/// bounded read calls.
pub(crate) struct InputReader {
    platform: PlatformInputReader,
}

impl InputReader {
    pub(crate) fn new() -> Self {
        Self {
            platform: PlatformInputReader::new(),
        }
    }

    /// Reads once from the platform input descriptor with a bounded timeout.
    pub(crate) fn read_raw(&mut self, timeout_ms: u32, stop: &AtomicBool) -> ReadEvent {
        let mut buf = [0u8; 128];
        match self.platform.read_input_timeout(&mut buf, timeout_ms, stop) {
            Ok(ReadOutcome::Bytes(count)) => ReadEvent::Bytes(buf[..count].to_vec()),
            Ok(ReadOutcome::Timeout) => ReadEvent::Timeout,
            Ok(ReadOutcome::Eof) => ReadEvent::Eof,
            Err(_) => ReadEvent::Error,
        }
    }
}
