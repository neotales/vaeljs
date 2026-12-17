//! Argv-only synchronous and streaming child process execution for `vael:exec`.
//!
//! * Never invokes a shell (`sh -c` or `cmd.exe /c`).
//! * On Windows, resolves bare program names via `PATH` + `PATHEXT` while skipping
//!   relative entries and never implicitly searching the current working directory.
//! * Drains `stdout` and `stderr` concurrently on bounded threads up to
//!   `max_output_bytes` with zero pipe deadlock.
//! * Enforces `timeout` via graceful `kill_signal` -> `kill_grace` -> `SIGKILL`
//!   escalation and unblocks/joins worker threads cleanly on Unix via atomic
//!   cancellation + `SO_RCVTIMEO`/`SO_SNDTIMEO` polling and sole-FD `UnixStream`
//!   drop (`soclose()`) so grandchildren inheriting FDs never leak threads.

use std::io::{self, Write as _};
#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::exec::contain::{self, Containment, OutputBudgetHold, PIPE_DRAIN_GRACE};
use crate::exec::error::{ExecError, map_io_error};
use crate::exec::types::{
    CommandOutput, CommandSpec, CommandStatus, EnvOp, MAX_OUTPUT_BYTES, Signal, StdioMode,
    validate_positive_duration,
};

const READ_CHUNK_CAP: usize = 64 * 1024;

/// Executes `spec` synchronously, capturing `stdout` and `stderr` concurrently.
///
/// Defaults unspecified `stdout`/`stderr` to [`StdioMode::Piped`] and unspecified
/// `stdin` to [`StdioMode::Null`]. Enforces `max_output_bytes` (failing with
/// [`crate::exec::ExecErrorCode::OutputTooLarge`] if exceeded) and `timeout` with
/// graceful `kill_signal` -> `SigKill` escalation.
pub fn exec_sync(spec: &CommandSpec) -> Result<CommandOutput, ExecError> {
    let stdin_mode = spec.stdin.as_ref().unwrap_or(&StdioMode::Null);
    let stdout_mode = spec.stdout.as_ref().unwrap_or(&StdioMode::Piped);
    let stderr_mode = spec.stderr.as_ref().unwrap_or(&StdioMode::Piped);

    execute_sync_inner(spec, stdin_mode, stdout_mode, stderr_mode)
}

/// Executes `spec` synchronously with inherited standard streams by default.
///
/// Defaults unspecified `stdin`, `stdout`, and `stderr` to [`StdioMode::Inherit`].
/// Enforces `timeout` with graceful `kill_signal` -> `SigKill` escalation and
/// returns [`CommandStatus`].
pub fn run_sync(spec: &CommandSpec) -> Result<CommandStatus, ExecError> {
    let stdin_mode = spec.stdin.as_ref().unwrap_or(&StdioMode::Inherit);
    let stdout_mode = spec.stdout.as_ref().unwrap_or(&StdioMode::Inherit);
    let stderr_mode = spec.stderr.as_ref().unwrap_or(&StdioMode::Inherit);

    let out = execute_sync_inner(spec, stdin_mode, stdout_mode, stderr_mode)?;
    Ok(CommandStatus {
        code: out.code,
        signal: out.signal,
        success: out.success,
        timed_out: out.timed_out,
    })
}

/// Spawns `spec` as a managed [`SpawnedChild`] handle for streaming stdio and signal control.
///
/// Defaults unspecified `stdin`, `stdout`, and `stderr` to [`StdioMode::Piped`].
pub fn spawn(spec: &CommandSpec) -> Result<SpawnedChild, ExecError> {
    let mut cmd = build_command(spec)?;

    let stdin_mode = spec.stdin.as_ref().unwrap_or(&StdioMode::Piped);
    let stdout_mode = spec.stdout.as_ref().unwrap_or(&StdioMode::Piped);
    let stderr_mode = spec.stderr.as_ref().unwrap_or(&StdioMode::Piped);

    #[cfg(unix)]
    {
        let (stdin_pair, piped_stdin) = match stdin_mode {
            StdioMode::Inherit => {
                cmd.stdin(Stdio::inherit());
                (None, false)
            }
            StdioMode::Null => {
                cmd.stdin(Stdio::null());
                (None, false)
            }
            StdioMode::Piped => {
                let (child_in, parent_in) = contain::anon_pipe()?;
                cmd.stdin(Stdio::from(child_in));
                (Some((parent_in, None)), true)
            }
            StdioMode::Bytes(bytes) => {
                let (child_in, parent_in) = contain::anon_pipe()?;
                cmd.stdin(Stdio::from(child_in));
                (
                    Some((parent_in, Some(Arc::<[u8]>::from(bytes.as_slice())))),
                    false,
                )
            }
        };

        let stdout_stream = configure_unix_output_stdio(&mut cmd, stdout_mode, true)?;
        let stderr_stream = configure_unix_output_stdio(&mut cmd, stderr_mode, false)?;

        let _spawn_guard = contain::lock_process_spawn();
        let child = cmd
            .spawn()
            .map_err(|err| map_io_error("spawn child process", err))?;
        drop(_spawn_guard);
        drop(cmd);
        let containment = Containment::attach(&child);

        let stdin_cancel = Arc::new(AtomicBool::new(false));
        let (stdin_pipe, stdin_writer) = match stdin_pair {
            Some((stream, None)) if piped_stdin => (Some(stream), None),
            Some((stream, Some(bytes))) => (
                None,
                Some(spawn_unix_writer(stream, bytes, Arc::clone(&stdin_cancel))),
            ),
            _ => (None, None),
        };

        Ok(SpawnedChild {
            child,
            containment,
            stdin_pipe,
            stdout_pipe: stdout_stream,
            stderr_pipe: stderr_stream,
            stdin_writer,
            stdin_cancel,
            kill_signal: spec.kill_signal,
            kill_grace: spec.kill_grace,
            timeout: spec.timeout,
            spawned_at: Instant::now(),
            status: None,
            reaped: false,
            force_timed_out: false,
            terminating: false,
        })
    }

    #[cfg(not(unix))]
    {
        let stdin_bytes = match stdin_mode {
            StdioMode::Inherit => {
                cmd.stdin(Stdio::inherit());
                None
            }
            StdioMode::Piped => {
                cmd.stdin(Stdio::piped());
                None
            }
            StdioMode::Null => {
                cmd.stdin(Stdio::null());
                None
            }
            StdioMode::Bytes(bytes) => {
                cmd.stdin(Stdio::piped());
                Some(Arc::<[u8]>::from(bytes.as_slice()))
            }
        };

        configure_output_stdio(&mut cmd, stdout_mode, true)?;
        configure_output_stdio(&mut cmd, stderr_mode, false)?;

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            cmd.creation_flags(0x0000_0004);
        }
        let mut child = cmd
            .spawn()
            .map_err(|err| map_io_error("spawn child process", err))?;
        drop(cmd);
        #[cfg(windows)]
        let containment = Containment::attach_suspended(&mut child)?;
        #[cfg(not(windows))]
        let containment = Containment::attach(&child);

        let stdin_cancel = Arc::new(AtomicBool::new(false));
        let stdin_writer = if let Some(bytes) = stdin_bytes {
            let cancel = Arc::clone(&stdin_cancel);
            child
                .stdin
                .take()
                .map(|pipe| spawn_generic_writer(pipe, bytes, cancel))
        } else {
            None
        };

        Ok(SpawnedChild {
            child,
            containment,
            stdin_writer,
            stdin_cancel,
            kill_signal: spec.kill_signal,
            kill_grace: spec.kill_grace,
            timeout: spec.timeout,
            spawned_at: Instant::now(),
            status: None,
            reaped: false,
            force_timed_out: false,
            terminating: false,
        })
    }
}

/// Managed child process handle returned by [`spawn`].
#[derive(Debug)]
pub struct SpawnedChild {
    child: Child,
    containment: Containment,
    #[cfg(unix)]
    stdin_pipe: Option<std::fs::File>,
    #[cfg(unix)]
    stdout_pipe: Option<std::fs::File>,
    #[cfg(unix)]
    stderr_pipe: Option<std::fs::File>,
    stdin_writer: Option<WorkerHandle<bool>>,
    stdin_cancel: Arc<AtomicBool>,
    kill_signal: Signal,
    kill_grace: Duration,
    timeout: Option<Duration>,
    spawned_at: Instant,
    status: Option<CommandStatus>,
    /// `true` after `wait`/`try_wait` has reaped the leader. Group signals after
    /// this point would target a reusable pid and are forbidden.
    reaped: bool,
    /// Deadline expired before a status was cached. Later reads stay `timed_out`.
    force_timed_out: bool,
    /// Grace-period termination is in progress. [`Self::try_wait`] must not reap
    /// the leader until the final group `SIGKILL` has been delivered.
    terminating: bool,
}

