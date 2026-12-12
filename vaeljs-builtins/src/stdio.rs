//! Shared `vael:stdio` metadata, facade, and bounded host reader.

use std::fmt;
use std::io::{ErrorKind, Read};
use std::sync::{Arc, Mutex};

/// Import and registry specifier.
pub const SPECIFIER: &str = "vael:stdio";
/// Exact named exports. There is no default export.
pub const EXPORTS: &[&str] = &[
    "MAX_BYTES",
    "Readable",
    "Writable",
    "stdin",
    "stdout",
    "stderr",
];
/// Maximum snapshot, write chunk, or stdin read size in bytes.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
/// Factory expression accepting private host functions and the byte limit.
pub const FACTORY_SOURCE: &str = concat!("(\n", include_str!("stdio.js"), "\n)");

/// An explicit runtime input capability. Cloning shares the reader, not a JS
/// wrapper's closed state.
#[derive(Clone)]
pub struct Stdin(Arc<Mutex<dyn Read + Send>>);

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
        Self(reader)
    }

    /// Performs one bounded read, retrying only interrupted calls. No engine
    /// code runs under the lock; only the initialized prefix is returned.
    pub fn read(&self, length: usize) -> Result<Vec<u8>, ReadError> {
        if length == 0 {
            return Err(ReadError::Empty);
        }
        if length > MAX_BYTES {
            return Err(ReadError::Limit);
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length)
            .map_err(|_| ReadError::Limit)?;
        bytes.resize(length, 0);
        let mut reader = self.0.lock().map_err(|_| ReadError::Read)?;
        loop {
            match reader.read(&mut bytes) {
                Ok(count) if count <= length => {
                    bytes.truncate(count);
                    return Ok(bytes);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                _ => return Err(ReadError::Read),
            }
        }
    }
}
