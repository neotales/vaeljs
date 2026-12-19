//! Process-tree containment, cancellable pipe I/O, and the process-wide output budget.
//!
//! Unix children are placed in their own process group (`setpgid(0, 0)`) so
//! timeout, kill, and drop signal the whole group. Windows children are assigned
//! to a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and terminated with
//! `TerminateJobObject`. Captured stdio uses real anonymous pipes (`pipe2` /
//! `CreatePipe`), not socketpairs.

use std::io;
#[cfg(not(unix))]
use std::io::{Read, Write};
use std::process::{Child, Command};
use std::sync::Arc;
#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_os = "freebsd"))
))]
use std::sync::RwLock;
use std::sync::RwLockReadGuard;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::exec::error::ExecError;
use crate::exec::types::Signal;

/// Grace period after a child exits before unread pipe data is abandoned.
pub(crate) const PIPE_DRAIN_GRACE: Duration = Duration::from_millis(250);

/// Poll interval for cancellable pipe reads and writes.
pub(crate) const STREAM_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Process-wide cap on captured child output held by this runtime.
pub const PROCESS_OUTPUT_BUDGET: usize = 128 * 1024 * 1024;

static OUTPUT_BUDGET_IN_USE: AtomicUsize = AtomicUsize::new(0);

/// RAII charge against [`PROCESS_OUTPUT_BUDGET`].
#[derive(Debug)]
pub struct OutputBudgetHold {
    bytes: usize,
}

impl OutputBudgetHold {
    /// Charges `bytes` against the process-wide output budget.
    ///
    /// # Errors
    ///
    /// Returns [`ExecError::OutputBudgetExceeded`] when the charge would exceed
    /// [`PROCESS_OUTPUT_BUDGET`].
    pub fn charge(bytes: usize) -> Result<Self, ExecError> {
        if bytes == 0 {
            return Ok(Self { bytes: 0 });
        }
        acquire_budget(bytes)?;
        Ok(Self { bytes })
    }

    /// Bytes currently charged by this hold.
    #[must_use]
    pub const fn bytes(&self) -> usize {
        self.bytes
    }

    /// Grows this hold by `extra` captured bytes, charging them exactly once.
    ///
    /// # Errors
    ///
    /// Returns [`ExecError::OutputBudgetExceeded`] when the additional charge
    /// would exceed [`PROCESS_OUTPUT_BUDGET`].
    pub fn grow(&mut self, extra: usize) -> Result<(), ExecError> {
        if extra == 0 {
            return Ok(());
        }
        acquire_budget(extra)?;
        self.bytes = self.bytes.saturating_add(extra);
        Ok(())
    }

    /// Detaches the charge so a later [`release_output_budget`] call owns it.
    ///
    /// Used when the captured bytes move into a JavaScript buffer whose
    /// finalizer releases the same count.
    #[must_use]
    pub fn into_charged_bytes(self) -> usize {
        let bytes = self.bytes;
        std::mem::forget(self);
        bytes
    }
}

fn acquire_budget(bytes: usize) -> Result<(), ExecError> {
    let mut current = OUTPUT_BUDGET_IN_USE.load(Ordering::Acquire);
    loop {
        let Some(next) = current.checked_add(bytes) else {
            return Err(ExecError::OutputBudgetExceeded);
        };
        if next > PROCESS_OUTPUT_BUDGET {
            return Err(ExecError::OutputBudgetExceeded);
        }
        match OUTPUT_BUDGET_IN_USE.compare_exchange_weak(
            current,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Ok(()),
            Err(actual) => current = actual,
        }
    }
}

fn release_budget_cas(bytes: usize) {
    if bytes == 0 {
        return;
    }
    let mut current = OUTPUT_BUDGET_IN_USE.load(Ordering::Acquire);
    loop {
        let next = current.saturating_sub(bytes);
        match OUTPUT_BUDGET_IN_USE.compare_exchange_weak(
            current,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return,
            Err(actual) => current = actual,
        }
    }
}

