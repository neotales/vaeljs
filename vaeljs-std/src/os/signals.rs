//! Cross-platform OS signal handling, async signal waiting, and signaling (`vael:os/signals`).
//!
//! * **Unix:** Async-signal-safe `sigaction` trampoline writing a 1-byte
//!   signal tag into a non-blocking, `FD_CLOEXEC` self-pipe (with an atomic
//!   overflow bitmask fallback), drained by a dedicated `poll(2)` dispatcher
//!   thread. Signal dispositions are refcounted per signal and restored when the
//!   last active subscriber or waiter drops.
//! * **Windows:** Refcounted `SetConsoleCtrlHandler` mapping `CTRL_C_EVENT` to
//!   `SIGINT`, `CTRL_BREAK_EVENT` to `SIGBREAK`, and `CTRL_CLOSE_EVENT` /
//!   `CTRL_SHUTDOWN_EVENT` to `SIGTERM`, plus `OpenProcess` +
//!   `GetExitCodeProcess` / `TerminateProcess` for `send(pid, signal)`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Maximum timeout accepted by [`wait_for`] (`86_400_000` ms = 24 hours).
pub const MAX_WAIT_TIMEOUT_MS: u64 = 86_400_000;

/// Maximum listeners registered for one signal name.
pub const MAX_SIGNAL_LISTENERS: usize = 1024;

/// Supported operating system signal identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Signal {
    /// Interactive attention (`SIGINT`).
    SigInt = 1,
    /// Termination request (`SIGTERM`).
    SigTerm = 2,
    /// Terminal hangup (`SIGHUP`).
    SigHup = 3,
    /// Interactive quit (`SIGQUIT`).
    SigQuit = 4,
    /// User-defined signal 1 (`SIGUSR1`).
    SigUsr1 = 5,
    /// User-defined signal 2 (`SIGUSR2`).
    SigUsr2 = 6,
    /// Uncatchable immediate termination (`SIGKILL`).
    SigKill = 7,
    /// Broken pipe (`SIGPIPE`).
    SigPipe = 8,
    /// Child process status change (`SIGCHLD`).
    SigChld = 9,
    /// Alarm clock timer (`SIGALRM`).
    SigAlrm = 10,
    /// Windows Ctrl+Break (`SIGBREAK`).
    SigBreak = 11,
    /// Uncatchable stop signal (`SIGSTOP`).
    SigStop = 12,
    /// Illegal instruction (`SIGILL`).
    SigIll = 13,
    /// Trace/breakpoint trap (`SIGTRAP`).
    SigTrap = 14,
    /// Abort (`SIGABRT`).
    SigAbrt = 15,
    /// Bus error (`SIGBUS`).
    SigBus = 16,
    /// Floating-point exception (`SIGFPE`).
    SigFpe = 17,
    /// Invalid memory reference (`SIGSEGV`).
    SigSegv = 18,
    /// Continue if stopped (`SIGCONT`).
    SigCont = 19,
    /// Terminal stop (`SIGTSTP`).
    SigTstp = 20,
    /// Background read from tty (`SIGTTIN`).
    SigTtin = 21,
    /// Background write to tty (`SIGTTOU`).
    SigTtou = 22,
    /// Urgent socket condition (`SIGURG`).
    SigUrg = 23,
    /// CPU time limit (`SIGXCPU`).
    SigXcpu = 24,
    /// File size limit (`SIGXFSZ`).
    SigXfsz = 25,
    /// Virtual alarm (`SIGVTALRM`).
    SigVtalrm = 26,
    /// Profiling timer (`SIGPROF`).
    SigProf = 27,
    /// Window size change (`SIGWINCH`).
    SigWinch = 28,
}

impl Signal {
    /// Total number of distinct [`Signal`] variants.
    const COUNT: usize = 28;

