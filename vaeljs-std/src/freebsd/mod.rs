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
    use std::time::{Duration, Instant};

    use super::FreeBsdError;

    #[cfg(target_os = "freebsd")]
    pub(super) const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
    /// Maximum time spent draining pipes after the direct child exits, bounded
    /// so a background descendant holding stdout/stderr open cannot stall us.
    const DRAIN_GRACE: Duration = Duration::from_millis(75);
    const POLL_SLICE: Duration = Duration::from_millis(10);
    const READ_CHUNK_BYTES: usize = 8192;

    /// Places the child in its own process group so descendants can be
    /// terminated together when the command times out.
    fn configure_group(cmd: &mut Command) {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }

    /// Kills the child's process group and reaps the direct child.
    #[allow(unsafe_code)]
    fn terminate(child: &mut Child) {
        // SAFETY: `Child::id()` is the process-group id established by
        // `configure_group` (`process_group(0)`), and `killpg` only sends a
        // signal to that group.
        unsafe {
            libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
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
    }

    impl<R: io::Read + AsRawFd> PipeCapture<R> {
        fn new(reader: R, max_bytes: usize, too_large: &'static str) -> Self {
            Self {
                reader,
                buf: Vec::new(),
                max_bytes,
                too_large,
                done: false,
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

        fn drain(&mut self) -> Result<(), FreeBsdError> {
            if self.done {
                return Ok(());
            }
            let mut chunk = [0_u8; READ_CHUNK_BYTES];
            loop {
                match self.reader.read(&mut chunk) {
                    Ok(0) => {
                        self.done = true;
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

        fn into_string(self) -> String {
            String::from_utf8_lossy(&self.buf).into_owned()
        }
    }

    type CapturedPipes = (PipeCapture<ChildStdout>, PipeCapture<ChildStderr>, Child);

    fn spawn_captured(
        cmd: &mut Command,
        max_bytes: usize,
        too_large: &'static str,
    ) -> Result<CapturedPipes, FreeBsdError> {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        configure_group(cmd);
        let mut child = cmd.spawn()?;
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            terminate(&mut child);
            return Err(FreeBsdError::System(io::Error::other(
                "child output pipe missing",
            )));
        };
        if let Err(err) =
            set_nonblocking(stdout.as_raw_fd()).and_then(|()| set_nonblocking(stderr.as_raw_fd()))
        {
            terminate(&mut child);
            return Err(FreeBsdError::System(err));
        }
        Ok((
            PipeCapture::new(stdout, max_bytes, too_large),
            PipeCapture::new(stderr, max_bytes, too_large),
            child,
        ))
    }

    fn drain_both(
        stdout: &mut PipeCapture<ChildStdout>,
        stderr: &mut PipeCapture<ChildStderr>,
    ) -> Result<(), FreeBsdError> {
        stdout.drain()?;
        stderr.drain()
    }

    /// Runs `cmd` with piped stdout/stderr bounded to `max_bytes` per stream.
    ///
    /// Both pipes are switched to `O_NONBLOCK` and drained with bounded
    /// `poll(2)` slices in the caller thread, so no reader threads or FDs are
    /// leaked when a direct child exits while a background descendant still
    /// holds stdout/stderr open, or when the command times out. If a descendant
    /// keeps either pipe open past the post-exit drain grace, the process group
    /// is terminated and [`FreeBsdError::Timeout`] is returned instead of
    /// exposing incomplete output.
    pub(super) fn run_command(
        cmd: &mut Command,
        max_bytes: usize,
        too_large: &'static str,
        timeout: Duration,
        context: &'static str,
    ) -> Result<(Option<i32>, String, String), FreeBsdError> {
        let (mut stdout, mut stderr, mut child) = spawn_captured(cmd, max_bytes, too_large)?;
        let deadline = Instant::now() + timeout;

        let status = loop {
            if let Err(error) = drain_both(&mut stdout, &mut stderr) {
                terminate(&mut child);
                return Err(error);
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(error) => {
                    terminate(&mut child);
                    return Err(FreeBsdError::System(error));
                }
            }
            let now = Instant::now();
            if now >= deadline {
                terminate(&mut child);
                return Err(FreeBsdError::Timeout(context));
            }
            let mut fds = [stdout.pollfd(), stderr.pollfd()];
            if let Err(error) = poll_readable(&mut fds, poll_timeout_ms(deadline, now)) {
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                terminate(&mut child);
                return Err(FreeBsdError::System(error));
            }
        };

        // The direct child has exited. Drain any already-buffered output, but
        // stop after a short bounded grace: a descendant that inherited the
        // pipe may keep it open indefinitely without writing anything. If the
        // pipes do not reach EOF within the grace, kill the process group and
        // fail rather than returning silently truncated output.
        let drain_deadline = std::cmp::min(deadline, Instant::now() + DRAIN_GRACE);
        loop {
            if let Err(error) = drain_both(&mut stdout, &mut stderr) {
                terminate(&mut child);
                return Err(error);
            }
            if stdout.done && stderr.done {
                break;
            }
            let now = Instant::now();
            if now >= drain_deadline {
                terminate(&mut child);
                return Err(FreeBsdError::Timeout(context));
            }
            let mut fds = [stdout.pollfd(), stderr.pollfd()];
            if let Err(error) = poll_readable(&mut fds, poll_timeout_ms(drain_deadline, now)) {
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                terminate(&mut child);
                return Err(FreeBsdError::System(error));
            }
        }

        Ok((status.code(), stdout.into_string(), stderr.into_string()))
    }
}

#[cfg(all(test, unix))]
mod process_tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::FreeBsdError;
    use super::process::run_command;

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
    fn timeout_terminates_and_reaps_within_deadline() {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("sleep 30 & wait");
        let started = Instant::now();
        let err = run_command(
            &mut cmd,
            4096,
            "test output exceeded",
            Duration::from_millis(200),
            "timeout test",
        )
        .expect_err("command must time out");
        let elapsed = started.elapsed();
        assert!(matches!(err, FreeBsdError::Timeout("timeout test")));
        assert!(
            elapsed < Duration::from_secs(2),
            "timeout path stalled for {elapsed:?}"
        );
    }
}