/// Charges `extra` captured bytes, or stops both pipe drains when the
/// process-wide budget is exhausted.
///
/// A rejected chunk is not appended by the caller. Any prefix already charged
/// on `hold` is released here because that capture is discarded instead of
/// being transferred into a JavaScript buffer. `budget_exceeded` wakes the
/// waiter; `stop_sibling` cancels the other drain without flipping unrelated
/// per-operation cancel tokens.
///
/// Returns `true` when `extra` was charged (including a zero-byte chunk).
pub fn charge_captured_chunk(
    hold: &mut Option<OutputBudgetHold>,
    extra: usize,
    budget_exceeded: &AtomicBool,
    stop_sibling: &AtomicBool,
) -> bool {
    if extra == 0 {
        return true;
    }
    let charged = hold
        .as_mut()
        .is_some_and(|existing| existing.grow(extra).is_ok());
    if charged {
        return true;
    }
    budget_exceeded.store(true, Ordering::Release);
    stop_sibling.store(true, Ordering::Release);
    drop(hold.take());
    false
}

/// Drops a capture whose budget hold was released.
///
/// Callers must not leave those bytes in a drain buffer: they are no longer
/// charged against [`PROCESS_OUTPUT_BUDGET`].
pub fn discard_uncharged_capture(buf: &mut Vec<u8>) {
    buf.clear();
    buf.shrink_to_fit();
}

/// Releases `bytes` previously detached by [`OutputBudgetHold::into_charged_bytes`].
pub fn release_output_budget(bytes: usize) {
    release_budget_cas(bytes);
}

impl Drop for OutputBudgetHold {
    fn drop(&mut self) {
        release_budget_cas(self.bytes);
        self.bytes = 0;
    }
}

/// Returns the bytes currently charged against the process-wide output budget.
#[must_use]
pub fn output_budget_in_use() -> usize {
    OUTPUT_BUDGET_IN_USE.load(Ordering::Acquire)
}

/// Serializes non-`pipe2` pipe creation with `Command::spawn` so a concurrent
/// spawn cannot inherit a pipe fd before `FD_CLOEXEC` is set.
#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_os = "freebsd"))
))]
static PROCESS_CREATE_LOCK: RwLock<()> = RwLock::new(());

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_os = "freebsd"))
))]
fn process_create_write() -> std::sync::RwLockWriteGuard<'static, ()> {
    PROCESS_CREATE_LOCK
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Read-locks process creation on non-`pipe2` Unix targets (macOS).
///
/// Other platforms return an empty guard. Hold it across `Command::spawn`.
#[must_use]
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn lock_process_spawn() -> ProcessSpawnGuard {
    #[cfg(all(
        unix,
        not(any(target_os = "linux", target_os = "android", target_os = "freebsd"))
    ))]
    {
        ProcessSpawnGuard {
            _guard: Some(
                PROCESS_CREATE_LOCK
                    .read()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            ),
        }
    }
    #[cfg(not(all(
        unix,
        not(any(target_os = "linux", target_os = "android", target_os = "freebsd"))
    )))]
    {
        ProcessSpawnGuard { _guard: None }
    }
}

/// RAII guard returned by [`lock_process_spawn`].
#[derive(Debug)]
#[cfg_attr(windows, allow(dead_code))]
pub(crate) struct ProcessSpawnGuard {
    #[cfg_attr(
        not(all(
            unix,
            not(any(target_os = "linux", target_os = "android", target_os = "freebsd"))
        )),
        allow(dead_code)
    )]
    _guard: Option<RwLockReadGuard<'static, ()>>,
}

/// OS handle that kills the child's descendants with the direct child.
#[derive(Debug)]
pub(crate) struct Containment {
    #[cfg(unix)]
    pgid: u32,
    #[cfg(windows)]
    job: Option<windows::JobHandle>,
}

