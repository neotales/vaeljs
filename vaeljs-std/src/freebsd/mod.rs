//! FreeBSD jail introspection and `rc.d` / `sysrc` service management
//! (`vael:freebsd/*`).
//!
//! On non-FreeBSD targets every submodule compiles cleanly with
//! `is_available()` returning `false` and OS-bound operations returning
//! [`FreeBsdError::UnsupportedPlatform`] (`"VAEL_UNSUPPORTED_PLATFORM"`).

use std::io;

use thiserror::Error;

pub mod jails;
#[forbid(unsafe_code)]
pub mod rc;

/// Maximum number of callers that may queue for a FreeBSD command
/// permit (4 concurrent commands) across the std ticket queue, the
/// V8 async semaphore, and the Lite FIFO admission queue. Excess
/// waiters are rejected immediately with
/// `VAEL_FREEBSD_LIMIT_EXCEEDED` instead of growing unboundedly.
pub const MAX_FREEBSD_WAITERS: usize = 64;

/// Machine-readable error codes for [`FreeBsdError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FreeBsdErrorCode {
    /// Operation is not supported on this platform.
    UnsupportedPlatform,
    /// Caller supplied an invalid jail/service/rcvar identifier or argument.
    InvalidInput,
    /// Requested jail, service, or rcvar was not found.
    NotFound,
    /// Operating system denied permission.
    PermissionDenied,
    /// Input, output, or JSON nesting exceeded safety bounds.
    LimitExceeded,
    /// `jls`, `service`, or `sysrc` subprocess failed.
    CommandFailed,
    /// Subprocess timed out.
    Timeout,
    /// Malformed `libxo` JSON or service/rcvar output.
    InvalidFormat,
    /// Underlying FreeBSD syscall or I/O failure.
    System,
    /// Caller aborted via `AbortSignal` while waiting for admission
    /// or before the child was spawned.
    Aborted,
}

impl FreeBsdErrorCode {
    /// Returns the stable `VAEL_*` error code string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedPlatform => "VAEL_UNSUPPORTED_PLATFORM",
            Self::InvalidInput => "VAEL_FREEBSD_INVALID_INPUT",
            Self::NotFound => "VAEL_FREEBSD_NOT_FOUND",
            Self::PermissionDenied => "VAEL_FREEBSD_PERMISSION_DENIED",
            Self::LimitExceeded => "VAEL_FREEBSD_LIMIT_EXCEEDED",
            Self::CommandFailed => "VAEL_FREEBSD_COMMAND_FAILED",
            Self::Timeout => "VAEL_FREEBSD_TIMEOUT",
            Self::InvalidFormat => "VAEL_FREEBSD_INVALID_FORMAT",
            Self::System => "VAEL_FREEBSD_SYSTEM",
            Self::Aborted => "AbortError",
        }
    }
}

