//! Full POSIX signal table and process/process-group signaling
//! (`vael:unix/signals`).

use super::UnixError;

/// Standard POSIX signal identifiers supported across Linux, macOS, and FreeBSD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Signal {
    /// Hangup detected on controlling terminal or death of controlling process (`SIGHUP`).
    SigHup,
    /// Interrupt from keyboard (`SIGINT`).
    SigInt,
    /// Quit from keyboard (`SIGQUIT`).
    SigQuit,
    /// Illegal instruction (`SIGILL`).
    SigIll,
    /// Trace/breakpoint trap (`SIGTRAP`).
    SigTrap,
    /// Abort signal (`SIGABRT`).
    SigAbrt,
    /// Bus error / bad memory access (`SIGBUS`).
    SigBus,
    /// Floating-point exception (`SIGFPE`).
    SigFpe,
    /// Uncatchable kill signal (`SIGKILL`).
    SigKill,
    /// User-defined signal 1 (`SIGUSR1`).
    SigUsr1,
    /// Invalid memory reference (`SIGSEGV`).
    SigSegv,
    /// User-defined signal 2 (`SIGUSR2`).
    SigUsr2,
    /// Broken pipe (`SIGPIPE`).
    SigPipe,
    /// Timer signal from `alarm(2)` (`SIGALRM`).
    SigAlrm,
    /// Termination signal (`SIGTERM`).
    SigTerm,
    /// Child stopped or terminated (`SIGCHLD`).
    SigChld,
    /// Continue if stopped (`SIGCONT`).
    SigCont,
    /// Uncatchable stop process (`SIGSTOP`).
    SigStop,
    /// Stop typed at terminal (`SIGTSTP`).
    SigTstp,
    /// Terminal input for background process (`SIGTTIN`).
    SigTtin,
    /// Terminal output for background process (`SIGTTOU`).
    SigTtou,
    /// Urgent condition on socket (`SIGURG`).
    SigUrg,
    /// CPU time limit exceeded (`SIGXCPU`).
    SigXcpu,
    /// File size limit exceeded (`SIGXFSZ`).
    SigXfsz,
    /// Virtual alarm clock (`SIGVTALRM`).
    SigVtalrm,
    /// Profiling timer expired (`SIGPROF`).
    SigProf,
    /// Window resize signal (`SIGWINCH`).
    SigWinch,
}

const ALL_SIGNALS: [Signal; 27] = [
    Signal::SigHup,
    Signal::SigInt,
    Signal::SigQuit,
    Signal::SigIll,
    Signal::SigTrap,
    Signal::SigAbrt,
    Signal::SigBus,
    Signal::SigFpe,
    Signal::SigKill,
    Signal::SigUsr1,
    Signal::SigSegv,
    Signal::SigUsr2,
    Signal::SigPipe,
    Signal::SigAlrm,
    Signal::SigTerm,
    Signal::SigChld,
    Signal::SigCont,
    Signal::SigStop,
    Signal::SigTstp,
    Signal::SigTtin,
    Signal::SigTtou,
    Signal::SigUrg,
    Signal::SigXcpu,
    Signal::SigXfsz,
    Signal::SigVtalrm,
    Signal::SigProf,
    Signal::SigWinch,
];