    /// Parses a canonical uppercase signal name such as `"SIGINT"`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "SIGINT" => Some(Self::SigInt),
            "SIGTERM" => Some(Self::SigTerm),
            "SIGHUP" => Some(Self::SigHup),
            "SIGQUIT" => Some(Self::SigQuit),
            "SIGUSR1" => Some(Self::SigUsr1),
            "SIGUSR2" => Some(Self::SigUsr2),
            "SIGKILL" => Some(Self::SigKill),
            "SIGSTOP" => Some(Self::SigStop),
            "SIGPIPE" => Some(Self::SigPipe),
            "SIGCHLD" => Some(Self::SigChld),
            "SIGALRM" => Some(Self::SigAlrm),
            "SIGBREAK" => Some(Self::SigBreak),
            "SIGILL" => Some(Self::SigIll),
            "SIGTRAP" => Some(Self::SigTrap),
            "SIGABRT" => Some(Self::SigAbrt),
            "SIGBUS" => Some(Self::SigBus),
            "SIGFPE" => Some(Self::SigFpe),
            "SIGSEGV" => Some(Self::SigSegv),
            "SIGCONT" => Some(Self::SigCont),
            "SIGTSTP" => Some(Self::SigTstp),
            "SIGTTIN" => Some(Self::SigTtin),
            "SIGTTOU" => Some(Self::SigTtou),
            "SIGURG" => Some(Self::SigUrg),
            "SIGXCPU" => Some(Self::SigXcpu),
            "SIGXFSZ" => Some(Self::SigXfsz),
            "SIGVTALRM" => Some(Self::SigVtalrm),
            "SIGPROF" => Some(Self::SigProf),
            "SIGWINCH" => Some(Self::SigWinch),
            _ => None,
        }
    }

    /// Returns the canonical signal name (e.g. `"SIGINT"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SigInt => "SIGINT",
            Self::SigTerm => "SIGTERM",
            Self::SigHup => "SIGHUP",
            Self::SigQuit => "SIGQUIT",
            Self::SigUsr1 => "SIGUSR1",
            Self::SigUsr2 => "SIGUSR2",
            Self::SigKill => "SIGKILL",
            Self::SigStop => "SIGSTOP",
            Self::SigPipe => "SIGPIPE",
            Self::SigChld => "SIGCHLD",
            Self::SigAlrm => "SIGALRM",
            Self::SigBreak => "SIGBREAK",
            Self::SigIll => "SIGILL",
            Self::SigTrap => "SIGTRAP",
            Self::SigAbrt => "SIGABRT",
            Self::SigBus => "SIGBUS",
            Self::SigFpe => "SIGFPE",
            Self::SigSegv => "SIGSEGV",
            Self::SigCont => "SIGCONT",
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

    #[cfg(unix)]
    #[must_use]
    const fn index(self) -> usize {
        (self as u8 as usize) - 1
    }

    #[cfg(unix)]
    #[must_use]
    const fn tag(self) -> u8 {
        self as u8
    }

    #[cfg(unix)]
    #[must_use]
    const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::SigInt),
            2 => Some(Self::SigTerm),
            3 => Some(Self::SigHup),
            4 => Some(Self::SigQuit),
            5 => Some(Self::SigUsr1),
            6 => Some(Self::SigUsr2),
            7 => Some(Self::SigKill),
            8 => Some(Self::SigPipe),
            9 => Some(Self::SigChld),
            10 => Some(Self::SigAlrm),
            11 => Some(Self::SigBreak),
            12 => Some(Self::SigStop),
            13 => Some(Self::SigIll),
            14 => Some(Self::SigTrap),
            15 => Some(Self::SigAbrt),
            16 => Some(Self::SigBus),
            17 => Some(Self::SigFpe),
            18 => Some(Self::SigSegv),
            19 => Some(Self::SigCont),
            20 => Some(Self::SigTstp),
            21 => Some(Self::SigTtin),
            22 => Some(Self::SigTtou),
            23 => Some(Self::SigUrg),
            24 => Some(Self::SigXcpu),
            25 => Some(Self::SigXfsz),
            26 => Some(Self::SigVtalrm),
            27 => Some(Self::SigProf),
            28 => Some(Self::SigWinch),
            _ => None,
        }
    }

    /// Returns the platform numeric signal value if supported on this OS.
    #[must_use]
    pub const fn number(self) -> Option<i32> {
        #[cfg(unix)]
        {
            match self {
                Self::SigInt => Some(libc::SIGINT),
                Self::SigTerm => Some(libc::SIGTERM),
                Self::SigHup => Some(libc::SIGHUP),
                Self::SigQuit => Some(libc::SIGQUIT),
                Self::SigUsr1 => Some(libc::SIGUSR1),
                Self::SigUsr2 => Some(libc::SIGUSR2),
                Self::SigKill => Some(libc::SIGKILL),
                Self::SigStop => Some(libc::SIGSTOP),
                Self::SigPipe => Some(libc::SIGPIPE),
                Self::SigChld => Some(libc::SIGCHLD),
                Self::SigAlrm => Some(libc::SIGALRM),
                Self::SigBreak => None,
                Self::SigIll => Some(libc::SIGILL),
                Self::SigTrap => Some(libc::SIGTRAP),
                Self::SigAbrt => Some(libc::SIGABRT),
                Self::SigBus => Some(libc::SIGBUS),
                Self::SigFpe => Some(libc::SIGFPE),
                Self::SigSegv => Some(libc::SIGSEGV),
                Self::SigCont => Some(libc::SIGCONT),
                Self::SigTstp => Some(libc::SIGTSTP),
                Self::SigTtin => Some(libc::SIGTTIN),
                Self::SigTtou => Some(libc::SIGTTOU),
                Self::SigUrg => Some(libc::SIGURG),
                Self::SigXcpu => Some(libc::SIGXCPU),
                Self::SigXfsz => Some(libc::SIGXFSZ),
                Self::SigVtalrm => Some(libc::SIGVTALRM),
                Self::SigProf => Some(libc::SIGPROF),
                Self::SigWinch => Some(libc::SIGWINCH),
            }
        }
        #[cfg(target_os = "windows")]
        {
            match self {
                Self::SigInt => Some(2),
                Self::SigKill => Some(9),
                Self::SigTerm => Some(15),
                Self::SigBreak => Some(21),
                _ => None,
            }
        }
        #[cfg(not(any(unix, target_os = "windows")))]
        {
            let _ = self;
            None
        }
    }

    /// Returns `true` if this signal can be caught by `on`/`once`/`waitFor` on
    /// the current platform.
    #[must_use]
    pub const fn is_catchable(self) -> bool {
        #[cfg(unix)]
        {
            !matches!(
                self,
                Self::SigKill
                    | Self::SigStop
                    | Self::SigBreak
                    | Self::SigSegv
                    | Self::SigBus
                    | Self::SigFpe
                    | Self::SigIll
                    | Self::SigAbrt
                    | Self::SigTrap
            )
        }
        #[cfg(target_os = "windows")]
        {
            matches!(self, Self::SigInt | Self::SigBreak | Self::SigTerm)
        }
        #[cfg(not(any(unix, target_os = "windows")))]
        {
            let _ = self;
            false
        }
    }
}

/// All signal variants in canonical order.
const ALL_SIGNALS: [Signal; Signal::COUNT] = [
    Signal::SigInt,
    Signal::SigTerm,
    Signal::SigHup,
    Signal::SigQuit,
    Signal::SigUsr1,
    Signal::SigUsr2,
    Signal::SigKill,
    Signal::SigStop,
    Signal::SigPipe,
    Signal::SigChld,
    Signal::SigAlrm,
    Signal::SigBreak,
    Signal::SigIll,
    Signal::SigTrap,
    Signal::SigAbrt,
    Signal::SigBus,
    Signal::SigFpe,
    Signal::SigSegv,
    Signal::SigCont,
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

/// Returns all `(name, number)` pairs supported on the current host platform.
#[must_use]
pub fn supported_signals() -> Vec<(&'static str, i32)> {
    let mut out = Vec::new();
    for sig in ALL_SIGNALS {
        if let Some(num) = sig.number() {
            out.push((sig.as_str(), num));
        }
    }
    out
}

/// Signal target passed to [`send`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalSendTarget {
    /// Named signal (e.g. `Signal::SigTerm`).
    Signal(Signal),
    /// Numeric signal (`0` for liveness probe, or a platform signal number).
    Number(i32),
}