/// Errors produced by `vaeljs_std::freebsd`.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum FreeBsdError {
    /// Operation is unsupported on this platform.
    #[error("freebsd operation is not supported on this platform")]
    UnsupportedPlatform,
    /// Invalid identifier or argument.
    #[error("invalid freebsd argument: {0}")]
    InvalidInput(&'static str),
    /// Jail, service, or rcvar not found.
    #[error("freebsd entity not found")]
    NotFound,
    /// Operating system denied permission.
    #[error("freebsd permission denied: {0}")]
    PermissionDenied(&'static str),
    /// Output or parser depth exceeded safety bounds.
    #[error("freebsd safety limit exceeded: {0}")]
    LimitExceeded(&'static str),
    /// FreeBSD management command failed.
    #[error("freebsd command `{context}` failed (exit code: {exit_code:?})")]
    CommandFailed {
        /// Static operation context.
        context: &'static str,
        /// Process exit code when available.
        exit_code: Option<i32>,
    },
    /// Command timed out.
    #[error("freebsd operation timed out: {0}")]
    Timeout(&'static str),
    /// Malformed JSON or command output.
    #[error("invalid freebsd format: {0}")]
    InvalidFormat(&'static str),
    /// Underlying OS I/O error.
    #[error("freebsd system error: {0}")]
    System(#[from] io::Error),
    /// Caller aborted while queued for admission or before spawn.
    #[error("the operation was aborted")]
    Aborted,
}

impl FreeBsdError {
    /// Returns the stable [`FreeBsdErrorCode`] for this error.
    #[must_use]
    pub const fn code(&self) -> FreeBsdErrorCode {
        match self {
            Self::UnsupportedPlatform => FreeBsdErrorCode::UnsupportedPlatform,
            Self::InvalidInput(_) => FreeBsdErrorCode::InvalidInput,
            Self::NotFound => FreeBsdErrorCode::NotFound,
            Self::PermissionDenied(_) => FreeBsdErrorCode::PermissionDenied,
            Self::LimitExceeded(_) => FreeBsdErrorCode::LimitExceeded,
            Self::CommandFailed { .. } => FreeBsdErrorCode::CommandFailed,
            Self::Timeout(_) => FreeBsdErrorCode::Timeout,
            Self::InvalidFormat(_) => FreeBsdErrorCode::InvalidFormat,
            Self::System(_) => FreeBsdErrorCode::System,
            Self::Aborted => FreeBsdErrorCode::Aborted,
        }
    }
}

#[cfg(unix)]
#[allow(dead_code)]
mod process {
    use std::collections::VecDeque;
    use std::io;
    use std::os::fd::{AsRawFd, RawFd};
    use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
    use std::sync::OnceLock;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError, sync_channel};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    use super::FreeBsdError;

    #[cfg(target_os = "freebsd")]
    pub(super) const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
    /// Maximum time spent draining pipes after the direct child exits, bounded
    /// so a background descendant holding stdout/stderr open cannot stall us.
    const DRAIN_GRACE: Duration = Duration::from_millis(75);
    const POLL_SLICE: Duration = Duration::from_millis(10);
    const REAP_GRACE: Duration = Duration::from_millis(250);
    const READ_CHUNK_BYTES: usize = 8192;
    const MAX_CLEANUP_PIPES: usize = 64;
    const MAX_CLEANUP_CHILDREN: usize = 64;
    const MAX_CLEANUP_QUEUE: usize = 64;
    const CLEANUP_ADMISSION_WAIT: Duration = Duration::from_millis(100);
    const CLEANUP_REAP_ADMISSION_WAIT: Duration = Duration::from_millis(2);
    /// Total bounded admission wait in `submit_reap` before falling
    /// back to a synchronous reap attempt (never loops indefinitely).
    const CLEANUP_REAP_ADMISSION_TOTAL: Duration = Duration::from_millis(500);
    /// Bounded synchronous reap grace used by the `submit_reap`
    /// fallback when every cleanup slot is busy.
    const REAP_FALLBACK_GRACE: Duration = Duration::from_secs(1);
    const CLEANUP_WAIT_SLICE: Duration = Duration::from_millis(25);
    const CLEANUP_POLL_TIMEOUT_MS: i32 = 25;
    /// Maximum concurrent FreeBSD subprocess invocations. Bounds slow
    /// `service`/`jls` calls so they cannot starve the runtime's shared
    /// blocking pool (Tokio `spawn_blocking` / Lite workers).
    const MAX_CONCURRENT_COMMANDS: usize = 4;
    /// Maximum callers allowed to wait for a command permit. Beyond
    /// this, acquisition fails immediately with
    /// [`FreeBsdError::LimitExceeded`] instead of piling up threads.
    const MAX_COMMAND_WAITERS: usize = super::MAX_FREEBSD_WAITERS;
    /// Maximum dedicated fallback reaper threads for children that
    /// outlive the bounded synchronous reap grace.
    const MAX_FALLBACK_REAPERS: usize = 4;

    struct CommandPermitState {
        free: usize,
        /// FIFO ticket queue of waiting acquirers. Only the front
        /// ticket may take a freed permit, so every queued waiter is
        /// eventually served (and a waiter can never block itself by
        /// counting itself in the wake condition).
        queue: VecDeque<u64>,
        next_ticket: u64,
    }

    pub(super) struct CommandPermits {
        state: Mutex<CommandPermitState>,
        available: Condvar,
    }

    impl CommandPermits {
        pub(super) fn new(permits: usize) -> Self {
            Self {
                state: Mutex::new(CommandPermitState {
                    free: permits,
                    queue: VecDeque::new(),
                    next_ticket: 0,
                }),
                available: Condvar::new(),
            }
        }

        /// Acquires a permit, waiting at most until `deadline` (started
        /// by the caller *before* acquisition, so wait time counts
        /// against the overall command timeout). Waiters are served
        /// in FIFO ticket order. At most [`MAX_COMMAND_WAITERS`]
        /// callers may wait; further callers fail immediately.
        ///
        /// # Errors
        ///
        /// Returns [`FreeBsdError::Timeout`] if the deadline passes
        /// while waiting, or [`FreeBsdError::LimitExceeded`] if the
        /// waiter queue is saturated.
        pub(super) fn acquire(
            &self,
            deadline: Instant,
            context: &'static str,
            abort: Option<&std::sync::atomic::AtomicBool>,
        ) -> Result<CommandPermit<'_>, FreeBsdError> {
            // Deadline/abort are checked BEFORE taking a ticket (and
            // again before any grant below), so an already-expired
            // or already-aborted caller never enters the FIFO queue.
            if Instant::now() >= deadline {
                return Err(FreeBsdError::Timeout(context));
            }
            if abort.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
                return Err(FreeBsdError::Aborted);
            }
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let ticket = state.next_ticket;
            state.next_ticket += 1;
            state.queue.push_back(ticket);
            loop {
                // Abort/deadline are rechecked BEFORE granting, on
                // every wake: an abort landing while queued removes
                // this ticket and fails without ever taking a permit
                // (the child is never spawned).
                if abort.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
                    state.queue.retain(|&queued| queued != ticket);
                    drop(state);
                    self.available.notify_all();
                    return Err(FreeBsdError::Aborted);
                }
                if Instant::now() >= deadline {
                    state.queue.retain(|&queued| queued != ticket);
                    drop(state);
                    self.available.notify_all();
                    return Err(FreeBsdError::Timeout(context));
                }
                if state.queue.front() == Some(&ticket) && state.free > 0 {
                    state.queue.pop_front();
                    state.free -= 1;
                    if state.free > 0 && !state.queue.is_empty() {
                        drop(state);
                        self.available.notify_all();
                    }
                    return Ok(CommandPermit { permits: self });
                }
                if state.queue.len() > MAX_COMMAND_WAITERS {
                    state.queue.retain(|&queued| queued != ticket);
                    drop(state);
                    self.available.notify_all();
                    return Err(FreeBsdError::LimitExceeded(
                        "too many FreeBSD commands waiting for a slot",
                    ));
                }
                let now = Instant::now();
                if now >= deadline {
                    state.queue.retain(|&queued| queued != ticket);
                    drop(state);
                    self.available.notify_all();
                    return Err(FreeBsdError::Timeout(context));
                }
                let remaining = deadline - now;
                // Wake in short slices so an abort (which sets a
                // flag, not this condvar) is observed promptly
                // instead of only at the deadline.
                let slice = remaining.min(POLL_SLICE);
                let (guard, _) = self
                    .available
                    .wait_timeout(state, slice)
                    .unwrap_or_else(|p| p.into_inner());
                state = guard;
            }
        }

        /// Immediate acquisition for callers that already hold a permit
        /// from an outer (async) gate. Returns `None` if no permit is
        /// free right now (queued waiters keep priority).
        fn try_acquire(&self) -> Option<CommandPermit<'_>> {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.free > 0 && state.queue.is_empty() {
                state.free -= 1;
                Some(CommandPermit { permits: self })
            } else {
                None
            }
        }

        fn release(&self) {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.free += 1;
            drop(state);
            self.available.notify_all();
        }
    }

    pub(super) struct CommandPermit<'a> {
        permits: &'a CommandPermits,
    }

    impl Drop for CommandPermit<'_> {
        fn drop(&mut self) {
            self.permits.release();
        }
    }

    fn command_permits() -> &'static CommandPermits {
        static PERMITS: std::sync::OnceLock<CommandPermits> = std::sync::OnceLock::new();
        PERMITS.get_or_init(|| CommandPermits::new(MAX_CONCURRENT_COMMANDS))
    }

    /// Tries to acquire a command permit without blocking. Used by
    /// async front-ends to gate admission before submitting work to a
    /// shared worker pool.
    pub(super) fn try_acquire_command_permit() -> Option<CommandPermit<'static>> {
        command_permits().try_acquire()
    }

    /// Acquires a command permit bounded by `deadline` and the waiter
    /// cap. Exposed for callers that gate execution before entering
    /// [`run_command`] (which then sees a permit already available).
    ///
    /// # Errors
    ///
    /// Same as `CommandPermits::acquire`.
    fn acquire_command_permit(
        deadline: Instant,
        context: &'static str,
    ) -> Result<CommandPermit<'static>, FreeBsdError> {
        command_permits().acquire(deadline, context, None)
    }

    /// Abort-aware variant of [`acquire_command_permit`]: `abort`
    /// (when set) cancels the FIFO wait promptly.
    fn acquire_command_permit_abort(
        deadline: Instant,
        context: &'static str,
        abort: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<CommandPermit<'static>, FreeBsdError> {
        command_permits().acquire(deadline, context, abort)
    }

    /// How [`run_command`] treats pipes still held open by a descendant after
    /// the direct child has already exited.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum PostExitPolicy {
        /// Pipes that remain open past the drain grace make the output
        /// incomplete, so return [`FreeBsdError::Timeout`] (without killing the
        /// descendant process group).
        FailOnLingeringPipes,
        /// Close our pipe handles and return the direct child's status/output.
        /// Used for service actions such as `start`/`restart` where a freshly
        /// started daemon may legitimately inherit stdout/stderr and keep the
        /// pipe open after the rc script exits `0`.
        CloseLingeringPipes,
    }

    /// Places the child in its own process group so descendants can be
    /// terminated together when the command times out.
    fn configure_group(cmd: &mut Command) {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum CleanupKind {
        Pipe,
        Child,
    }

    struct AdmissionState {
        pipes: usize,
        children: usize,
    }

    /// Tracks active cleanup slots for lingering pipes and unreaped children.
    ///
    /// Slots are reserved before a job is queued, so an accepted job always has
    /// room in the worker and the worker never drops a pipe or child.
    struct CleanupAdmission {
        state: Mutex<AdmissionState>,
        available: Condvar,
    }

    impl CleanupAdmission {
        fn new() -> Self {
            Self {
                state: Mutex::new(AdmissionState {
                    pipes: 0,
                    children: 0,
                }),
                available: Condvar::new(),
            }
        }

        /// Waits at most `wait` for a free slot of `kind`.
        fn acquire_bounded(
            self: &Arc<Self>,
            kind: CleanupKind,
            wait: Duration,
        ) -> Option<CleanupSlot> {
            let deadline = Instant::now() + wait;
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            loop {
                let (used, limit) = match kind {
                    CleanupKind::Pipe => (state.pipes, MAX_CLEANUP_PIPES),
                    CleanupKind::Child => (state.children, MAX_CLEANUP_CHILDREN),
                };
                if used < limit {
                    match kind {
                        CleanupKind::Pipe => state.pipes += 1,
                        CleanupKind::Child => state.children += 1,
                    }
                    drop(state);
                    return Some(CleanupSlot {
                        admission: Arc::clone(self),
                        kind,
                    });
                }
                let now = Instant::now();
                if now >= deadline {
                    return None;
                }
                let (guard, _) = self
                    .available
                    .wait_timeout(state, deadline - now)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state = guard;
            }
        }

        fn release(&self, kind: CleanupKind) {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match kind {
                CleanupKind::Pipe => state.pipes = state.pipes.saturating_sub(1),
                CleanupKind::Child => state.children = state.children.saturating_sub(1),
            }
            drop(state);
            self.available.notify_one();
        }
    }

    struct CleanupSlot {
        admission: Arc<CleanupAdmission>,
        kind: CleanupKind,
    }

    impl Drop for CleanupSlot {
        fn drop(&mut self) {
            self.admission.release(self.kind);
        }
    }

    enum CleanupTarget {
        DrainStdout(ChildStdout),
        DrainStderr(ChildStderr),
        /// `(child, kill_group)`: `kill_group == false` for
        /// direct-only children (`CloseLingeringPipes` / capture
        /// errors) — such a child must only ever be signalled at
        /// its direct PID, never via `killpg`.
        Reap(Child, bool),
    }

    struct CleanupJob {
        target: CleanupTarget,
        _slot: CleanupSlot,
    }

    enum PipeSource {
        Stdout(ChildStdout),
        Stderr(ChildStderr),
    }

    impl PipeSource {
        fn as_raw_fd(&self) -> RawFd {
            match self {
                Self::Stdout(pipe) => pipe.as_raw_fd(),
                Self::Stderr(pipe) => pipe.as_raw_fd(),
            }
        }

        fn read_scratch(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self {
                Self::Stdout(pipe) => io::Read::read(pipe, buf),
                Self::Stderr(pipe) => io::Read::read(pipe, buf),
            }
        }
    }

    struct OwnedPipe {
        source: PipeSource,
        _slot: CleanupSlot,
    }

    impl OwnedPipe {
        fn as_raw_fd(&self) -> RawFd {
            self.source.as_raw_fd()
        }

        fn read_scratch(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.source.read_scratch(buf)
        }
    }

    struct OwnedChild {
        child: Child,
        /// Direct-only children carry `false` (never `killpg`):
        /// the signalling class recorded at queue time, consulted
        /// before any reaper-side signal is ever issued.
        #[allow(dead_code)]
        kill_group: bool,
        _slot: CleanupSlot,
    }

    struct CleanupHandle {
        sender: SyncSender<CleanupJob>,
        admission: Arc<CleanupAdmission>,
    }

    /// Single lazily-spawned worker that owns lingering pipe read ends and
    /// children that outlived the bounded caller grace period.
    ///
    /// All lingering pipes are multiplexed through `poll(2)` with a fixed 4 KiB
    /// scratch buffer and its read ends stay open until EOF, preventing a
    /// freshly started daemon from receiving `SIGPIPE`/`EPIPE`. Timed-out
    /// children are always reaped opportunistically with non-blocking
    /// `try_wait()`; the worker uses short 25 ms `poll(2)`/`recv_timeout()`
    /// slices so a stuck child can never stall pipe drains or other reaps.
    /// Pending pipes and children are each bounded to 64 admitted slots, with a
    /// bounded 64-entry channel queue; admission is checked before queuing and
    /// the worker never discards an accepted job.
    fn cleanup_handle() -> &'static CleanupHandle {
        static HANDLE: OnceLock<CleanupHandle> = OnceLock::new();
        HANDLE.get_or_init(|| {
            let admission = Arc::new(CleanupAdmission::new());
            let (sender, receiver) = sync_channel::<CleanupJob>(MAX_CLEANUP_QUEUE);
            let _ = std::thread::Builder::new()
                .name("vaeljs-freebsd-cleanup".to_owned())
                .spawn(move || cleanup_worker(receiver));
            CleanupHandle { sender, admission }
        })
    }

    fn send_cleanup_job(job: CleanupJob) -> Result<(), CleanupJob> {
        use std::sync::mpsc::TrySendError;

        // Bounded timed send via `try_send` polling: never block the
        // caller indefinitely on a saturated cleanup queue.
        let sender = &cleanup_handle().sender;
        let send_deadline = Instant::now() + CLEANUP_REAP_ADMISSION_TOTAL;
        let mut pending = job;
        loop {
            match sender.try_send(pending) {
                Ok(()) => return Ok(()),
                Err(TrySendError::Disconnected(job)) => return Err(job),
                Err(TrySendError::Full(job)) => {
                    pending = job;
                    if Instant::now() >= send_deadline {
                        return Err(pending);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
    }

    fn submit_pipe_cleanup(target: CleanupTarget) -> Result<(), FreeBsdError> {
        let Some(slot) = cleanup_handle()
            .admission
            .acquire_bounded(CleanupKind::Pipe, CLEANUP_ADMISSION_WAIT)
        else {
            return Err(FreeBsdError::LimitExceeded(
                "lingering pipe cleanup queue full",
            ));
        };
        let job = CleanupJob {
            target,
            _slot: slot,
        };
        match send_cleanup_job(job) {
            Ok(()) => Ok(()),
            Err(job) => {
                drop(job);
                Err(FreeBsdError::System(io::Error::other(
                    "cleanup worker unavailable",
                )))
            }
        }
    }

    fn enqueue_cleanup_job(
        job: CleanupJob,
        pipes: &mut Vec<OwnedPipe>,
        children: &mut Vec<OwnedChild>,
    ) {
        let CleanupJob {
            target,
            _slot: slot,
        } = job;
        match target {
            CleanupTarget::DrainStdout(pipe) => pipes.push(OwnedPipe {
                source: PipeSource::Stdout(pipe),
                _slot: slot,
            }),
            CleanupTarget::DrainStderr(pipe) => pipes.push(OwnedPipe {
                source: PipeSource::Stderr(pipe),
                _slot: slot,
            }),
            CleanupTarget::Reap(child, kill_group) => children.push(OwnedChild {
                child,
                kill_group,
                _slot: slot,
            }),
        }
    }

    #[allow(unsafe_code, clippy::zombie_processes)]
    fn cleanup_worker(rx: Receiver<CleanupJob>) {
        let mut pipes: Vec<OwnedPipe> = Vec::new();
        let mut children: Vec<OwnedChild> = Vec::new();
        let mut scratch = [0_u8; 4096];
        loop {
            loop {
                match rx.try_recv() {
                    Ok(job) => enqueue_cleanup_job(job, &mut pipes, &mut children),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }

            let mut index = 0;
            while index < children.len() {
                match children[index].child.try_wait() {
                    Ok(Some(_)) => {}
                    Err(err) if try_wait_error_discards(&err) => {}
                    // Retryable (`EINTR` / any other error): RETAIN
                    // the child — only `ECHILD` proves it already
                    // reaped and may be discarded.
                    Err(_) => {
                        index += 1;
                        continue;
                    }
                    Ok(None) => {
                        index += 1;
                        continue;
                    }
                }
                children.swap_remove(index);
            }

            if pipes.is_empty() && children.is_empty() {
                // Fully idle: block cleanly on `recv()` — ZERO idle
                // wakeups (no 25ms polling while nothing is tracked).
                match rx.recv() {
                    Ok(job) => enqueue_cleanup_job(job, &mut pipes, &mut children),
                    Err(_) => return,
                }
                continue;
            }
            if pipes.is_empty() {
                // Children tracked but no pipes: bounded slices so
                // pending children are re-polled promptly (the ONLY
                // place `recv_timeout` is used). Never block on a
                // child indefinitely here.
                match rx.recv_timeout(CLEANUP_WAIT_SLICE) {
                    Ok(job) => enqueue_cleanup_job(job, &mut pipes, &mut children),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                continue;
            }

            let mut fds: Vec<libc::pollfd> = pipes
                .iter()
                .map(|pipe| libc::pollfd {
                    fd: pipe.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                })
                .collect();
            // SAFETY: `fds` is a live slice of initialized pollfd entries for
            // descriptors owned by `pipes`; poll only observes them.
            let rc = unsafe {
                libc::poll(
                    fds.as_mut_ptr(),
                    fds.len() as libc::nfds_t,
                    CLEANUP_POLL_TIMEOUT_MS,
                )
            };
            if rc > 0 {
                let mut index = 0;
                while index < pipes.len() {
                    if fds[index].revents == 0 {
                        index += 1;
                        continue;
                    }
                    let read = pipes[index].read_scratch(&mut scratch);
                    let remove = match read {
                        Ok(0) => true,
                        Ok(_) => false,
                        Err(err) => {
                            err.kind() != io::ErrorKind::Interrupted
                                && err.kind() != io::ErrorKind::WouldBlock
                        }
                    };
                    if remove {
                        pipes.remove(index);
                        fds.remove(index);
                        continue;
                    }
                    index += 1;
                }
            } else if rc < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// Whether a `try_wait()` error proves the child was already
    /// reaped and its handle may be discarded: ONLY `ECHILD`.
    /// `EINTR` and every other (retryable) error RETAIN the child
    /// so a zombie is never leaked on a transient failure.
    pub(super) fn try_wait_error_discards(err: &io::Error) -> bool {
        err.raw_os_error() == Some(libc::ECHILD)
    }

    /// `true` while `child` must be retained (still running, or a
    /// retryable `try_wait()` error); `false` only for an exited
    /// child or an `ECHILD`-discardable error.
    fn child_still_unreaped(child: &mut Child) -> bool {
        match child.try_wait() {
            Ok(Some(_)) => false,
            Ok(None) => true,
            Err(err) if try_wait_error_discards(&err) => false,
            Err(_) => true,
        }
    }

    fn reap_bounded(mut child: Child, kill_group: bool, admission: ReaperAdmissionGuard) {
        let reap_deadline = Instant::now() + REAP_GRACE;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return,
                Err(err) if try_wait_error_discards(&err) => return,
                Err(_) => {
                    // Retryable: RETAIN — keep polling until the
                    // grace deadline, then hand to `submit_reap`.
                    if Instant::now() >= reap_deadline {
                        submit_reap(child, kill_group, admission);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(None) => {
                    if Instant::now() >= reap_deadline {
                        submit_reap(child, kill_group, admission);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
    }

    /// Hands a timed-out child to the cleanup worker without ever
    /// dropping it unreaped, with *finite* admission: at most
    /// [`CLEANUP_REAP_ADMISSION_TOTAL`] is spent waiting for a cleanup
    /// slot (polling `try_wait()` in between). If every slot stays busy
    /// past that budget, admission falls back to a bounded synchronous
    /// reap ([`REAP_FALLBACK_GRACE`]); a SIGKILLed child normally exits
    /// well inside it. Only a child stuck in uninterruptible sleep can
    /// outlive the fallback — for that last case a single dedicated
    /// reaper thread owns the `Child` until it exits, so the caller
    /// never loops indefinitely and the child is never dropped unreaped.
    /// Children reach this path only after `SIGKILL`, so they normally
    /// exit immediately.
    fn submit_reap(mut child: Child, kill_group: bool, admission: ReaperAdmissionGuard) {
        let admission_deadline = Instant::now() + CLEANUP_REAP_ADMISSION_TOTAL;
        loop {
            if let Some(slot) = cleanup_handle()
                .admission
                .acquire_bounded(CleanupKind::Child, CLEANUP_REAP_ADMISSION_WAIT)
            {
                let job = CleanupJob {
                    target: CleanupTarget::Reap(child, kill_group),
                    _slot: slot,
                };
                if let Err(job) = send_cleanup_job(job) {
                    let CleanupJob {
                        target,
                        _slot: slot,
                    } = job;
                    drop(slot);
                    if let CleanupTarget::Reap(child, kill_group) = target {
                        reap_synchronous_fallback(child, kill_group, admission);
                    }
                }
                // Success (or clean fallback): `admission` drops
                // here, releasing its reservation; the child is
                // now owned by the bounded cleanup worker.
                return;
            }
            match child.try_wait() {
                Ok(Some(_)) => return,
                Err(err) if try_wait_error_discards(&err) => return,
                // Retryable errors RETAIN the child (loop polls
                // until the admission deadline, then falls back).
                Err(_) | Ok(None) => {}
            }
            if Instant::now() >= admission_deadline {
                reap_synchronous_fallback(child, kill_group, admission);
                return;
            }
        }
    }

    /// Polls `try_wait` for at most `grace`; returns `true` when the
    /// child exited (or was `ECHILD`-discarded) within the window.
    /// Retryable errors keep polling until the deadline and return
    /// `false` so the caller queues the still-owned child.
    fn reap_poll_bounded(child: &mut Child, grace: Duration) -> bool {
        let reap_deadline = Instant::now() + grace;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return true,
                Err(err) if try_wait_error_discards(&err) => return true,
                Err(_) | Ok(None) => {}
            }
            if Instant::now() >= reap_deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Global queue of children that outlived every bounded reap
    /// grace, drained by ONE persistent dedicated reaper thread.
    /// Admission is gated BEFORE spawn (`acquire_reaper_admission`):
    /// an atomic RAII [`ReaperAdmissionGuard`] reservation is
    /// taken under the queue mutex, so
    /// `queue.len() + reserved_in_flight` NEVER exceeds
    /// [`MAX_REAPER_QUEUE`] — concurrent callers cannot
    /// oversubscribe the queue. Every in-flight spawned command
    /// holds one reservation; on timeout the guard converts
    /// directly into the queued entry under the same mutex
    /// (`reserved_in_flight -= 1; queue.push_back(child)`), and
    /// on clean exit its `Drop` releases the reservation.
    /// Enqueue NEVER drops an unreaped `Child` or blocks on
    /// `oldest.wait()`.
    pub(super) const MAX_REAPER_QUEUE: usize = 64;

    /// A queued unreaped child plus its signalling class:
    /// `kill_group == false` for direct-only children
    /// (`CloseLingeringPipes` / direct-only capture errors), which
    /// must only ever receive `SIGKILL` at the direct PID, never
    /// `killpg`.
    pub(super) struct QueuedReaperChild {
        pub(super) child: Child,
        /// Signalling class recorded at queue time; consulted
        /// before any reaper-side signal is ever issued.
        #[allow(dead_code)]
        pub(super) kill_group: bool,
    }

    /// Reaper queue state behind ONE mutex: queued unreaped
    /// children, RAII in-flight reservations
    /// (`reserved_in_flight`), and whether the persistent reaper
    /// thread is running. Keeping the reservation count inside
    /// this mutex makes admission + conversion atomic.
    pub(super) struct ReapQueueState {
        pub(super) queue: VecDeque<QueuedReaperChild>,
        pub(super) reserved_in_flight: usize,
        pub(super) reaper_running: bool,
        /// Test-only shutdown flag, guarded by this state's mutex
        /// (the same mutex the condvar waits on) so `shutdown_and_join`
        /// cannot set it between the worker's check and its
        /// `condvar.wait(state)` — no lost wakeup.
        #[cfg(test)]
        pub(super) shutdown: bool,
    }

    /// RAII reaper-admission reservation: incremented atomically
    /// under the queue mutex at acquisition, released on `Drop`
    /// (clean exit), or converted into a queued entry on timeout
    /// via [`ReaperAdmissionGuard::into_queued_child`].
    pub(super) struct ReaperAdmissionGuard {
        controller: ReaperController,
        active: bool,
    }

    impl ReaperAdmissionGuard {
        /// Converts this reservation directly into a queued entry
        /// under the SAME queue mutex (`reserved_in_flight -= 1;
        /// queue.push_back(child)`), strictly preserving
        /// `queue.len() + reserved_in_flight <= MAX_REAPER_QUEUE`
        /// at every instant. Exited queued children are swept
        /// first (only `ECHILD` discards a handle).
        pub(super) fn into_queued_child(mut self, queued: QueuedReaperChild) {
            let needs_spawn = {
                let mut state = self
                    .controller
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state
                    .queue
                    .retain_mut(|q| child_still_unreaped(&mut q.child));
                state.reserved_in_flight = state.reserved_in_flight.saturating_sub(1);
                self.active = false;
                state.queue.push_back(queued);
                !state.reaper_running
            };
            self.controller.inner.condvar.notify_all();
            if needs_spawn {
                self.controller.ensure_reaper_thread();
            }
        }
    }

    impl Drop for ReaperAdmissionGuard {
        fn drop(&mut self) {
            if !self.active {
                return;
            }
            self.active = false;
            let needs_spawn = {
                let mut state = self
                    .controller
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.reserved_in_flight = state.reserved_in_flight.saturating_sub(1);
                !state.reaper_running && !state.queue.is_empty()
            };
            // Retry spawning the reaper on every guard drop while
            // queued children remain (e.g. after a transient
            // spawn failure left `reaper_running == false`).
            if needs_spawn {
                self.controller.ensure_reaper_thread();
            }
        }
    }

    /// Test-only after-exit hook type: invoked with the exited
    /// status code when `try_wait()` observes a child exit. See
    /// `ReaperControllerInner::after_exit_hook`.
    #[cfg(test)]
    type AfterExitHook = Arc<dyn Fn(Option<i32>) + Send + Sync>;

    /// Owns ALL reaper state: the queue mutex, the condvar signaled
    /// when a child is enqueued (the reaper thread blocks on it with
    /// ZERO wakeups/sec while the queue is empty), and the spawn
    /// lock serializing reaper-thread spawn attempts so the single
    /// persistent reaper starts exactly once (a failed spawn under
    /// transient `EAGAIN`/`RLIMIT_NPROC` is retried by the next
    /// caller via `eager_reaper_sweep`). Production code uses the
    /// process-wide `REAPER` instance; the spawn-failure unit test
    /// constructs a fresh `ReaperController::new()` so it never
    /// depends on whether an earlier test in the same process
    /// already started the global reaper thread. The inner state is
    /// behind an `Arc` so the (never-exiting) reaper thread and
    /// every [`ReaperAdmissionGuard`] can own a clone.
    #[derive(Clone)]
    pub(super) struct ReaperController {
        inner: Arc<ReaperControllerInner>,
    }

    pub(super) struct ReaperControllerInner {
        queue: Mutex<ReapQueueState>,
        /// Signaled when a child is enqueued.
        condvar: Condvar,
        /// Serializes reaper-thread spawn attempts.
        spawn_lock: Mutex<()>,
        #[cfg(test)]
        force_spawn_failure: std::sync::atomic::AtomicBool,
        /// Test-only join handle for the worker thread, so tests can
        /// join it instead of leaving a detached thread behind.
        #[cfg(test)]
        worker_handle: Mutex<Option<std::thread::JoinHandle<()>>>,
        /// Test-only one-shot hook invoked in
        /// `run_command_permitted_with_controller` immediately AFTER
        /// admission is acquired and BEFORE the deadline re-check;
        /// it returns the effective deadline to check. This lets a
        /// test expire the deadline deterministically at exactly that
        /// point (after the reservation exists) instead of racing a
        /// wall-clock budget against admission latency.
        #[cfg(test)]
        after_admission_hook: Mutex<Option<Arc<dyn Fn() -> Instant + Send + Sync>>>,
        /// Test-only one-shot hook invoked in
        /// `run_command_permitted_with_controller` right when
        /// `try_wait()` observes `Ok(Some(status))`, with the
        /// exited status code. This lets a test run a fast child
        /// that genuinely completes, then deterministically push
        /// completion past the deadline before the final
        /// post-completion deadline check, instead of racing a
        /// wall-clock budget against child scheduling — or
        /// killing a still-running child mid-sleep.
        #[cfg(test)]
        after_exit_hook: Mutex<Option<AfterExitHook>>,
    }

    impl ReaperController {
        pub(super) fn new() -> Self {
            Self {
                inner: Arc::new(ReaperControllerInner {
                    queue: Mutex::new(ReapQueueState {
                        queue: VecDeque::new(),
                        reserved_in_flight: 0,
                        reaper_running: false,
                        #[cfg(test)]
                        shutdown: false,
                    }),
                    condvar: Condvar::new(),
                    spawn_lock: Mutex::new(()),
                    #[cfg(test)]
                    force_spawn_failure: std::sync::atomic::AtomicBool::new(false),
                    #[cfg(test)]
                    worker_handle: Mutex::new(None),
                    #[cfg(test)]
                    after_admission_hook: Mutex::new(None),
                    #[cfg(test)]
                    after_exit_hook: Mutex::new(None),
                }),
            }
        }

        pub(super) fn reap_queue(&self) -> &Mutex<ReapQueueState> {
            &self.inner.queue
        }

        /// Installs the one-shot after-admission hook on THIS
        /// controller (consumed by the next permitted command run
        /// on it). See `after_admission_hook`.
        #[cfg(test)]
        pub(super) fn set_after_admission_hook(
            &self,
            hook: Arc<dyn Fn() -> Instant + Send + Sync>,
        ) {
            *self
                .inner
                .after_admission_hook
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hook);
        }

        #[cfg(test)]
        fn take_after_admission_hook(&self) -> Option<Arc<dyn Fn() -> Instant + Send + Sync>> {
            self.inner
                .after_admission_hook
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
        }

        /// Installs the one-shot after-exit hook on THIS
        /// controller (consumed when the next permitted command
        /// run on it observes its child exit). See
        /// `after_exit_hook`.
        #[cfg(test)]
        pub(super) fn set_after_exit_hook(&self, hook: AfterExitHook) {
            *self
                .inner
                .after_exit_hook
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hook);
        }

        #[cfg(test)]
        fn take_after_exit_hook(&self) -> Option<AfterExitHook> {
            self.inner
                .after_exit_hook
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
        }

        /// Arms a one-shot forced spawn failure on THIS controller
        /// (consumed by the next spawn attempt on it).
        #[cfg(test)]
        pub(super) fn set_force_reaper_spawn_failure(&self) {
            self.inner
                .force_spawn_failure
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }

        /// Number of still-unreaped children currently queued.
        #[cfg(test)]
        pub(super) fn reaper_queue_len(&self) -> usize {
            self.reap_queue()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .queue
                .len()
        }

        /// Number of in-flight admission reservations currently held.
        #[cfg(test)]
        pub(super) fn reaper_reserved_in_flight(&self) -> usize {
            self.reap_queue()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .reserved_in_flight
        }

        /// Test-only clean shutdown for an isolated controller:
        /// sets the shutdown flag under the queue mutex (the same
        /// mutex the condvar waits on), wakes the worker via the
        /// condvar, and joins it. Setting the flag under that mutex
        /// means the worker either observes `shutdown` before it
        /// waits, or is already blocked in `condvar.wait` and is
        /// woken by the `notify_all` — no lost wakeup. Callers must
        /// drain/kill any remaining test children first — the worker
        /// only exits once its queue is empty, so it never drops an
        /// unreaped `Child`. Idempotent and a no-op when no worker
        /// was ever spawned.
        #[cfg(test)]
        pub(super) fn shutdown_and_join(&self) {
            {
                let mut state = self
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.shutdown = true;
                self.inner.condvar.notify_all();
            }
            let handle = self
                .inner
                .worker_handle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(handle) = handle {
                let _ = handle.join();
            }
            let mut state = self
                .reap_queue()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.reaper_running = false;
        }
    }

    /// Process-wide production reaper controller.
    static REAPER: OnceLock<ReaperController> = OnceLock::new();

    pub(super) fn reaper() -> &'static ReaperController {
        REAPER.get_or_init(ReaperController::new)
    }

    pub(super) fn reap_queue() -> &'static Mutex<ReapQueueState> {
        reaper().reap_queue()
    }

    /// Admission gate run BEFORE spawning any child: eager-reap
    /// exited orphans, then atomically (under the queue mutex)
    /// fail closed if `queue.len() + reserved_in_flight` is at
    /// capacity, otherwise increment `reserved_in_flight`. Before
    /// returning `Ok`, if the reaper thread is not already live it
    /// is spawned RIGHT HERE — even when the queue is empty — so
    /// the single condvar-waiting reaper thread (which blocks with
    /// zero CPU/wakeups while idle and never exits) is ALREADY
    /// live before `cmd.spawn()` can run. If that spawn fails,
    /// admission fails closed: the reservation is rolled back and
    /// NO child is ever spawned by the caller. Concurrent callers
    /// can NEVER exceed [`MAX_REAPER_QUEUE`] reservations + queued
    /// children, and no child is spawned without a reservation
    /// and a live reaper owner. The entry sweep here is
    /// drain-only (no spawn attempt), so admission makes exactly
    /// one spawn attempt and a failure is never masked by a
    /// second immediate retry inside the same call.
    impl ReaperController {
        pub(super) fn acquire_reaper_admission(
            &self,
        ) -> Result<ReaperAdmissionGuard, FreeBsdError> {
            let _ = self.drain_reap_queue_sync();
            let needs_spawn = {
                let mut state = self
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if state.queue.len() + state.reserved_in_flight >= MAX_REAPER_QUEUE {
                    return Err(FreeBsdError::LimitExceeded("reaper queue at capacity"));
                }
                state.reserved_in_flight += 1;
                !state.reaper_running
            };
            if needs_spawn && !self.ensure_reaper_thread_for_admission() {
                // Fail closed WITHOUT spawning any child: roll the
                // reservation back under the queue mutex. Any
                // pre-queued child stays queued (never dropped
                // unreaped) for the next admission retry, which
                // re-ensures the reaper thread.
                let mut state = self
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.reserved_in_flight = state.reserved_in_flight.saturating_sub(1);
                return Err(FreeBsdError::System(io::Error::other(
                    "reaper thread spawn failed",
                )));
            }
            Ok(ReaperAdmissionGuard {
                controller: self.clone(),
                active: true,
            })
        }

        /// One synchronous non-blocking drain pass over the queue:
        /// `try_wait`s every queued handle, dropping only exited ones.
        /// Called whenever a new child arrives so previously-queued
        /// unreaped children are retried even if the reaper thread could
        /// not be spawned.
        fn drain_reap_queue_sync(&self) -> bool {
            // Bounded locked scan: the queue cap (`MAX_REAPER_QUEUE`)
            // bounds the handles scanned and lock hold time. Returns
            // whether any still-running children remain queued.
            let mut state = self
                .reap_queue()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Retain on retryable `try_wait` errors (`EINTR` etc.);
            // discard only exited or `ECHILD` handles.
            state
                .queue
                .retain_mut(|queued| child_still_unreaped(&mut queued.child));
            !state.queue.is_empty()
        }

        /// Eager reaper guarantee invoked on EVERY command entry: one
        /// bounded synchronous `try_wait` sweep over every queued entry
        /// (so exited children are reaped even if the reaper thread
        /// never spawned), plus a LAZY reaper-spawn retry when the queue
        /// is non-empty. Admission itself separately guarantees the
        /// reaper thread is live before any child spawn (see
        /// `acquire_reaper_admission`); a healthy command with an empty
        /// queue never polls here.
        fn eager_reaper_sweep(&self) {
            if self.drain_reap_queue_sync() {
                self.ensure_reaper_thread();
            }
        }

        /// Attempts to spawn the single persistent reaper thread under
        /// this controller's spawn lock, returning `true` iff live
        /// when this returns. With `force_even_if_queue_empty == false`
        /// the spawn is LAZY: an empty queue returns `false` without
        /// attempting a spawn. With `true` (admission) the thread is
        /// spawned even for an empty queue, so a successful admission
        /// guarantees a live condvar-waiting reaper owner exists BEFORE
        /// any child is spawned. `reaper_running` is set ONLY after
        /// `thread::Builder::spawn` succeeds, while the spawn lock is
        /// still held: concurrent acquirers either observe the flag
        /// after a real spawn, or block on the spawn lock and then
        /// re-check the flag — never an optimistic `true` for a thread
        /// that does not exist yet.
        fn ensure_reaper_thread_inner(&self, force_even_if_queue_empty: bool) -> bool {
            let _spawn_guard = self
                .inner
                .spawn_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            {
                let state = self
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if state.reaper_running {
                    return true;
                }
                #[cfg(test)]
                if state.shutdown {
                    return false;
                }
                if !force_even_if_queue_empty && state.queue.is_empty() {
                    return false;
                }
            }
            #[cfg(test)]
            let forced_failure = self
                .inner
                .force_spawn_failure
                .swap(false, std::sync::atomic::Ordering::SeqCst);
            #[cfg(not(test))]
            let forced_failure = false;
            let spawned = if forced_failure {
                Err(io::Error::other("forced reaper spawn failure"))
            } else {
                std::thread::Builder::new()
                    .name("vaeljs-freebsd-reaper".to_owned())
                    .spawn({
                        let thread_controller = self.clone();
                        move || {
                            let controller = thread_controller;
                            loop {
                                let mut state = controller
                                    .reap_queue()
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                // Test-only shutdown: checked while
                                // holding the queue mutex, right
                                // before the condvar wait below, and
                                // `shutdown_and_join` sets the flag
                                // under that same mutex — so the flag
                                // cannot flip between this check and
                                // the wait (no lost wakeup). Exit only
                                // once the queue is empty, so no queued
                                // child is ever dropped unreaped.
                                #[cfg(test)]
                                if state.shutdown && state.queue.is_empty() {
                                    state.reaper_running = false;
                                    break;
                                }
                                #[cfg(test)]
                                let wait_when_empty = state.queue.is_empty() && !state.shutdown;
                                #[cfg(not(test))]
                                let wait_when_empty = state.queue.is_empty();
                                if wait_when_empty {
                                    // Idle: block cleanly with ZERO wakeups/sec
                                    // until an enqueue signals the condvar.
                                    let _guard = controller
                                        .inner
                                        .condvar
                                        .wait(state)
                                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                                    continue;
                                }
                                // Retain on still-running and on retryable
                                // `try_wait` errors; discard only exited or
                                // `ECHILD` handles.
                                state
                                    .queue
                                    .retain_mut(|queued| child_still_unreaped(&mut queued.child));
                                if state.queue.is_empty() {
                                    drop(state);
                                    continue;
                                }
                                // Still-running (D-state) children: bounded
                                // 20ms condvar wait, then sweep again. Enqueues
                                // notify and wake this early.
                                let (guard, _) = controller
                                    .inner
                                    .condvar
                                    .wait_timeout(state, Duration::from_millis(20))
                                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                                drop(guard);
                            }
                        }
                    })
            };
            match spawned {
                Ok(handle) => {
                    // Test-only: keep the handle so tests can join
                    // the worker on shutdown (zero production cost —
                    // the handle is dropped/detached in production).
                    #[cfg(test)]
                    {
                        *self
                            .inner
                            .worker_handle
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(handle);
                    }
                    #[cfg(not(test))]
                    {
                        // Detach: dropping the handle leaves the
                        // production thread running.
                        drop(handle);
                    }
                    // Thread creation succeeded: only NOW publish
                    // `reaper_running = true` (still under the spawn
                    // lock), so any observer of the flag is guaranteed
                    // a live thread. In production the detached thread
                    // blocks on `condvar` while the queue is empty and
                    // never exits.
                    let mut state = self
                        .reap_queue()
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.reaper_running = true;
                    true
                }
                Err(_) => {
                    // Thread creation failed: do NOT leave
                    // `reaper_running = true`. Reset it under the queue
                    // mutex, run one brief local non-blocking `try_wait`
                    // sweep (reaping already-exited children right
                    // away), and let every subsequent guard drop /
                    // admission check retry the spawn while the queue
                    // is non-empty. Queued children STAY queued (never
                    // dropped unreaped).
                    {
                        let mut state = self
                            .reap_queue()
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.reaper_running = false;
                    }
                    let _ = self.drain_reap_queue_sync();
                    false
                }
            }
        }

        /// Lazily ensures the reaper thread is running when the queue
        /// is non-empty (used on enqueue / guard drop and by the entry
        /// sweeps, where a child may already be queued). Admission
        /// uses `ensure_reaper_thread_for_admission` instead, which
        /// spawns even for an empty queue BEFORE any child exists.
        fn ensure_reaper_thread(&self) {
            let _ = self.ensure_reaper_thread_inner(false);
        }

        /// Ensures the single persistent condvar-waiting reaper thread
        /// is ALREADY live, spawning it even when the queue is empty.
        /// Returns `true` iff the thread is live on return; `false`
        /// iff `thread::Builder::spawn` failed, in which case no
        /// admission is granted and the caller must not spawn a child.
        fn ensure_reaper_thread_for_admission(&self) -> bool {
            self.ensure_reaper_thread_inner(true)
        }
    }

    /// Admission on the process-wide controller (test-only wrapper;
    /// production callers use `ReaperController::acquire_reaper_admission`
    /// on their controller directly).
    #[cfg(test)]
    pub(super) fn acquire_reaper_admission() -> Result<ReaperAdmissionGuard, FreeBsdError> {
        reaper().acquire_reaper_admission()
    }

    /// Eager sweep on the process-wide controller (production path).
    fn eager_reaper_sweep() {
        reaper().eager_reaper_sweep();
    }

    /// Retains a still-running `child` in the global reaper queue:
    /// synchronously drains previously-queued handles, then ALWAYS
    /// pushes the child (never dropped unreaped, never a blocking
    /// `oldest.wait()`), then ensures the periodic reaper thread
    /// is running (spawned LAZILY, only once a child is actually
    /// enqueued into a non-empty queue). Even when thread spawn
    /// fails the handle stays queued and the next non-empty sweep
    /// retries the spawn. `kill_group` is stored alongside the
    /// child AND consulted here: the (already-killed) child is
    /// re-signalled exactly once on enqueue — group children via
    /// `killpg`, direct-only children (`kill_group == false`,
    /// `CloseLingeringPipes` / capture errors) ONLY via
    /// `Child::kill()` at the direct PID, never `killpg`.
    #[allow(unsafe_code)]
    pub(super) fn queue_unreaped_child(
        mut child: Child,
        kill_group: bool,
        admission: ReaperAdmissionGuard,
    ) {
        if kill_group {
            // SAFETY: `child.id()` is the process-group id
            // established by `configure_group` (`process_group(0)`)
            // and the child is still unreaped (its PID/group cannot
            // have been recycled); `killpg` only signals that group.
            unsafe {
                libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
            }
        } else {
            // Direct-only: SIGKILL the direct PID, never the group.
            let _ = child.kill();
        }
        // CONVERT the caller's reservation directly into the
        // queued entry under the same queue mutex (never dropped
        // unreaped, never a blocking `oldest.wait()`).
        admission.into_queued_child(QueuedReaperChild { child, kill_group });
    }

    /// Bounded synchronous reap used when cleanup admission is
    /// saturated. If the child outlives the grace period
    /// (uninterruptible-sleep last resort), ownership moves into the
    /// GLOBAL reaper queue above (periodic drain thread + synchronous
    /// drain on every new arrival) instead of being dropped
    /// unreaped when a bounded poll, a thread-spawn failure, or a
    /// reaper cap would otherwise exhaust the retries.
    fn reap_synchronous_fallback(
        mut child: Child,
        kill_group: bool,
        admission: ReaperAdmissionGuard,
    ) {
        if reap_poll_bounded(&mut child, REAP_FALLBACK_GRACE) {
            // Clean reap: `admission` drops, releasing reservation.
            return;
        }
        queue_unreaped_child(child, kill_group, admission);
    }

    /// Signals only the direct child process (never its process group) and
    /// reaps it with a bounded non-blocking poll. The queued
    /// remainder (if any) carries `kill_group == false`, so no
    /// reaper path ever `killpg`s a direct-only child.
    fn terminate_direct(mut child: Child, admission: ReaperAdmissionGuard) {
        let _ = child.kill();
        reap_bounded(child, false, admission);
    }

    /// Terminates a child after a capture or setup error, limiting signals to
    /// the direct PID under [`PostExitPolicy::CloseLingeringPipes`] so a daemon
    /// started in the same process group is never killed.
    fn terminate_capture_error(
        child: Child,
        post_exit: PostExitPolicy,
        admission: ReaperAdmissionGuard,
    ) {
        if post_exit == PostExitPolicy::CloseLingeringPipes {
            terminate_direct(child, admission);
        } else {
            terminate(child, admission);
        }
    }

    /// Kills the child's process group and reaps the direct child with a
    /// bounded non-blocking poll so timeout cleanup cannot block indefinitely.
    /// A child that still has not exited when the caller grace expires is handed
    /// to the cleanup worker to reap non-blockingly.
    #[allow(unsafe_code)]
    fn terminate(mut child: Child, admission: ReaperAdmissionGuard) {
        // SAFETY: `Child::id()` is the process-group id established by
        // `configure_group` (`process_group(0)`), and `killpg` only sends a
        // signal to that group.
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
        // Also SIGKILL the direct PID (idempotent) and queue any
        // unreaped remainder with `kill_group == true` — the group
        // was already signalled above, exactly once.
        let _ = child.kill();
        reap_bounded(child, true, admission);
    }

    #[allow(unsafe_code)]
    fn set_nonblocking(fd: RawFd) -> io::Result<()> {
        // SAFETY: `fd` is an open pipe descriptor owned by the child handle;
        // `F_GETFL`/`F_SETFL` only query and update file status flags.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: same live descriptor; `flags | O_NONBLOCK` is valid flags.
        let rc = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[allow(unsafe_code)]
    fn poll_readable(fds: &mut [libc::pollfd], timeout_ms: i32) -> io::Result<()> {
        // SAFETY: `fds` is a live mutable slice of initialized `pollfd` entries.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout_ms) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn poll_timeout_ms(deadline: Instant, now: Instant) -> i32 {
        let remaining = deadline.saturating_duration_since(now);
        if remaining.is_zero() {
            return 0;
        }
        let millis = remaining.min(POLL_SLICE).as_millis().max(1);
        i32::try_from(millis).unwrap_or(1)
    }

    struct PipeCapture<R> {
        reader: R,
        buf: Vec<u8>,
        max_bytes: usize,
        too_large: &'static str,
        done: bool,
        eof: bool,
    }

    impl<R: io::Read + AsRawFd> PipeCapture<R> {
        fn new(reader: R, max_bytes: usize, too_large: &'static str) -> Self {
            Self {
                reader,
                buf: Vec::new(),
                max_bytes,
                too_large,
                done: false,
                eof: false,
            }
        }

        fn pollfd(&self) -> libc::pollfd {
            libc::pollfd {
                fd: if self.done {
                    -1
                } else {
                    self.reader.as_raw_fd()
                },
                events: libc::POLLIN,
                revents: 0,
            }
        }

        fn drain(&mut self, deadline: Instant) -> Result<(), FreeBsdError> {
            if self.done {
                return Ok(());
            }
            let mut chunk = [0_u8; READ_CHUNK_BYTES];
            loop {
                if Instant::now() >= deadline {
                    return Ok(());
                }
                match self.reader.read(&mut chunk) {
                    Ok(0) => {
                        self.done = true;
                        self.eof = true;
                        return Ok(());
                    }
                    Ok(n) => {
                        let remaining = self.max_bytes.saturating_sub(self.buf.len());
                        if n > remaining {
                            self.buf.extend_from_slice(&chunk[..remaining]);
                            self.done = true;
                            return Err(FreeBsdError::LimitExceeded(self.too_large));
                        }
                        self.buf.extend_from_slice(&chunk[..n]);
                    }
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                    Err(err) => {
                        self.done = true;
                        return Err(FreeBsdError::System(err));
                    }
                }
            }
        }

        fn into_string_and_reader(self) -> (Result<String, FreeBsdError>, Option<R>) {
            let reader = if self.eof { None } else { Some(self.reader) };
            let text = String::from_utf8(self.buf)
                .map_err(|_| FreeBsdError::InvalidFormat("command output is not valid UTF-8"));
            (text, reader)
        }

        fn into_reader_if_open(self) -> Option<R> {
            if self.eof { None } else { Some(self.reader) }
        }
    }

    type CapturedPipes = (
        Option<PipeCapture<ChildStdout>>,
        PipeCapture<ChildStderr>,
        Child,
        ReaperAdmissionGuard,
    );

    fn inert_pollfd() -> libc::pollfd {
        libc::pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        }
    }

    fn spawn_captured(
        cmd: &mut Command,
        max_bytes: usize,
        too_large: &'static str,
        post_exit: PostExitPolicy,
        admission: ReaperAdmissionGuard,
    ) -> Result<CapturedPipes, FreeBsdError> {
        cmd.stdin(Stdio::null());
        if post_exit == PostExitPolicy::CloseLingeringPipes {
            cmd.stdout(Stdio::null());
        } else {
            cmd.stdout(Stdio::piped());
        }
        cmd.stderr(Stdio::piped());
        configure_group(cmd);
        let mut child = cmd.spawn()?;
        let Some(stderr) = child.stderr.take() else {
            terminate_capture_error(child, post_exit, admission);
            return Err(FreeBsdError::System(io::Error::other(
                "child output pipe missing",
            )));
        };
        if let Err(err) = set_nonblocking(stderr.as_raw_fd()) {
            terminate_capture_error(child, post_exit, admission);
            return Err(FreeBsdError::System(err));
        }
        let stdout_capture = if post_exit == PostExitPolicy::CloseLingeringPipes {
            None
        } else {
            let Some(stdout) = child.stdout.take() else {
                terminate_capture_error(child, post_exit, admission);
                return Err(FreeBsdError::System(io::Error::other(
                    "child output pipe missing",
                )));
            };
            if let Err(err) = set_nonblocking(stdout.as_raw_fd()) {
                terminate_capture_error(child, post_exit, admission);
                return Err(FreeBsdError::System(err));
            }
            Some(PipeCapture::new(stdout, max_bytes, too_large))
        };
        Ok((
            stdout_capture,
            PipeCapture::new(stderr, max_bytes, too_large),
            child,
            admission,
        ))
    }

    fn drain_both(
        stdout: &mut Option<PipeCapture<ChildStdout>>,
        stderr: &mut PipeCapture<ChildStderr>,
        deadline: Instant,
    ) -> Result<(), FreeBsdError> {
        if let Some(stdout) = stdout.as_mut() {
            stdout.drain(deadline)?;
        }
        stderr.drain(deadline)
    }

    fn poll_streams(
        stdout: &Option<PipeCapture<ChildStdout>>,
        stderr: &PipeCapture<ChildStderr>,
    ) -> [libc::pollfd; 2] {
        let stdout_fd = stdout
            .as_ref()
            .map_or_else(inert_pollfd, |capture| capture.pollfd());
        [stdout_fd, stderr.pollfd()]
    }

    fn streams_done(
        stdout: &Option<PipeCapture<ChildStdout>>,
        stderr: &PipeCapture<ChildStderr>,
    ) -> bool {
        stdout.as_ref().is_none_or(|capture| capture.done) && stderr.done
    }

    fn handoff_readers(
        stdout: Option<ChildStdout>,
        stderr: Option<ChildStderr>,
    ) -> Result<(), FreeBsdError> {
        let mut result = Ok(());
        if let Some(reader) = stdout
            && let Err(error) = submit_pipe_cleanup(CleanupTarget::DrainStdout(reader))
        {
            result = Err(error);
        }
        if let Some(reader) = stderr {
            match submit_pipe_cleanup(CleanupTarget::DrainStderr(reader)) {
                Ok(()) => {}
                Err(error) => {
                    if result.is_ok() {
                        result = Err(error);
                    }
                }
            }
        }
        result
    }

    fn handoff_open_pipes(
        stdout: Option<PipeCapture<ChildStdout>>,
        stderr: PipeCapture<ChildStderr>,
    ) -> Result<(), FreeBsdError> {
        handoff_readers(
            stdout.and_then(PipeCapture::into_reader_if_open),
            stderr.into_reader_if_open(),
        )
    }

    /// Runs `cmd` with piped stdout/stderr bounded to `max_bytes` per stream.
    ///
    /// Pipes are switched to `O_NONBLOCK` and drained with bounded `poll(2)`
    /// slices in the caller thread, checking the deadline on every read so
    /// continuous output still honors the return deadline. For
    /// [`PostExitPolicy::CloseLingeringPipes`], stdout is `/dev/null` and any
    /// stderr pipe still held open after the direct child's clean exit is
    /// handed to a lazy background worker that drains it to EOF, keeping the
    /// read end open so daemons never receive `SIGPIPE`/`EPIPE`.
    ///
    /// If the direct child is still running past `timeout`, the whole process
    /// group is killed and [`FreeBsdError::Timeout`] is returned; a child that
    /// does not exit within the bounded reap grace is handed to the same
    /// background worker for `wait()` so it cannot become a zombie. If the
    /// direct child already exited, its status is authoritative: lingering
    /// pipe holders are never signalled, and `post_exit` decides whether an
    /// incomplete drain is an error or a successful result.
    pub(super) fn run_command(
        cmd: &mut Command,
        max_bytes: usize,
        too_large: &'static str,
        timeout: Duration,
        context: &'static str,
        post_exit: PostExitPolicy,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        // The deadline starts *before* permit acquisition so waiting
        // for a slot counts against the overall command timeout, and
        // acquisition itself is bounded (deadline + waiter cap) so
        // excess callers fail fast instead of piling up threads.
        // Eager reaper sweep at ENTRY, BEFORE permit acquisition
        // (matching `systemd.rs`): exited orphans are reaped and a
        // failed reaper spawn is retried even if this call then
        // waits on / fails to acquire a permit.
        eager_reaper_sweep();
        let deadline = Instant::now() + timeout;
        let _permit = acquire_command_permit(deadline, context)?;
        run_command_permitted(
            cmd, max_bytes, too_large, deadline, context, post_exit, None,
        )
    }

    /// Runs a command bounded by the absolute `deadline` computed by
    /// the caller before any admission wait. Shares the SAME FIFO
    /// ticket queue and permit mechanism as [`run_command`] (used by
    /// the synchronous verbs): the caller WAITS in FIFO order for a
    /// permit — bounded by `deadline` and the waiter cap — instead
    /// of failing immediately on contention. Async front-ends gate
    /// admission separately before entering a blocking worker, but
    /// this std queue is the process-wide backstop; the child is
    /// NEVER spawned when acquisition fails (deadline expiry yields
    /// [`FreeBsdError::Timeout`], a saturated waiter queue yields
    /// [`FreeBsdError::LimitExceeded`]).
    pub(super) fn run_command_with_deadline(
        cmd: &mut Command,
        max_bytes: usize,
        too_large: &'static str,
        deadline: Instant,
        context: &'static str,
        post_exit: PostExitPolicy,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        run_command_with_deadline_abort(
            cmd, max_bytes, too_large, deadline, context, post_exit, None,
        )
    }

    /// Abort-aware variant of [`run_command_with_deadline`]: the
    /// caller's `abort` flag is checked BEFORE the permit is taken,
    /// throughout the FIFO wait, and one final time right before
    /// the child is spawned, so an abort at any pre-spawn point
    /// cancels cleanly without spawning.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_command_with_deadline_abort(
        cmd: &mut Command,
        max_bytes: usize,
        too_large: &'static str,
        deadline: Instant,
        context: &'static str,
        post_exit: PostExitPolicy,
        abort: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        // Eager reaper sweep at ENTRY, BEFORE permit acquisition
        // (matching `run_command` / `systemd.rs`).
        eager_reaper_sweep();
        if Instant::now() >= deadline {
            return Err(FreeBsdError::Timeout(context));
        }
        if abort.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
            return Err(FreeBsdError::Aborted);
        }
        let _permit = acquire_command_permit_abort(deadline, context, abort)?;
        // Final recheck after the FIFO grant, right before spawn
        // (again inside `run_command_permitted`).
        if Instant::now() >= deadline {
            return Err(FreeBsdError::Timeout(context));
        }
        if abort.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
            return Err(FreeBsdError::Aborted);
        }
        run_command_permitted(
            cmd, max_bytes, too_large, deadline, context, post_exit, abort,
        )
    }

    /// Runs a command whose caller already holds a command permit
    /// (acquired by [`run_command`] or [`run_command_with_deadline`]
    /// in this frame). The child is spawned only under that permit.
    /// Production path: the process-wide reaper controller.
    fn run_command_permitted(
        cmd: &mut Command,
        max_bytes: usize,
        too_large: &'static str,
        deadline: Instant,
        context: &'static str,
        post_exit: PostExitPolicy,
        abort: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        run_command_permitted_with_controller(
            reaper(),
            cmd,
            max_bytes,
            too_large,
            deadline,
            context,
            post_exit,
            abort,
        )
    }

    /// [`run_command_permitted`] against an explicit reaper
    /// controller: production passes the process-wide `reaper()`;
    /// tests pass a fresh isolated `ReaperController::new()` so the
    /// reservation counter they assert on starts at exactly 0 and is
    /// unaffected by sibling parallel tests.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_command_permitted_with_controller(
        controller: &ReaperController,
        cmd: &mut Command,
        max_bytes: usize,
        too_large: &'static str,
        deadline: Instant,
        context: &'static str,
        post_exit: PostExitPolicy,
        abort: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        // Every command call: bounded synchronous reap sweep +
        // reaper-spawn retry (see `eager_reaper_sweep`) on THIS
        // controller.
        controller.eager_reaper_sweep();
        // Admission BEFORE the final deadline/abort checks:
        // acquire the atomic RAII reservation first (fail closed
        // at reaper capacity so no unreaped `Child` is ever
        // dropped for lack of a queue slot), THEN re-check the
        // deadline + abort IMMEDIATELY after acquiring the guard,
        // right before `cmd.spawn()` inside `spawn_captured` — a
        // deadline/abort transition during the sweep can never
        // still spawn a service command. On either early return
        // the guard drops cleanly, releasing its reservation.
        let admission = controller.acquire_reaper_admission()?;
        // Test-only deterministic expiry trigger: a hook installed on
        // this controller runs HERE — after admission, before the
        // deadline re-check below — and supplies the effective
        // deadline. Production builds have no hook and always check
        // the caller's real deadline.
        #[cfg(test)]
        let deadline = controller
            .take_after_admission_hook()
            .map_or(deadline, |hook| hook());
        if Instant::now() >= deadline {
            return Err(FreeBsdError::Timeout(context));
        }
        if abort.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
            return Err(FreeBsdError::Aborted);
        }
        let (mut stdout, mut stderr, mut child, admission) =
            spawn_captured(cmd, max_bytes, too_large, post_exit, admission)?;

        let status = loop {
            if let Err(error) = drain_both(&mut stdout, &mut stderr, deadline) {
                // Check the direct child before deciding whether to signal its
                // process group: under the close policy a service script may
                // already have exited cleanly after starting a daemon.
                if post_exit == PostExitPolicy::CloseLingeringPipes {
                    let child_exited = matches!(child.try_wait(), Ok(Some(_)));
                    let handoff = handoff_open_pipes(stdout, stderr);
                    if !child_exited {
                        // Never signal the whole process group here: signal
                        // only the direct child PID so a daemon started in the
                        // same group is never killed on a capture error.
                        terminate_direct(child, admission);
                    }
                    handoff?;
                } else {
                    terminate(child, admission);
                }
                return Err(error);
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    // Test-only deterministic post-exit trigger: a
                    // hook installed on this controller runs HERE —
                    // the child has genuinely exited (try_wait just
                    // observed it) — before the post-exit drain and
                    // the final post-completion deadline check.
                    // Production builds have no hook and no delay.
                    #[cfg(test)]
                    if let Some(hook) = controller.take_after_exit_hook() {
                        hook(status.code());
                    }
                    break status;
                }
                Ok(None) => {}
                Err(error) => {
                    terminate_capture_error(child, post_exit, admission);
                    return Err(FreeBsdError::System(error));
                }
            }
            let now = Instant::now();
            if now >= deadline {
                terminate(child, admission);
                return Err(FreeBsdError::Timeout(context));
            }
            let mut fds = poll_streams(&stdout, &stderr);
            if let Err(error) = poll_readable(&mut fds, poll_timeout_ms(deadline, now)) {
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                terminate_capture_error(child, post_exit, admission);
                return Err(FreeBsdError::System(error));
            }
        };

        // The direct child has exited. Drain any already-buffered output, but
        // stop after a short bounded grace: a descendant that inherited the
        // pipe may keep it open indefinitely. Never signal the process group
        // here: a service command that exited 0 may have just started a daemon
        // in that group which must survive.
        let drain_deadline = std::cmp::min(deadline, Instant::now() + DRAIN_GRACE);
        let mut lingering = false;
        loop {
            if let Err(error) = drain_both(&mut stdout, &mut stderr, drain_deadline) {
                if post_exit == PostExitPolicy::CloseLingeringPipes {
                    handoff_open_pipes(stdout, stderr)?;
                }
                return Err(error);
            }
            if streams_done(&stdout, &stderr) {
                break;
            }
            let now = Instant::now();
            if now >= drain_deadline {
                lingering = true;
                break;
            }
            let mut fds = poll_streams(&stdout, &stderr);
            if let Err(error) = poll_readable(&mut fds, poll_timeout_ms(drain_deadline, now)) {
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(FreeBsdError::System(error));
            }
        }
        if lingering && post_exit == PostExitPolicy::FailOnLingeringPipes {
            return Err(FreeBsdError::Timeout(context));
        }

        let (stdout_result, stdout_reader) = match stdout {
            Some(capture) => capture.into_string_and_reader(),
            None => (Ok(String::new()), None),
        };
        let (stderr_result, stderr_reader) = stderr.into_string_and_reader();
        handoff_readers(stdout_reader, stderr_reader)?;
        let stdout_text = stdout_result?;
        let stderr_text = stderr_result?;

        // A completion that lands at/after the absolute deadline is
        // a timeout, never a success — even if the child itself
        // exited cleanly just before the deadline and the drain
        // pushed completion past it.
        if Instant::now() >= deadline {
            return Err(FreeBsdError::Timeout(context));
        }
        Ok((status.code(), stdout_text, stderr_text))
    }
}

/// RAII guard for a FreeBSD command permit acquired via
/// [`try_acquire_command_permit`]; the permit is released on drop.
#[cfg(unix)]
pub struct CommandPermitGuard {
    _permit: process::CommandPermit<'static>,
}

/// RAII guard for a FreeBSD command permit (non-unix stub).
#[cfg(not(unix))]
pub struct CommandPermitGuard {
    _permit: (),
}

/// Tries to acquire a FreeBSD command permit without blocking.
/// Async front-ends should call this *before* submitting work to a
/// shared worker pool so excess concurrent operations are rejected
/// immediately instead of occupying a pool worker while waiting.
/// Returns `None` when every permit is in use (or queued waiters
/// hold priority).
#[must_use]
pub fn try_acquire_command_permit() -> Option<CommandPermitGuard> {
    #[cfg(unix)]
    {
        process::try_acquire_command_permit().map(|permit| CommandPermitGuard { _permit: permit })
    }
    #[cfg(not(unix))]
    {
        Some(CommandPermitGuard { _permit: () })
    }
}

#[cfg(all(test, unix))]
mod process_tests {
    use std::fs;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::FreeBsdError;
    use super::process::{
        MAX_REAPER_QUEUE, PostExitPolicy, QueuedReaperChild, ReaperController,
        acquire_reaper_admission, queue_unreaped_child, reap_queue, run_command,
        run_command_permitted_with_controller, run_command_with_deadline, try_wait_error_discards,
    };
    use super::try_acquire_command_permit;

    fn process_alive(pid: u32) -> bool {
        Command::new("sh")
            .arg("-c")
            .arg(format!("kill -0 {pid} 2>/dev/null"))
            .status()
            .is_ok_and(|status| status.success())
    }

    #[test]
    fn failed_permit_acquisition_never_spawns_the_child() {
        // Hold all 4 in-process command permits (retrying briefly so
        // a sibling test's in-flight command cannot flake this one),
        // then prove `run_command_with_deadline` shares the SAME FIFO
        // waiting gate as `run_command`: it waits for a permit bounded
        // by its deadline (queueing counts against the timeout) and
        // NEVER spawns the child — the short deadline expires while
        // it waits, yielding Timeout.
        let mut guards = Vec::new();
        let give_up = Instant::now() + Duration::from_secs(5);
        while guards.len() < 4 && Instant::now() < give_up {
            match try_acquire_command_permit() {
                Some(guard) => guards.push(guard),
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        }
        assert_eq!(guards.len(), 4, "could not saturate all command permits");
        let marker = std::env::temp_dir().join(format!(
            "vaeljs-freebsd-never-spawned-{}",
            std::process::id()
        ));
        let _ = fs::remove_file(&marker);
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(format!("touch '{}'; echo spawned", marker.display()));
        let started = Instant::now();
        let err = run_command_with_deadline(
            &mut cmd,
            4096,
            "test output exceeded",
            Instant::now() + Duration::from_millis(300),
            "permit saturation test",
            PostExitPolicy::FailOnLingeringPipes,
        )
        .expect_err("saturated permits must expire by deadline, never spawn");
        assert_eq!(err.code().as_str(), "VAEL_FREEBSD_TIMEOUT");
        assert!(
            matches!(&err, FreeBsdError::Timeout("permit saturation test")),
            "expected Timeout, got {err:?}"
        );
        assert!(
            started.elapsed() >= Duration::from_millis(250),
            "deadline path must WAIT in the FIFO queue, not fail fast: {:?}",
            started.elapsed()
        );
        assert!(
            !marker.exists(),
            "child must never be spawned when permit acquisition fails"
        );
    }

    #[test]
    fn completion_past_the_deadline_returns_timeout_not_success() {
        // Genuinely covers the FINAL post-completion deadline
        // check in `run_command_permitted_with_controller` (the
        // `Instant::now() >= deadline` after the post-exit drain):
        // a fast `echo late` child completes with exit code 0
        // well BEFORE the deadline, and the controller's test-only
        // after-exit hook — invoked right when `try_wait()`
        // observes that exit — sleeps deterministically until
        // 60 ms PAST the deadline. Completion therefore lands
        // after the deadline through post-exit handling, never by
        // killing a still-running child at the deadline (the old
        // `sleep 1` version only exercised the in-loop kill path)
        // and never by racing CPU speed. Removing or mutating
        // the final post-completion check makes this return
        // `Ok((Some(0), ..))`, so `expect_err` fails.
        //
        // The 500 ms budget is generous headroom for the echo
        // child to genuinely exit under a loaded parallel runner
        // before the deadline; the hook then sleeps until
        // deadline + 60 ms, so the past-deadline landing does not
        // depend on how quickly the child happened to run.
        //
        // `CloseLingeringPipes` is deliberate: under
        // `FailOnLingeringPipes` a not-yet-EOF pipe after the
        // hook's sleep would surface as Timeout from the
        // lingering-drain branch BEFORE the final check, masking
        // it. The close policy hands lingering pipes off instead,
        // leaving the final post-completion deadline check as
        // the only Timeout source on this path.
        let controller = ReaperController::new();
        let _reaper_guard = ReaperTestGuard(&controller);
        let started = Instant::now();
        let deadline = started + Duration::from_millis(500);
        // Outer `Some` = hook ran; inner value = `status.code()`
        // the hook observed when `try_wait()` saw the exit.
        let observed_exit = std::sync::Arc::new(std::sync::Mutex::new(None));
        let observed_in_hook = std::sync::Arc::clone(&observed_exit);
        controller.set_after_exit_hook(std::sync::Arc::new(move |code| {
            *observed_in_hook
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(code);
            let past_deadline = deadline + Duration::from_millis(60);
            let now = Instant::now();
            if past_deadline > now {
                std::thread::sleep(past_deadline - now);
            }
        }));
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("echo late");
        let err = run_command_permitted_with_controller(
            &controller,
            &mut cmd,
            4096,
            "test output exceeded",
            deadline,
            "late completion test",
            PostExitPolicy::CloseLingeringPipes,
            None,
        )
        .expect_err("completion past the deadline must not succeed");
        let elapsed = started.elapsed();
        assert_eq!(err.code().as_str(), "VAEL_FREEBSD_TIMEOUT");
        assert!(matches!(
            &err,
            FreeBsdError::Timeout("late completion test")
        ));
        assert_eq!(
            *observed_exit
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            Some(Some(0)),
            "hook must observe the child genuinely exiting 0 \
             (not killed mid-run) before sleeping past the deadline"
        );
        assert!(
            elapsed >= Duration::from_millis(550),
            "return must land past the deadline via the hook's \
             post-exit sleep, not an early kill: {elapsed:?}"
        );
    }

    fn wait_dead(pid: u32) -> bool {
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            if !process_alive(pid) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        !process_alive(pid)
    }

    #[test]
    fn direct_child_exit_with_descendant_holding_stdout_returns_promptly() {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("sleep 30 & echo $!; echo child-done");
        let started = Instant::now();
        let err = run_command(
            &mut cmd,
            4096,
            "test output exceeded",
            Duration::from_secs(5),
            "direct-child-exit test",
            PostExitPolicy::FailOnLingeringPipes,
        )
        .expect_err("descendant holding stdout open must be an explicit error");
        let elapsed = started.elapsed();
        assert_eq!(err.code().as_str(), "VAEL_FREEBSD_TIMEOUT");
        assert!(matches!(
            &err,
            FreeBsdError::Timeout("direct-child-exit test")
        ));
        assert!(
            elapsed < Duration::from_secs(2),
            "command stalled for {elapsed:?}"
        );
    }

    #[test]
    fn exited_service_command_does_not_kill_background_grandchild() {
        let dir =
            std::env::temp_dir().join(format!("vaeljs-freebsd-rc-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let pid_path = dir.join("grandchild.pid");
        let script = format!(
            "sleep 30 & echo $! > '{}'; echo started >&2",
            pid_path.display()
        );
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(&script);
        let (code, stdout, stderr) = run_command(
            &mut cmd,
            4096,
            "test output exceeded",
            Duration::from_secs(5),
            "service start test",
            PostExitPolicy::CloseLingeringPipes,
        )
        .expect("exited service command with lingering daemon must succeed");
        assert_eq!(code, Some(0));
        assert_eq!(stdout, "");
        assert!(stderr.contains("started"));
        let pid: u32 = fs::read_to_string(&pid_path)
            .expect("read pid file")
            .trim()
            .parse()
            .expect("parse pid");
        assert!(
            process_alive(pid),
            "background grandchild {pid} was killed after direct child exited 0"
        );
        let _ = Command::new("sh")
            .arg("-c")
            .arg(format!("kill {pid} 2>/dev/null"))
            .status();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lingering_stderr_pipe_drains_so_late_writing_grandchild_survives() {
        let dir = std::env::temp_dir().join(format!(
            "vaeljs-freebsd-late-stderr-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let pid_path = dir.join("grandchild.pid");
        let result_path = dir.join("result.txt");
        let script = format!(
            "( sleep 2; echo late >&2; printf survived > '{}' ) & echo $! > '{}'",
            result_path.display(),
            pid_path.display()
        );
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(&script);
        let started = Instant::now();
        let (code, stdout, stderr) = run_command(
            &mut cmd,
            4096,
            "test output exceeded",
            Duration::from_secs(5),
            "service start test",
            PostExitPolicy::CloseLingeringPipes,
        )
        .expect("service command with late-writing grandchild must succeed");
        let elapsed = started.elapsed();
        assert_eq!(code, Some(0));
        assert_eq!(stdout, "");
        assert!(
            elapsed < Duration::from_secs(1),
            "service command did not return promptly: {elapsed:?}"
        );
        assert!(
            !stderr.contains("late"),
            "late write should happen after the caller returned"
        );
        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline && !result_path.exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        let result = fs::read_to_string(&result_path)
            .expect("grandchild survived late stderr write and wrote result");
        assert_eq!(result, "survived");
        let pid: u32 = fs::read_to_string(&pid_path)
            .expect("read pid file")
            .trim()
            .parse()
            .expect("parse pid");
        assert!(
            wait_dead(pid),
            "grandchild {pid} still alive after completing"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn timeout_terminates_group_and_reaps_within_deadline() {
        let dir = std::env::temp_dir().join(format!(
            "vaeljs-freebsd-timeout-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let pid_path = dir.join("child.pid");
        let script = format!("sleep 30 & echo $! > '{}'; wait", pid_path.display());
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(&script);
        let started = Instant::now();
        // The 2 s budget (not 200 ms) is deliberate startup headroom:
        // under parallel `cargo test` load on CI, `sh` may not have
        // written the pid file within 200 ms, and the timeout would
        // kill the group before the pid exists to verify against —
        // a false failure that says nothing about group termination.
        let err = run_command(
            &mut cmd,
            4096,
            "test output exceeded",
            Duration::from_secs(2),
            "timeout test",
            PostExitPolicy::FailOnLingeringPipes,
        )
        .expect_err("command must time out");
        let elapsed = started.elapsed();
        assert!(matches!(err, FreeBsdError::Timeout("timeout test")));
        assert!(
            elapsed < Duration::from_secs(5),
            "timeout path stalled for {elapsed:?}"
        );
        // Poll briefly for the pid file: the group is already dead,
        // so this only absorbs filesystem visibility latency — the
        // file either was written by `sh` before the kill or never
        // will be, and the deadline below keeps that a hard failure.
        let pid_deadline = Instant::now() + Duration::from_secs(2);
        let pid_text = loop {
            match fs::read_to_string(&pid_path) {
                Ok(text) if !text.trim().is_empty() => break text,
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => panic!("read pid file: {err}"),
            }
            assert!(
                Instant::now() < pid_deadline,
                "child never wrote its pid file within the startup headroom"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let pid: u32 = pid_text.trim().parse().expect("parse pid");
        assert!(
            wait_dead(pid),
            "timed-out process group member {pid} still alive"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_permit_limiter_serves_eight_threads_on_four_permits() {
        use std::sync::Arc;

        use super::process::CommandPermits;

        let permits = Arc::new(CommandPermits::new(4));
        let mut handles = Vec::new();
        for _ in 0..8 {
            let shared = Arc::clone(&permits);
            handles.push(std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(10);
                let permit = shared
                    .acquire(deadline, "command permit test", None)
                    .expect("every queued waiter must eventually acquire a permit");
                std::thread::sleep(Duration::from_millis(50));
                drop(permit);
            }));
        }
        for handle in handles {
            handle.join().expect("permit waiter thread panicked");
        }
    }

    /// Kills a test child at its direct PID and reaps it
    /// deterministically: `wait()` is retried on `Interrupted` and
    /// stops only on `Ok(_)` or `ECHILD` (already reaped, ownership
    /// gone), so a killed test child is never dropped unreaped on
    /// normal return or panic unwind. Used by the RAII test cleanup
    /// guards below.
    fn kill_and_reap_test_child(mut child: std::process::Child) {
        let _ = child.kill();
        loop {
            match child.wait() {
                Ok(_) => break,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                Err(err) if try_wait_error_discards(&err) => break,
                Err(_) => {}
            }
        }
    }

    /// RAII cleanup for a spawned test `Child`: on drop (including
    /// unwinding from a panicking assertion between spawn and
    /// enqueue/cleanup) the child is killed and reaped, so no test
    /// child is left running or unreaped. `into_child` disarms the
    /// guard when ownership of the child is transferred (e.g. into
    /// the reaper queue).
    struct ChildCleanup(Option<std::process::Child>);

    impl ChildCleanup {
        fn new(child: std::process::Child) -> Self {
            Self(Some(child))
        }

        fn into_child(mut self) -> std::process::Child {
            self.0.take().expect("ChildCleanup child already taken")
        }
    }

    impl Drop for ChildCleanup {
        fn drop(&mut self) {
            if let Some(child) = self.0.take() {
                kill_and_reap_test_child(child);
            }
        }
    }

    /// RAII guard for an isolated test `ReaperController`: on drop
    /// (including unwinding) it drains any still-queued children
    /// (kill + reap, so the shutdown join below cannot block on
    /// the worker waiting for a running queued child) and then
    /// calls `shutdown_and_join`. Declared right after the
    /// controller so reservation guards and child handles declared
    /// later drop BEFORE it, and the worker is joined even if an
    /// assertion panics mid-test. Tolerates the double call after
    /// a test's own explicit `shutdown_and_join`: the queue lock
    /// is taken via `into_inner` (poison-tolerant) and
    /// `shutdown_and_join` is idempotent.
    struct ReaperTestGuard<'a>(&'a ReaperController);

    impl Drop for ReaperTestGuard<'_> {
        fn drop(&mut self) {
            let queued: Vec<QueuedReaperChild> = {
                let mut state = self
                    .0
                    .reap_queue()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.queue.drain(..).collect()
            };
            for queued_child in queued {
                kill_and_reap_test_child(queued_child.child);
            }
            self.0.shutdown_and_join();
        }
    }

    /// Drains ONLY the given (isolated test) controller's queue:
    /// kills and reaps every queued child so the controller can be
    /// shut down and joined with an empty queue.
    fn drain_reaper_queue(controller: &ReaperController) {
        let queued: Vec<QueuedReaperChild> = {
            let mut state = controller.reap_queue().lock().expect("reap queue lock");
            state.queue.drain(..).collect()
        };
        for queued_child in queued {
            kill_and_reap_test_child(queued_child.child);
        }
    }

    fn drain_global_reaper_queue() {
        let queued: Vec<QueuedReaperChild> = {
            let mut state = reap_queue().lock().expect("reap queue lock");
            state.queue.drain(..).collect()
        };
        for queued_child in queued {
            kill_and_reap_test_child(queued_child.child);
        }
    }

    #[test]
    fn reaper_admission_fails_closed_at_capacity_before_spawn() {
        // R11-02: at reaper-queue capacity the admission gate
        // fails closed BEFORE spawning — callers never reach
        // `cmd.spawn()` when admission returns this error (the
        // same gate `run_command` runs before spawning).
        use std::os::unix::process::CommandExt as _;

        // R15: a FRESH controller isolates this test from the
        // process-wide `REAPER` singleton, so parallel test runs
        // never contend on shared queue/reservation state.
        let controller = ReaperController::new();
        let _reaper_guard = ReaperTestGuard(&controller);

        for _ in 0..MAX_REAPER_QUEUE {
            let mut cmd = Command::new("sleep");
            cmd.arg("30")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .process_group(0);
            let child = ChildCleanup::new(cmd.spawn().expect("spawn filler sleep"));
            controller
                .reap_queue()
                .lock()
                .expect("reap queue lock")
                .queue
                .push_back(QueuedReaperChild {
                    child: child.into_child(),
                    kill_group: false,
                });
        }
        let admission = controller.acquire_reaper_admission();
        // Drain this controller's queue first, then join its
        // worker (if admission ever spawned one).
        drain_reaper_queue(&controller);
        assert!(matches!(
            admission,
            Err(FreeBsdError::LimitExceeded("reaper queue at capacity"))
        ));
        controller.shutdown_and_join();
    }

    #[test]
    fn direct_only_enqueue_never_killpg_grandchild_survives() {
        // R11-02: a direct-only queued child (`kill_group == false`)
        // receives SIGKILL only at its direct PID — a grandchild in
        // the same process group must survive the enqueue signal.
        use std::os::unix::process::CommandExt as _;

        let dir = std::env::temp_dir().join(format!(
            "vaeljs-freebsd-direct-only-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let pid_path = dir.join("grandchild.pid");
        let script = format!("sleep 30 & echo $! > '{}'; wait", pid_path.display());
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(&script)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        let direct = cmd.spawn().expect("spawn direct child");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !pid_path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let grandchild_pid: u32 = fs::read_to_string(&pid_path)
            .expect("read grandchild pid")
            .trim()
            .parse()
            .expect("parse grandchild pid");
        let admission = acquire_reaper_admission().expect("direct-only admission reservation");
        queue_unreaped_child(direct, false, admission);
        std::thread::sleep(Duration::from_millis(200));
        let grandchild_alive = process_alive(grandchild_pid);
        // Cleanup: kill grandchild, drain the queued direct child.
        let _ = Command::new("sh")
            .arg("-c")
            .arg(format!("kill {grandchild_pid} 2>/dev/null"))
            .status();
        drain_global_reaper_queue();
        let _ = fs::remove_dir_all(&dir);
        assert!(
            grandchild_alive,
            "direct-only enqueue must never killpg the whole group"
        );
    }

    #[test]
    fn reaper_admission_reservation_never_exceeds_capacity() {
        // R12: concurrent RAII reservations are counted
        // atomically inside the queue mutex —
        // `queue.len() + reserved_in_flight` can never exceed
        // `MAX_REAPER_QUEUE`, a clean drop frees exactly one
        // slot, and converting a guard into a queued entry
        // preserves the bound.
        use std::os::unix::process::CommandExt as _;

        // R15: fresh controller (see capacity test above) so
        // parallel runs never share reservation state.
        let controller = ReaperController::new();
        let _reaper_guard = ReaperTestGuard(&controller);

        let mut guards = Vec::new();
        for _ in 0..MAX_REAPER_QUEUE {
            guards.push(
                controller
                    .acquire_reaper_admission()
                    .expect("reserve admission"),
            );
        }
        assert_eq!(controller.reaper_reserved_in_flight(), MAX_REAPER_QUEUE);
        assert!(matches!(
            controller.acquire_reaper_admission(),
            Err(FreeBsdError::LimitExceeded("reaper queue at capacity"))
        ));
        drop(guards.pop());
        assert_eq!(controller.reaper_reserved_in_flight(), MAX_REAPER_QUEUE - 1);
        let guard = controller
            .acquire_reaper_admission()
            .expect("reserve freed slot");
        assert_eq!(controller.reaper_reserved_in_flight(), MAX_REAPER_QUEUE);
        let mut cmd = Command::new("sleep");
        cmd.arg("30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        let child = ChildCleanup::new(cmd.spawn().expect("spawn sleep"));
        // Convert directly (no enqueue signal) so the running
        // child deterministically stays queued for the asserts.
        guard.into_queued_child(QueuedReaperChild {
            child: child.into_child(),
            kill_group: false,
        });
        assert_eq!(controller.reaper_queue_len(), 1);
        assert_eq!(controller.reaper_reserved_in_flight(), MAX_REAPER_QUEUE - 1);
        assert_eq!(
            controller.reaper_queue_len() + controller.reaper_reserved_in_flight(),
            MAX_REAPER_QUEUE
        );
        assert!(matches!(
            controller.acquire_reaper_admission(),
            Err(FreeBsdError::LimitExceeded("reaper queue at capacity"))
        ));
        drop(guards);
        drain_reaper_queue(&controller);
        assert_eq!(controller.reaper_reserved_in_flight(), 0);
        controller.shutdown_and_join();
    }

    #[test]
    fn try_wait_error_discards_only_echild() {
        // R12: only `ECHILD` proves a child already reaped.
        // `EINTR` and any other error must RETAIN the child.
        assert!(try_wait_error_discards(&std::io::Error::from_raw_os_error(
            libc::ECHILD
        )));
        assert!(!try_wait_error_discards(
            &std::io::Error::from_raw_os_error(libc::EINTR)
        ));
        assert!(!try_wait_error_discards(
            &std::io::Error::from_raw_os_error(libc::EAGAIN)
        ));
    }

    #[test]
    fn reaper_spawn_failure_retains_child_and_next_admission_retries() {
        // R13: `acquire_reaper_admission()` must spawn the single
        // condvar-waiting reaper thread BEFORE returning `Ok`
        // (before any `cmd.spawn()`), even with an empty queue. A
        // failed thread spawn must fail admission cleanly — no
        // reservation leaked, no child spawned or left unreaped —
        // and a pre-queued child injected before a failed spawn
        // must be retained (never dropped) until the next
        // admission retries and re-ensures the reaper.
        use std::os::unix::process::CommandExt as _;

        // R14: a FRESH controller isolates this test from any
        // global reaper thread an earlier test in the same
        // process may already have started.
        let controller = ReaperController::new();
        let _reaper_guard = ReaperTestGuard(&controller);

        // Phase 1: empty queue + forced spawn failure.
        controller.set_force_reaper_spawn_failure();
        let admission = controller.acquire_reaper_admission();
        assert!(
            matches!(admission, Err(FreeBsdError::System(_))),
            "forced spawn failure must fail admission closed"
        );
        assert_eq!(
            controller.reaper_reserved_in_flight(),
            0,
            "failed admission must roll its reservation back"
        );
        assert_eq!(controller.reaper_queue_len(), 0, "no child may be queued");
        {
            let state = controller.reap_queue().lock().expect("reap queue lock");
            assert!(
                !state.reaper_running,
                "failed spawn must not leave reaper_running set"
            );
        }
        // Phase 2: inject a pre-queued child (as if queued by an
        // earlier spawn before the reaper failed), then force
        // another spawn failure inside admission.
        let mut cmd = Command::new("sleep");
        cmd.arg("30")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        let prequeued = ChildCleanup::new(cmd.spawn().expect("spawn pre-queued sleep"));
        {
            let mut state = controller.reap_queue().lock().expect("reap queue lock");
            state.queue.push_back(QueuedReaperChild {
                child: prequeued.into_child(),
                kill_group: false,
            });
        }
        controller.set_force_reaper_spawn_failure();
        let admission = controller.acquire_reaper_admission();
        assert!(
            matches!(admission, Err(FreeBsdError::System(_))),
            "forced spawn failure with pre-queued child must fail closed"
        );
        assert_eq!(
            controller.reaper_reserved_in_flight(),
            0,
            "failed admission must roll its reservation back"
        );
        {
            let state = controller.reap_queue().lock().expect("reap queue lock");
            assert!(
                !state.reaper_running,
                "failed spawn must reset reaper_running"
            );
            assert_eq!(
                state.queue.len(),
                1,
                "pre-queued child must be retained, never dropped unreaped"
            );
        }
        // Next admission retries the spawn and re-ensures the
        // reaper before returning `Ok`.
        let retry_guard = controller
            .acquire_reaper_admission()
            .expect("retry admission");
        {
            let state = controller.reap_queue().lock().expect("reap queue lock");
            assert!(state.reaper_running, "retry must start the reaper");
            assert_eq!(state.queue.len(), 1);
        }
        drop(retry_guard);
        // Drain THIS controller's queue (not the global one), then
        // kill + reap the pre-queued child.
        let queued: Vec<QueuedReaperChild> = {
            let mut state = controller.reap_queue().lock().expect("reap queue lock");
            state.queue.drain(..).collect()
        };
        for queued_child in queued {
            kill_and_reap_test_child(queued_child.child);
        }
        // R15: join this isolated controller's reaper worker
        // (queue already drained above) — no detached thread.
        controller.shutdown_and_join();
    }

    #[test]
    fn expired_deadline_after_admission_never_spawns() {
        // R12 pre-spawn ordering, genuinely exercised: run against a
        // FRESH isolated controller (reservation counter starts at
        // exactly 0, unaffected by sibling parallel tests), and
        // expire the deadline AFTER admission via the controller's
        // test-only after-admission hook. The hook runs after the
        // reservation is acquired, records the in-flight count it
        // observes (must be exactly 1), and returns an already-past
        // effective deadline; the post-admission re-check must then
        // return Timeout, never spawn, and release the reservation
        // back to exactly 0 on this private counter. (The previous
        // version passed an already-expired deadline, which returned
        // before admission, and polled the process-global counter
        // against a baseline — neither proved acquisition or release.)
        let controller = ReaperController::new();
        let _reaper_guard = ReaperTestGuard(&controller);
        assert_eq!(controller.reaper_reserved_in_flight(), 0);
        let marker = std::env::temp_dir().join(format!(
            "vaeljs-freebsd-expired-never-spawned-{}",
            std::process::id()
        ));
        let _ = fs::remove_file(&marker);
        let observed = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(usize::MAX));
        let probe = controller.clone();
        let observed_in_hook = std::sync::Arc::clone(&observed);
        controller.set_after_admission_hook(std::sync::Arc::new(move || {
            observed_in_hook.store(
                probe.reaper_reserved_in_flight(),
                std::sync::atomic::Ordering::SeqCst,
            );
            Instant::now() - Duration::from_millis(1)
        }));
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(format!("touch '{}'", marker.display()));
        let err = run_command_permitted_with_controller(
            &controller,
            &mut cmd,
            4096,
            "test output exceeded",
            // Generous future deadline at entry: the expiry under
            // test is the hook's, applied strictly after admission.
            Instant::now() + Duration::from_secs(60),
            "expired admission test",
            PostExitPolicy::FailOnLingeringPipes,
            None,
        )
        .expect_err("deadline expiring after admission must fail before spawn");
        assert!(
            matches!(&err, FreeBsdError::Timeout("expired admission test")),
            "expected Timeout, got {err:?}"
        );
        assert_eq!(
            observed.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "hook must observe the admission reservation held after acquire"
        );
        assert!(!marker.exists(), "child must never spawn past the deadline");
        assert_eq!(
            controller.reaper_reserved_in_flight(),
            0,
            "post-admission expiry must release its reservation exactly to 0"
        );
    }
}
