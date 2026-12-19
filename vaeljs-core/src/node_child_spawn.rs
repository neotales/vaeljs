//! Streaming `node:child_process.spawn` table for the V8 runtime.
//!
//! Backed by [`tokio::process::Command`]. Each isolate holds at most
//! [`MAX_STREAMING_CHILDREN`] children. Dropping the table sends SIGKILL
//! (`Child::start_kill`) and reaps any child that is still running. The child
//! mutex is never held across `sleep` or `wait`. `options.timeout` is a Tokio
//! deadline that kills the child the same way.

use std::collections::{HashMap, VecDeque};
use std::io::{self, ErrorKind};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin};
use tokio::sync::Notify;
use vaeljs_node_core::NodeCoreError;
use vaeljs_node_core::child_process::{
    ChildBufferReservation, MAX_STREAMING_CHILDREN, SpawnOptions, StdioMode, extract_signal,
    resolve_program_for_spawn, validate_spawn_inputs,
};

const READ_CHUNK: usize = 16 * 1024;

/// R8: bound how long one chunk may sit backpressured in [`PipeEnd::push`]
/// with NO consumption progress (no `pop` shrinking `buf.total`). An
/// actively consuming stream resets this deadline on every pop, so slow
/// consumers never hit spurious overflow; a pipe JS never reads overflows
/// deterministically within this window instead of parking its reader
/// task (and its `Arc<LiveChild>`/`Arc<PipeEnd>` / shared-budget charge)
/// forever. Kill/timeout/release/detach paths wake the push in 0 ms via
/// `LiveChild::close_pipes`, well before this deadline.
const MAX_BACKPRESSURE_STALL: Duration = Duration::from_secs(2);

/// Error code rejected by [`canonical_kill_signal`] for unknown names.
pub(crate) const ERR_UNKNOWN_SIGNAL: &str = "ERR_UNKNOWN_SIGNAL";

/// Maps a requested kill signal to its canonical `&'static str` name.
///
/// Zero heap allocation: the allowlist is a fixed table of string
/// literals covering every standard Node signal name (Linux, BSD, and
/// Windows tables unioned), and the returned name is one of those
/// literals. `None` (no signal requested) defaults to `"SIGTERM"`,
/// matching Node's `child.kill()` default. Unknown names are rejected
/// with [`ERR_UNKNOWN_SIGNAL`] at this Rust boundary as defence in
/// depth behind the JS validation in `child_process.js`.
pub(crate) fn canonical_kill_signal(signal: Option<&str>) -> Result<&'static str, &'static str> {
    const SIGNALS: &[&str] = &[
        "SIGHUP",
        "SIGINT",
        "SIGQUIT",
        "SIGILL",
        "SIGTRAP",
        "SIGABRT",
        "SIGIOT",
        "SIGBUS",
        "SIGFPE",
        "SIGKILL",
        "SIGUSR1",
        "SIGSEGV",
        "SIGUSR2",
        "SIGPIPE",
        "SIGALRM",
        "SIGTERM",
        "SIGCHLD",
        "SIGCLD",
        "SIGSTKFLT",
        "SIGCONT",
        "SIGSTOP",
        "SIGTSTP",
        "SIGTTIN",
        "SIGTTOU",
        "SIGURG",
        "SIGXCPU",
        "SIGXFSZ",
        "SIGVTALRM",
        "SIGPROF",
        "SIGWINCH",
        "SIGIO",
        "SIGPOLL",
        "SIGLOST",
        "SIGPWR",
        "SIGSYS",
        "SIGINFO",
        "SIGEMT",
        "SIGBREAK",
    ];
    match signal {
        None => Ok("SIGTERM"),
        Some(name) => SIGNALS
            .iter()
            .copied()
            .find(|candidate| *candidate == name)
            .ok_or(ERR_UNKNOWN_SIGNAL),
    }
}

/// Successful streaming spawn handle.
pub(crate) struct SpawnStart {
    pub id: u32,
    pub pid: u32,
}

/// Why a streaming spawn did not start.
pub(crate) enum SpawnStartError {
    /// Argument validation failed. The host should throw synchronously.
    Validation(NodeCoreError),
    /// The operating system refused the spawn. Emit `'error'` asynchronously.
    Failed { code: &'static str, message: String },
}

/// One pulled stdout or stderr chunk.
///
/// R3-H2: `reservation` charges the chunk's bytes against the shared
/// 64 MiB budget and must stay alive until the host has converted the
/// bytes for JS; dropping it releases the charge.
pub(crate) struct ReadChunk {
    pub bytes: Option<Vec<u8>>,
    pub overflow: bool,
    pub reservation: ChildBufferReservation,
}

/// Exit observation for a streaming child.
#[derive(Clone)]
pub(crate) struct WaitResult {
    pub status: Option<i32>,
    pub signal: Option<String>,
    pub error_code: Option<&'static str>,
    pub error_message: Option<String>,
}

struct PipeBuf {
    /// Queued chunks with the [`ChildBufferReservation`] charging their
    /// bytes against the shared budget until JS conversion (R3-H2).
    chunks: VecDeque<(Vec<u8>, ChildBufferReservation)>,
    total: usize,
    eof: bool,
    overflow: bool,
    /// Set by `mark_eof`/`mark_overflow`: a reader task blocked on
    /// backpressure wakes and aborts instead of queueing.
    closed: bool,
}

/// Outcome of [`PipeEnd::push`] for the reader task.
enum PushOutcome {
    /// Chunk queued.
    Delivered,
    /// Single chunk larger than `maxBuffer`, or shared budget tripped.
    Overflow,
    /// Pipe closed (kill/drop/EOF) while backpressured: stop quietly.
    Aborted,
}

struct PipeEnd {
    buf: Mutex<PipeBuf>,
    notify: Notify,
    /// Signalled when popping a chunk frees queue space (`pop`).
    space_notify: Notify,
    /// Isolate-wide buffered-byte counter (NCP-10 budget).
    shared_total: Arc<AtomicUsize>,
    /// R9 test sync: true while a push is in its backpressure wait.
    #[cfg(test)]
    waiting_for_space: AtomicBool,
    /// R9 test sync: number of times a push entered that wait.
    #[cfg(test)]
    blocked_entries: AtomicUsize,
}

impl PipeEnd {
    fn new(shared_total: Arc<AtomicUsize>) -> Self {
        Self {
            buf: Mutex::new(PipeBuf {
                chunks: VecDeque::new(),
                total: 0,
                eof: false,
                overflow: false,
                closed: false,
            }),
            notify: Notify::new(),
            space_notify: Notify::new(),
            shared_total,
            #[cfg(test)]
            waiting_for_space: AtomicBool::new(false),
            #[cfg(test)]
            blocked_entries: AtomicUsize::new(0),
        }
    }