impl Signal {
    /// Returns the complete static slice of POSIX signals in this table.
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &ALL_SIGNALS
    }

    /// Returns the canonical uppercase signal name (e.g. `"SIGTERM"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SigHup => "SIGHUP",
            Self::SigInt => "SIGINT",
            Self::SigQuit => "SIGQUIT",
            Self::SigIll => "SIGILL",
            Self::SigTrap => "SIGTRAP",
            Self::SigAbrt => "SIGABRT",
            Self::SigBus => "SIGBUS",
            Self::SigFpe => "SIGFPE",
            Self::SigKill => "SIGKILL",
            Self::SigUsr1 => "SIGUSR1",
            Self::SigSegv => "SIGSEGV",
            Self::SigUsr2 => "SIGUSR2",
            Self::SigPipe => "SIGPIPE",
            Self::SigAlrm => "SIGALRM",
            Self::SigTerm => "SIGTERM",
            Self::SigChld => "SIGCHLD",
            Self::SigCont => "SIGCONT",
            Self::SigStop => "SIGSTOP",
            Self::SigTstp => "SIGTSTP",
            Self::SigTtin => "SIGTTIN",
            Self::SigTtou => "SIGTTOU",
            Self::SigUrg => "SIGURG",
            Self::SigXcpu => "SIGXCPU",
            Self::SigXfsz => "SIGXFSZ",
            Self::SigVtalrm => "SIGVTALRM",
            Self::SigProf => "SIGPROF",
            Self::SigWinch => "SIGWINCH",
        }
    }

    /// Parses a signal name such as `"SIGTERM"` or `"TERM"` (case-insensitive).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        let upper = name.trim().to_ascii_uppercase();
        let normalized = upper.strip_prefix("SIG").unwrap_or(&upper);
        match normalized {
            "HUP" => Some(Self::SigHup),
            "INT" => Some(Self::SigInt),
            "QUIT" => Some(Self::SigQuit),
            "ILL" => Some(Self::SigIll),
            "TRAP" => Some(Self::SigTrap),
            "ABRT" => Some(Self::SigAbrt),
            "BUS" => Some(Self::SigBus),
            "FPE" => Some(Self::SigFpe),
            "KILL" => Some(Self::SigKill),
            "USR1" => Some(Self::SigUsr1),
            "SEGV" => Some(Self::SigSegv),
            "USR2" => Some(Self::SigUsr2),
            "PIPE" => Some(Self::SigPipe),
            "ALRM" => Some(Self::SigAlrm),
            "TERM" => Some(Self::SigTerm),
            "CHLD" => Some(Self::SigChld),
            "CONT" => Some(Self::SigCont),
            "STOP" => Some(Self::SigStop),
            "TSTP" => Some(Self::SigTstp),
            "TTIN" => Some(Self::SigTtin),
            "TTOU" => Some(Self::SigTtou),
            "URG" => Some(Self::SigUrg),
            "XCPU" => Some(Self::SigXcpu),
            "XFSZ" => Some(Self::SigXfsz),
            "VTALRM" => Some(Self::SigVtalrm),
            "PROF" => Some(Self::SigProf),
            "WINCH" => Some(Self::SigWinch),
            _ => None,
        }
    }

    /// Returns the platform numeric signal constant.
    ///
    /// # Errors
    ///
    /// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets.
    pub fn number(self) -> Result<i32, UnixError> {
        #[cfg(unix)]
        {
            Ok(unix_impl::to_raw(self))
        }
        #[cfg(not(unix))]
        {
            Err(UnixError::UnsupportedPlatform)
        }
    }

    /// Looks up a [`Signal`] from its platform numeric signal value.
    #[must_use]
    pub fn from_number(num: i32) -> Option<Self> {
        #[cfg(unix)]
        {
            unix_impl::from_raw(num)
        }
        #[cfg(not(unix))]
        {
            let _ = num;
            None
        }
    }
}

/// Options controlling [`kill_with_options`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KillOptions {
    /// Permit `pid_or_pgid == -1` (broadcast to all signalable processes).
    /// Defaults to `false` to prevent accidental system-wide signaling.
    pub allow_broadcast: bool,
}

/// Returns `true` when POSIX signal primitives are available on this host.
#[must_use]
pub const fn is_available() -> bool {
    cfg!(unix)
}

/// Sends `signal` to a process (`pid > 0`), caller's process group (`0`), or
/// a negative process group (`-pgid <= -2`) via `kill(2)`.
///
/// Rejects `i32::MIN` and `-1` (broadcast) by default; use
/// [`kill_with_options`] with `allow_broadcast: true` to explicitly allow `-1`.
///
/// # Errors
///
/// Returns [`UnixError::InvalidInput`] for `i32::MIN` or unpermitted `-1`,
/// [`UnixError::UnsupportedPlatform`] on non-Unix targets, or [`UnixError`]
/// on OS failure (`ESRCH` -> `NotFound`, `EPERM` -> `PermissionDenied`).
pub fn kill(pid_or_pgid: i32, signal: Signal) -> Result<(), UnixError> {
    kill_with_options(pid_or_pgid, signal, KillOptions::default())
}

