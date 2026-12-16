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
        }
    }
}

#[cfg(any(target_os = "freebsd", all(unix, test)))]
mod process {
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
    const CLEANUP_WAIT_SLICE: Duration = Duration::from_millis(25);
    const CLEANUP_POLL_TIMEOUT_MS: i32 = 25;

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
        Reap(Child),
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
        match cleanup_handle().sender.send(job) {
            Ok(()) => Ok(()),
            Err(err) => Err(err.0),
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
            CleanupTarget::Reap(child) => children.push(OwnedChild { child, _slot: slot }),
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
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => {
                        index += 1;
                        continue;
                    }
                    Err(_) => {}
                    Ok(None) => {
                        index += 1;
                        continue;
                    }
                }
                children.swap_remove(index);
            }

            if pipes.is_empty() {
                // Never block on a child: wait only for new work in short
                // slices so pending children are re-polled promptly.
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

    fn reap_bounded(mut child: Child) {
        let reap_deadline = Instant::now() + REAP_GRACE;
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => {
                    if Instant::now() >= reap_deadline {
                        submit_reap(child);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
    }

    /// Hands a timed-out child to the cleanup worker without ever dropping it
    /// unreaped.
    ///
    /// Admission is bounded to `MAX_CLEANUP_CHILDREN`. If every slot is busy,
    /// this waits in short admission slices while continuing to call
    /// `try_wait()`, so it returns only once a slot accepts the child or the
    /// child exits locally and is reaped here. Children reach this path only
    /// after `SIGKILL`, so they normally exit immediately.
    fn submit_reap(mut child: Child) {
        loop {
            if let Some(slot) = cleanup_handle()
                .admission
                .acquire_bounded(CleanupKind::Child, CLEANUP_REAP_ADMISSION_WAIT)
            {
                let job = CleanupJob {
                    target: CleanupTarget::Reap(child),
                    _slot: slot,
                };
                if let Err(job) = send_cleanup_job(job) {
                    let CleanupJob {
                        target,
                        _slot: slot,
                    } = job;
                    drop(slot);
                    if let CleanupTarget::Reap(mut child) = target {
                        let reap_deadline = Instant::now() + REAP_GRACE;
                        loop {
                            match child.try_wait() {
                                Ok(Some(_)) => break,
                                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                                Err(_) => break,
                                Ok(None) => {}
                            }
                            if Instant::now() >= reap_deadline {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                }
                return;
            }
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) => {}
            }
        }
    }

    /// Signals only the direct child process (never its process group) and
    /// reaps it with a bounded non-blocking poll.
    fn terminate_direct(mut child: Child) {
        let _ = child.kill();
        reap_bounded(child);
    }

    /// Terminates a child after a capture or setup error, limiting signals to
    /// the direct PID under [`PostExitPolicy::CloseLingeringPipes`] so a daemon
    /// started in the same process group is never killed.
    fn terminate_capture_error(child: Child, post_exit: PostExitPolicy) {
        if post_exit == PostExitPolicy::CloseLingeringPipes {
            terminate_direct(child);
        } else {
            terminate(child);
        }
    }

    /// Kills the child's process group and reaps the direct child with a
    /// bounded non-blocking poll so timeout cleanup cannot block indefinitely.
    /// A child that still has not exited when the caller grace expires is handed
    /// to the cleanup worker to reap non-blockingly.
    #[allow(unsafe_code)]
    fn terminate(child: Child) {
        // SAFETY: `Child::id()` is the process-group id established by
        // `configure_group` (`process_group(0)`), and `killpg` only sends a
        // signal to that group.
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
        terminate_direct(child);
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

        fn into_string_and_reader(self) -> (String, Option<R>) {
            let text = String::from_utf8_lossy(&self.buf).into_owned();
            let reader = if self.eof { None } else { Some(self.reader) };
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
            terminate_capture_error(child, post_exit);
            return Err(FreeBsdError::System(io::Error::other(
                "child output pipe missing",
            )));
        };
        if let Err(err) = set_nonblocking(stderr.as_raw_fd()) {
            terminate_capture_error(child, post_exit);
            return Err(FreeBsdError::System(err));
        }
        let stdout_capture = if post_exit == PostExitPolicy::CloseLingeringPipes {
            None
        } else {
            let Some(stdout) = child.stdout.take() else {
                terminate_capture_error(child, post_exit);
                return Err(FreeBsdError::System(io::Error::other(
                    "child output pipe missing",
                )));
            };
            if let Err(err) = set_nonblocking(stdout.as_raw_fd()) {
                terminate_capture_error(child, post_exit);
                return Err(FreeBsdError::System(err));
            }
            Some(PipeCapture::new(stdout, max_bytes, too_large))
        };
        Ok((
            stdout_capture,
            PipeCapture::new(stderr, max_bytes, too_large),
            child,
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
        let (mut stdout, mut stderr, mut child) =
            spawn_captured(cmd, max_bytes, too_large, post_exit)?;
        let deadline = Instant::now() + timeout;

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
                        terminate_direct(child);
                    }
                    handoff?;
                } else {
                    terminate(child);
                }
                return Err(error);
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(error) => {
                    terminate_capture_error(child, post_exit);
                    return Err(FreeBsdError::System(error));
                }
            }
            let now = Instant::now();
            if now >= deadline {
                terminate(child);
                return Err(FreeBsdError::Timeout(context));
            }
            let mut fds = poll_streams(&stdout, &stderr);
            if let Err(error) = poll_readable(&mut fds, poll_timeout_ms(deadline, now)) {
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                terminate_capture_error(child, post_exit);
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

        let (stdout_text, stdout_reader) = match stdout {
            Some(capture) => capture.into_string_and_reader(),
            None => (String::new(), None),
        };
        let (stderr_text, stderr_reader) = stderr.into_string_and_reader();
        handoff_readers(stdout_reader, stderr_reader)?;

        Ok((status.code(), stdout_text, stderr_text))
    }
}

#[cfg(all(test, unix))]
mod process_tests {
    use std::fs;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::FreeBsdError;
    use super::process::{PostExitPolicy, run_command};

    fn process_alive(pid: u32) -> bool {
        Command::new("sh")
            .arg("-c")
            .arg(format!("kill -0 {pid} 2>/dev/null"))
            .status()
            .is_ok_and(|status| status.success())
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
        let err = run_command(
            &mut cmd,
            4096,
            "test output exceeded",
            Duration::from_millis(200),
            "timeout test",
            PostExitPolicy::FailOnLingeringPipes,
        )
        .expect_err("command must time out");
        let elapsed = started.elapsed();
        assert!(matches!(err, FreeBsdError::Timeout("timeout test")));
        assert!(
            elapsed < Duration::from_secs(2),
            "timeout path stalled for {elapsed:?}"
        );
        let pid: u32 = fs::read_to_string(&pid_path)
            .expect("read pid file")
            .trim()
            .parse()
            .expect("parse pid");
        assert!(
            wait_dead(pid),
            "timed-out process group member {pid} still alive"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
