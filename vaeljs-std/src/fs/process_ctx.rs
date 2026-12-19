//! Process-wide creation/mask gate. Foreign native libraries must coordinate
//! their own mask mutations; this mutex cannot serialize external code.
#![forbid(unsafe_code)]

use super::FsError;
use std::sync::{Mutex, MutexGuard};

static CREATION_GATE: Mutex<()> = Mutex::new(());

/// Innermost lock: never acquire runtime/resource mutexes while holding it.
/// Hold only over creation syscalls, not writes, copies or blocking lock waits.
pub fn creation_gate() -> MutexGuard<'static, ()> {
    CREATION_GATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Host-provided runtime provenance; worker-pool threads retain this value.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessFsContext {
    worker: bool,
}

impl ProcessFsContext {
    /// Construct using trusted runtime configuration, not script globals.
    pub const fn new(is_worker: bool) -> Self {
        Self { worker: is_worker }
    }

    /// Query or change the process mask. Workers may query, never mutate.
    /// Windows is unsupported. W6 connects other first-party creation paths.
    pub fn umask(self, mask: Option<u32>) -> Result<u32, FsError> {
        if mask.is_some_and(|m| m > 0o777) || (self.worker && mask.is_some()) {
            return Err(FsError::InvalidArgument {
                reason: "invalid mask or worker mutation",
            });
        }
        #[cfg(unix)]
        {
            use rustix::fs::Mode;
            let _gate = creation_gate();
            if let Some(mask) = mask {
                // RawMode is u16 on macOS and u32 on Linux.
                #[allow(clippy::unnecessary_cast)]
                let prev =
                    rustix::process::umask(Mode::from_bits_retain(mask as rustix::fs::RawMode))
                        .bits() as u32;
                // Keep the `unix::user` cache (used by
                // `node:process.umask()`) in sync with this mutation.
                #[cfg(all(unix, feature = "unix"))]
                crate::unix::user::note_umask_cache(mask);
                return Ok(prev);
            }
            let old = rustix::process::umask(Mode::from_bits_retain(0o777));
            rustix::process::umask(old);
            #[allow(clippy::unnecessary_cast)]
            let current = old.bits() as u32;
            #[cfg(all(unix, feature = "unix"))]
            crate::unix::user::note_umask_cache(current);
            Ok(current)
        }
        #[cfg(not(unix))]
        Err(FsError::unsupported("process mask"))
    }
}

/// Strict UTF-8 real process working directory.
pub fn cwd() -> Result<String, FsError> {
    super::parity::path_string(&std::env::current_dir().map_err(super::error::map_io_error)?)
}
/// Real process user ID; absent on Windows.
pub fn uid() -> Option<u32> {
    #[cfg(unix)]
    {
        Some(rustix::process::getuid().as_raw())
    }
    #[cfg(not(unix))]
    {
        None
    }
}
/// Real process group ID; absent on Windows.
pub fn gid() -> Option<u32> {
    #[cfg(unix)]
    {
        Some(rustix::process::getgid().as_raw())
    }
    #[cfg(not(unix))]
    {
        None
    }
}
/// Explicit context is required so scheduling cannot grant worker authority.
pub fn umask(context: ProcessFsContext, mask: Option<u32>) -> Result<u32, FsError> {
    context.umask(mask)
}