/// Sends `signal` to `pid_or_pgid` with explicit [`KillOptions`].
///
/// # Errors
///
/// Returns [`UnixError::InvalidInput`] if `pid_or_pgid == i32::MIN` or
/// `pid_or_pgid == -1 && !options.allow_broadcast`, or [`UnixError`] on OS
/// failure.
pub fn kill_with_options(
    pid_or_pgid: i32,
    signal: Signal,
    options: KillOptions,
) -> Result<(), UnixError> {
    if pid_or_pgid == i32::MIN {
        return Err(UnixError::InvalidInput("pid_or_pgid must not be i32::MIN"));
    }
    if pid_or_pgid == -1 && !options.allow_broadcast {
        return Err(UnixError::InvalidInput(
            "broadcast kill(-1) requires allow_broadcast = true",
        ));
    }

    #[cfg(unix)]
    {
        unix_impl::kill(pid_or_pgid, signal)
    }
    #[cfg(not(unix))]
    {
        let _ = signal;
        Err(UnixError::UnsupportedPlatform)
    }
}

/// Sends `signal` to the calling process/thread via `raise(3)`.
///
/// # Errors
///
/// Returns [`UnixError::UnsupportedPlatform`] on non-Unix targets or
/// [`UnixError`] on OS failure.
pub fn raise(signal: Signal) -> Result<(), UnixError> {
    #[cfg(unix)]
    {
        unix_impl::raise(signal)
    }
    #[cfg(not(unix))]
    {
        let _ = signal;
        Err(UnixError::UnsupportedPlatform)
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod unix_impl {
    use std::io;

    use super::{ALL_SIGNALS, Signal};
    use crate::unix::{UnixError, map_io_error};

    pub(super) const fn to_raw(sig: Signal) -> libc::c_int {
        match sig {
            Signal::SigHup => libc::SIGHUP,
            Signal::SigInt => libc::SIGINT,
            Signal::SigQuit => libc::SIGQUIT,
            Signal::SigIll => libc::SIGILL,
            Signal::SigTrap => libc::SIGTRAP,
            Signal::SigAbrt => libc::SIGABRT,
            Signal::SigBus => libc::SIGBUS,
            Signal::SigFpe => libc::SIGFPE,
            Signal::SigKill => libc::SIGKILL,
            Signal::SigUsr1 => libc::SIGUSR1,
            Signal::SigSegv => libc::SIGSEGV,
            Signal::SigUsr2 => libc::SIGUSR2,
            Signal::SigPipe => libc::SIGPIPE,
            Signal::SigAlrm => libc::SIGALRM,
            Signal::SigTerm => libc::SIGTERM,
            Signal::SigChld => libc::SIGCHLD,
            Signal::SigCont => libc::SIGCONT,
            Signal::SigStop => libc::SIGSTOP,
            Signal::SigTstp => libc::SIGTSTP,
            Signal::SigTtin => libc::SIGTTIN,
            Signal::SigTtou => libc::SIGTTOU,
            Signal::SigUrg => libc::SIGURG,
            Signal::SigXcpu => libc::SIGXCPU,
            Signal::SigXfsz => libc::SIGXFSZ,
            Signal::SigVtalrm => libc::SIGVTALRM,
            Signal::SigProf => libc::SIGPROF,
            Signal::SigWinch => libc::SIGWINCH,
        }
    }

    pub(super) fn from_raw(num: libc::c_int) -> Option<Signal> {
        ALL_SIGNALS.iter().copied().find(|s| to_raw(*s) == num)
    }

    pub(super) fn kill(pid_or_pgid: i32, signal: Signal) -> Result<(), UnixError> {
        let sig = to_raw(signal);
        // SAFETY: `kill` validates the pid/pgid and signal inside the kernel.
        let rc = unsafe { libc::kill(pid_or_pgid as libc::pid_t, sig) };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) {
            return Err(UnixError::NotFound);
        }
        Err(map_io_error(err))
    }

    pub(super) fn raise(signal: Signal) -> Result<(), UnixError> {
        let sig = to_raw(signal);
        // SAFETY: `raise` delivers `sig` to the calling thread.
        let rc = unsafe { libc::raise(sig) };
        if rc == 0 {
            Ok(())
        } else {
            Err(map_io_error(io::Error::last_os_error()))
        }
    }
}