    /// R9 test sync: whether a push has entered its backpressure wait.
    #[cfg(test)]
    fn is_waiting_for_space(&self) -> bool {
        self.waiting_for_space.load(Ordering::Acquire)
    }

    /// R9 test sync: how many times a push entered the backpressure wait.
    #[cfg(test)]
    fn blocked_count(&self) -> usize {
        self.blocked_entries.load(Ordering::Acquire)
    }

    /// Push with the production [`MAX_BACKPRESSURE_STALL`] deadline.
    async fn push(&self, bytes: &[u8], max_buffer: usize) -> PushOutcome {
        self.push_with_stall_limit(bytes, max_buffer, MAX_BACKPRESSURE_STALL)
            .await
    }

    /// Push with an explicit stall limit (test seam for R9: unit tests
    /// pass a fast limit so a real blocked push can be observed).
    async fn push_with_stall_limit(
        &self,
        bytes: &[u8],
        max_buffer: usize,
        stall_limit: Duration,
    ) -> PushOutcome {
        enum Decision {
            Done(PushOutcome),
            WaitSpace(tokio::time::Instant),
        }
        // R8 bounded non-consumption stall: armed when this chunk first
        // blocks, reset whenever a `pop` shrinks `buf.total` (active
        // consumption), expired into `Overflow` when JS never consumes.
        let mut stall_deadline: Option<tokio::time::Instant> = None;
        let mut last_blocked_total: Option<usize> = None;
        loop {
            // Enable the notification BEFORE inspecting the queue so a
            // `pop` racing the check cannot lose its wakeup.
            let notified = self.space_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            // The lock guard is confined to this block so no guard is
            // live across the await below (keeps the future `Send`).
            let decision = {
                let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
                if buf.closed {
                    Decision::Done(PushOutcome::Aborted)
                } else if buf.overflow {
                    Decision::Done(PushOutcome::Overflow)
                } else {
                    let next = buf.total.saturating_add(bytes.len());
                    if next > max_buffer && bytes.len() > max_buffer {
                        // A single chunk larger than the cap can never be
                        // buffered-in-transit (NCP-17): overflow now.
                        buf.overflow = true;
                        Decision::Done(PushOutcome::Overflow)
                    } else if next > max_buffer {
                        // Backpressure (NCP-17): the JS consumer is
                        // flowing but momentarily behind this reader
                        // task. Wait (holding only this one chunk) until
                        // `pop` frees queue space, instead of killing a
                        // child whose output is being consumed.
                        // `maxBuffer` bounds JS-heap buffered bytes; this
                        // task drains the OS pipe into the heap queue
                        // ahead of the JS hop, defeating OS-pipe pacing.
                        //
                        // R8 bounded stall: reset the deadline whenever
                        // a pop shrank `buf.total` since we last blocked
                        // (active consumption makes progress in ms);
                        // expire into Overflow when the queue stays over
                        // `maxBuffer` with no consumption for the whole
                        // window (abandoned/unread pipe). A single chunk
                        // larger than `maxBuffer` (incl. `maxBuffer == 0`)
                        // already overflowed immediately above.
                        let now = tokio::time::Instant::now();
                        if last_blocked_total.is_some_and(|prev| buf.total < prev) {
                            stall_deadline = Some(now + stall_limit);
                        }
                        last_blocked_total = Some(buf.total);
                        let deadline = *stall_deadline.get_or_insert_with(|| now + stall_limit);
                        if now >= deadline {
                            buf.overflow = true;
                            Decision::Done(PushOutcome::Overflow)
                        } else {
                            #[cfg(test)]
                            {
                                self.waiting_for_space.store(true, Ordering::SeqCst);
                                self.blocked_entries.fetch_add(1, Ordering::SeqCst);
                            }
                            Decision::WaitSpace(deadline)
                        }
                    } else {
                        // Charge the isolate-wide budget via a reservation
                        // that travels with the chunk until JS conversion
                        // (R3-H2); on exhaustion the reservation charges
                        // nothing and the stream overflows.
                        let mut reservation = ChildBufferReservation::with_counter(Some(
                            Arc::clone(&self.shared_total),
                        ));
                        if reservation.try_grow(bytes.len()) {
                            buf.total = next;
                            buf.chunks.push_back((bytes.to_vec(), reservation));
                            Decision::Done(PushOutcome::Delivered)
                        } else {
                            buf.overflow = true;
                            Decision::Done(PushOutcome::Overflow)
                        }
                    }
                }
            };
            match decision {
                Decision::Done(PushOutcome::Delivered) => {
                    self.notify.notify_waiters();
                    return PushOutcome::Delivered;
                }
                Decision::Done(outcome) => {
                    self.notify.notify_waiters();
                    return outcome;
                }
                Decision::WaitSpace(deadline) => {
                    // R8: wake at the stall deadline even if no `pop`
                    // ever notifies; the next loop iteration marks
                    // Overflow while still over `maxBuffer` (or delivers
                    // if a pop freed enough space in the meantime).
                    // Kill/release/detach wake us in 0 ms via `closed`.
                    let _ = tokio::time::timeout_at(deadline, notified).await;
                    #[cfg(test)]
                    self.waiting_for_space.store(false, Ordering::SeqCst);
                }
            }
        }
    }