/// Error returned by signal subscription, waiting, or signaling operations.
#[derive(Debug, thiserror::Error)]
pub enum SignalError {
    /// Argument had the wrong type or format.
    #[error("{0}")]
    InvalidInput(&'static str),
    /// PID or signal number or timeout was out of range.
    #[error("{0}")]
    OutOfRange(&'static str),
    /// Signal name or number is not supported on this platform.
    #[error("unsupported signal: {0}")]
    UnsupportedSignal(String),
    /// Signal cannot be caught (such as `SIGKILL`).
    #[error("signal {0} cannot be caught")]
    UncatchableSignal(&'static str),
    /// Waiting for a signal timed out.
    #[error("timed out waiting for signal {0}")]
    Timeout(&'static str),
    /// Underlying operating system error.
    #[error("signal operation failed: {0}")]
    System(#[from] std::io::Error),
    /// Platform does not support OS signal operations.
    #[error("OS signals are not supported on this platform")]
    Unsupported,
    /// Per-signal listener table is full.
    #[error("signal listener cap exceeded")]
    ListenerCap,
}

/// Callback invoked when a subscribed signal arrives.
pub type SignalCallback = Arc<dyn Fn(Signal) + Send + Sync>;

/// Completion callback invoked when [`wait_for`] settles with a signal or timeout.
pub type WaitCallback = Box<dyn FnOnce(Result<Signal, SignalError>) + Send>;

/// RAII handle for an active signal subscription registered with [`subscribe`].
///
/// Disposes automatically on drop.
pub struct Subscription {
    id: u64,
    signal: Signal,
    active: Arc<AtomicBool>,
    disposed: bool,
}

impl Subscription {
    /// Returns the signal this subscription listens for.
    #[must_use]
    pub const fn signal(&self) -> Signal {
        self.signal
    }

    /// Returns `true` if this subscription has already been disposed.
    #[must_use]
    pub fn is_disposed(&self) -> bool {
        self.disposed || !self.active.load(Ordering::Acquire)
    }

    /// Idempotently unregisters the subscription and decrements the platform
    /// signal handler reference count.
    pub fn dispose(&mut self) {
        if self.disposed {
            return;
        }
        self.disposed = true;
        self.active.store(false, Ordering::Release);
        platform::remove_listener(self.id);
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.dispose();
    }
}

/// RAII handle for an active [`wait_for`] request.
///
/// Cancels the pending wait automatically on drop if not yet settled.
pub struct WaitHandle {
    id: u64,
    cancelled: Arc<AtomicBool>,
    finished: bool,
}

impl WaitHandle {
    /// Idempotently cancels the pending wait without invoking its completion
    /// callback.
    pub fn cancel(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.cancelled.store(true, Ordering::Release);
        platform::remove_waiter(self.id);
    }
}

impl Drop for WaitHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Subscribes `callback` to receive notifications whenever `signal` is
/// delivered to the process.
///
/// # Errors
///
/// Returns [`SignalError`] if `signal` is unsupported or uncatchable on this
/// platform, or if installing the OS signal handler fails.
pub fn subscribe(signal: Signal, callback: SignalCallback) -> Result<Subscription, SignalError> {
    if signal.number().is_none() {
        return Err(SignalError::UnsupportedSignal(signal.as_str().to_owned()));
    }
    if !signal.is_catchable() {
        return Err(SignalError::UncatchableSignal(signal.as_str()));
    }
    platform::add_listener(signal, callback)
}

/// Waits asynchronously for a single occurrence of `signal`, optionally bounded
/// by `timeout`.
///
/// Invokes `on_done` on the signal dispatcher thread with either `Ok(signal)` or
/// `Err(SignalError::Timeout(signal.as_str()))`.
///
/// # Errors
///
/// Returns [`SignalError`] if `signal` is unsupported/uncatchable, `timeout` is
/// zero or exceeds [`MAX_WAIT_TIMEOUT_MS`], or installing the OS signal handler
/// fails.
pub fn wait_for(
    signal: Signal,
    timeout: Option<Duration>,
    on_done: WaitCallback,
) -> Result<WaitHandle, SignalError> {
    if signal.number().is_none() {
        return Err(SignalError::UnsupportedSignal(signal.as_str().to_owned()));
    }
    if !signal.is_catchable() {
        return Err(SignalError::UncatchableSignal(signal.as_str()));
    }
    if let Some(dur) = timeout {
        let ms = dur.as_millis();
        if ms == 0 || ms > u128::from(MAX_WAIT_TIMEOUT_MS) {
            return Err(SignalError::OutOfRange(
                "timeout must be a safe integer between 1 and 86400000 milliseconds",
            ));
        }
    }
    platform::add_waiter(signal, timeout, on_done)
}

/// Sends `target` signal to process `pid` (single-process only; `pid >= 1`).
///
/// On Unix, wraps `libc::kill(pid, sig)`. On Windows, supports `0` (liveness
/// probe via `OpenProcess` + `GetExitCodeProcess`) and `SIGTERM`/`SIGKILL` via
/// `OpenProcess` + `TerminateProcess`.
///
/// This is not restricted to the caller or its children. A script can signal
/// any process of the same UID. Prefer a narrower API when one exists.
///
/// # Errors
///
/// Returns [`SignalError`] if `pid` is invalid, `target` is unsupported on this
/// platform, or the OS signaling call fails.
pub fn send(pid: u32, target: SignalSendTarget) -> Result<(), SignalError> {
    if pid == 0 {
        return Err(SignalError::OutOfRange("pid must be a positive integer"));
    }
    platform::send(pid, target)
}

/// Raises `signal` in the current process.
///
/// # Errors
///
/// Returns [`SignalError`] when the signal is unsupported on this platform or
/// the OS call fails. `SIGKILL` and `SIGSTOP` terminate or stop the caller.
pub fn raise(signal: Signal) -> Result<(), SignalError> {
    send(std::process::id(), SignalSendTarget::Signal(signal))
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod platform {
    use std::mem::MaybeUninit;
    use std::os::raw::c_int;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::{
        Signal, SignalCallback, SignalError, SignalSendTarget, Subscription, WaitCallback,
        WaitHandle,
    };

    /// Self-pipe write descriptor accessed exclusively from `signal_trampoline`
    /// and internal dispatcher wakeups.
    static SIG_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

    /// Lock-free fallback bitmask set if `write(2)` in `signal_trampoline`
    /// fails (e.g. `EAGAIN` on a full pipe).
    static OVERFLOW_MASK: AtomicU32 = AtomicU32::new(0);

    struct ListenerEntry {
        id: u64,
        signal: Signal,
        active: Arc<AtomicBool>,
        callback: SignalCallback,
    }

    struct WaiterEntry {
        id: u64,
        signal: Signal,
        cancelled: Arc<AtomicBool>,
        deadline: Option<Instant>,
        on_done: Option<WaitCallback>,
    }

    struct DispatcherState {
        next_id: u64,
        ref_counts: [usize; Signal::COUNT],
        prev_actions: [Option<libc::sigaction>; Signal::COUNT],
        listeners: Vec<ListenerEntry>,
        waiters: Vec<WaiterEntry>,
    }

    impl DispatcherState {
        fn new() -> Self {
            Self {
                next_id: 1,
                ref_counts: [0; Signal::COUNT],
                prev_actions: [None; Signal::COUNT],
                listeners: Vec::new(),
                waiters: Vec::new(),
            }
        }

        fn acquire_signal(&mut self, signal: Signal) -> Result<(), SignalError> {
            let idx = signal.index();
            if self.ref_counts[idx] == 0 {
                let raw_sig = signal
                    .number()
                    .ok_or_else(|| SignalError::UnsupportedSignal(signal.as_str().to_owned()))?;
                // SAFETY: `signal_trampoline` is 100% async-signal-safe (atomic
                // load/store + `libc::write` of 1 byte on a non-blocking pipe).
                let prev = unsafe { install_sigaction(raw_sig)? };
                self.prev_actions[idx] = Some(prev);
            }
            self.ref_counts[idx] += 1;
            Ok(())
        }

        fn release_signal(&mut self, signal: Signal) {
            let idx = signal.index();
            if self.ref_counts[idx] == 0 {
                return;
            }
            self.ref_counts[idx] -= 1;
            if self.ref_counts[idx] == 0
                && let Some(prev) = self.prev_actions[idx].take()
                && let Some(raw_sig) = signal.number()
            {
                // SAFETY: restoring the previously saved `sigaction` struct.
                unsafe {
                    let _ = libc::sigaction(raw_sig, &prev, ptr::null_mut());
                }
            }
        }
    }

    struct Dispatcher {
        read_fd: c_int,
        write_fd: c_int,
        state: Mutex<DispatcherState>,
    }

    /// Successful dispatcher only. Transient init failures are not cached.
    static DISPATCHER: Mutex<Option<Arc<Dispatcher>>> = Mutex::new(None);

    const fn sig_to_tag(sig: c_int) -> u8 {
        match sig {
            libc::SIGINT => Signal::SigInt.tag(),
            libc::SIGTERM => Signal::SigTerm.tag(),
            libc::SIGHUP => Signal::SigHup.tag(),
            libc::SIGQUIT => Signal::SigQuit.tag(),
            libc::SIGUSR1 => Signal::SigUsr1.tag(),
            libc::SIGUSR2 => Signal::SigUsr2.tag(),
            libc::SIGKILL => Signal::SigKill.tag(),
            libc::SIGSTOP => Signal::SigStop.tag(),
            libc::SIGPIPE => Signal::SigPipe.tag(),
            libc::SIGCHLD => Signal::SigChld.tag(),
            libc::SIGALRM => Signal::SigAlrm.tag(),
            libc::SIGILL => Signal::SigIll.tag(),
            libc::SIGTRAP => Signal::SigTrap.tag(),
            libc::SIGABRT => Signal::SigAbrt.tag(),
            libc::SIGBUS => Signal::SigBus.tag(),
            libc::SIGFPE => Signal::SigFpe.tag(),
            libc::SIGSEGV => Signal::SigSegv.tag(),
            libc::SIGCONT => Signal::SigCont.tag(),
            libc::SIGTSTP => Signal::SigTstp.tag(),
            libc::SIGTTIN => Signal::SigTtin.tag(),
            libc::SIGTTOU => Signal::SigTtou.tag(),
            libc::SIGURG => Signal::SigUrg.tag(),
            libc::SIGXCPU => Signal::SigXcpu.tag(),
            libc::SIGXFSZ => Signal::SigXfsz.tag(),
            libc::SIGVTALRM => Signal::SigVtalrm.tag(),
            libc::SIGPROF => Signal::SigProf.tag(),
            libc::SIGWINCH => Signal::SigWinch.tag(),
            _ => 0,
        }
    }

    #[inline]
    unsafe fn errno_ptr() -> *mut c_int {
        #[cfg(any(target_os = "linux", target_os = "dragonfly"))]
        {
            // SAFETY: `__errno_location` returns the calling thread's `errno` pointer.
            unsafe { libc::__errno_location() }
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        {
            // SAFETY: `__error` returns the calling thread's `errno` pointer.
            unsafe { libc::__error() }
        }
        #[cfg(any(target_os = "android", target_os = "netbsd", target_os = "openbsd"))]
        {
            // SAFETY: `__errno` returns the calling thread's `errno` pointer.
            unsafe { libc::__errno() }
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "android",
            target_os = "netbsd",
            target_os = "openbsd",
        )))]
        {
            ptr::null_mut()
        }
    }

    /// Async-signal-safe `sigaction` handler.
    ///
    /// Performs ONLY atomic operations and a single 1-byte `libc::write` on a
    /// non-blocking self-pipe, preserving `errno` across the call. Zero
    /// allocations, zero mutexes, zero stdio.
    extern "C" fn signal_trampoline(sig: c_int) {
        let tag = sig_to_tag(sig);
        if tag == 0 {
            return;
        }
        let fd = SIG_WRITE_FD.load(Ordering::Relaxed);
        if fd >= 0 {
            // SAFETY: `errno_ptr()` is async-signal-safe; saving and restoring
            // `errno` avoids clobbering interrupted user code's `errno`.
            let err_ptr = unsafe { errno_ptr() };
            let saved_errno = if err_ptr.is_null() {
                0
            } else {
                // SAFETY: `err_ptr` points to the calling thread's `errno`.
                unsafe { *err_ptr }
            };
            // SAFETY: `tag` is a stack `u8`; `write` on a non-blocking pipe
            // of 1 byte is POSIX async-signal-safe.
            let written = unsafe { libc::write(fd, (&raw const tag).cast(), 1) };
            if written <= 0 {
                OVERFLOW_MASK.fetch_or(1u32 << tag, Ordering::Release);
            }
            if !err_ptr.is_null() {
                // SAFETY: `err_ptr` points to the calling thread's `errno`.
                unsafe {
                    *err_ptr = saved_errno;
                }
            }
        }
    }

    unsafe fn install_sigaction(sig: c_int) -> Result<libc::sigaction, SignalError> {
        let mut sa: libc::sigaction = unsafe { MaybeUninit::zeroed().assume_init() };
        sa.sa_sigaction = signal_trampoline as *const () as usize;
        sa.sa_flags = libc::SA_RESTART;
        if unsafe { libc::sigemptyset(&raw mut sa.sa_mask) } != 0 {
            return Err(SignalError::System(std::io::Error::last_os_error()));
        }
        let mut prev: libc::sigaction = unsafe { MaybeUninit::zeroed().assume_init() };
        if unsafe { libc::sigaction(sig, &raw const sa, &raw mut prev) } != 0 {
            return Err(SignalError::System(std::io::Error::last_os_error()));
        }
        Ok(prev)
    }

    fn set_cloexec_nonblock(fd: c_int) -> std::io::Result<()> {
        // SAFETY: `fd` is an open pipe file descriptor.
        unsafe {
            let fd_flags = libc::fcntl(fd, libc::F_GETFD);
            if fd_flags < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let fl_flags = libc::fcntl(fd, libc::F_GETFL);
            if fl_flags < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(fd, libc::F_SETFL, fl_flags | libc::O_NONBLOCK) < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn init_dispatcher() -> Result<Arc<Dispatcher>, SignalError> {
        let mut fds = [0 as c_int; 2];
        // SAFETY: `fds` is a valid 2-element array for `pipe`.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(SignalError::System(std::io::Error::last_os_error()));
        }
        let read_fd = fds[0];
        let write_fd = fds[1];
        if let Err(err) =
            set_cloexec_nonblock(read_fd).and_then(|()| set_cloexec_nonblock(write_fd))
        {
            unsafe {
                let _ = libc::close(read_fd);
                let _ = libc::close(write_fd);
            }
            return Err(SignalError::System(err));
        }

        let dispatcher = Arc::new(Dispatcher {
            read_fd,
            write_fd,
            state: Mutex::new(DispatcherState::new()),
        });
        SIG_WRITE_FD.store(write_fd, Ordering::Release);

        let worker_disp = Arc::clone(&dispatcher);
        if let Err(err) = std::thread::Builder::new()
            .name("vael-os-signals".to_owned())
            .spawn(move || dispatcher_loop(&worker_disp))
        {
            SIG_WRITE_FD.store(-1, Ordering::Release);
            unsafe {
                let _ = libc::close(read_fd);
                let _ = libc::close(write_fd);
            }
            return Err(SignalError::System(err));
        }
        Ok(dispatcher)
    }

    fn get_dispatcher() -> Result<Arc<Dispatcher>, SignalError> {
        let mut slot = DISPATCHER.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = slot.as_ref() {
            return Ok(Arc::clone(existing));
        }
        match init_dispatcher() {
            Ok(dispatcher) => {
                *slot = Some(Arc::clone(&dispatcher));
                Ok(dispatcher)
            }
            Err(err) => Err(err),
        }
    }

    fn wake_dispatcher(dispatcher: &Dispatcher) {
        let wake_byte: u8 = 0;
        // SAFETY: writing a single `0u8` wake byte to the non-blocking self-pipe.
        unsafe {
            let _ = libc::write(dispatcher.write_fd, (&raw const wake_byte).cast(), 1);
        }
    }

    fn expire_due_waiters(dispatcher: &Dispatcher) {
        let mut to_complete = Vec::new();
        {
            let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let mut idx = 0;
            while idx < guard.waiters.len() {
                let expired = guard.waiters[idx]
                    .deadline
                    .is_some_and(|deadline| now >= deadline);
                if expired {
                    let mut waiter = guard.waiters.swap_remove(idx);
                    guard.release_signal(waiter.signal);
                    if let Some(cb) = waiter.on_done.take() {
                        to_complete.push((Arc::clone(&waiter.cancelled), cb, waiter.signal));
                    }
                } else {
                    idx += 1;
                }
            }
        }
        for (cancelled, cb, signal) in to_complete {
            if !cancelled.swap(true, Ordering::AcqRel) {
                cb(Err(SignalError::Timeout(signal.as_str())));
            }
        }
    }

    fn dispatcher_loop(dispatcher: &Dispatcher) {
        let mut buf = [0u8; 64];
        loop {
            let timeout_ms: c_int = {
                let guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();
                let mut earliest: Option<Instant> = None;
                for waiter in &guard.waiters {
                    if let Some(deadline) = waiter.deadline {
                        earliest = Some(match earliest {
                            Some(cur) => cur.min(deadline),
                            None => deadline,
                        });
                    }
                }
                match earliest {
                    Some(deadline) => {
                        let rem = deadline.saturating_duration_since(now);
                        rem.as_millis().min(c_int::MAX as u128) as c_int
                    }
                    None => -1,
                }
            };

            let mut pfd = libc::pollfd {
                fd: dispatcher.read_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: `pfd` points to a valid stack `pollfd`.
            let rc = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
            if rc < 0 {
                let err = std::io::Error::last_os_error();
                expire_due_waiters(dispatcher);
                if err.kind() != std::io::ErrorKind::Interrupted {
                    // EBADF and other poll failures must not spin a core.
                    std::thread::sleep(Duration::from_millis(50));
                }
                continue;
            }
            if pfd.revents & (libc::POLLNVAL | libc::POLLHUP | libc::POLLERR) != 0 {
                expire_due_waiters(dispatcher);
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }

            let mut received_signals: Vec<Signal> = Vec::new();
            let mut seen_tags = 0u32;
            loop {
                // SAFETY: `buf` is valid for `buf.len()` bytes on a non-blocking fd.
                let n =
                    unsafe { libc::read(dispatcher.read_fd, buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 {
                    break;
                }
                for &byte in &buf[..n as usize] {
                    if byte != 0
                        && let Some(sig) = Signal::from_tag(byte)
                    {
                        seen_tags |= 1u32 << byte;
                        received_signals.push(sig);
                    }
                }
            }

            let overflow = OVERFLOW_MASK.swap(0, Ordering::AcqRel);
            if overflow != 0 {
                for bit in 1..=Signal::COUNT as u8 {
                    let mask = 1u32 << bit;
                    if (overflow & mask) != 0
                        && (seen_tags & mask) == 0
                        && let Some(sig) = Signal::from_tag(bit)
                    {
                        received_signals.push(sig);
                    }
                }
            }

            let mut to_invoke_listeners: Vec<(Signal, Arc<AtomicBool>, SignalCallback)> =
                Vec::new();
            let mut to_complete_waiters: Vec<(
                Arc<AtomicBool>,
                WaitCallback,
                Result<Signal, SignalError>,
            )> = Vec::new();

            {
                let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
                let now = Instant::now();

                for sig in received_signals {
                    for listener in &guard.listeners {
                        if listener.signal == sig && listener.active.load(Ordering::Acquire) {
                            to_invoke_listeners.push((
                                sig,
                                Arc::clone(&listener.active),
                                Arc::clone(&listener.callback),
                            ));
                        }
                    }

                    let mut idx = 0;
                    while idx < guard.waiters.len() {
                        if guard.waiters[idx].signal == sig {
                            let mut waiter = guard.waiters.swap_remove(idx);
                            guard.release_signal(waiter.signal);
                            if let Some(cb) = waiter.on_done.take() {
                                to_complete_waiters.push((
                                    Arc::clone(&waiter.cancelled),
                                    cb,
                                    Ok(sig),
                                ));
                            }
                        } else {
                            idx += 1;
                        }
                    }
                }

                let mut idx = 0;
                while idx < guard.waiters.len() {
                    let expired = guard.waiters[idx]
                        .deadline
                        .is_some_and(|deadline| now >= deadline);
                    if expired {
                        let mut waiter = guard.waiters.swap_remove(idx);
                        guard.release_signal(waiter.signal);
                        if let Some(cb) = waiter.on_done.take() {
                            to_complete_waiters.push((
                                Arc::clone(&waiter.cancelled),
                                cb,
                                Err(SignalError::Timeout(waiter.signal.as_str())),
                            ));
                        }
                    } else {
                        idx += 1;
                    }
                }
            }

            for (sig, active, cb) in to_invoke_listeners {
                if active.load(Ordering::Acquire) {
                    cb(sig);
                }
            }
            for (cancelled, cb, outcome) in to_complete_waiters {
                if !cancelled.swap(true, Ordering::AcqRel) {
                    cb(outcome);
                }
            }
        }
    }

    pub(super) fn add_listener(
        signal: Signal,
        callback: SignalCallback,
    ) -> Result<Subscription, SignalError> {
        let dispatcher = get_dispatcher()?;
        let active = Arc::new(AtomicBool::new(true));
        let id = {
            let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
            let active_count = guard
                .listeners
                .iter()
                .filter(|entry| entry.signal == signal)
                .count();
            if active_count >= super::MAX_SIGNAL_LISTENERS {
                return Err(SignalError::ListenerCap);
            }
            guard.acquire_signal(signal)?;
            let id = guard.next_id;
            guard.next_id += 1;
            guard.listeners.push(ListenerEntry {
                id,
                signal,
                active: Arc::clone(&active),
                callback,
            });
            id
        };
        Ok(Subscription {
            id,
            signal,
            active,
            disposed: false,
        })
    }

    pub(super) fn remove_listener(id: u64) {
        let Ok(dispatcher) = get_dispatcher() else {
            return;
        };
        let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.listeners.iter().position(|entry| entry.id == id) {
            let entry = guard.listeners.swap_remove(pos);
            guard.release_signal(entry.signal);
        }
    }

    pub(super) fn add_waiter(
        signal: Signal,
        timeout: Option<Duration>,
        on_done: WaitCallback,
    ) -> Result<WaitHandle, SignalError> {
        let dispatcher = get_dispatcher()?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let deadline = timeout.map(|dur| Instant::now() + dur);
        let id = {
            let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.acquire_signal(signal)?;
            let id = guard.next_id;
            guard.next_id += 1;
            guard.waiters.push(WaiterEntry {
                id,
                signal,
                cancelled: Arc::clone(&cancelled),
                deadline,
                on_done: Some(on_done),
            });
            id
        };
        if deadline.is_some() {
            wake_dispatcher(&dispatcher);
        }
        Ok(WaitHandle {
            id,
            cancelled,
            finished: false,
        })
    }

    pub(super) fn remove_waiter(id: u64) {
        let Ok(dispatcher) = get_dispatcher() else {
            return;
        };
        let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.waiters.iter().position(|entry| entry.id == id) {
            let entry = guard.waiters.swap_remove(pos);
            guard.release_signal(entry.signal);
        }
    }

    pub(super) fn send(pid: u32, target: SignalSendTarget) -> Result<(), SignalError> {
        let raw_pid = libc::pid_t::try_from(pid)
            .map_err(|_| SignalError::OutOfRange("pid exceeds platform pid_t range"))?;
        let sig_num: c_int = match target {
            SignalSendTarget::Signal(sig) => sig
                .number()
                .ok_or_else(|| SignalError::UnsupportedSignal(sig.as_str().to_owned()))?,
            SignalSendTarget::Number(n) => {
                if !(0..=64).contains(&n) {
                    return Err(SignalError::OutOfRange("signal number out of range"));
                }
                n as c_int
            }
        };
        // SAFETY: `raw_pid >= 1` (validated above) and `sig_num` is validated.
        if unsafe { libc::kill(raw_pid, sig_num) } != 0 {
            return Err(SignalError::System(std::io::Error::last_os_error()));
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod platform {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, STILL_ACTIVE};
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_SHUTDOWN_EVENT,
        SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        TerminateProcess,
    };

    use super::{
        Signal, SignalCallback, SignalError, SignalSendTarget, Subscription, WaitCallback,
        WaitHandle,
    };

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is a valid Win32 handle obtained from `OpenProcess`.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    struct ListenerEntry {
        id: u64,
        signal: Signal,
        active: Arc<AtomicBool>,
        callback: SignalCallback,
    }

    struct WaiterEntry {
        id: u64,
        signal: Signal,
        cancelled: Arc<AtomicBool>,
        deadline: Option<Instant>,
        on_done: Option<WaitCallback>,
    }

    struct DispatcherState {
        next_id: u64,
        handler_installed: bool,
        pending_signals: Vec<Signal>,
        listeners: Vec<ListenerEntry>,
        waiters: Vec<WaiterEntry>,
    }

    impl DispatcherState {
        fn new() -> Self {
            Self {
                next_id: 1,
                handler_installed: false,
                pending_signals: Vec::new(),
                listeners: Vec::new(),
                waiters: Vec::new(),
            }
        }

        fn ensure_handler(&mut self) -> Result<(), SignalError> {
            if !self.handler_installed {
                // SAFETY: `console_ctrl_handler` matches `PHANDLER_ROUTINE`.
                if unsafe { SetConsoleCtrlHandler(Some(console_ctrl_handler), 1) } == 0 {
                    return Err(SignalError::System(std::io::Error::last_os_error()));
                }
                self.handler_installed = true;
            }
            Ok(())
        }

        fn take_handler_removal(&mut self) -> bool {
            if self.handler_installed && self.listeners.is_empty() && self.waiters.is_empty() {
                self.handler_installed = false;
                true
            } else {
                false
            }
        }
    }

    struct Dispatcher {
        state: Mutex<DispatcherState>,
        handler_lock: Mutex<()>,
        condvar: Condvar,
    }

    /// Successful dispatcher only. Transient thread-spawn failures are not cached.
    static DISPATCHER: Mutex<Option<Arc<Dispatcher>>> = Mutex::new(None);

    unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> i32 {
        let sig = match ctrl_type {
            CTRL_C_EVENT => Signal::SigInt,
            CTRL_BREAK_EVENT => Signal::SigBreak,
            CTRL_CLOSE_EVENT | CTRL_SHUTDOWN_EVENT => Signal::SigTerm,
            _ => return 0,
        };
        let Ok(dispatcher) = get_dispatcher() else {
            return 0;
        };
        let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
        let has_consumer = guard
            .listeners
            .iter()
            .any(|l| l.signal == sig && l.active.load(Ordering::Acquire))
            || guard.waiters.iter().any(|w| w.signal == sig);
        if !has_consumer {
            return 0;
        }
        if !guard.pending_signals.contains(&sig) && guard.pending_signals.len() < 64 {
            guard.pending_signals.push(sig);
        }
        drop(guard);
        dispatcher.condvar.notify_one();
        1
    }

    fn get_dispatcher() -> Result<Arc<Dispatcher>, SignalError> {
        let mut slot = DISPATCHER.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = slot.as_ref() {
            return Ok(Arc::clone(existing));
        }
        let dispatcher = Arc::new(Dispatcher {
            state: Mutex::new(DispatcherState::new()),
            handler_lock: Mutex::new(()),
            condvar: Condvar::new(),
        });
        let worker_disp = Arc::clone(&dispatcher);
        if let Err(err) = std::thread::Builder::new()
            .name("vael-os-signals".to_owned())
            .spawn(move || dispatcher_loop(&worker_disp))
        {
            return Err(SignalError::System(err));
        }
        *slot = Some(Arc::clone(&dispatcher));
        Ok(dispatcher)
    }

    fn dispatcher_loop(dispatcher: &Dispatcher) {
        loop {
            let mut to_invoke_listeners: Vec<(Signal, Arc<AtomicBool>, SignalCallback)> =
                Vec::new();
            let mut to_complete_waiters: Vec<(
                Arc<AtomicBool>,
                WaitCallback,
                Result<Signal, SignalError>,
            )> = Vec::new();

            let maybe_empty = {
                let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    let now = Instant::now();
                    let has_expired = guard
                        .waiters
                        .iter()
                        .any(|w| w.deadline.is_some_and(|d| now >= d));
                    if !guard.pending_signals.is_empty() || has_expired {
                        break;
                    }
                    let earliest = guard.waiters.iter().filter_map(|w| w.deadline).min();
                    guard = match earliest {
                        Some(deadline) => {
                            let rem = deadline.saturating_duration_since(now);
                            let (g, _) = dispatcher
                                .condvar
                                .wait_timeout(guard, rem)
                                .unwrap_or_else(|e| e.into_inner());
                            g
                        }
                        None => dispatcher
                            .condvar
                            .wait(guard)
                            .unwrap_or_else(|e| e.into_inner()),
                    };
                }

                let signals = std::mem::take(&mut guard.pending_signals);
                let now = Instant::now();

                for sig in signals {
                    for listener in &guard.listeners {
                        if listener.signal == sig && listener.active.load(Ordering::Acquire) {
                            to_invoke_listeners.push((
                                sig,
                                Arc::clone(&listener.active),
                                Arc::clone(&listener.callback),
                            ));
                        }
                    }

                    let mut idx = 0;
                    while idx < guard.waiters.len() {
                        if guard.waiters[idx].signal == sig {
                            let mut waiter = guard.waiters.swap_remove(idx);
                            if let Some(cb) = waiter.on_done.take() {
                                to_complete_waiters.push((
                                    Arc::clone(&waiter.cancelled),
                                    cb,
                                    Ok(sig),
                                ));
                            }
                        } else {
                            idx += 1;
                        }
                    }
                }

                let mut idx = 0;
                while idx < guard.waiters.len() {
                    let expired = guard.waiters[idx]
                        .deadline
                        .is_some_and(|deadline| now >= deadline);
                    if expired {
                        let mut waiter = guard.waiters.swap_remove(idx);
                        if let Some(cb) = waiter.on_done.take() {
                            to_complete_waiters.push((
                                Arc::clone(&waiter.cancelled),
                                cb,
                                Err(SignalError::Timeout(waiter.signal.as_str())),
                            ));
                        }
                    } else {
                        idx += 1;
                    }
                }

                guard.handler_installed && guard.listeners.is_empty() && guard.waiters.is_empty()
            };

            if maybe_empty {
                let _handler_guard = dispatcher
                    .handler_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let should_remove = {
                    let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
                    guard.take_handler_removal()
                };
                if should_remove {
                    // SAFETY: removing our previously installed `console_ctrl_handler`
                    // after releasing `dispatcher.state` so `console_ctrl_handler` cannot deadlock.
                    unsafe {
                        let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), 0);
                    }
                }
            }

            for (sig, active, cb) in to_invoke_listeners {
                if active.load(Ordering::Acquire) {
                    cb(sig);
                }
            }
            for (cancelled, cb, outcome) in to_complete_waiters {
                if !cancelled.swap(true, Ordering::AcqRel) {
                    cb(outcome);
                }
            }
        }
    }

    pub(super) fn add_listener(
        signal: Signal,
        callback: SignalCallback,
    ) -> Result<Subscription, SignalError> {
        let dispatcher = get_dispatcher()?;
        let active = Arc::new(AtomicBool::new(true));
        let id = {
            let _handler_guard = dispatcher
                .handler_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
            let active_count = guard
                .listeners
                .iter()
                .filter(|entry| entry.signal == signal)
                .count();
            if active_count >= super::MAX_SIGNAL_LISTENERS {
                return Err(SignalError::ListenerCap);
            }
            guard.ensure_handler()?;
            let id = guard.next_id;
            guard.next_id += 1;
            guard.listeners.push(ListenerEntry {
                id,
                signal,
                active: Arc::clone(&active),
                callback,
            });
            id
        };
        Ok(Subscription {
            id,
            signal,
            active,
            disposed: false,
        })
    }

    pub(super) fn remove_listener(id: u64) {
        let Ok(dispatcher) = get_dispatcher() else {
            return;
        };
        let _handler_guard = dispatcher
            .handler_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let should_remove = {
            let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) = guard.listeners.iter().position(|entry| entry.id == id) {
                guard.listeners.swap_remove(pos);
                guard.take_handler_removal()
            } else {
                false
            }
        };
        if should_remove {
            // SAFETY: removing our previously installed `console_ctrl_handler`
            // after releasing `dispatcher.state` so `console_ctrl_handler` cannot deadlock.
            unsafe {
                let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), 0);
            }
        }
    }

    pub(super) fn add_waiter(
        signal: Signal,
        timeout: Option<Duration>,
        on_done: WaitCallback,
    ) -> Result<WaitHandle, SignalError> {
        let dispatcher = get_dispatcher()?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let deadline = timeout.map(|dur| Instant::now() + dur);
        let id = {
            let _handler_guard = dispatcher
                .handler_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.ensure_handler()?;
            let id = guard.next_id;
            guard.next_id += 1;
            guard.waiters.push(WaiterEntry {
                id,
                signal,
                cancelled: Arc::clone(&cancelled),
                deadline,
                on_done: Some(on_done),
            });
            id
        };
        if deadline.is_some() {
            dispatcher.condvar.notify_one();
        }
        Ok(WaitHandle {
            id,
            cancelled,
            finished: false,
        })
    }

    pub(super) fn remove_waiter(id: u64) {
        let Ok(dispatcher) = get_dispatcher() else {
            return;
        };
        let _handler_guard = dispatcher
            .handler_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let should_remove = {
            let mut guard = dispatcher.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) = guard.waiters.iter().position(|entry| entry.id == id) {
                guard.waiters.swap_remove(pos);
                guard.take_handler_removal()
            } else {
                false
            }
        };
        if should_remove {
            // SAFETY: removing our previously installed `console_ctrl_handler`
            // after releasing `dispatcher.state` so `console_ctrl_handler` cannot deadlock.
            unsafe {
                let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), 0);
            }
        }
    }