impl Containment {
    /// Installs process-group setup on `cmd` before spawn (Unix only).
    #[allow(unsafe_code)]
    pub(crate) fn prepare(cmd: &mut Command) {
        #[cfg(unix)]
        {
            // SAFETY: the closure runs in the forked child before exec and only
            // calls the async-signal-safe `setpgid(0, 0)`. It captures no state.
            unsafe {
                use std::os::unix::process::CommandExt as _;
                cmd.pre_exec(|| {
                    if libc::setpgid(0, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        #[cfg(not(unix))]
        {
            let _ = cmd;
        }
    }

    /// Attaches containment to an already-spawned child.
    ///
    /// Windows must use [`Self::attach_suspended`] so the job is assigned before
    /// the primary thread runs.
    #[cfg(not(windows))]
    pub(crate) fn attach(child: &Child) -> Self {
        #[cfg(unix)]
        {
            Self { pgid: child.id() }
        }
        #[cfg(not(unix))]
        {
            let _ = child;
            Self {}
        }
    }

    /// Assigns a `CREATE_SUSPENDED` child to a Job Object, then resumes it.
    ///
    /// Fails closed: a job setup or resume failure terminates the suspended
    /// process, closes handles, and returns [`ExecError`].
    #[cfg(windows)]
    pub(crate) fn attach_suspended(child: &mut Child) -> Result<Self, ExecError> {
        Ok(Self {
            job: Some(windows::install_suspended(child)?),
        })
    }

    /// Signals the child and its descendants.
    pub(crate) fn signal(&self, child: &mut Child, signal: Signal) -> Result<(), ExecError> {
        #[cfg(unix)]
        {
            let _ = child;
            send_group(self.pgid, signal)
        }
        #[cfg(windows)]
        {
            // Validate before the job-object terminate branch so unsupported
            // Unix signals still fail closed instead of killing the job.
            match signal {
                Signal::SigTerm | Signal::SigKill => {}
                _ => {
                    return Err(ExecError::UnsupportedSignal {
                        signal: signal.as_str(),
                    });
                }
            }
            if let Some(job) = &self.job {
                return windows::terminate_job(job);
            }
            child
                .kill()
                .map_err(|err| crate::exec::error::map_io_error("terminate child process", err))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (self, child, signal);
            Err(ExecError::InvalidArgument {
                reason: "process signals are not supported on this platform",
            })
        }
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn send_group(pgid: u32, signal: Signal) -> Result<(), ExecError> {
    let raw = libc::pid_t::try_from(pgid).map_err(|_| ExecError::InvalidArgument {
        reason: "process group id overflows pid_t",
    })?;
    // `kill(-1, …)` is a broadcast. A pgid of 1 must never be negated.
    if raw <= 1 {
        return Err(ExecError::InvalidArgument {
            reason: "process group id must be greater than 1",
        });
    }
    let target = -raw;
    let signo = signal.to_posix();
    // SAFETY: `target` is strictly negative and not -1, so `libc::kill` signals
    // only that process group. `signo` comes from `Signal::to_posix`.
    let rc = unsafe { libc::kill(target, signo) };
    if rc == 0 {
        Ok(())
    } else {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) {
            return Ok(());
        }
        Err(crate::exec::error::map_io_error(
            "send signal to child process group",
            err,
        ))
    }
}

/// Creates an anonymous pipe pair `(read, write)` with `O_CLOEXEC`.
#[cfg(unix)]
#[allow(unsafe_code)]
pub(crate) fn anon_pipe() -> Result<(std::fs::File, std::fs::File), ExecError> {
    use std::os::fd::{FromRawFd as _, OwnedFd};
    // Hold the write lock across `pipe` + `FD_CLOEXEC` so a concurrent spawn
    // (read lock) cannot inherit the fds. `pipe2(O_CLOEXEC)` is atomic.
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
    let _cloexec_lock = process_create_write();
    let mut fds = [0; 2];
    // SAFETY: `fds` is a valid two-int buffer. `pipe2` writes both ends.
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
    let rc = unsafe { libc::pipe(fds.as_mut_ptr()) };
    if rc != 0 {
        return Err(crate::exec::error::map_io_error(
            "create output pipe",
            io::Error::last_os_error(),
        ));
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
    unsafe {
        for fd in fds {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
                let err = io::Error::last_os_error();
                let _ = libc::close(fds[0]);
                let _ = libc::close(fds[1]);
                return Err(crate::exec::error::map_io_error("create output pipe", err));
            }
        }
    }
    // SAFETY: `pipe2` succeeded, so both fds are open and uniquely owned here.
    let read = unsafe { std::fs::File::from(OwnedFd::from_raw_fd(fds[0])) };
    let write = unsafe { std::fs::File::from(OwnedFd::from_raw_fd(fds[1])) };
    Ok((read, write))
}

/// Reads up to `buf.len()` bytes, polling so `cancel` and `deadline` unblock the call.
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn read_cancellable(
    file: &mut impl std::os::fd::AsRawFd,
    buf: &mut [u8],
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
) -> Result<usize, ExecError> {
    if buf.is_empty() {
        return Ok(0);
    }
    let fd = file.as_raw_fd();
    set_nonblock(fd);
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(ExecError::Aborted);
        }
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            return Err(ExecError::Timeout {
                elapsed: STREAM_POLL_INTERVAL,
            });
        }
        let wait = match deadline {
            Some(dl) => dl
                .saturating_duration_since(Instant::now())
                .min(STREAM_POLL_INTERVAL),
            None => STREAM_POLL_INTERVAL,
        };
        match poll_fd(fd, libc::POLLIN, wait) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => {
                return Err(crate::exec::error::map_io_error("read child pipe", err));
            }
        }
        // SAFETY: `fd` is the live pipe end owned by `file`. The buffer is valid.
        let rc = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if rc > 0 {
            return Ok(rc as usize);
        }
        if rc == 0 {
            return Ok(0);
        }
        let err = io::Error::last_os_error();
        if matches!(
            err.kind(),
            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
        ) {
            continue;
        }
        return Err(crate::exec::error::map_io_error("read child pipe", err));
    }
}

/// Writes `bytes`, polling so `cancel` and `deadline` unblock the call.
#[cfg(unix)]
#[allow(unsafe_code)]
pub fn write_cancellable(
    file: &mut impl std::os::fd::AsRawFd,
    bytes: &[u8],
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
) -> Result<(), ExecError> {
    let fd = file.as_raw_fd();
    set_nonblock(fd);
    let mut offset = 0usize;
    while offset < bytes.len() {
        if cancel.load(Ordering::Acquire) {
            return Err(ExecError::Aborted);
        }
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            return Err(ExecError::Timeout {
                elapsed: STREAM_POLL_INTERVAL,
            });
        }
        let wait = match deadline {
            Some(dl) => dl
                .saturating_duration_since(Instant::now())
                .min(STREAM_POLL_INTERVAL),
            None => STREAM_POLL_INTERVAL,
        };
        match poll_fd(fd, libc::POLLOUT, wait) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => {
                return Err(crate::exec::error::map_io_error("write child pipe", err));
            }
        }
        // SAFETY: `fd` is the live pipe end owned by `file`. The slice is valid.
        let rc = unsafe { libc::write(fd, bytes[offset..].as_ptr().cast(), bytes.len() - offset) };
        if rc > 0 {
            offset += rc as usize;
            continue;
        }
        let err = io::Error::last_os_error();
        if matches!(
            err.kind(),
            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
        ) {
            continue;
        }
        return Err(crate::exec::error::map_io_error("write child pipe", err));
    }
    Ok(())
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn set_nonblock(fd: std::os::fd::RawFd) {
    // SAFETY: `fd` is an open pipe end owned by the caller.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags >= 0 {
        // SAFETY: same fd; `F_SETFL` only changes status flags.
        unsafe {
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn poll_fd(fd: std::os::fd::RawFd, events: libc::c_short, timeout: Duration) -> io::Result<bool> {
    let mut pfd = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
    loop {
        // SAFETY: `pfd` is a valid one-element pollfd array.
        let rc = unsafe { libc::poll(&mut pfd, 1, ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if rc == 0 {
            return Ok(false);
        }
        if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL | events) != 0 {
            return Ok(true);
        }
        return Ok(false);
    }
}

/// Windows cancellable read. Blocking `ReadFile` is unwound by [`interruptible_io`].
#[cfg(windows)]
pub fn read_cancellable(
    reader: &mut impl Read,
    buf: &mut [u8],
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
) -> Result<usize, ExecError> {
    if buf.is_empty() {
        return Ok(0);
    }
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(ExecError::Aborted);
        }
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            return Err(ExecError::Timeout {
                elapsed: STREAM_POLL_INTERVAL,
            });
        }
        match interruptible_io(cancel, deadline, || {
            reader
                .read(buf)
                .map_err(|err| crate::exec::error::map_io_error("read child pipe", err))
        }) {
            Ok(n) => return Ok(n),
            Err(ExecError::Io { source, .. }) if source.kind() == io::ErrorKind::Interrupted => {
                continue;
            }
            Err(ExecError::Io { source, .. }) if source.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(STREAM_POLL_INTERVAL);
                continue;
            }
            other => return other,
        }
    }
}