    /// Removes one buffered chunk (NCP-17: `total` tracks *currently
    /// buffered* bytes). The shared charge travels with the returned
    /// reservation until JS conversion (R3-H2).
    fn pop(&self) -> Option<(Vec<u8>, ChildBufferReservation)> {
        let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
        let (chunk, reservation) = buf.chunks.pop_front()?;
        buf.total = buf.total.saturating_sub(chunk.len());
        drop(buf);
        // Freed queue space may unblock a backpressured reader.
        self.space_notify.notify_waiters();
        Some((chunk, reservation))
    }

    fn mark_eof(&self) {
        let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
        buf.eof = true;
        // Wake a backpressured reader so it aborts instead of queueing
        // behind a closing pipe.
        buf.closed = true;
        drop(buf);
        self.notify.notify_waiters();
        self.space_notify.notify_waiters();
    }

    fn mark_overflow(&self) {
        let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
        buf.overflow = true;
        buf.eof = true;
        buf.closed = true;
        drop(buf);
        self.notify.notify_waiters();
        self.space_notify.notify_waiters();
    }
}

// No manual `Drop` for `PipeEnd`: every queued chunk carries a
// `ChildBufferReservation` whose `Drop` releases its shared-budget
// charge exactly once when the pipe (and its chunks) are dropped.

struct ExitSlot {
    status: Mutex<Option<WaitResult>>,
    notify: Notify,
}

impl ExitSlot {
    fn new() -> Self {
        Self {
            status: Mutex::new(None),
            notify: Notify::new(),
        }
    }

    fn is_done(&self) -> bool {
        self.status
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .is_some()
    }

    fn snapshot(&self) -> Option<WaitResult> {
        self.status
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    fn record(&self, result: WaitResult) {
        let mut slot = self.status.lock().unwrap_or_else(|err| err.into_inner());
        if slot.is_none() {
            *slot = Some(result);
        }
        self.notify.notify_waiters();
    }
}

pub(crate) struct LiveChild {
    child: Mutex<Option<Child>>,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    stdout: Option<Arc<PipeEnd>>,
    stderr: Option<Arc<PipeEnd>>,
    exit: Arc<ExitSlot>,
    kill_flag: AtomicBool,
    killed: AtomicBool,
    /// Requested kill signal (first kill wins). On Windows a host kill is
    /// `TerminateProcess`, whose exit status carries no OS signal, so the
    /// exit reports this recorded signal with a `null` code — matching
    /// Node.js on Windows (`code: null, signal: killSignal`).
    kill_signal: Mutex<Option<&'static str>>,
    cancel: Arc<Notify>,
    overflow: AtomicBool,
    /// NCP-19: `unref()`ed children are detached on shutdown, not killed.
    unref: AtomicBool,
}

impl LiveChild {
    /// Records the first successful kill signal; later kill requests
    /// keep the originally reported signal (the one that terminated the
    /// child). Zero allocation: canonical names are `&'static str`.
    fn record_kill_signal(&self, signal: &'static str) {
        let mut guard = self
            .kill_signal
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if guard.is_none() {
            *guard = Some(signal);
        }
    }

    fn kill_signal_snapshot(&self) -> Option<&'static str> {
        *self
            .kill_signal
            .lock()
            .unwrap_or_else(|err| err.into_inner())
    }

    /// Delivers a kill to a LIVE child and, only on success, records
    /// the canonical signal (first successful kill wins).
    ///
    /// Coordinates with the waiter under the child mutex: a child that
    /// already exited is detected via `try_wait()` first and its exit
    /// is recorded WITHOUT the new signal; the signal is recorded only
    /// after `start_kill()` returns `Ok(())` on a still-live child.
    /// Returns `true` iff the kill was delivered to a live child.
    fn deliver_kill(&self, canonical: &'static str) -> bool {
        let mut guard = self.child.lock().unwrap_or_else(|err| err.into_inner());
        let Some(proc) = guard.as_mut() else {
            return false;
        };
        match proc.try_wait() {
            Ok(Some(status)) => {
                // Already exited (possibly raced a natural exit): never
                // attribute the new signal to this exit.
                let overflow = self.overflow.load(Ordering::Acquire);
                let recorded = self.kill_signal_snapshot();
                drop(guard.take());
                drop(guard);
                self.exit
                    .record(wait_from_status(status, overflow, recorded));
                false
            }
            Ok(None) => {
                if proc.start_kill().is_ok() {
                    self.record_kill_signal(canonical);
                    // Rev #1: set `kill_flag` while still holding the
                    // child lock, immediately after delivery, so the
                    // waiter can never preempt this kill with SIGKILL
                    // between the flag store and the kill itself.
                    self.kill_flag.store(true, Ordering::Release);
                    true
                } else {
                    false
                }
            }
            Err(_) => false,
        }
    }

    /// Take the process out of the mutex. Poisoned locks are recovered so a
    /// child is never abandoned inside a poisoned guard.
    fn take_child(&self) -> Option<Child> {
        self.child
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take()
    }

    /// R8: wake every backpressured `spawn_reader` on BOTH pipes at once.
    /// `mark_eof` sets `closed`, so a reader parked in `PipeEnd::push`
    /// aborts immediately, drops its `Arc<LiveChild>`/`Arc<PipeEnd>`, and
    /// releases its queued chunks' shared-budget reservations — instead
    /// of leaking the reader task, its pipe FDs, and `total_buffered`
    /// bytes forever. Every kill/timeout/overflow/release/detach/drop
    /// teardown path calls this (queued chunks stay poppable by JS).
    fn close_pipes(&self) {
        if let Some(pipe) = &self.stdout {
            pipe.mark_eof();
        }
        if let Some(pipe) = &self.stderr {
            pipe.mark_eof();
        }
    }