    /// `OpenProcess` failure mapping: a nonexistent pid fails with
    /// `ERROR_INVALID_PARAMETER` (87), which libuv/Node report as ESRCH
    /// (errno `3`).
    fn open_process_error() -> SignalError {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(87) {
            SignalError::System(std::io::Error::from_raw_os_error(3))
        } else {
            SignalError::System(err)
        }
    }

    pub(super) fn send(pid: u32, target: SignalSendTarget) -> Result<(), SignalError> {
        let action = match target {
            SignalSendTarget::Number(0) => None,
            SignalSendTarget::Number(9) | SignalSendTarget::Signal(Signal::SigKill) => {
                Some(Signal::SigKill)
            }
            SignalSendTarget::Number(15) | SignalSendTarget::Signal(Signal::SigTerm) => {
                Some(Signal::SigTerm)
            }
            SignalSendTarget::Signal(sig) => {
                return Err(SignalError::UnsupportedSignal(sig.as_str().to_owned()));
            }
            SignalSendTarget::Number(n) => {
                return Err(SignalError::UnsupportedSignal(n.to_string()));
            }
        };

        match action {
            None => {
                // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION`
                // and RAII `HandleGuard`.
                let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                if handle.is_null() {
                    return Err(open_process_error());
                }
                let _guard = HandleGuard(handle);
                let mut exit_code: u32 = 0;
                // SAFETY: `handle` is valid and `exit_code` is a valid `*mut u32`.
                if unsafe { GetExitCodeProcess(handle, &raw mut exit_code) } == 0 {
                    return Err(SignalError::System(std::io::Error::last_os_error()));
                }
                if exit_code != STILL_ACTIVE as u32 {
                    return Err(SignalError::System(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "process has already exited",
                    )));
                }
                Ok(())
            }
            Some(_) => {
                // SAFETY: `OpenProcess` with `PROCESS_TERMINATE` and RAII `HandleGuard`.
                let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
                if handle.is_null() {
                    return Err(open_process_error());
                }
                let _guard = HandleGuard(handle);
                // SAFETY: `handle` is a valid `PROCESS_TERMINATE` handle.
                if unsafe { TerminateProcess(handle, 1) } == 0 {
                    return Err(SignalError::System(std::io::Error::last_os_error()));
                }
                Ok(())
            }
        }
    }
}