/// Windows cancellable write. Blocking `WriteFile` is unwound by [`interruptible_io`].
#[cfg(windows)]
pub fn write_cancellable(
    writer: &mut impl Write,
    bytes: &[u8],
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
) -> Result<(), ExecError> {
    let mut offset = 0usize;
    while offset < bytes.len() {
        if cancel.load(Ordering::Acquire) {
            return Err(ExecError::Aborted);
        }
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            return Err(ExecError::Timeout {
                elapsed: STREAM_POLL_INTERVAL,
            });
        }
        let write_res = interruptible_io(cancel, deadline, || {
            writer
                .write(&bytes[offset..])
                .map_err(|err| crate::exec::error::map_io_error("write child pipe", err))
        });
        match write_res {
            Ok(0) => {
                return Err(crate::exec::error::map_io_error(
                    "write child pipe",
                    io::Error::new(io::ErrorKind::WriteZero, "stdin write returned 0"),
                ));
            }
            Ok(n) => offset += n,
            Err(ExecError::Io { source, .. }) if source.kind() == io::ErrorKind::Interrupted => {
                continue;
            }
            Err(ExecError::Io { source, .. }) if source.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(STREAM_POLL_INTERVAL);
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Generic cancellable read for non-Unix, non-Windows targets.
#[cfg(not(any(unix, windows)))]
pub fn read_cancellable(
    reader: &mut impl Read,
    buf: &mut [u8],
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
) -> Result<usize, ExecError> {
    if buf.is_empty() {
        return Ok(0);
    }
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(ExecError::Aborted);
        }
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            return Err(ExecError::Timeout {
                elapsed: STREAM_POLL_INTERVAL,
            });
        }
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(STREAM_POLL_INTERVAL);
                continue;
            }
            Err(err) => return Err(crate::exec::error::map_io_error("read child pipe", err)),
        }
    }
}