/// Sets `SpawnedChild::terminating` and clears it on drop, after reap.
///
/// The flag lives on the child, which callers store inside the child-state
/// mutex. A concurrent `try_wait` that observes it returns `Ok(None)` instead
/// of reaping the leader before the final group `SIGKILL`.
pub struct TerminationGuard<'a> {
    child: &'a mut SpawnedChild,
}

impl Drop for TerminationGuard<'_> {
    fn drop(&mut self) {
        self.child.terminating = false;
    }
}

impl<'a> TerminationGuard<'a> {
    /// Returns the child whose termination flag this guard owns.
    pub fn child(&mut self) -> &mut SpawnedChild {
        self.child
    }
}

impl Drop for SpawnedChild {
    fn drop(&mut self) {
        if let Some(writer) = self.stdin_writer.take() {
            finish_writer_after_exit(writer, &self.stdin_cancel);
        }
        #[cfg(unix)]
        {
            drop(self.stdin_pipe.take());
            drop(self.stdout_pipe.take());
            drop(self.stderr_pipe.take());
        }
        #[cfg(not(unix))]
        {
            drop(self.child.stdin.take());
            drop(self.child.stdout.take());
            drop(self.child.stderr.take());
        }
        if !self.reaped {
            // Signal the group while the leader is still unreaped, then reap.
            let _ = self.containment.signal(&mut self.child, Signal::SigKill);
            let deadline = Instant::now() + Duration::from_millis(200);
            loop {
                match self.child.try_wait() {
                    Ok(Some(_)) => {
                        self.reaped = true;
                        self.terminating = false;
                        break;
                    }
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    _ => break,
                }
            }
            if !self.reaped {
                let _ = self.child.wait();
                self.reaped = true;
                self.terminating = false;
            }
        }
    }
}

impl SpawnedChild {
    /// Returns the OS-assigned process identifier for this child.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Reports whether the leader has exited without reaping it.
    ///
    /// An exited-but-unreaped leader still owns its process group. Callers that
    /// must deliver a final group `SIGKILL` should signal before [`Self::wait`]
    /// or [`Self::try_wait`], which both reap.
    #[must_use]
    pub fn leader_exited_unreaped(&self) -> bool {
        if self.reaped {
            return false;
        }
        leader_exited_unreaped(&self.child)
    }

    /// Instant at which this child was spawned.
    ///
    /// `timeout` is measured from this instant, not from a later `wait` call.
    #[must_use]
    pub const fn spawned_at(&self) -> Instant {
        self.spawned_at
    }

    /// Configured execution timeout, measured from [`Self::spawned_at`].
    #[must_use]
    pub const fn configured_timeout(&self) -> Option<Duration> {
        self.timeout
    }

    /// Remaining timeout budget from spawn time.
    ///
    /// `None` means no timeout was configured. `Some(0)` means the budget is
    /// already exhausted.
    #[must_use]
    pub fn remaining_timeout(&self) -> Option<Duration> {
        let timeout = self.timeout?;
        let elapsed = self.spawned_at.elapsed();
        Some(timeout.saturating_sub(elapsed))
    }

    /// Returns the cached exit status if the leader has already been reaped.
    #[must_use]
    pub fn cached_status(&self) -> Option<CommandStatus> {
        self.status.clone()
    }

    /// Records that a later status read must keep `timed_out: true`.
    pub fn mark_timed_out(&mut self) {
        if let Some(status) = self.status.as_mut() {
            status.timed_out = true;
            status.success = false;
        }
    }