#[cfg(not(any(unix, target_os = "windows")))]
mod platform {
    use std::time::Duration;

    use super::{
        Signal, SignalCallback, SignalError, SignalSendTarget, Subscription, WaitCallback,
        WaitHandle,
    };

    pub(super) fn add_listener(
        _signal: Signal,
        _callback: SignalCallback,
    ) -> Result<Subscription, SignalError> {
        Err(SignalError::Unsupported)
    }

    pub(super) fn remove_listener(_id: u64) {}

    pub(super) fn add_waiter(
        _signal: Signal,
        _timeout: Option<Duration>,
        _on_done: WaitCallback,
    ) -> Result<WaitHandle, SignalError> {
        Err(SignalError::Unsupported)
    }

    pub(super) fn remove_waiter(_id: u64) {}

    pub(super) fn send(_pid: u32, _target: SignalSendTarget) -> Result<(), SignalError> {
        Err(SignalError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_names_and_numbers_are_consistent() {
        assert_eq!(Signal::from_name("SIGINT"), Some(Signal::SigInt));
        assert_eq!(Signal::from_name("SIGTERM"), Some(Signal::SigTerm));
        assert_eq!(Signal::from_name("SIGKILL"), Some(Signal::SigKill));
        assert_eq!(Signal::from_name("SIGSTOP"), Some(Signal::SigStop));
        assert_eq!(Signal::from_name("SIGNOPE"), None);
        assert!(!Signal::SigKill.is_catchable());
        assert!(!Signal::SigStop.is_catchable());

        let supported = supported_signals();
        assert!(!supported.is_empty());
        assert!(supported.iter().any(|(name, _)| *name == "SIGINT"));
        assert!(supported.iter().any(|(name, _)| *name == "SIGTERM"));
        assert!(supported.iter().any(|(name, _)| *name == "SIGKILL"));
        if cfg!(unix) {
            assert!(supported.iter().any(|(name, _)| *name == "SIGSTOP"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_self_pipe_subscribe_and_wait_for_sigusr1() {
        use std::sync::mpsc;

        let (tx, rx) = mpsc::channel();
        let sub = subscribe(
            Signal::SigUsr1,
            Arc::new(move |sig| {
                let _ = tx.send(sig);
            }),
        )
        .expect("subscribe SIGUSR1");
        assert_eq!(sub.signal(), Signal::SigUsr1);
        assert!(!sub.is_disposed());

        let pid = std::process::id();
        send(pid, SignalSendTarget::Number(0)).expect("liveness probe");
        send(pid, SignalSendTarget::Signal(Signal::SigUsr1)).expect("send SIGUSR1");

        let got = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("receive SIGUSR1");
        assert_eq!(got, Signal::SigUsr1);
        drop(sub);

        let (wtx, wrx) = mpsc::channel();
        let _wait = wait_for(
            Signal::SigUsr2,
            Some(Duration::from_secs(2)),
            Box::new(move |res| {
                let _ = wtx.send(res);
            }),
        )
        .expect("wait_for SIGUSR2");
        send(pid, SignalSendTarget::Signal(Signal::SigUsr2)).expect("send SIGUSR2");
        let wgot = wrx
            .recv_timeout(Duration::from_secs(2))
            .expect("receive wait_for SIGUSR2")
            .expect("wait_for ok");
        assert_eq!(wgot, Signal::SigUsr2);
    }

    #[test]
    fn wait_for_times_out_and_validates_inputs() {
        use std::sync::mpsc;

        let (tx, rx) = mpsc::channel();
        let _wait = wait_for(
            if cfg!(unix) {
                Signal::SigAlrm
            } else {
                Signal::SigInt
            },
            Some(Duration::from_millis(25)),
            Box::new(move |res| {
                let _ = tx.send(res);
            }),
        )
        .expect("wait_for");
        let res = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("timeout callback");
        assert!(matches!(res, Err(SignalError::Timeout(_))));

        assert!(matches!(
            subscribe(Signal::SigKill, Arc::new(|_| {})),
            Err(SignalError::UncatchableSignal("SIGKILL"))
        ));
        if cfg!(unix) {
            assert!(matches!(
                subscribe(Signal::SigStop, Arc::new(|_| {})),
                Err(SignalError::UncatchableSignal("SIGSTOP"))
            ));
            assert!(matches!(
                wait_for(Signal::SigStop, None, Box::new(|_| {})),
                Err(SignalError::UncatchableSignal("SIGSTOP"))
            ));
        }
        assert!(matches!(
            wait_for(Signal::SigInt, Some(Duration::ZERO), Box::new(|_| {})),
            Err(SignalError::OutOfRange(_))
        ));
        assert!(matches!(
            send(0, SignalSendTarget::Number(0)),
            Err(SignalError::OutOfRange(_))
        ));
    }
}