/// Generic cancellable write for non-Unix, non-Windows targets.
#[cfg(not(any(unix, windows)))]
pub fn write_cancellable(
    writer: &mut impl Write,
    bytes: &[u8],
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
) -> Result<(), ExecError> {
    let mut offset = 0usize;
    while offset < bytes.len() {
        if cancel.load(Ordering::Acquire) {
            return Err(ExecError::Aborted);
        }
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            return Err(ExecError::Timeout {
                elapsed: STREAM_POLL_INTERVAL,
            });
        }
        match writer.write(&bytes[offset..]) {
            Ok(0) => {
                return Err(crate::exec::error::map_io_error(
                    "write child pipe",
                    io::Error::new(io::ErrorKind::WriteZero, "stdin write returned 0"),
                ));
            }
            Ok(n) => offset += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(STREAM_POLL_INTERVAL);
                continue;
            }
            Err(err) => return Err(crate::exec::error::map_io_error("write child pipe", err)),
        }
    }
    Ok(())
}

#[cfg(windows)]
#[allow(unsafe_code)]
pub(crate) mod windows {
    use std::io;
    use std::process::Child;

    use std::os::windows::io::AsRawHandle as _;

    use super::ExecError;

    #[derive(Debug)]
    pub(super) struct JobHandle(isize);