    /// Takes ownership of the child's piped standard input handle, if still present.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        #[cfg(unix)]
        {
            self.stdin_pipe
                .take()
                .map(|file| ChildStdin::from(OwnedFd::from(file)))
        }
        #[cfg(not(unix))]
        {
            self.child.stdin.take()
        }
    }

    /// Takes ownership of the child's piped standard output handle, if still present.
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        #[cfg(unix)]
        {
            self.stdout_pipe.take().map(file_to_stdout)
        }
        #[cfg(not(unix))]
        {
            self.child.stdout.take()
        }
    }

    /// Takes ownership of the child's piped standard error handle, if still present.
    pub fn take_stderr(&mut self) -> Option<ChildStderr> {
        #[cfg(unix)]
        {
            self.stderr_pipe.take().map(file_to_stderr)
        }
        #[cfg(not(unix))]
        {
            self.child.stderr.take()
        }
    }

    /// Writes `bytes` to the child's piped standard input and flushes it.
    pub fn write_stdin(&mut self, bytes: &[u8]) -> Result<(), ExecError> {
        let deadline = self.io_deadline()?;
        #[cfg(unix)]
        let stdin = self.stdin_pipe.as_mut().ok_or(ExecError::InvalidArgument {
            reason: "child stdin is not piped or already closed",
        })?;
        #[cfg(not(unix))]
        let stdin = self
            .child
            .stdin
            .as_mut()
            .ok_or(ExecError::InvalidArgument {
                reason: "child stdin is not piped or already closed",
            })?;
        let cancel = Arc::clone(&self.stdin_cancel);
        contain::write_cancellable(stdin, bytes, &cancel, deadline)?;
        stdin
            .flush()
            .map_err(|err| map_io_error("flush child stdin", err))
    }

    /// Closes the parent's handle to the child's standard input (sending EOF).
    pub fn close_stdin(&mut self) {
        self.stdin_cancel.store(true, Ordering::Release);
        #[cfg(unix)]
        drop(self.stdin_pipe.take());
        #[cfg(not(unix))]
        drop(self.child.stdin.take());
    }

    /// Reads up to `max_bytes` currently available bytes from the child's piped `stdout`.
    ///
    /// Returns an empty `Vec` on EOF. Fails with [`crate::exec::ExecErrorCode::InvalidArgument`]
    /// if `stdout` is not piped/already taken or if `max_bytes` exceeds [`MAX_OUTPUT_BYTES`].
    pub fn read_stdout(&mut self, max_bytes: usize) -> Result<Vec<u8>, ExecError> {
        if max_bytes > MAX_OUTPUT_BYTES {
            return Err(ExecError::InvalidArgument {
                reason: "max_bytes exceeds hard limit of 64 MiB",
            });
        }
        let deadline = self.io_deadline()?;
        #[cfg(unix)]
        let stdout = self
            .stdout_pipe
            .as_mut()
            .ok_or(ExecError::InvalidArgument {
                reason: "child stdout is not piped or already taken",
            })?;
        #[cfg(not(unix))]
        let stdout = self
            .child
            .stdout
            .as_mut()
            .ok_or(ExecError::InvalidArgument {
                reason: "child stdout is not piped or already taken",
            })?;
        let cancel = Arc::new(AtomicBool::new(false));
        read_chunk(stdout, max_bytes, &cancel, deadline, "read child stdout")
    }

    /// Reads up to `max_bytes` currently available bytes from the child's piped `stderr`.
    ///
    /// Returns an empty `Vec` on EOF. Fails with [`crate::exec::ExecErrorCode::InvalidArgument`]
    /// if `stderr` is not piped/already taken or if `max_bytes` exceeds [`MAX_OUTPUT_BYTES`].
    pub fn read_stderr(&mut self, max_bytes: usize) -> Result<Vec<u8>, ExecError> {
        if max_bytes > MAX_OUTPUT_BYTES {
            return Err(ExecError::InvalidArgument {
                reason: "max_bytes exceeds hard limit of 64 MiB",
            });
        }
        let deadline = self.io_deadline()?;
        #[cfg(unix)]
        let stderr = self
            .stderr_pipe
            .as_mut()
            .ok_or(ExecError::InvalidArgument {
                reason: "child stderr is not piped or already taken",
            })?;
        #[cfg(not(unix))]
        let stderr = self
            .child
            .stderr
            .as_mut()
            .ok_or(ExecError::InvalidArgument {
                reason: "child stderr is not piped or already taken",
            })?;
        let cancel = Arc::new(AtomicBool::new(false));
        read_chunk(stderr, max_bytes, &cancel, deadline, "read child stderr")
    }

    fn spawn_deadline(&self) -> Option<Instant> {
        self.timeout
            .and_then(|dur| self.spawned_at.checked_add(dur))
    }

    fn deadline_expired(&self) -> bool {
        self.force_timed_out || self.spawn_deadline().is_some_and(|dl| Instant::now() >= dl)
    }

    /// Signals the process tree only while the leader is unreaped.
    fn signal_tree(&mut self, signal: Signal) -> Result<(), ExecError> {
        if self.reaped {
            return Ok(());
        }
        self.containment.signal(&mut self.child, signal)
    }

    fn reap_status(&mut self, timed_out: bool) -> Result<CommandStatus, ExecError> {
        if let Some(status) = &self.status {
            let mut status = status.clone();
            if timed_out || self.force_timed_out {
                status.timed_out = true;
                status.success = false;
            }
            self.terminating = false;
            return Ok(status);
        }
        let exit_status = self
            .child
            .wait()
            .map_err(|err| map_io_error("wait for child process", err))?;
        let timed_out = timed_out || self.force_timed_out;
        let status = status_from_exit(&exit_status, timed_out);
        self.status = Some(status.clone());
        self.reaped = true;
        self.terminating = false;
        Ok(status)
    }

    /// Sends the final group kill before reaping so a reused pgid is never targeted.
    fn escalate_timeout(&mut self) -> Result<CommandStatus, ExecError> {
        self.force_timed_out = true;
        let status = {
            let mut guard = self.begin_termination();
            let child = guard.child();
            let signal = child.kill_signal;
            let grace = child.kill_grace;
            if !child.reaped {
                if signal != Signal::SigKill && !grace.is_zero() {
                    let _ = child.signal_tree(signal);
                    wait_grace_unreaped(&child.child, grace);
                }
                let _ = child.signal_tree(Signal::SigKill);
            }
            child.reap_status(true)
        };
        if status.is_ok() {
            self.finish_stdin_after_exit();
        }
        status
    }

    fn io_deadline(&mut self) -> Result<Option<Instant>, ExecError> {
        if self.deadline_expired() {
            let _ = self.escalate_timeout();
            return Err(ExecError::Timeout {
                elapsed: self.timeout.unwrap_or(Duration::from_millis(1)),
            });
        }
        Ok(self.spawn_deadline())
    }

    /// Sends `signal` to the child process tree.
    ///
    /// No-ops if the leader has already been reaped (preventing PID reuse hazards).
    /// Does not reap first: an exited-but-unreaped leader still owns the process group.
    /// On Windows, [`Signal::SigTerm`] and [`Signal::SigKill`] terminate the job,
    /// while other signals fail with [`crate::exec::ExecErrorCode::UnsupportedSignal`].
    pub fn kill(&mut self, signal: Signal) -> Result<(), ExecError> {
        self.signal_tree(signal)
    }

    /// Marks grace-period termination so [`Self::try_wait`] will not reap.
    ///
    /// Unlike [`Self::begin_termination`], the flag stays set after this call
    /// returns. The owner must call [`Self::end_termination`] after the final
    /// group `SIGKILL` and reap. Use this when the child mutex is released
    /// during the grace sleep.
    pub fn latch_termination(&mut self) {
        self.terminating = true;
    }

    /// Marks grace-period termination and clears the flag when the guard drops.
    ///
    /// The guard must be held until after reap. Dropping it early lets a
    /// concurrent `try_wait` reap the leader.
    pub fn begin_termination(&mut self) -> TerminationGuard<'_> {
        self.terminating = true;
        TerminationGuard { child: self }
    }

    /// Clears the grace-period termination latch after the final group `SIGKILL`
    /// has been sent so the leader may be reaped.
    pub fn end_termination(&mut self) {
        self.terminating = false;
    }

    /// Reports whether a grace-period termination currently forbids reaping.
    #[must_use]
    pub const fn is_terminating(&self) -> bool {
        self.terminating
    }

    /// Non-blocking reap that also respects the grace-period termination latch.
    ///
    /// While [`Self::is_terminating`] is set it returns `Ok(None)` without
    /// reaping so a concurrent waiter cannot collect the leader before the
    /// final group `SIGKILL` is delivered.
    pub fn poll_reap(&mut self) -> Result<Option<CommandStatus>, ExecError> {
        if let Some(status) = self.status.clone() {
            self.terminating = false;
            return Ok(Some(status));
        }
        if self.terminating {
            return Ok(None);
        }
        self.try_wait_inner()
    }

    /// Non-blocking poll for child exit.
    ///
    /// Enforces the spawn deadline before accepting an exit as non-timed-out.
    /// While termination grace is running, returns `Ok(None)` without reaping so
    /// a concurrent caller cannot collect the leader before the final group
    /// `SIGKILL`.
    pub fn try_wait(&mut self) -> Result<Option<CommandStatus>, ExecError> {
        if let Some(status) = self.status.clone() {
            self.terminating = false;
            return Ok(Some(status));
        }
        if self.terminating {
            return Ok(None);
        }
        if self.deadline_expired() {
            return self.escalate_timeout().map(Some);
        }
        self.try_wait_inner()
    }

    fn try_wait_inner(&mut self) -> Result<Option<CommandStatus>, ExecError> {
        if let Some(status) = self.status.clone() {
            self.terminating = false;
            return Ok(Some(status));
        }
        if self.deadline_expired() {
            return self.escalate_timeout().map(Some);
        }
        match self
            .child
            .try_wait()
            .map_err(|err| map_io_error("try_wait child process", err))?
        {
            Some(exit_status) => {
                let timed_out = self.deadline_expired();
                if timed_out {
                    self.force_timed_out = true;
                }
                let status = status_from_exit(&exit_status, timed_out);
                self.status = Some(status.clone());
                self.reaped = true;
                self.terminating = false;
                self.finish_stdin_after_exit();
                Ok(Some(status))
            }
            None => Ok(None),
        }
    }

    fn finish_stdin_after_exit(&mut self) {
        if let Some(writer) = self.stdin_writer.take() {
            finish_writer_after_exit(writer, &self.stdin_cancel);
        }
    }

    /// Waits for the child process to exit and reaps it.
    ///
    /// When a spawn timeout is configured this never falls back to an unbounded
    /// `child.wait()`.
    pub fn wait(&mut self) -> Result<CommandStatus, ExecError> {
        if let Some(status) = self.status.clone() {
            self.terminating = false;
            self.finish_stdin_after_exit();
            return Ok(status);
        }
        if self.timeout.is_some() {
            loop {
                if self.deadline_expired() {
                    let status = self.escalate_timeout()?;
                    self.finish_stdin_after_exit();
                    return Ok(status);
                }
                match self
                    .child
                    .try_wait()
                    .map_err(|err| map_io_error("wait for child process", err))?
                {
                    Some(exit_status) => {
                        let timed_out = self.deadline_expired();
                        if timed_out {
                            self.force_timed_out = true;
                        }
                        let status = status_from_exit(&exit_status, timed_out);
                        self.status = Some(status.clone());
                        self.reaped = true;
                        self.terminating = false;
                        self.finish_stdin_after_exit();
                        return Ok(status);
                    }
                    None => std::thread::sleep(Duration::from_millis(10)),
                }
            }
        }
        let status = self.reap_status(false)?;
        self.finish_stdin_after_exit();
        Ok(status)
    }

    /// Closes any remaining `stdin` handle, concurrently drains `stdout` and `stderr`
    /// up to `max_output_bytes` per stream, and waits for exit (enforcing `timeout` if set).
    pub fn wait_with_output(
        mut self,
        max_output_bytes: usize,
        timeout: Option<Duration>,
    ) -> Result<CommandOutput, ExecError> {
        if max_output_bytes > MAX_OUTPUT_BYTES {
            return Err(ExecError::InvalidArgument {
                reason: "max_output_bytes exceeds hard limit of 64 MiB",
            });
        }
        if let Some(dur) = timeout {
            validate_positive_duration(dur, "timeout")?;
        }
        let op_deadline = timeout.and_then(|dur| Instant::now().checked_add(dur));
        let combined_deadline = match (self.spawn_deadline(), op_deadline) {
            (Some(spawn), Some(op)) => Some(spawn.min(op)),
            (Some(spawn), None) => Some(spawn),
            (None, op) => op,
        };
        let overall_deadline = combined_deadline;

        // Close an interactive stdin pipe so children awaiting EOF do not deadlock.
        // Fixed `StdioMode::Bytes` input must finish writing; cancelling that
        // writer drops unread bytes before the child sees them.
        if self.stdin_writer.is_none() {
            self.close_stdin();
        } else {
            #[cfg(unix)]
            drop(self.stdin_pipe.take());
            #[cfg(not(unix))]
            drop(self.child.stdin.take());
        }

        let stdout_exceeded = Arc::new(AtomicBool::new(false));
        let stderr_exceeded = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));

        #[cfg(unix)]
        let stdout_handle = self.stdout_pipe.take().map(|pipe| {
            spawn_unix_reader(
                pipe,
                max_output_bytes,
                Arc::clone(&stdout_exceeded),
                Arc::clone(&cancel),
            )
        });
        #[cfg(not(unix))]
        let stdout_handle = self.child.stdout.take().map(|pipe| {
            spawn_generic_reader(
                pipe,
                max_output_bytes,
                Arc::clone(&stdout_exceeded),
                Arc::clone(&cancel),
            )
        });

        #[cfg(unix)]
        let stderr_handle = self.stderr_pipe.take().map(|pipe| {
            spawn_unix_reader(
                pipe,
                max_output_bytes,
                Arc::clone(&stderr_exceeded),
                Arc::clone(&cancel),
            )
        });
        #[cfg(not(unix))]
        let stderr_handle = self.child.stderr.take().map(|pipe| {
            spawn_generic_reader(
                pipe,
                max_output_bytes,
                Arc::clone(&stderr_exceeded),
                Arc::clone(&cancel),
            )
        });

        let budget = combined_deadline.map(|dl| dl.saturating_duration_since(Instant::now()));
        let wait_res = if let Some(status) = self.status.take() {
            self.terminating = false;
            Ok((None, Some(status)))
        } else {
            wait_with_timeout_and_escalation(
                &mut self.child,
                &self.containment,
                budget,
                self.kill_signal,
                self.kill_grace,
                &stdout_exceeded,
                &stderr_exceeded,
            )
            .map(|(exit, timed_out)| (Some((exit, timed_out)), None))
        };

        let (exit_pair, cached_status, wait_err) = match wait_res {
            Ok((exit_pair, cached)) => {
                // The helper reaped the leader. Mark it before Drop so a recycled
                // pgid is never signaled.
                self.reaped = true;
                self.terminating = false;
                (exit_pair, cached, None)
            }
            Err(err) => {
                let _ = self.containment.signal(&mut self.child, Signal::SigKill);
                let _ = self.child.wait();
                self.reaped = true;
                self.terminating = false;
                (None, None, Some(err))
            }
        };

        let timed_out = exit_pair.as_ref().is_some_and(|(_, t)| *t)
            || cached_status.as_ref().is_some_and(|s| s.timed_out);
        let _exceeded =
            stdout_exceeded.load(Ordering::Acquire) || stderr_exceeded.load(Ordering::Acquire);
        let _ = overall_deadline;
        // Always bound the post-exit drain so an fd-inheriting descendant cannot
        // hang `waitWithOutput` forever when no caller timeout was set.
        let drain_deadline = Instant::now().checked_add(PIPE_DRAIN_GRACE);

        // The child has exited. A grandchild holding the stdin read end must
        // not hang this join, even when the caller set no timeout.
        self.finish_stdin_after_exit();

        let mut read_error: Option<io::Error> = None;
        let (stdout, stdout_hold) = if let Some(ref handle) = stdout_handle {
            let (buf, err, budget) = collect_stream(&handle.signal, drain_deadline);
            if read_error.is_none() {
                read_error = err;
            }
            (buf, budget.map(Arc::new))
        } else {
            (Vec::new(), None)
        };
        let (stderr, stderr_hold) = if let Some(ref handle) = stderr_handle {
            let (buf, err, budget) = collect_stream(&handle.signal, drain_deadline);
            if read_error.is_none() {
                read_error = err;
            }
            (buf, budget.map(Arc::new))
        } else {
            (Vec::new(), None)
        };
        let mut budgets = Vec::new();
        if let Some(hold) = stdout_hold.clone() {
            budgets.push(hold);
        }
        if let Some(hold) = stderr_hold.clone() {
            budgets.push(hold);
        }

        if drain_deadline.is_some() {
            cancel.store(true, Ordering::Release);
        }
        if let Some(handle) = stdout_handle {
            handle.finish(drain_deadline.is_some());
        }
        if let Some(handle) = stderr_handle {
            handle.finish(drain_deadline.is_some());
        }

        if let Some(err) = wait_err {
            return Err(map_io_error("wait for child process", err));
        }
        if stdout_exceeded.load(Ordering::Acquire) {
            return Err(ExecError::OutputTooLarge {
                limit: max_output_bytes,
                stream: "stdout",
                stdout,
                stderr,
                stdout_hold,
                stderr_hold,
            });
        }
        if stderr_exceeded.load(Ordering::Acquire) {
            return Err(ExecError::OutputTooLarge {
                limit: max_output_bytes,
                stream: "stderr",
                stdout,
                stderr,
                stdout_hold,
                stderr_hold,
            });
        }
        if let Some(err) = read_error
            && !timed_out
        {
            return Err(map_io_error("read child process output", err));
        }

        if let Some(cached) = cached_status {
            return Ok(CommandOutput {
                code: cached.code,
                signal: cached.signal,
                success: cached.success,
                stdout,
                stderr,
                timed_out: cached.timed_out,
                truncated: false,
                budget: budgets,
            });
        }

        let (exit_status, did_timeout) = exit_pair.ok_or(ExecError::Io {
            context: "wait for child process",
            source: io::Error::other("child exit status unavailable"),
        })?;
        let mut out = output_from_exit(&exit_status, stdout, stderr, did_timeout, false);
        out.budget = budgets;
        Ok(out)
    }
}