    /// SEC-H1: detach an `unref()`ed child on teardown (NCP-19). Called
    /// ONLY from drop paths when `unref == true`: signal readers/waiters
    /// to finish and close the pipe ends so `spawn_reader` tasks
    /// terminate promptly, then drop the handle WITHOUT killing. The
    /// command is built without `kill_on_drop`, so dropping the handle
    /// neither kills the process nor leaks it via `mem::forget`.
    fn detach_on_drop(&self) {
        // R3-H1: take the process out FIRST. Setting `kill_flag` while
        // `Some(proc)` is still in the mutex lets a concurrently woken
        // waiter see kill==true and SIGKILL the child we are detaching.
        let _detached = self.take_child();
        self.kill_flag.store(true, Ordering::Release);
        self.cancel.notify_waiters();
        self.close_pipes();
        // `_detached` (tokio Child without kill_on_drop) drops here: the
        // OS process keeps running and is reaped by the OS on exit.
    }

    /// Kill and reap without holding `child` across `sleep` or `try_wait`.
    ///
    /// SEC-H1: ALWAYS kills and reaps — even for `unref()`ed /
    /// `detached: true` children — whenever reached via explicit
    /// `child.kill()`, `timeout`, `AbortSignal`, or `maxBuffer` overflow.
    /// The process is moved out of the mutex first. The reap loop owns the
    /// child until `try_wait` observes it, so `Drop` cannot leave a zombie.
    fn kill_and_reap_blocking(&self) {
        self.kill_flag.store(true, Ordering::Release);
        self.killed.store(true, Ordering::Release);
        self.cancel.notify_waiters();
        self.close_pipes();
        let Some(mut child) = self.take_child() else {
            return;
        };
        // Sec L2: check for an already-exited child first — a natural
        // exit is NEVER attributed the SIGKILL below.
        match child.try_wait() {
            Ok(Some(status)) => {
                let overflow = self.overflow.load(Ordering::Acquire);
                self.exit.record(wait_from_status(
                    status,
                    overflow,
                    self.kill_signal_snapshot(),
                ));
                return;
            }
            Ok(None) => {}
            Err(_) => {
                self.exit.record(wait_io_error());
                return;
            }
        }
        // Record SIGKILL only after a successful kill of a live child.
        if child.start_kill().is_ok() {
            self.record_kill_signal("SIGKILL");
        }
        let overflow = self.overflow.load(Ordering::Acquire);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.exit.record(wait_from_status(
                        status,
                        overflow,
                        self.kill_signal_snapshot(),
                    ));
                    return;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Err(_) => {
                    self.exit.record(wait_io_error());
                    return;
                }
            }
        }
    }
}

impl Drop for LiveChild {
    fn drop(&mut self) {
        // SEC-H1/R3-H1: detach on drop only when `unref && !killed`. If
        // the caller explicitly called `kill()` (`killed == true`), the
        // child is ALWAYS killed and reaped on drop even when unref'd.
        if self.unref.load(Ordering::Acquire) && !self.killed.load(Ordering::Acquire) {
            self.detach_on_drop();
        } else {
            self.kill_and_reap_blocking();
        }
    }
}

/// Per-isolate streaming child table. `Drop` kills and reaps leftovers.
pub(crate) struct NodeChildTable {
    next_id: u32,
    children: HashMap<u32, Arc<LiveChild>>,
    /// Isolate-wide buffered child-stdio bytes (NCP-10).
    total_buffered: Arc<AtomicUsize>,
    /// In-flight async `execFile` operations (SEC-H4.2 shared cap).
    exec_inflight: Arc<AtomicUsize>,
}