    impl Drop for JobHandle {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: `self.0` is a job handle created by `CreateJobObjectW`.
                unsafe {
                    CloseHandle(self.0 as *mut std::ffi::c_void);
                }
            }
        }
    }

    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attrs: *const u8, name: *const u16) -> isize;
        fn SetInformationJobObject(job: isize, class: i32, info: *const u8, len: u32) -> i32;
        fn AssignProcessToJobObject(job: isize, process: isize) -> i32;
        fn TerminateJobObject(job: isize, exit_code: u32) -> i32;
        fn TerminateProcess(process: isize, exit_code: u32) -> i32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        fn CancelSynchronousIo(thread: isize) -> i32;
        fn OpenThread(access: u32, inherit: i32, tid: u32) -> isize;
        fn ResumeThread(thread: isize) -> u32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Thread32First(snap: isize, entry: *mut ThreadEntry32) -> i32;
        fn Thread32Next(snap: isize, entry: *mut ThreadEntry32) -> i32;
        fn WaitForSingleObject(handle: isize, dw_milliseconds: u32) -> u32;
    }

    const THREAD_TERMINATE: u32 = 0x0001;
    const THREAD_SUSPEND_RESUME: u32 = 0x0002;
    const TH32CS_SNAPTHREAD: u32 = 0x00000004;
    const INVALID_HANDLE: isize = -1;
    const WAIT_OBJECT_0: u32 = 0;

    #[repr(C)]
    struct ThreadEntry32 {
        size: u32,
        cnt_usage: u32,
        thread_id: u32,
        owner_process_id: u32,
        base_pri: i32,
        delta_pri: i32,
        flags: u32,
    }

    // Exact Win32 ABI layouts (`winnt.h`): `SetInformationJobObject` rejects
    // any length other than `size_of::<JobObjectExtendedLimitInformation>()`
    // with `ERROR_BAD_LENGTH`. Fields are consumed by the kernel, never read
    // back in Rust, hence `dead_code` is allowed on the structs.
    #[allow(dead_code)]
    #[repr(C)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[allow(dead_code)]
    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[allow(dead_code)]
    #[repr(C)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    const _: () = {
        assert!(std::mem::size_of::<ThreadEntry32>() == 28);
        assert!(std::mem::size_of::<IoCounters>() == 48);
        assert!(std::mem::offset_of!(JobObjectBasicLimitInformation, limit_flags) == 16);
    };
    #[cfg(target_pointer_width = "64")]
    const _: () = {
        assert!(std::mem::size_of::<JobObjectBasicLimitInformation>() == 64);
        assert!(std::mem::size_of::<JobObjectExtendedLimitInformation>() == 144);
    };
    #[cfg(target_pointer_width = "32")]
    const _: () = {
        assert!(std::mem::size_of::<JobObjectBasicLimitInformation>() == 48);
        assert!(std::mem::size_of::<JobObjectExtendedLimitInformation>() == 112);
    };

    fn job_setup_error() -> ExecError {
        crate::exec::error::map_io_error("assign child to job object", io::Error::last_os_error())
    }

    pub(crate) fn child_exited_unreaped(child: &Child) -> bool {
        let raw = child.as_raw_handle();
        if raw.is_null() || raw as isize == INVALID_HANDLE {
            return false;
        }
        // SAFETY: `raw` is the live child process handle owned by `child`.
        unsafe { WaitForSingleObject(raw as isize, 0) == WAIT_OBJECT_0 }
    }

    pub(super) fn terminate_process(child: &Child) {
        let process = child.as_raw_handle() as isize;
        if process != 0 {
            // SAFETY: `process` is the live child process handle.
            unsafe {
                let _ = TerminateProcess(process, 1);
            }
        }
    }

    /// Creates a job, assigns the still-suspended child, then resumes its primary thread.
    ///
    /// On any failure the suspended process is terminated and its handles are closed
    /// by the caller dropping `child` after `wait`.
    pub(super) fn install_suspended(child: &mut Child) -> Result<JobHandle, ExecError> {
        let fail = |child: &mut Child, err: ExecError| -> ExecError {
            terminate_process(child);
            let _ = child.wait();
            err
        };
        // SAFETY: anonymous job creation and assignment of the child's process handle.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job == 0 {
            return Err(fail(child, job_setup_error()));
        }
        let handle = JobHandle(job);
        let info = JobObjectExtendedLimitInformation {
            basic_limit_information: JobObjectBasicLimitInformation {
                per_process_user_time_limit: 0,
                per_job_user_time_limit: 0,
                limit_flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                minimum_working_set_size: 0,
                maximum_working_set_size: 0,
                active_process_limit: 0,
                affinity: 0,
                priority_class: 0,
                scheduling_class: 0,
            },
            io_info: IoCounters {
                read_operation_count: 0,
                write_operation_count: 0,
                other_operation_count: 0,
                read_transfer_count: 0,
                write_transfer_count: 0,
                other_transfer_count: 0,
            },
            process_memory_limit: 0,
            job_memory_limit: 0,
            peak_process_memory_used: 0,
            peak_job_memory_used: 0,
        };
        let configured = unsafe {
            SetInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &info as *const JobObjectExtendedLimitInformation as *const u8,
                std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            )
        };
        if configured == 0 {
            return Err(fail(child, job_setup_error()));
        }
        let process = child.as_raw_handle() as isize;
        let assigned = unsafe { AssignProcessToJobObject(job, process) };
        if assigned == 0 {
            return Err(fail(child, job_setup_error()));
        }
        if let Err(err) = resume_primary(child.id()) {
            let _ = terminate_job(&handle);
            return Err(fail(child, err));
        }
        Ok(handle)
    }

    fn resume_primary(pid: u32) -> Result<(), ExecError> {
        // SAFETY: snapshotting threads of a CREATE_SUSPENDED process and resuming
        // the single primary thread. The snapshot handle is closed before return.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snap == 0 || snap == INVALID_HANDLE {
                return Err(job_setup_error());
            }
            let mut entry = ThreadEntry32 {
                size: std::mem::size_of::<ThreadEntry32>() as u32,
                cnt_usage: 0,
                thread_id: 0,
                owner_process_id: 0,
                base_pri: 0,
                delta_pri: 0,
                flags: 0,
            };
            let mut found = 0u32;
            if Thread32First(snap, &mut entry) != 0 {
                loop {
                    if entry.owner_process_id == pid {
                        found = entry.thread_id;
                        break;
                    }
                    entry.size = std::mem::size_of::<ThreadEntry32>() as u32;
                    if Thread32Next(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap as *mut std::ffi::c_void);
            if found == 0 {
                return Err(ExecError::Io {
                    context: "resume suspended child",
                    source: io::Error::other("suspended child has no primary thread"),
                });
            }
            let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, found);
            if thread == 0 {
                return Err(job_setup_error());
            }
            let rc = ResumeThread(thread);
            let _ = CloseHandle(thread as *mut std::ffi::c_void);
            if rc == u32::MAX {
                return Err(job_setup_error());
            }
            Ok(())
        }
    }

    pub(super) fn close_raw(handle: isize) {
        if handle != 0 {
            // SAFETY: `handle` is an owned kernel handle opened by this module.
            unsafe {
                let _ = CloseHandle(handle as *mut std::ffi::c_void);
            }
        }
    }

    /// Cancels synchronous I/O on an already-open thread handle. Retried by the watcher.
    pub fn cancel_thread_handle(thread: isize) {
        if thread == 0 {
            return;
        }
        // SAFETY: `thread` is a handle opened with THREAD_TERMINATE for this op only.
        unsafe {
            let _ = CancelSynchronousIo(thread);
        }
    }

    pub fn open_current_thread() -> isize {
        let tid = super::current_exec_thread_id();
        if tid == 0 {
            return 0;
        }
        // SAFETY: opens the calling thread so a watcher can cancel its synchronous I/O.
        unsafe { OpenThread(THREAD_TERMINATE, 0, tid) }
    }

    pub(super) fn terminate_job(job: &JobHandle) -> Result<(), ExecError> {
        // SAFETY: `job.0` is a live job handle. Exit code 1 marks forced termination.
        let ok = unsafe { TerminateJobObject(job.0, 1) };
        if ok == 0 {
            return Err(crate::exec::error::map_io_error(
                "terminate child job",
                io::Error::last_os_error(),
            ));
        }
        Ok(())
    }

    /// Cancels a blocking read/write on `thread_id` (`GetCurrentThreadId`).
    pub fn cancel_thread_io(thread_id: u32) {
        if thread_id == 0 {
            return;
        }
        // SAFETY: opening the worker thread only to cancel its synchronous I/O.
        unsafe {
            let thread = OpenThread(THREAD_TERMINATE, 0, thread_id);
            if thread != 0 {
                let _ = CancelSynchronousIo(thread);
                let _ = CloseHandle(thread as *mut std::ffi::c_void);
            }
        }
    }
}