#[cfg(unix)]
fn read_chunk(
    reader: &mut std::fs::File,
    max_bytes: usize,
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
    context: &'static str,
) -> Result<Vec<u8>, ExecError> {
    let _ = context;
    if max_bytes == 0 {
        return Err(ExecError::InvalidArgument {
            reason: "max_bytes must be greater than zero",
        });
    }
    let mut buf = vec![0u8; max_bytes.min(READ_CHUNK_CAP)];
    let n = contain::read_cancellable(reader, &mut buf, cancel, deadline)?;
    buf.truncate(n);
    Ok(buf)
}

#[cfg(not(unix))]
fn read_chunk(
    reader: &mut impl io::Read,
    max_bytes: usize,
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
    context: &'static str,
) -> Result<Vec<u8>, ExecError> {
    let _ = context;
    if max_bytes == 0 {
        return Err(ExecError::InvalidArgument {
            reason: "max_bytes must be greater than zero",
        });
    }
    let mut buf = vec![0u8; max_bytes.min(READ_CHUNK_CAP)];
    let n = contain::read_cancellable(reader, &mut buf, cancel, deadline)?;
    buf.truncate(n);
    Ok(buf)
}

#[cfg(unix)]
fn file_to_stdout(file: std::fs::File) -> ChildStdout {
    ChildStdout::from(OwnedFd::from(file))
}

#[cfg(unix)]
fn file_to_stderr(file: std::fs::File) -> ChildStderr {
    ChildStderr::from(OwnedFd::from(file))
}

#[cfg(unix)]
fn configure_unix_output_stdio(
    cmd: &mut Command,
    mode: &StdioMode,
    is_stdout: bool,
) -> Result<Option<std::fs::File>, ExecError> {
    let stream = match mode {
        StdioMode::Inherit => {
            if is_stdout {
                cmd.stdout(Stdio::inherit());
            } else {
                cmd.stderr(Stdio::inherit());
            }
            None
        }
        StdioMode::Null => {
            if is_stdout {
                cmd.stdout(Stdio::null());
            } else {
                cmd.stderr(Stdio::null());
            }
            None
        }
        StdioMode::Piped => {
            let (parent, child) = contain::anon_pipe()?;
            let stdio = Stdio::from(child);
            if is_stdout {
                cmd.stdout(stdio);
            } else {
                cmd.stderr(stdio);
            }
            Some(parent)
        }
        StdioMode::Bytes(_) => {
            return Err(ExecError::InvalidArgument {
                reason: "StdioMode::Bytes is only valid for stdin",
            });
        }
    };
    Ok(stream)
}

#[cfg(not(unix))]
fn configure_output_stdio(
    cmd: &mut Command,
    mode: &StdioMode,
    is_stdout: bool,
) -> Result<(), ExecError> {
    let stdio = match mode {
        StdioMode::Inherit => Stdio::inherit(),
        StdioMode::Piped => Stdio::piped(),
        StdioMode::Null => Stdio::null(),
        StdioMode::Bytes(_) => {
            return Err(ExecError::InvalidArgument {
                reason: "StdioMode::Bytes is only valid for stdin",
            });
        }
    };
    if is_stdout {
        cmd.stdout(stdio);
    } else {
        cmd.stderr(stdio);
    }
    Ok(())
}