impl Default for NodeChildTable {
    fn default() -> Self {
        Self {
            next_id: 1,
            children: HashMap::new(),
            total_buffered: Arc::new(AtomicUsize::new(0)),
            exec_inflight: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl Drop for NodeChildTable {
    fn drop(&mut self) {
        for (_, child) in self.children.drain() {
            // R3-H1: an unref'd child the caller explicitly killed is
            // still killed + reaped here, never detached alive.
            if child.unref.load(Ordering::Acquire) && !child.killed.load(Ordering::Acquire) {
                child.detach_on_drop();
            } else {
                child.kill_and_reap_blocking();
            }
        }
    }
}

/// RAII reservation of one shared `execFile` slot (R3-H3). Dropping the
/// guard decrements `exec_inflight`, so early returns, failed host calls,
/// and future cancellation all release the slot exactly once.
pub(crate) struct ExecSlotGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for ExecSlotGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

impl NodeChildTable {
    pub(crate) fn start(
        &mut self,
        program: &str,
        args: &[String],
        opts: &SpawnOptions,
    ) -> Result<SpawnStart, SpawnStartError> {
        validate_spawn_inputs(program, args, opts).map_err(SpawnStartError::Validation)?;
        // SEC-H4.2: ONE shared 256-slot cap across streaming spawn and
        // async `execFile` (`children + exec_inflight`).
        if self.children.len() + self.exec_inflight.load(Ordering::Acquire)
            >= MAX_STREAMING_CHILDREN
        {
            return Err(SpawnStartError::Failed {
                code: "EMFILE",
                message: "too many child processes".to_owned(),
            });
        }
        let resolved = resolve_program_for_spawn(program, opts).map_err(spawn_core_error)?;
        let mut cmd = tokio::process::Command::new(&resolved);
        cmd.args(args);
        // SEC-H1: deliberately NO `kill_on_drop(true)` — teardown kills
        // only ref'd (`!unref`) children explicitly (see `Drop` impls);
        // unref'd children detach by dropping the handle, never by
        // `mem::forget` (which leaked the Windows HANDLE / Unix zombie).
        if let Some(cwd) = &opts.cwd {
            cmd.current_dir(cwd);
        }
        if opts.clear_env {
            cmd.env_clear();
        }
        if let Some(env) = &opts.env {
            for (key, val) in env {
                cmd.env(key, val);
            }
        }
        // NCP-01: privilege-drop/identity options (Unix only; the core
        // validator rejects them elsewhere).
        #[cfg(unix)]
        {
            if let Some(uid) = opts.uid {
                cmd.uid(uid);
            }
            if let Some(gid) = opts.gid {
                cmd.gid(gid);
            }
            if let Some(argv0) = &opts.argv0 {
                cmd.arg0(argv0);
            }
        }
        cmd.stdin(opts.stdin_mode.to_std());
        cmd.stdout(opts.stdout_mode.to_std());
        cmd.stderr(opts.stderr_mode.to_std());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                return Err(SpawnStartError::Failed {
                    code: io_code(&err),
                    message: "failed to spawn child process".to_owned(),
                });
            }
        };
        let pid = child.id().unwrap_or(0);
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stdin = child.stdin.take();
        let max_buffer = opts.max_buffer;
        let stdout_pipe = if opts.stdout_mode == StdioMode::Pipe {
            Some(Arc::new(PipeEnd::new(Arc::clone(&self.total_buffered))))
        } else {
            None
        };
        let stderr_pipe = if opts.stderr_mode == StdioMode::Pipe {
            Some(Arc::new(PipeEnd::new(Arc::clone(&self.total_buffered))))
        } else {
            None
        };
        let live = Arc::new(LiveChild {
            child: Mutex::new(Some(child)),
            stdin: tokio::sync::Mutex::new(stdin),
            stdout: stdout_pipe.clone(),
            stderr: stderr_pipe.clone(),
            exit: Arc::new(ExitSlot::new()),
            kill_flag: AtomicBool::new(false),
            killed: AtomicBool::new(false),
            kill_signal: Mutex::new(None),
            cancel: Arc::new(Notify::new()),
            overflow: AtomicBool::new(false),
            unref: AtomicBool::new(false),
        });
        if let (Some(reader), Some(pipe)) = (stdout, stdout_pipe) {
            spawn_reader(reader, pipe, Arc::clone(&live), max_buffer);
        }
        if let (Some(reader), Some(pipe)) = (stderr, stderr_pipe) {
            spawn_reader(reader, pipe, Arc::clone(&live), max_buffer);
        }
        spawn_waiter(Arc::clone(&live), opts.timeout_ms);
        let id = self.alloc_id();
        self.children.insert(id, live);
        Ok(SpawnStart { id, pid })
    }

    pub(crate) fn get(&self, id: u32) -> Option<Arc<LiveChild>> {
        self.children.get(&id).cloned()
    }

    pub(crate) fn kill(&self, id: u32, signal: Option<&str>) -> Result<bool, &'static str> {
        // Sec M1: canonicalize through the zero-allocation allowlist
        // first; unknown names reject with ERR_UNKNOWN_SIGNAL here too.
        let canonical = canonical_kill_signal(signal)?;
        let Some(child) = self.children.get(&id) else {
            return Ok(false);
        };
        if child.exit.is_done() {
            return Ok(false);
        }
        // Rev #1: deliver FIRST. `deliver_kill` locks the child, checks
        // `try_wait()`, kills, records `Some(canonical)`, and sets
        // `kill_flag` while holding the lock — setting `kill_flag`
        // before it would let the waiter preempt `SIGTERM` with
        // `SIGKILL` (or take the child so this kill returns `false`).
        // R3-H1/Sec L2: the signal is recorded only if start_kill
        // succeeds on a still-live child (never for an exited child).
        let delivered = child.deliver_kill(canonical);
        child.killed.store(true, Ordering::Release);
        child.cancel.notify_waiters();
        // R8: wake backpressured readers immediately (0 ms).
        child.close_pipes();
        Ok(delivered)
    }

    pub(crate) fn release(&mut self, id: u32) {
        // R5-H1: NEVER evict a live (non-exited) child from the table
        // without killing it — that would bypass the 256-slot cap
        // (and the process would escape `Table::drop` cleanup apart
        // from the last-`Arc` drop). A killed-but-not-yet-reaped child
        // is synchronously reaped first; a live child that was never
        // killed refuses release entirely (no-op), so a spoofed or
        // malicious JS call can never evict an active process.
        let Some(child) = self.children.get(&id).cloned() else {
            return;
        };
        if !child.exit.is_done() {
            if child.killed.load(Ordering::Acquire) {
                child.kill_and_reap_blocking();
            } else {
                return;
            }
        }
        // R8/H1: wake any reader still backpressured on an unread pipe
        // BEFORE evicting the table entry, so it drops its
        // `Arc<LiveChild>`/`Arc<PipeEnd>` and releases `total_buffered`
        // instead of leaking the task/FDs/budget charge forever. This
        // covers the already-exited case above, where no kill path ran.
        child.close_pipes();
        self.children.remove(&id);
    }