#[cfg(windows)]
pub use windows::cancel_thread_io;

/// Cancels a blocking read or write on `thread_id`. No-op off Windows.
#[cfg(not(windows))]
pub fn cancel_thread_io(_thread_id: u32) {}

/// OS thread id of the calling thread, for [`cancel_thread_io`].
#[allow(unsafe_code)]
#[must_use]
pub fn current_exec_thread_id() -> u32 {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThreadId() -> u32;
        }
        // SAFETY: returns the calling thread id. No pointers are involved.
        unsafe { GetCurrentThreadId() }
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Per-operation Windows thread handle, registered only while a syscall runs.
///
/// The mutex serializes `CancelSynchronousIo` and `CloseHandle` so the watcher
/// cannot use a handle the RAII guard has already closed (and the kernel may
/// have reused).
#[cfg(windows)]
struct InIoGuard {
    in_io: Arc<AtomicBool>,
    handle: Arc<std::sync::Mutex<Option<isize>>>,
}

#[cfg(windows)]
impl InIoGuard {
    fn enter(in_io: &Arc<AtomicBool>, handle: &Arc<std::sync::Mutex<Option<isize>>>) -> Self {
        let opened = windows::open_current_thread();
        {
            let mut slot = handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *slot = Some(opened);
        }
        in_io.store(true, Ordering::Release);
        Self {
            in_io: Arc::clone(in_io),
            handle: Arc::clone(handle),
        }
    }
}