fn execute_sync_inner(
    spec: &CommandSpec,
    stdin_mode: &StdioMode,
    stdout_mode: &StdioMode,
    stderr_mode: &StdioMode,
) -> Result<CommandOutput, ExecError> {
    if matches!(stdin_mode, StdioMode::Piped) {
        return Err(ExecError::InvalidArgument {
            reason: "stdin 'piped' requires spawn()",
        });
    }
    let mut cmd = build_command(spec)?;
    let max_bytes = spec.max_output_bytes;
    let stdout_exceeded = Arc::new(AtomicBool::new(false));
    let stderr_exceeded = Arc::new(AtomicBool::new(false));
    let stdin_cancel = Arc::new(AtomicBool::new(false));
    let cancel = Arc::new(AtomicBool::new(false));

    #[cfg(unix)]
    let (mut child, containment, stdin_handle, stdout_handle, stderr_handle) = {
        let stdin_pair = match stdin_mode {
            StdioMode::Inherit => {
                cmd.stdin(Stdio::inherit());
                None
            }
            StdioMode::Null | StdioMode::Piped => {
                cmd.stdin(Stdio::null());
                None
            }
            StdioMode::Bytes(bytes) => {
                let (child_in, parent_in) = contain::anon_pipe()?;
                cmd.stdin(Stdio::from(child_in));
                Some((parent_in, Arc::<[u8]>::from(bytes.as_slice())))
            }
        };

        let stdout_pair = match stdout_mode {
            StdioMode::Inherit => {
                cmd.stdout(Stdio::inherit());
                None
            }
            StdioMode::Null => {
                cmd.stdout(Stdio::null());
                None
            }
            StdioMode::Piped => {
                let (parent_out, child_out) = contain::anon_pipe()?;
                cmd.stdout(Stdio::from(child_out));
                Some(parent_out)
            }
            StdioMode::Bytes(_) => {
                return Err(ExecError::InvalidArgument {
                    reason: "StdioMode::Bytes is only valid for stdin",
                });
            }
        };

        let stderr_pair = match stderr_mode {
            StdioMode::Inherit => {
                cmd.stderr(Stdio::inherit());
                None
            }
            StdioMode::Null => {
                cmd.stderr(Stdio::null());
                None
            }
            StdioMode::Piped => {
                let (parent_err, child_err) = contain::anon_pipe()?;
                cmd.stderr(Stdio::from(child_err));
                Some(parent_err)
            }
            StdioMode::Bytes(_) => {
                return Err(ExecError::InvalidArgument {
                    reason: "StdioMode::Bytes is only valid for stdin",
                });
            }
        };

        let _spawn_guard = contain::lock_process_spawn();
        let child = cmd
            .spawn()
            .map_err(|err| map_io_error("spawn child process", err))?;
        drop(_spawn_guard);
        // Drop `cmd` immediately so parent never retains child-side FDs.
        drop(cmd);
        let containment = Containment::attach(&child);

        let stdin_handle =
            stdin_pair.map(|(pipe, data)| spawn_unix_writer(pipe, data, Arc::clone(&stdin_cancel)));
        let stdout_handle = stdout_pair.map(|pipe| {
            spawn_unix_reader(
                pipe,
                max_bytes,
                Arc::clone(&stdout_exceeded),
                Arc::clone(&cancel),
            )
        });
        let stderr_handle = stderr_pair.map(|pipe| {
            spawn_unix_reader(
                pipe,
                max_bytes,
                Arc::clone(&stderr_exceeded),
                Arc::clone(&cancel),
            )
        });

        (
            child,
            containment,
            stdin_handle,
            stdout_handle,
            stderr_handle,
        )
    };

    #[cfg(not(unix))]
    let (mut child, containment, stdin_handle, stdout_handle, stderr_handle) = {
        let has_stdin_bytes = match stdin_mode {
            StdioMode::Inherit => {
                cmd.stdin(Stdio::inherit());
                None
            }
            StdioMode::Null | StdioMode::Piped => {
                cmd.stdin(Stdio::null());
                None
            }
            StdioMode::Bytes(bytes) => {
                cmd.stdin(Stdio::piped());
                Some(Arc::<[u8]>::from(bytes.as_slice()))
            }
        };
        configure_output_stdio(&mut cmd, stdout_mode, true)?;
        configure_output_stdio(&mut cmd, stderr_mode, false)?;

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            cmd.creation_flags(0x0000_0004);
        }
        let mut child = cmd
            .spawn()
            .map_err(|err| map_io_error("spawn child process", err))?;
        drop(cmd);
        #[cfg(windows)]
        let containment = Containment::attach_suspended(&mut child)?;
        #[cfg(not(windows))]
        let containment = Containment::attach(&child);

        let stdin_pipe = child.stdin.take();
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let stdin_handle = stdin_pipe
            .zip(has_stdin_bytes)
            .map(|(pipe, data)| spawn_generic_writer(pipe, data, Arc::clone(&stdin_cancel)));
        let stdout_handle = stdout_pipe.map(|pipe| {
            spawn_generic_reader(
                pipe,
                max_bytes,
                Arc::clone(&stdout_exceeded),
                Arc::clone(&cancel),
            )
        });
        let stderr_handle = stderr_pipe.map(|pipe| {
            spawn_generic_reader(
                pipe,
                max_bytes,
                Arc::clone(&stderr_exceeded),
                Arc::clone(&cancel),
            )
        });

        (
            child,
            containment,
            stdin_handle,
            stdout_handle,
            stderr_handle,
        )
    };

    let overall_deadline = spec.timeout.and_then(|d| Instant::now().checked_add(d));
    let mut timed_out = false;
    let mut exit_status: Option<ExitStatus> = None;
    let mut wait_error: Option<io::Error> = None;

    match wait_with_timeout_and_escalation(
        &mut child,
        &containment,
        spec.timeout,
        spec.kill_signal,
        spec.kill_grace,
        &stdout_exceeded,
        &stderr_exceeded,
    ) {
        Ok((status, did_timeout)) => {
            exit_status = Some(status);
            timed_out = did_timeout;
        }
        Err(err) => {
            let _ = child.kill();
            let _ = child.wait();
            wait_error = Some(err);
        }
    }

    let _exceeded =
        stdout_exceeded.load(Ordering::Acquire) || stderr_exceeded.load(Ordering::Acquire);
    let _ = overall_deadline;
    let grace_deadline = Instant::now().checked_add(PIPE_DRAIN_GRACE);

    let stdin_done = if let Some(ref handle) = stdin_handle {
        stdin_cancel.store(true, Ordering::Release);
        let stdin_deadline = Instant::now().checked_add(PIPE_DRAIN_GRACE);
        wait_for_done(&handle.signal, stdin_deadline)
    } else {
        true
    };

    let mut read_error: Option<io::Error> = None;
    let (stdout, stdout_hold) = if let Some(ref handle) = stdout_handle {
        let (buf, err, budget) = collect_stream(&handle.signal, grace_deadline);
        if read_error.is_none() {
            read_error = err;
        }
        (buf, budget.map(Arc::new))
    } else {
        (Vec::new(), None)
    };
    let (stderr, stderr_hold) = if let Some(ref handle) = stderr_handle {
        let (buf, err, budget) = collect_stream(&handle.signal, grace_deadline);
        if read_error.is_none() {
            read_error = err;
        }
        (buf, budget.map(Arc::new))
    } else {
        (Vec::new(), None)
    };
    let mut budgets = Vec::new();
    if let Some(hold) = stdout_hold.clone() {
        budgets.push(hold);
    }
    if let Some(hold) = stderr_hold.clone() {
        budgets.push(hold);
    }

    if grace_deadline.is_some() {
        cancel.store(true, Ordering::Release);
    }
    if let Some(handle) = stdin_handle {
        if stdin_done {
            handle.finish(false);
        } else {
            handle.detach();
        }
    }
    if let Some(handle) = stdout_handle {
        handle.finish(grace_deadline.is_some());
    }
    if let Some(handle) = stderr_handle {
        handle.finish(grace_deadline.is_some());
    }

    if let Some(err) = wait_error {
        return Err(map_io_error("wait for child process", err));
    }
    if stdout_exceeded.load(Ordering::Acquire) {
        return Err(ExecError::OutputTooLarge {
            limit: max_bytes,
            stream: "stdout",
            stdout,
            stderr,
            stdout_hold,
            stderr_hold,
        });
    }
    if stderr_exceeded.load(Ordering::Acquire) {
        return Err(ExecError::OutputTooLarge {
            limit: max_bytes,
            stream: "stderr",
            stdout,
            stderr,
            stdout_hold,
            stderr_hold,
        });
    }
    if let Some(err) = read_error
        && !timed_out
    {
        return Err(map_io_error("read child process output", err));
    }

    let exit_status = exit_status.ok_or(ExecError::Io {
        context: "wait for child process",
        source: io::Error::other("child exit status unavailable"),
    })?;

    let mut out = output_from_exit(&exit_status, stdout, stderr, timed_out, false);
    out.budget = budgets;
    Ok(out)
}

/// Absolutizes `cwd` once against the host process directory.
///
/// A relative `cwd` must be joined with [`std::env::current_dir`] a single
/// time. Joining it again when resolving a relative program or `PATH` entry
/// produces `cwd/cwd/...`.
fn absolutize_cwd(cwd: &std::path::Path) -> PathBuf {
    if cwd.is_absolute() {
        return cwd.to_path_buf();
    }
    match std::env::current_dir() {
        Ok(base) => base.join(cwd),
        Err(_) => cwd.to_path_buf(),
    }
}

/// Returns `(requested, canonical)`.
///
/// The child is started from `canonical` so the ELF/Mach-O/shebang check and
/// the executed inode agree. `requested` is preserved as argv0: tool shims
/// (for example a `python3` symlink to `mise`) dispatch on the name the caller
/// asked for, which `canonicalize` would erase.
fn child_program_paths(path: PathBuf, cwd: Option<&std::path::Path>) -> (PathBuf, PathBuf) {
    let requested = if path.is_absolute() {
        path
    } else {
        let base = cwd
            .map(absolutize_cwd)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        // `absolutize_cwd` already joined a relative cwd once. Do not prepend it again.
        base.join(path)
    };
    let canonical = std::fs::canonicalize(&requested).unwrap_or_else(|_| requested.clone());
    (requested, canonical)
}

