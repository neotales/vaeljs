//! Shared `vael:stdio` metadata, facade, and bounded host reader.

use std::fmt;
use std::io::{ErrorKind, IsTerminal as _, Read};
use std::sync::{Arc, Mutex};

/// Import and registry specifier.
pub const SPECIFIER: &str = "vael:stdio";
/// Exact named exports. There is no default export.
pub const EXPORTS: &[&str] = &[
    "MAX_BYTES",
    "Readable",
    "Writable",
    "StdioError",
    "stdin",
    "stdout",
    "stderr",
];
/// Maximum snapshot, write chunk, or stdin read size in bytes.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
/// Factory expression accepting private host functions and the byte limit.
pub const FACTORY_SOURCE: &str = concat!("(\n", include_str!("stdio.js"), "\n)");

/// An explicit runtime input capability. Cloning shares the reader and the
/// reusable read scratch buffer, not a JS wrapper's closed state.
#[derive(Clone)]
pub struct Stdin {
    reader: Arc<Mutex<dyn Read + Send>>,
    scratch: Arc<Mutex<Vec<u8>>>,
    terminal: bool,
    /// `true` only for the real process stdin ([`Stdin::from_stdin`]).
    /// Custom embedder readers are captures: host tty operations on the
    /// standard descriptors must not bypass them, and their reads are not
    /// gated on host fd 0 readiness (they may be in-memory cursors).
    host_stdin: bool,
}

impl fmt::Debug for Stdin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Stdin(..)")
    }
}

/// Input failures safe to surface without echoing a host reader's error text.
#[derive(Debug)]
pub enum ReadError {
    /// Scratch allocation failed, or the requested size exceeded the cap.
    Limit,
    /// The requested size was zero.
    Empty,
    /// The reader failed, its lock was poisoned, or it returned an invalid count.
    Read,
}

impl Stdin {
    /// Wraps a host reader without reading it.
    pub fn new<R: Read + Send + 'static>(reader: Arc<Mutex<R>>) -> Self {
        Self {
            reader,
            scratch: Arc::new(Mutex::new(Vec::new())),
            terminal: false,
            host_stdin: false,
        }
    }

    /// Wraps the real process stdin, recording whether it is a terminal.
    /// Used by the CLI binaries so `isatty(0)` / `process.stdin.isTTY`
    /// stay truthful when the embedder stdin sink is the host stdin.
    #[must_use]
    pub fn from_stdin() -> Self {
        Self {
            terminal: std::io::stdin().is_terminal(),
            host_stdin: true,
            ..Self::new(Arc::new(Mutex::new(std::io::stdin())))
        }
    }

    /// Whether this source is the real process stdin (as opposed to a
    /// custom embedder-supplied reader/capture).
    #[must_use]
    pub const fn is_host_stdin(&self) -> bool {
        self.host_stdin
    }

    /// Whether this stdin source is an interactive terminal.
    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        self.terminal
    }

    /// Performs one bounded read, retrying only interrupted calls. No engine
    /// code runs under the lock; only the initialized prefix is returned.
    ///
    /// The scratch buffer is reused across calls, so repeated 1-byte records or
    /// EOF probes into a large target do not re-zero-fill the full target on
    /// every call.
    pub fn read(&self, length: usize) -> Result<Vec<u8>, ReadError> {
        if length == 0 {
            return Err(ReadError::Empty);
        }
        if length > MAX_BYTES {
            return Err(ReadError::Limit);
        }
        let mut scratch = self.scratch.lock().map_err(|_| ReadError::Read)?;
        if scratch.len() < length {
            let extra = length - scratch.len();
            scratch
                .try_reserve_exact(extra)
                .map_err(|_| ReadError::Limit)?;
            scratch.resize(length, 0);
        }
        let mut reader = self.reader.lock().map_err(|_| ReadError::Read)?;
        loop {
            match reader.read(&mut scratch[..length]) {
                Ok(count) if count <= length => return Ok(scratch[..count].to_vec()),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                _ => return Err(ReadError::Read),
            }
        }
    }
}