#[cfg(windows)]
impl Drop for InIoGuard {
    fn drop(&mut self) {
        self.in_io.store(false, Ordering::Release);
        let raw = {
            let mut slot = self
                .handle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slot.take()
        };
        if let Some(raw) = raw {
            windows::close_raw(raw);
        }
    }
}

/// Runs `work` on the calling thread and unblocks it when `cancel` is set or
/// `deadline` expires.
///
/// Unix pipe I/O already polls. Windows synchronous `ReadFile`/`WriteFile` is
/// interrupted by retrying `CancelSynchronousIo` on a per-operation thread
/// handle that exists only for the duration of the syscall. The watcher is not
/// joined indefinitely.
pub fn interruptible_io<T>(
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
    work: impl FnOnce() -> Result<T, ExecError>,
) -> Result<T, ExecError> {
    #[cfg(not(windows))]
    {
        let _ = (cancel, deadline);
        work()
    }
    #[cfg(windows)]
    {
        let in_io = Arc::new(AtomicBool::new(false));
        let handle = Arc::new(std::sync::Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let watch_in_io = Arc::clone(&in_io);
        let watch_handle = Arc::clone(&handle);
        let watch_stop = Arc::clone(&stop);
        let watch_cancel = Arc::clone(cancel);
        let watcher = std::thread::spawn(move || {
            loop {
                if watch_stop.load(Ordering::Acquire) && !watch_in_io.load(Ordering::Acquire) {
                    break;
                }
                let expired = deadline.is_some_and(|dl| Instant::now() >= dl);
                if watch_cancel.load(Ordering::Acquire) || expired {
                    while watch_in_io.load(Ordering::Acquire) {
                        let slot = watch_handle
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if let Some(thread) = *slot {
                            windows::cancel_thread_handle(thread);
                        }
                        drop(slot);
                        if watch_stop.load(Ordering::Acquire)
                            && !watch_in_io.load(Ordering::Acquire)
                        {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    if watch_stop.load(Ordering::Acquire) {
                        break;
                    }
                }
                if watch_stop.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(STREAM_POLL_INTERVAL);
            }
            let _ = done_tx.send(());
        });
        let result = {
            let _guard = InIoGuard::enter(&in_io, &handle);
            work()
        };
        stop.store(true, Ordering::Release);
        let _ = done_rx.recv_timeout(Duration::from_millis(500));
        drop(watcher);
        match result {
            Err(err) if deadline.is_some_and(|dl| Instant::now() >= dl) => match err {
                ExecError::Aborted | ExecError::Timeout { .. } | ExecError::Io { .. } => {
                    Err(ExecError::Timeout {
                        elapsed: STREAM_POLL_INTERVAL,
                    })
                }
                other => Err(other),
            },
            Err(ExecError::Io { context, source })
                if source.raw_os_error() == Some(995) || cancel.load(Ordering::Acquire) =>
            {
                let _ = context;
                if cancel.load(Ordering::Acquire) {
                    Err(ExecError::Aborted)
                } else {
                    Err(ExecError::Io { context, source })
                }
            }
            other => other,
        }
    }
}