fn reject_windows_batch(path: &std::path::Path) -> Result<(), ExecError> {
    #[cfg(windows)]
    {
        if is_windows_batch(path) {
            return Err(ExecError::InvalidArgument {
                reason: "batch files are not executed; vael:exec does not invoke a shell",
            });
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
    Ok(())
}

/// Installs a last `pre_exec` hook that `execve`s the validated absolute path.
///
/// Rust runs `pre_exec` after `dup2`, `chdir`, and the `SIGPIPE` reset. `execve`
/// never falls back to `/bin/sh` on `ENOEXEC`, so a FIFO, a non-binary, or a
/// swapped inode cannot be interpreted by a shell. Pointer arrays are built
/// before `spawn` because the child hook must stay async-signal-safe.
#[cfg(unix)]
#[allow(unsafe_code)]
fn install_direct_execve(
    cmd: &mut Command,
    spec: &CommandSpec,
    program: &std::path::Path,
    argv0: &std::path::Path,
) -> Result<(), ExecError> {
    use std::os::unix::process::CommandExt as _;

    let image = ExecImage::build(spec, program, argv0)?;
    let program_ptr = image.program_ptr;
    let argv_ptr = image.argv_ptr;
    let envp_ptr = image.envp_ptr;
    // SAFETY: the closure runs in the forked child and only calls
    // async-signal-safe `setpgid` and `execve`. The pointer arrays were built
    // in the parent and remain valid because `image` is moved, not rebuilt.
    unsafe {
        cmd.pre_exec(move || {
            let _keep = (
                &image.program,
                &image.argv,
                &image.envp,
                &image.argv_ptrs,
                &image.envp_ptrs,
            );
            if libc::setpgid(0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            let _ = libc::execve(
                program_ptr as *const libc::c_char,
                argv_ptr as *const *const libc::c_char,
                envp_ptr as *const *const libc::c_char,
            );
            Err(io::Error::last_os_error())
        });
    }
    Ok(())
}

#[cfg(unix)]
struct ExecImage {
    program: std::ffi::CString,
    argv: Vec<std::ffi::CString>,
    envp: Vec<std::ffi::CString>,
    argv_ptrs: Vec<usize>,
    envp_ptrs: Vec<usize>,
    program_ptr: usize,
    argv_ptr: usize,
    envp_ptr: usize,
}

#[cfg(unix)]
impl ExecImage {
    fn build(
        spec: &CommandSpec,
        program: &std::path::Path,
        argv0: &std::path::Path,
    ) -> Result<Self, ExecError> {
        use std::ffi::CString;

        let program = cstring_os(program, "program path contains NUL")?;
        let mut argv = Vec::with_capacity(spec.args.len() + 1);
        argv.push(cstring_os(argv0, "argv0 contains NUL")?);
        for arg in &spec.args {
            argv.push(
                CString::new(arg.as_str()).map_err(|_| ExecError::InvalidArgument {
                    reason: "argument contains NUL",
                })?,
            );
        }
        let envp = build_unix_envp(spec)?;
        let program_ptr = program.as_ptr() as usize;
        let mut argv_ptrs: Vec<usize> = argv.iter().map(|s| s.as_ptr() as usize).collect();
        argv_ptrs.push(0);
        let mut envp_ptrs: Vec<usize> = envp.iter().map(|s| s.as_ptr() as usize).collect();
        envp_ptrs.push(0);
        let argv_ptr = argv_ptrs.as_ptr() as usize;
        let envp_ptr = envp_ptrs.as_ptr() as usize;
        Ok(Self {
            program,
            argv,
            envp,
            argv_ptrs,
            envp_ptrs,
            program_ptr,
            argv_ptr,
            envp_ptr,
        })
    }
}

#[cfg(unix)]
fn cstring_os(
    path: &std::path::Path,
    reason: &'static str,
) -> Result<std::ffi::CString, ExecError> {
    use std::os::unix::ffi::OsStrExt as _;
    std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| ExecError::InvalidArgument { reason })
}

#[cfg(unix)]
fn build_unix_envp(spec: &CommandSpec) -> Result<Vec<std::ffi::CString>, ExecError> {
    use std::ffi::{CString, OsString};
    use std::os::unix::ffi::OsStrExt as _;

    let mut pairs: Vec<(OsString, OsString)> = if spec.clear_env {
        Vec::new()
    } else if let Some(base) = &spec.env_base {
        base.iter()
            .map(|(k, v)| (OsString::from(k.as_str()), OsString::from(v.as_str())))
            .collect()
    } else {
        // `vars()` panics when the host environment contains non-UTF-8 bytes.
        std::env::vars_os().collect()
    };
    for op in &spec.env_ops {
        match op {
            EnvOp::Set(key, value) => {
                let key_os = OsString::from(key.as_str());
                if let Some(existing) = pairs.iter_mut().find(|(k, _)| k == &key_os) {
                    existing.1 = OsString::from(value.as_str());
                } else {
                    pairs.push((key_os, OsString::from(value.as_str())));
                }
            }
            EnvOp::Remove(key) => {
                let key_os = OsString::from(key.as_str());
                pairs.retain(|(k, _)| k != &key_os);
            }
        }
    }
    let mut envp = Vec::with_capacity(pairs.len());
    for (key, value) in pairs {
        let key_bytes = key.as_bytes();
        let value_bytes = value.as_bytes();
        if key_bytes.contains(&0) || value_bytes.contains(&0) {
            continue;
        }
        let mut bytes = Vec::with_capacity(key_bytes.len() + 1 + value_bytes.len());
        bytes.extend_from_slice(key_bytes);
        bytes.push(b'=');
        bytes.extend_from_slice(value_bytes);
        if let Ok(entry) = CString::new(bytes) {
            envp.push(entry);
        }
    }
    Ok(envp)
}

#[cfg(windows)]
fn is_windows_batch(path: &std::path::Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let trimmed = name.trim_end_matches([' ', '.']);
    let ext = std::path::Path::new(trimmed)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd")
}

fn build_command(spec: &CommandSpec) -> Result<Command, ExecError> {
    let (requested_program, resolved_program) =
        child_program_paths(resolve_program_for_spawn(spec)?, spec.cwd.as_deref());
    reject_windows_batch(&requested_program)?;
    reject_windows_batch(&resolved_program)?;
    #[cfg(unix)]
    let mut cmd = {
        use std::os::unix::process::CommandExt as _;
        let mut cmd = Command::new(&resolved_program);
        cmd.arg0(requested_program.as_os_str());
        cmd
    };
    #[cfg(not(unix))]
    let mut cmd = Command::new(&resolved_program);
    cmd.args(&spec.args);
    // Remaining env/cwd setup follows. Unix `execve` is installed last so it
    // runs after `Containment::prepare`'s `setpgid` hook.

    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    if spec.clear_env || spec.env_base.is_some() {
        cmd.env_clear();
    }
    if let Some(base) = &spec.env_base {
        for (key, value) in base {
            cmd.env(key, value);
        }
    }
    for op in &spec.env_ops {
        match op {
            EnvOp::Set(key, val) => {
                cmd.env(key, val);
            }
            EnvOp::Remove(key) => {
                cmd.env_remove(key);
            }
        }
    }
    Containment::prepare(&mut cmd);
    #[cfg(unix)]
    {
        let program = if resolved_program.is_absolute() {
            resolved_program.clone()
        } else {
            let base = spec
                .cwd
                .clone()
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            base.join(&resolved_program)
        };
        install_direct_execve(&mut cmd, spec, &program, &requested_program)?;
    }
    Ok(cmd)
}

fn resolve_program_for_spawn(spec: &CommandSpec) -> Result<PathBuf, ExecError> {
    #[cfg(windows)]
    {
        if !crate::exec::which::is_bare_program_name_win(&spec.program) {
            return Ok(PathBuf::from(&spec.program));
        }
        let env_lookup = |target: &str| -> Option<std::ffi::OsString> {
            let mut removed = false;
            let mut value: Option<String> = None;
            for op in &spec.env_ops {
                match op {
                    EnvOp::Set(k, v) if k.eq_ignore_ascii_case(target) => {
                        removed = false;
                        value = Some(v.clone());
                    }
                    EnvOp::Remove(k) if k.eq_ignore_ascii_case(target) => {
                        removed = true;
                        value = None;
                    }
                    _ => {}
                }
            }
            if let Some(v) = value {
                return Some(std::ffi::OsString::from(v));
            }
            if removed || spec.clear_env {
                return None;
            }
            if let Some(base) = &spec.env_base {
                return base
                    .iter()
                    .rev()
                    .find(|(k, _)| k.eq_ignore_ascii_case(target))
                    .map(|(_, v)| std::ffi::OsString::from(v));
            }
            std::env::var_os(target)
        };
        let path_var = env_lookup("PATH");
        let pathext_var = env_lookup("PATHEXT");
        crate::exec::which::resolve_bare_program_in_path(
            &spec.program,
            path_var.as_deref(),
            pathext_var.as_deref(),
            ';',
        )
        .ok_or_else(|| ExecError::NotFound {
            source: io::Error::new(
                io::ErrorKind::NotFound,
                "executable not found on absolute PATH entries",
            ),
        })
    }
    #[cfg(not(windows))]
    {
        let env_lookup = |target: &str| -> Option<std::ffi::OsString> {
            let mut removed = false;
            let mut value: Option<String> = None;
            for op in &spec.env_ops {
                match op {
                    EnvOp::Set(k, v) if k == target => {
                        removed = false;
                        value = Some(v.clone());
                    }
                    EnvOp::Remove(k) if k == target => {
                        removed = true;
                        value = None;
                    }
                    _ => {}
                }
            }
            if let Some(v) = value {
                return Some(std::ffi::OsString::from(v));
            }
            if removed || spec.clear_env {
                return None;
            }
            if let Some(base) = &spec.env_base {
                return base
                    .iter()
                    .rev()
                    .find(|(k, _)| k.as_str() == target)
                    .map(|(_, v)| std::ffi::OsString::from(v));
            }
            std::env::var_os(target)
        };
        if spec.program.contains('/') {
            return Ok(PathBuf::from(&spec.program));
        }
        let path_var = env_lookup("PATH");
        let effective_cwd = spec.cwd.as_deref().map(absolutize_cwd);
        crate::exec::which::resolve_unix_program(
            &spec.program,
            path_var.as_deref(),
            effective_cwd.as_deref(),
        )
        .ok_or_else(|| ExecError::NotFound {
            source: io::Error::new(
                io::ErrorKind::NotFound,
                "executable not found on configured PATH",
            ),
        })
    }
}

fn wait_with_timeout_and_escalation(
    child: &mut Child,
    containment: &Containment,
    timeout: Option<Duration>,
    kill_signal: Signal,
    kill_grace: Duration,
    stdout_exceeded: &Arc<AtomicBool>,
    stderr_exceeded: &Arc<AtomicBool>,
) -> io::Result<(ExitStatus, bool)> {
    let deadline = match timeout {
        Some(dur) => Some(Instant::now().checked_add(dur).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "timeout overflows clock")
        })?),
        None => None,
    };
    let mut sleep_dur = Duration::from_millis(1);

    loop {
        // Deadline is checked before `try_wait` so a late exit is not accepted
        // as non-timed-out, and the group is signaled before the leader is reaped.
        if deadline.is_some_and(|dl| Instant::now() >= dl) {
            break;
        }
        if stdout_exceeded.load(Ordering::Acquire) || stderr_exceeded.load(Ordering::Acquire) {
            let _ = containment.signal(child, Signal::SigKill);
            let status = child.wait()?;
            return Ok((status, deadline.is_some_and(|dl| Instant::now() >= dl)));
        }
        if let Some(status) = child.try_wait()? {
            let timed_out = deadline.is_some_and(|dl| Instant::now() >= dl);
            return Ok((status, timed_out));
        }

        if let Some(deadline) = deadline {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(now);
            std::thread::sleep(sleep_dur.min(remaining));
        } else {
            std::thread::sleep(sleep_dur);
        }
        sleep_dur = (sleep_dur * 2).min(Duration::from_millis(10));
    }

    // Timeout reached. Do not reap during the grace window: an exited leader
    // still owns the process group until the final SIGKILL has been sent.
    if kill_signal != Signal::SigKill && !kill_grace.is_zero() {
        let _ = containment.signal(child, kill_signal);
        wait_grace_unreaped(child, kill_grace);
    }

    // Escalate to SIGKILL / unconditional termination and reap.
    let _ = containment.signal(child, Signal::SigKill);
    let status = child.wait()?;
    Ok((status, true))
}