    /// SEC-H4.2/R3-H2: reserves one shared exec slot against the 256 cap.
    /// Output bytes are NOT pre-reserved here; `execFile` passes
    /// [`Self::total_budget`] into `spawn_sync_with_budget`, whose readers
    /// charge ACTUAL retained bytes against the same 64 MiB counter the
    /// streaming pipes use. Returns `None` (caller fails with `EMFILE`)
    /// when the slot cap is exhausted.
    pub(crate) fn try_acquire_exec_slot(&self) -> Option<ExecSlotGuard> {
        let mut current = self.exec_inflight.load(Ordering::Acquire);
        loop {
            if self.children.len() + current >= MAX_STREAMING_CHILDREN {
                return None;
            }
            match self.exec_inflight.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(ExecSlotGuard {
                        counter: Arc::clone(&self.exec_inflight),
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }

    /// The ONE shared 64 MiB budget counter (`total_buffered`) charged by
    /// both streaming pipes and synchronous `execFile` readers.
    pub(crate) fn total_budget(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.total_buffered)
    }

    /// Records `unref()` state (NCP-19). Shutdown paths consult the flag
    /// and detach (`detach_on_drop`) instead of killing; explicit
    /// kill/timeout/abort paths always kill via the waiter/`kill()`.
    pub(crate) fn set_unref(&self, id: u32, unref: bool) {
        let Some(child) = self.children.get(&id) else {
            return;
        };
        child.unref.store(unref, Ordering::Release);
    }

    fn alloc_id(&mut self) -> u32 {
        let start = self.next_id;
        loop {
            let candidate = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            if self.next_id == 0 {
                self.next_id = 1;
            }
            if candidate != 0 && !self.children.contains_key(&candidate) {
                return candidate;
            }
            if self.next_id == start {
                return candidate.max(1);
            }
        }
    }
}

pub(crate) async fn read_child(child: &LiveChild, which: u8) -> ReadChunk {
    let pipe = match which {
        1 => child.stdout.clone(),
        2 => child.stderr.clone(),
        _ => None,
    };
    let Some(pipe) = pipe else {
        return ReadChunk {
            bytes: None,
            overflow: false,
            reservation: ChildBufferReservation::empty(),
        };
    };
    loop {
        let notified = pipe.notify.notified();
        {
            // NCP-17: popping a chunk decrements the buffered-byte total
            // (cumulative-lifetime accounting killed long-lived children
            // after 10 MiB of *consumed* output). The shared charge
            // travels with the chunk's reservation (R3-H2).
            if let Some((chunk, reservation)) = pipe.pop() {
                return ReadChunk {
                    bytes: Some(chunk),
                    overflow: false,
                    reservation,
                };
            }
            let buf = pipe.buf.lock().unwrap_or_else(|err| err.into_inner());
            if buf.overflow || child.overflow.load(Ordering::Acquire) {
                return ReadChunk {
                    bytes: None,
                    overflow: true,
                    reservation: ChildBufferReservation::empty(),
                };
            }
            if buf.eof {
                return ReadChunk {
                    bytes: None,
                    overflow: false,
                    reservation: ChildBufferReservation::empty(),
                };
            }
        }
        notified.await;
    }
}

pub(crate) async fn write_stdin(child: &LiveChild, bytes: &[u8]) -> io::Result<usize> {
    let mut guard = child.stdin.lock().await;
    let Some(stdin) = guard.as_mut() else {
        return Err(io::Error::new(ErrorKind::BrokenPipe, "stdin is closed"));
    };
    stdin.write_all(bytes).await?;
    Ok(bytes.len())
}

pub(crate) async fn close_stdin(child: &LiveChild) -> io::Result<()> {
    let mut guard = child.stdin.lock().await;
    if let Some(mut stdin) = guard.take() {
        stdin.shutdown().await?;
    }
    Ok(())
}

pub(crate) async fn wait_child(child: &LiveChild) -> WaitResult {
    loop {
        let notified = child.exit.notify.notified();
        if let Some(result) = child.exit.snapshot() {
            return result;
        }
        notified.await;
    }
}

fn spawn_reader(
    mut reader: impl AsyncRead + Unpin + Send + 'static,
    pipe: Arc<PipeEnd>,
    child: Arc<LiveChild>,
    max_buffer: usize,
) {
    tokio::spawn(async move {
        let mut buf = vec![0u8; READ_CHUNK];
        loop {
            if child.kill_flag.load(Ordering::Acquire) {
                pipe.mark_eof();
                return;
            }
            match reader.read(&mut buf).await {
                Ok(0) => {
                    pipe.mark_eof();
                    return;
                }
                Ok(n) => {
                    match pipe.push(&buf[..n], max_buffer).await {
                        PushOutcome::Delivered => {}
                        PushOutcome::Overflow => {
                            child.overflow.store(true, Ordering::Release);
                            // Kill synchronously NOW (same rationale as
                            // Lite): dropping this reader must not let the
                            // child EPIPE-exit before the waiter acts.
                            // Sec L2: the signal is recorded only by a
                            // successful deliver to a live child.
                            child.killed.store(true, Ordering::Release);
                            child.kill_flag.store(true, Ordering::Release);
                            child.cancel.notify_waiters();
                            child.deliver_kill("SIGKILL");
                            // R8: close the SIBLING pipe too, so its
                            // reader never stays parked backpressured on
                            // a dead child (then flag this pipe overflow).
                            child.close_pipes();
                            pipe.mark_overflow();
                            return;
                        }
                        PushOutcome::Aborted => {
                            // Killed/dropped while backpressured: stop
                            // quietly (no overflow flag).
                            pipe.mark_eof();
                            return;
                        }
                    }
                }
                Err(_) => {
                    pipe.mark_eof();
                    return;
                }
            }
        }
    });
}

fn spawn_waiter(child: Arc<LiveChild>, timeout_ms: Option<u64>) {
    // NCP-15: `timeout: 0` means no timeout, never an expired deadline.
    let deadline = match timeout_ms {
        Some(ms) if ms > 0 => tokio::time::Instant::now().checked_add(Duration::from_millis(ms)),
        _ => None,
    };
    tokio::spawn(async move {
        loop {
            if child.exit.is_done() {
                return;
            }
            let timed_out = deadline.is_some_and(|at| tokio::time::Instant::now() >= at);
            if timed_out {
                child.killed.store(true, Ordering::Release);
                child.kill_flag.store(true, Ordering::Release);
                // R8: timeout teardown wakes backpressured readers now.
                child.close_pipes();
                // Sec L2: deliver under the child mutex; SIGKILL is
                // recorded only on a successful kill of a live child
                // (a first successful user kill already recorded wins).
                child.deliver_kill("SIGKILL");
            }
            let kill = child.kill_flag.load(Ordering::Acquire);
            if kill {
                // R8: any kill observed here (timeout/abort/overflow)
                // also wakes readers parked on an unread pipe.
                child.close_pipes();
            }
            let polled = {
                let mut guard = child.child.lock().unwrap_or_else(|err| err.into_inner());
                let waited = match guard.as_mut() {
                    Some(proc) => {
                        // Sec L2: observe a natural exit BEFORE any
                        // kill delivery under this same lock hold, so a
                        // kill flag racing natural exit never masks it.
                        match proc.try_wait() {
                            Ok(Some(status)) => Ok(Some(status)),
                            Ok(None) => {
                                if kill && proc.start_kill().is_ok() {
                                    // Timeout kills reach here with no
                                    // recorded signal yet; SIGKILL is
                                    // the timeout signal (first wins).
                                    child.record_kill_signal("SIGKILL");
                                }
                                proc.try_wait()
                            }
                            Err(err) => Err(err),
                        }
                    }
                    None => return,
                };
                match waited {
                    Ok(Some(status)) => {
                        let overflow = child.overflow.load(Ordering::Acquire);
                        let kill_signal = child.kill_signal_snapshot();
                        drop(guard.take());
                        Some(Ok(wait_from_status(status, overflow, kill_signal)))
                    }
                    Ok(None) => None,
                    Err(_) => Some(Err(())),
                }
            };
            match polled {
                Some(Ok(result)) => {
                    child.exit.record(result);
                    return;
                }
                Some(Err(())) => {
                    child.exit.record(wait_io_error());
                    return;
                }
                None => {}
            }
            let notified = child.cancel.notified();
            if let Some(at) = deadline {
                tokio::select! {
                    _ = notified => {}
                    _ = tokio::time::sleep_until(at) => {
                        child.killed.store(true, Ordering::Release);
                        child.kill_flag.store(true, Ordering::Release);
                        child.deliver_kill("SIGKILL");
                        // R8: timeout teardown wakes backpressured readers.
                        child.close_pipes();
                    }
                    _ = tokio::time::sleep(Duration::from_millis(20)) => {}
                }
            } else {
                tokio::select! {
                    _ = notified => {}
                    _ = tokio::time::sleep(Duration::from_millis(20)) => {}
                }
            }
        }
    });
}

fn wait_io_error() -> WaitResult {
    WaitResult {
        status: None,
        signal: None,
        error_code: Some("EIO"),
        error_message: Some("failed while waiting for child".to_owned()),
    }
}

fn wait_from_status(
    status: ExitStatus,
    overflow: bool,
    kill_signal: Option<&'static str>,
) -> WaitResult {
    let extracted = extract_signal(&status);
    // Windows: a host kill is `TerminateProcess(handle, 1)`, so the
    // status carries exit code 1 and no OS signal. ONLY then (recorded
    // signal AND code == Some(1)) does Node report `code: null` with
    // the requested signal; a natural exit (0, 42, ...) is never masked.
    #[cfg(windows)]
    if extracted.is_none()
        && status.code() == Some(1)
        && let Some(signal) = kill_signal
    {
        return WaitResult {
            status: None,
            signal: Some(signal.to_owned()),
            error_code: overflow.then_some("ERR_CHILD_PROCESS_STDIO_MAXBUFFER"),
            error_message: overflow.then(|| "child stdio exceeded maxBuffer".to_owned()),
        };
    }
    #[cfg(not(windows))]
    let _ = &kill_signal;
    if overflow {
        WaitResult {
            status: status.code(),
            signal: extracted,
            error_code: Some("ERR_CHILD_PROCESS_STDIO_MAXBUFFER"),
            error_message: Some("child stdio exceeded maxBuffer".to_owned()),
        }
    } else {
        WaitResult {
            status: status.code(),
            signal: extracted,
            error_code: None,
            error_message: None,
        }
    }
}

fn spawn_core_error(err: NodeCoreError) -> SpawnStartError {
    match err.code() {
        vaeljs_node_core::NodeCoreErrorCode::NotFound => SpawnStartError::Failed {
            code: "ENOENT",
            message: "failed to spawn child process".to_owned(),
        },
        vaeljs_node_core::NodeCoreErrorCode::PermissionDenied => SpawnStartError::Failed {
            code: "EACCES",
            message: "failed to spawn child process".to_owned(),
        },
        _ => SpawnStartError::Validation(err),
    }
}

fn io_code(err: &io::Error) -> &'static str {
    match err.kind() {
        ErrorKind::NotFound => "ENOENT",
        ErrorKind::PermissionDenied => "EACCES",
        _ => "EIO",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_pipe() -> (Arc<PipeEnd>, Arc<AtomicUsize>) {
        let shared = Arc::new(AtomicUsize::new(0));
        (Arc::new(PipeEnd::new(Arc::clone(&shared))), shared)
    }

    /// R8: a chunk blocked with NO consumption overflows at the bounded
    /// stall deadline instead of parking the reader forever.
    #[tokio::test]
    async fn push_stall_without_consumption_overflows() {
        let (pipe, _shared) = test_pipe();
        assert!(matches!(
            pipe.push(&[1u8; 8], 8).await,
            PushOutcome::Delivered
        ));
        let blocked = Arc::clone(&pipe);
        let outcome = tokio::time::timeout(Duration::from_secs(10), async move {
            blocked.push(&[2u8; 8], 8).await
        })
        .await
        .expect("blocked push must resolve via the stall deadline");
        assert!(matches!(outcome, PushOutcome::Overflow));
    }

    /// R8: single chunk larger than `maxBuffer` (incl. zero) overflows
    /// immediately, without waiting for the stall deadline.
    #[tokio::test]
    async fn push_oversized_chunk_overflows_immediately() {
        let (pipe, _shared) = test_pipe();
        let outcome = tokio::time::timeout(Duration::from_secs(1), pipe.push(&[1u8; 8], 0))
            .await
            .expect("oversized chunk must not wait");
        assert!(matches!(outcome, PushOutcome::Overflow));
    }

    /// R8: `close_pipes()` (the release/kill/detach wake) aborts a
    /// backpressured push in 0 ms rather than at the stall deadline.
    #[tokio::test]
    async fn mark_eof_wakes_backpressured_push() {
        let (pipe, _shared) = test_pipe();
        assert!(matches!(
            pipe.push(&[1u8; 8], 8).await,
            PushOutcome::Delivered
        ));
        let blocked = Arc::clone(&pipe);
        let handle = tokio::spawn(async move { blocked.push(&[2u8; 8], 8).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        pipe.mark_eof();
        let outcome = tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("push must wake on close")
            .expect("push task joins");
        assert!(matches!(outcome, PushOutcome::Aborted));
    }

    /// R9: a REAL blocked push on a full pipe, with a fast 120 ms stall
    /// limit, succeeds only because each partial pop (16 B every 60 ms)
    /// resets the deadline: the 48 B producer chunk needs 3 pops to fit
    /// in the 64 B pipe, so it stays blocked ~180 ms in total — past a
    /// single 120 ms window. Without deadline-reset on partial
    /// progress it would overflow; with it, every byte delivers cleanly.
    /// The opposite case (no pops for >120 ms) deterministically
    /// overflows.
    #[tokio::test]
    async fn push_with_active_consumption_delivers() {
        let (pipe, _shared) = test_pipe();
        // Fill the pipe to max_buffer: 4 x 16 B = 64 B.
        for value in [1u8, 2, 3, 4] {
            assert!(matches!(
                pipe.push(&[value; 16], 64).await,
                PushOutcome::Delivered
            ));
        }
        let stall_limit = Duration::from_millis(120);
        let producer_pipe = Arc::clone(&pipe);
        let producer = tokio::spawn(async move {
            producer_pipe
                .push_with_stall_limit(&[9u8; 48], 64, stall_limit)
                .await
        });
        // R10: synchronize EACH partial pop with the producer
        // re-entering its blocked wait before the next pop. Blocked #1
        // at total=64; after pop #1 (48) the producer wakes, resets its
        // stall deadline, sees 48+48>64 and re-enters blocked #2;
        // likewise #3 at 32; after pop #3 (16) the 48 B chunk fits.
        async fn wait_blocked(pipe: &PipeEnd, expected: usize) {
            let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            while pipe.blocked_count() < expected {
                assert!(
                    tokio::time::Instant::now() < wait_deadline,
                    "producer must re-enter blocked wait #{expected}"
                );
                tokio::task::yield_now().await;
            }
        }
        // R9 entry signal, then R10 blocked_count confirmation for #1.
        let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !pipe.is_waiting_for_space() {
            assert!(
                tokio::time::Instant::now() < wait_deadline,
                "producer must enter its blocked wait"
            );
            tokio::task::yield_now().await;
        }
        wait_blocked(&pipe, 1).await;
        let started = tokio::time::Instant::now();
        let consumer_pipe = Arc::clone(&pipe);
        let consumer = tokio::spawn(async move {
            let mut popped = Vec::new();
            tokio::time::sleep(Duration::from_millis(60)).await;
            let (chunk, _reservation) = consumer_pipe
                .pop()
                .expect("consumer pop must free a 16 B chunk");
            assert_eq!(chunk.len(), 16);
            popped.extend_from_slice(&chunk);
            wait_blocked(&consumer_pipe, 2).await;
            tokio::time::sleep(Duration::from_millis(60)).await;
            let (chunk, _reservation) = consumer_pipe
                .pop()
                .expect("consumer pop must free a 16 B chunk");
            assert_eq!(chunk.len(), 16);
            popped.extend_from_slice(&chunk);
            wait_blocked(&consumer_pipe, 3).await;
            tokio::time::sleep(Duration::from_millis(60)).await;
            let (chunk, _reservation) = consumer_pipe
                .pop()
                .expect("consumer pop must free a 16 B chunk");
            assert_eq!(chunk.len(), 16);
            popped.extend_from_slice(&chunk);
            popped
        });
        let outcome = tokio::time::timeout(Duration::from_secs(5), producer)
            .await
            .expect("blocked producer must resolve")
            .expect("producer task joins");
        assert!(
            matches!(outcome, PushOutcome::Delivered),
            "partial pops every 60ms must reset the 120ms stall deadline"
        );
        assert!(
            pipe.blocked_count() >= 3,
            "producer must actually have blocked, blocked_count={}",
            pipe.blocked_count()
        );
        assert!(
            started.elapsed() > stall_limit,
            "producer must have stayed blocked across >1 stall window, took {:?}",
            started.elapsed()
        );
        let mut delivered = consumer.await.expect("consumer task joins");
        // Remaining queued chunks: the un-popped 4th fill chunk, then
        // the producer chunk delivered cleanly behind it.
        let (chunk, _reservation) = pipe.pop().expect("4th fill chunk must be queued");
        assert_eq!(chunk, vec![4u8; 16]);
        delivered.extend_from_slice(&chunk);
        let (chunk, _reservation) = pipe.pop().expect("producer chunk must be queued");
        assert_eq!(chunk, vec![9u8; 48]);
        delivered.extend_from_slice(&chunk);
        let mut expected = Vec::new();
        for value in [1u8, 2, 3, 4, 9] {
            let repeat = if value == 9 { 48 } else { 16 };
            expected.extend_from_slice(&[value; 48][..repeat]);
        }
        assert_eq!(delivered, expected, "every byte must deliver cleanly");

        // No consumption for >120 ms: the blocked push overflows.
        let (pipe, _shared) = test_pipe();
        for _ in 0..4 {
            assert!(matches!(
                pipe.push(&[1u8; 16], 64).await,
                PushOutcome::Delivered
            ));
        }
        let started = tokio::time::Instant::now();
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            pipe.push_with_stall_limit(&[9u8; 48], 64, Duration::from_millis(120)),
        )
        .await
        .expect("unconsumed blocked push must resolve via the stall deadline");
        assert!(matches!(outcome, PushOutcome::Overflow));
        assert!(
            started.elapsed() >= Duration::from_millis(120),
            "overflow must land at/after the 120ms stall limit, took {:?}",
            started.elapsed()
        );
    }
}