#[derive(Default)]
struct StreamState {
    buf: Vec<u8>,
    done: bool,
    err: Option<io::Error>,
    budget: Option<OutputBudgetHold>,
}

struct WorkerHandle<T> {
    signal: Arc<(Mutex<T>, Condvar)>,
    cancel: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    join: Option<JoinHandle<()>>,
}

impl<T> std::fmt::Debug for WorkerHandle<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerHandle")
            .field("has_join", &self.join.is_some())
            .finish()
    }
}

impl<T> WorkerHandle<T> {
    fn finish(self, force_stop: bool) {
        if let Some(join) = self.join {
            if force_stop {
                self.cancel.store(true, Ordering::Release);
                join_cancellable_worker(join, self.thread_id.load(Ordering::Acquire), &self.cancel);
            } else {
                let _ = join.join();
            }
        }
    }

    /// Cancels the worker and detaches it without an unbounded join.
    fn detach(self) {
        self.cancel.store(true, Ordering::Release);
        contain::cancel_thread_io(self.thread_id.load(Ordering::Acquire));
        drop(self.join);
    }
}

#[cfg(unix)]
fn spawn_unix_writer(
    mut stream: std::fs::File,
    payload: Arc<[u8]>,
    cancel: Arc<AtomicBool>,
) -> WorkerHandle<bool> {
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let worker_signal = Arc::clone(&signal);
    let worker_cancel = Arc::clone(&cancel);
    let thread_id = Arc::new(AtomicU32::new(0));
    let worker_tid = Arc::clone(&thread_id);
    let join = std::thread::spawn(move || {
        worker_tid.store(current_thread_id(), Ordering::Release);
        let _ = contain::write_cancellable(&mut stream, &payload, &worker_cancel, None);
        drop(stream);
        let (lock, cvar) = &*worker_signal;
        let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
        *done = true;
        cvar.notify_all();
    });
    WorkerHandle {
        signal,
        cancel,
        thread_id,
        join: Some(join),
    }
}

#[cfg(not(unix))]
fn spawn_generic_writer(
    mut pipe: impl io::Write + Send + 'static,
    payload: Arc<[u8]>,
    cancel: Arc<AtomicBool>,
) -> WorkerHandle<bool> {
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let worker_signal = Arc::clone(&signal);
    let thread_id = Arc::new(AtomicU32::new(0));
    let worker_tid = Arc::clone(&thread_id);
    let worker_cancel = Arc::clone(&cancel);
    let join = std::thread::spawn(move || {
        worker_tid.store(current_thread_id(), Ordering::Release);
        while !worker_cancel.load(Ordering::Acquire) {
            match pipe.write_all(&payload) {
                Ok(()) => break,
                Err(_) => break,
            }
        }
        drop(pipe);
        let (lock, cvar) = &*worker_signal;
        let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
        *done = true;
        cvar.notify_all();
    });
    WorkerHandle {
        signal,
        cancel,
        thread_id,
        join: Some(join),
    }
}

#[cfg(unix)]
fn spawn_unix_reader(
    mut stream: std::fs::File,
    max_bytes: usize,
    exceeded: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
) -> WorkerHandle<StreamState> {
    let signal = Arc::new((Mutex::new(StreamState::default()), Condvar::new()));
    let worker_signal = Arc::clone(&signal);
    let worker_cancel = Arc::clone(&cancel);
    let join = std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        let mut hold = OutputBudgetHold::charge(0).ok();
        loop {
            if worker_cancel.load(Ordering::Acquire) {
                let (lock, cvar) = &*worker_signal;
                let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                park_stream_budget(&mut state, &mut hold);
                state.done = true;
                cvar.notify_all();
                break;
            }
            let read_res = contain::read_cancellable(&mut stream, &mut chunk, &worker_cancel, None);
            match read_res {
                Ok(0) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    park_stream_budget(&mut state, &mut hold);
                    state.done = true;
                    cvar.notify_all();
                    break;
                }
                Ok(n) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if hold.is_none() {
                        hold = state.budget.take();
                    }
                    if hold.is_none() {
                        state.done = true;
                        cvar.notify_all();
                        drop(state);
                        drop(stream);
                        break;
                    }
                    let remaining = max_bytes.saturating_sub(state.buf.len());
                    let take = n.min(remaining);
                    let charged = hold
                        .as_mut()
                        .is_some_and(|existing| existing.grow(take).is_ok());
                    if !charged {
                        exceeded.store(true, Ordering::Release);
                        state.err = Some(io::Error::other("output budget exceeded"));
                        park_stream_budget(&mut state, &mut hold);
                        state.done = true;
                        cvar.notify_all();
                        drop(state);
                        drop(stream);
                        break;
                    }
                    if n > remaining {
                        state.buf.extend_from_slice(&chunk[..remaining]);
                        exceeded.store(true, Ordering::Release);
                        state.budget = hold.take();
                        state.done = true;
                        cvar.notify_all();
                        drop(state);
                        drop(stream);
                        break;
                    }
                    state.buf.extend_from_slice(&chunk[..n]);
                    state.budget = hold.take();
                }
                Err(ExecError::Aborted) | Err(ExecError::Timeout { .. }) => continue,
                Err(err) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    state.err = Some(io::Error::other(err.to_string()));
                    park_stream_budget(&mut state, &mut hold);
                    state.done = true;
                    cvar.notify_all();
                    drop(state);
                    drop(stream);
                    break;
                }
            }
        }
    });
    WorkerHandle {
        signal,
        cancel,
        thread_id: Arc::new(AtomicU32::new(0)),
        join: Some(join),
    }
}

#[cfg(not(unix))]
fn spawn_generic_reader(
    mut reader: impl io::Read + Send + 'static,
    max_bytes: usize,
    exceeded: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
) -> WorkerHandle<StreamState> {
    let signal = Arc::new((Mutex::new(StreamState::default()), Condvar::new()));
    let worker_signal = Arc::clone(&signal);
    let thread_id = Arc::new(AtomicU32::new(0));
    let worker_tid = Arc::clone(&thread_id);
    let worker_cancel = Arc::clone(&cancel);
    let join = std::thread::spawn(move || {
        worker_tid.store(current_thread_id(), Ordering::Release);
        let mut chunk = [0u8; 8192];
        let mut hold = OutputBudgetHold::charge(0).ok();
        loop {
            if worker_cancel.load(Ordering::Acquire) {
                let (lock, cvar) = &*worker_signal;
                let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                park_stream_budget(&mut state, &mut hold);
                state.done = true;
                cvar.notify_all();
                break;
            }
            match contain::read_cancellable(&mut reader, &mut chunk, &worker_cancel, None) {
                Ok(0) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    park_stream_budget(&mut state, &mut hold);
                    state.done = true;
                    cvar.notify_all();
                    break;
                }
                Ok(n) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if hold.is_none() {
                        hold = state.budget.take();
                    }
                    if hold.is_none() {
                        state.done = true;
                        cvar.notify_all();
                        drop(state);
                        drop(reader);
                        break;
                    }
                    let remaining = max_bytes.saturating_sub(state.buf.len());
                    let take = n.min(remaining);
                    let charged = hold
                        .as_mut()
                        .is_some_and(|existing| existing.grow(take).is_ok());
                    if !charged {
                        exceeded.store(true, Ordering::Release);
                        state.err = Some(io::Error::other("output budget exceeded"));
                        park_stream_budget(&mut state, &mut hold);
                        state.done = true;
                        cvar.notify_all();
                        drop(state);
                        drop(reader);
                        break;
                    }
                    if n > remaining {
                        state.buf.extend_from_slice(&chunk[..remaining]);
                        exceeded.store(true, Ordering::Release);
                        state.budget = hold.take();
                        state.done = true;
                        cvar.notify_all();
                        drop(state);
                        drop(reader);
                        break;
                    }
                    state.buf.extend_from_slice(&chunk[..n]);
                    state.budget = hold.take();
                }
                Err(ExecError::Aborted) | Err(ExecError::Timeout { .. }) => continue,
                Err(err) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    state.err = Some(io::Error::other(err.to_string()));
                    park_stream_budget(&mut state, &mut hold);
                    state.done = true;
                    cvar.notify_all();
                    break;
                }
            }
        }
    });
    WorkerHandle {
        signal,
        cancel,
        thread_id,
        join: Some(join),
    }
}

#[allow(unsafe_code)]
fn current_thread_id() -> u32 {
    #[cfg(unix)]
    {
        // SAFETY: `pthread_self` returns the calling thread id. We only use it
        // as an opaque token; Unix cancellation uses poll, not this id.
        let _ = unsafe { libc::pthread_self() };
        0
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThreadId() -> u32;
        }
        // SAFETY: returns the calling thread's id. No pointers involved.
        unsafe { GetCurrentThreadId() }
    }
    #[cfg(not(any(unix, windows)))]
    {
        0
    }
}

/// Waits out `grace` without reaping. An exited-but-unreaped leader still owns
/// its process group, so the caller must send the final group `SIGKILL` first.
#[cfg_attr(not(unix), allow(dead_code))]
fn wait_grace_unreaped(child: &Child, grace: Duration) {
    let deadline = Instant::now() + grace;
    while Instant::now() < deadline {
        if leader_exited_unreaped(child) {
            return;
        }
        let slice =
            Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now()));
        if slice.is_zero() {
            return;
        }
        std::thread::sleep(slice);
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn leader_exited_unreaped(child: &Child) -> bool {
    let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
    let pid = libc::id_t::try_from(child.id()).unwrap_or(0);
    if pid == 0 {
        return false;
    }
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            &mut info,
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        )
    };
    rc == 0 && unsafe { info.si_pid() } > 0
}

#[cfg(windows)]
fn leader_exited_unreaped(child: &Child) -> bool {
    contain::windows::child_exited_unreaped(child)
}

#[cfg(not(any(unix, windows)))]
fn leader_exited_unreaped(_child: &Child) -> bool {
    false
}

fn join_cancellable_worker(join: JoinHandle<()>, thread_id: u32, cancel: &AtomicBool) {
    cancel.store(true, Ordering::Release);
    loop {
        contain::cancel_thread_io(thread_id);
        if join.is_finished() {
            let _ = join.join();
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for_done(signal: &(Mutex<bool>, Condvar), deadline: Option<Instant>) -> bool {
    let (lock, cvar) = signal;
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if !*guard {
        match deadline {
            None => {
                guard = cvar
                    .wait_while(guard, |done| !*done)
                    .unwrap_or_else(|e| e.into_inner());
            }
            Some(dl) => {
                let remaining = dl.saturating_duration_since(Instant::now());
                if !remaining.is_zero() {
                    guard = cvar
                        .wait_timeout_while(guard, remaining, |done| !*done)
                        .map(|(g, _)| g)
                        .unwrap_or_else(|e| e.into_inner().0);
                }
            }
        }
    }
    *guard
}

/// Finishes or detaches a fixed-stdin writer after the child has exited.
///
/// Waits at most [`PIPE_DRAIN_GRACE`] for the writer to observe EOF/cancel. If
/// it is still blocked on a pipe held by a descendant, the worker is cancelled
/// and detached instead of joined without bound.
fn finish_writer_after_exit(writer: WorkerHandle<bool>, cancel: &AtomicBool) {
    cancel.store(true, Ordering::Release);
    let deadline = Instant::now().checked_add(PIPE_DRAIN_GRACE);
    if wait_for_done(&writer.signal, deadline) {
        writer.finish(false);
    } else {
        writer.detach();
    }
}

/// Parks `hold` in `state` without dropping a hold already stored there.
fn park_stream_budget(state: &mut StreamState, hold: &mut Option<OutputBudgetHold>) {
    if state.budget.is_none() {
        state.budget = hold.take();
    }
}

fn collect_stream(
    shared: &(Mutex<StreamState>, Condvar),
    deadline: Option<Instant>,
) -> (Vec<u8>, Option<io::Error>, Option<OutputBudgetHold>) {
    let (lock, cvar) = shared;
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = match deadline {
        None => cvar
            .wait_while(guard, |s| !s.done)
            .unwrap_or_else(|e| e.into_inner()),
        Some(dl) => {
            let remaining = dl.saturating_duration_since(Instant::now());
            if !guard.done && !remaining.is_zero() {
                cvar.wait_timeout_while(guard, remaining, |s| !s.done)
                    .map(|(g, _)| g)
                    .unwrap_or_else(|e| e.into_inner().0)
            } else {
                guard
            }
        }
    };
    (
        std::mem::take(&mut state.buf),
        state.err.take(),
        state.budget.take(),
    )
}

fn status_from_exit(status: &ExitStatus, timed_out: bool) -> CommandStatus {
    let (code, signal) = extract_code_and_signal(status);
    let success = status.success() && !timed_out;
    CommandStatus {
        code,
        signal,
        success,
        timed_out,
    }
}

fn output_from_exit(
    status: &ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    timed_out: bool,
    truncated: bool,
) -> CommandOutput {
    let (code, signal) = extract_code_and_signal(status);
    let success = status.success() && !timed_out;
    CommandOutput {
        code,
        signal,
        success,
        stdout,
        stderr,
        timed_out,
        truncated,
        budget: Vec::new(),
    }
}

fn extract_code_and_signal(status: &ExitStatus) -> (i32, Option<String>) {
    if let Some(code) = status.code() {
        return (code, None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(sig) = status.signal() {
            return (128 + sig, Some(signal_name(sig)));
        }
    }
    (-1, None)
}

#[cfg(unix)]
fn signal_name(sig: i32) -> String {
    match sig {
        libc::SIGHUP => "SIGHUP".to_owned(),
        libc::SIGINT => "SIGINT".to_owned(),
        libc::SIGQUIT => "SIGQUIT".to_owned(),
        libc::SIGILL => "SIGILL".to_owned(),
        libc::SIGTRAP => "SIGTRAP".to_owned(),
        libc::SIGABRT => "SIGABRT".to_owned(),
        libc::SIGFPE => "SIGFPE".to_owned(),
        libc::SIGKILL => "SIGKILL".to_owned(),
        libc::SIGSEGV => "SIGSEGV".to_owned(),
        libc::SIGPIPE => "SIGPIPE".to_owned(),
        libc::SIGALRM => "SIGALRM".to_owned(),
        libc::SIGTERM => "SIGTERM".to_owned(),
        libc::SIGUSR1 => "SIGUSR1".to_owned(),
        libc::SIGUSR2 => "SIGUSR2".to_owned(),
        other => format!("SIG{other}"),
    }
}
