//! Streaming `node:child_process.spawn` table for the QuickJS runtime.
//!
//! Backed by [`std::process::Command`] plus reader and waiter threads. Those
//! threads complete pending reads and waits directly: the host registers a
//! poster, and the poster enqueues a [`crate::reactor::CompletionQueue`] event.
//! [`crate::reactor::HostReactor`] worker-pool threads are never parked for the
//! lifetime of a pipe read or `wait`. Each runtime holds at most
//! [`MAX_STREAMING_CHILDREN`] children. `Drop` sends SIGKILL (`Child::kill`),
//! reaps leftovers without holding the child mutex across `wait`, and joins
//! the reader and waiter threads after they have been cancelled.

use std::collections::{HashMap, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::process::{Child, ChildStdin, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use vaeljs_node_core::NodeCoreError;
use vaeljs_node_core::child_process::{
    MAX_STREAMING_CHILDREN, SpawnOptions, StdioMode, extract_signal, resolve_program_for_spawn,
    validate_spawn_inputs,
};

const READ_CHUNK: usize = 16 * 1024;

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
pub(crate) struct ReadChunk {
    pub bytes: Option<Vec<u8>>,
    pub overflow: bool,
}

/// Exit observation for a streaming child.
#[derive(Clone)]
pub(crate) struct WaitResult {
    pub status: Option<i32>,
    pub signal: Option<String>,
    pub error_code: Option<&'static str>,
    pub error_message: Option<String>,
}

/// Invoked on the reader thread when a chunk, EOF, or overflow is ready.
pub(crate) type ReadPoster = Box<dyn FnOnce(ReadChunk) + Send>;

/// Invoked on the waiter thread when the child has been reaped.
pub(crate) type WaitPoster = Box<dyn FnOnce(WaitResult) + Send>;

/// Result of arming a stdout or stderr pull.
pub(crate) enum ArmRead {
    /// A chunk, EOF, or overflow is already available. The poster was not stored.
    Ready(ReadChunk),
    /// The poster will run when the reader thread produces a result.
    Armed,
}

struct PipeBuf {
    chunks: VecDeque<Vec<u8>>,
    total: usize,
    eof: bool,
    overflow: bool,
    waiters: VecDeque<ReadPoster>,
}

struct PipeEnd {
    buf: Mutex<PipeBuf>,
}

impl PipeEnd {
    fn new() -> Self {
        Self {
            buf: Mutex::new(PipeBuf {
                chunks: VecDeque::new(),
                total: 0,
                eof: false,
                overflow: false,
                waiters: VecDeque::new(),
            }),
        }
    }

    fn push(&self, bytes: &[u8], max_buffer: usize) -> bool {
        let pending = {
            let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
            let next = buf.total.saturating_add(bytes.len());
            if next > max_buffer {
                buf.overflow = true;
                Some(std::mem::take(&mut buf.waiters))
            } else {
                buf.total = next;
                if let Some(waiter) = buf.waiters.pop_front() {
                    drop(buf);
                    waiter(ReadChunk {
                        bytes: Some(bytes.to_vec()),
                        overflow: false,
                    });
                    return false;
                }
                buf.chunks.push_back(bytes.to_vec());
                None
            }
        };
        if let Some(waiters) = pending {
            for waiter in waiters {
                waiter(ReadChunk {
                    bytes: None,
                    overflow: true,
                });
            }
            return true;
        }
        false
    }

    fn mark_eof(&self) {
        self.finish_waiters(false);
    }

    fn mark_overflow(&self) {
        self.finish_waiters(true);
    }

    fn finish_waiters(&self, overflow: bool) {
        let waiters = {
            let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
            if overflow {
                buf.overflow = true;
            }
            buf.eof = true;
            std::mem::take(&mut buf.waiters)
        };
        for waiter in waiters {
            waiter(ReadChunk {
                bytes: None,
                overflow,
            });
        }
    }

    fn arm(&self, child_overflow: bool, poster: ReadPoster) -> ArmRead {
        let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(chunk) = buf.chunks.pop_front() {
            return ArmRead::Ready(ReadChunk {
                bytes: Some(chunk),
                overflow: false,
            });
        }
        if buf.overflow || child_overflow {
            return ArmRead::Ready(ReadChunk {
                bytes: None,
                overflow: true,
            });
        }
        if buf.eof {
            return ArmRead::Ready(ReadChunk {
                bytes: None,
                overflow: false,
            });
        }
        buf.waiters.push_back(poster);
        ArmRead::Armed
    }
}

struct ExitInner {
    status: Option<WaitResult>,
    waiters: Vec<WaitPoster>,
}

struct ExitSlot {
    inner: Mutex<ExitInner>,
}

impl ExitSlot {
    fn new() -> Self {
        Self {
            inner: Mutex::new(ExitInner {
                status: None,
                waiters: Vec::new(),
            }),
        }
    }

    fn is_done(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .status
            .is_some()
    }

    fn record(&self, result: WaitResult) {
        let waiters = {
            let mut inner = self.inner.lock().unwrap_or_else(|err| err.into_inner());
            if inner.status.is_some() {
                return;
            }
            inner.status = Some(result.clone());
            std::mem::take(&mut inner.waiters)
        };
        for waiter in waiters {
            waiter(result.clone());
        }
    }

    /// Returns an already-recorded result, or stores `poster` until [`Self::record`].
    fn arm(&self, poster: WaitPoster) -> Option<WaitResult> {
        let mut inner = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(result) = inner.status.clone() {
            return Some(result);
        }
        inner.waiters.push(poster);
        None
    }
}

pub(crate) struct LiveChild {
    child: Mutex<Option<Child>>,
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Option<Arc<PipeEnd>>,
    stderr: Option<Arc<PipeEnd>>,
    exit: Arc<ExitSlot>,
    kill_flag: AtomicBool,
    killed: AtomicBool,
    overflow: AtomicBool,
    unref: AtomicBool,
    op_ids: Mutex<Vec<u64>>,
}

impl LiveChild {
    fn take_child(&self) -> Option<Child> {
        self.child
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take()
    }

    /// Kill and reap. The child mutex is released before `Child::wait`.
    fn kill_and_reap(&self) {
        self.kill_flag.store(true, Ordering::Release);
        self.killed.store(true, Ordering::Release);
        let Some(mut child) = self.take_child() else {
            return;
        };
        let _ = child.kill();
        match child.wait() {
            Ok(status) => self.exit.record(wait_from_status(
                status,
                self.overflow.load(Ordering::Acquire),
            )),
            Err(_) => self.exit.record(wait_io_error()),
        }
    }

    fn request_kill(&self) -> bool {
        if self.exit.is_done() {
            return false;
        }
        self.killed.store(true, Ordering::Release);
        self.kill_flag.store(true, Ordering::Release);
        true
    }

    fn cancel_io(&self) {
        self.kill_flag.store(true, Ordering::Release);
        if let Some(pipe) = &self.stdout {
            pipe.mark_eof();
        }
        if let Some(pipe) = &self.stderr {
            pipe.mark_eof();
        }
        if !self.exit.is_done() {
            self.exit.record(WaitResult {
                status: None,
                signal: None,
                error_code: Some("ECHILD"),
                error_message: Some("child process closed".to_owned()),
            });
        }
    }
}

impl Drop for LiveChild {
    fn drop(&mut self) {
        self.kill_flag.store(true, Ordering::Release);
        if let Some(mut child) = self
            .child
            .get_mut()
            .unwrap_or_else(|err| err.into_inner())
            .take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.cancel_io();
    }
}

/// Per-runtime streaming child table. `Drop` kills, reaps, and joins leftovers.
pub(crate) struct LiteChildTable {
    next_id: u32,
    children: HashMap<u32, Arc<LiveChild>>,
    threads: Vec<JoinHandle<()>>,
}

impl Default for LiteChildTable {
    fn default() -> Self {
        Self {
            next_id: 1,
            children: HashMap::new(),
            threads: Vec::new(),
        }
    }
}

impl Drop for LiteChildTable {
    fn drop(&mut self) {
        for (_, child) in self.children.drain() {
            child.kill_and_reap();
        }
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

impl LiteChildTable {
    pub(crate) fn start(
        &mut self,
        program: &str,
        args: &[String],
        opts: &SpawnOptions,
    ) -> Result<SpawnStart, SpawnStartError> {
        validate_spawn_inputs(program, args, opts).map_err(SpawnStartError::Validation)?;
        if self.children.len() >= MAX_STREAMING_CHILDREN {
            return Err(SpawnStartError::Failed {
                code: "EMFILE",
                message: "too many child processes".to_owned(),
            });
        }
        let resolved = resolve_program_for_spawn(program, opts).map_err(spawn_core_error)?;
        let mut cmd = std::process::Command::new(&resolved);
        cmd.args(args);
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
        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stdin = child.stdin.take();
        let max_buffer = opts.max_buffer;
        let stdout_pipe = if opts.stdout_mode == StdioMode::Pipe {
            Some(Arc::new(PipeEnd::new()))
        } else {
            None
        };
        let stderr_pipe = if opts.stderr_mode == StdioMode::Pipe {
            Some(Arc::new(PipeEnd::new()))
        } else {
            None
        };
        let live = Arc::new(LiveChild {
            child: Mutex::new(Some(child)),
            stdin: Mutex::new(stdin),
            stdout: stdout_pipe.clone(),
            stderr: stderr_pipe.clone(),
            exit: Arc::new(ExitSlot::new()),
            kill_flag: AtomicBool::new(false),
            killed: AtomicBool::new(false),
            overflow: AtomicBool::new(false),
            unref: AtomicBool::new(false),
            op_ids: Mutex::new(Vec::new()),
        });
        if let (Some(reader), Some(pipe)) = (stdout, stdout_pipe) {
            self.threads
                .push(spawn_reader(reader, pipe, Arc::clone(&live), max_buffer));
        }
        if let (Some(reader), Some(pipe)) = (stderr, stderr_pipe) {
            self.threads
                .push(spawn_reader(reader, pipe, Arc::clone(&live), max_buffer));
        }
        self.threads
            .push(spawn_waiter(Arc::clone(&live), opts.timeout_ms));
        let id = self.alloc_id();
        self.children.insert(id, live);
        Ok(SpawnStart { id, pid })
    }

    pub(crate) fn get(&self, id: u32) -> Option<Arc<LiveChild>> {
        self.children.get(&id).cloned()
    }

    pub(crate) fn kill(&self, id: u32) -> bool {
        let Some(child) = self.children.get(&id) else {
            return false;
        };
        child.request_kill()
    }

    pub(crate) fn release(&mut self, id: u32) {
        self.children.remove(&id);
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

/// Arm a stdout (`1`) or stderr (`2`) pull. Does not block.
///
/// When data is already buffered the poster is dropped and the chunk is
/// returned so the host can post the completion itself. Otherwise the reader
/// thread invokes `poster`, which must enqueue a reactor completion.
pub(crate) fn arm_read(child: &LiveChild, which: u8, poster: ReadPoster) -> ArmRead {
    let pipe = match which {
        1 => child.stdout.as_ref(),
        2 => child.stderr.as_ref(),
        _ => None,
    };
    let Some(pipe) = pipe else {
        return ArmRead::Ready(ReadChunk {
            bytes: None,
            overflow: false,
        });
    };
    pipe.arm(child.overflow.load(Ordering::Acquire), poster)
}

/// Arm an exit wait. Does not block.
///
/// `Some` means the child has already exited and the poster was not stored.
pub(crate) fn arm_wait(child: &LiveChild, poster: WaitPoster) -> Option<WaitResult> {
    child.exit.arm(poster)
}

pub(crate) fn write_stdin(child: &LiveChild, bytes: &[u8]) -> io::Result<usize> {
    let mut guard = child.stdin.lock().unwrap_or_else(|err| err.into_inner());
    let Some(stdin) = guard.as_mut() else {
        return Err(io::Error::new(ErrorKind::BrokenPipe, "stdin is closed"));
    };
    stdin.write_all(bytes)?;
    Ok(bytes.len())
}

pub(crate) fn close_stdin(child: &LiveChild) {
    let mut guard = child.stdin.lock().unwrap_or_else(|err| err.into_inner());
    drop(guard.take());
}

pub(crate) fn note_op(child: &LiveChild, op_id: u64) {
    child
        .op_ids
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .push(op_id);
}

pub(crate) fn op_ids(child: &LiveChild) -> Vec<u64> {
    child
        .op_ids
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone()
}

pub(crate) fn set_unref(child: &LiveChild, unref: bool) {
    child.unref.store(unref, Ordering::Release);
}

pub(crate) fn is_unref(child: &LiveChild) -> bool {
    child.unref.load(Ordering::Acquire)
}

fn spawn_reader(
    mut reader: impl Read + Send + 'static,
    pipe: Arc<PipeEnd>,
    child: Arc<LiveChild>,
    max_buffer: usize,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; READ_CHUNK];
        loop {
            if child.kill_flag.load(Ordering::Acquire) {
                pipe.mark_eof();
                return;
            }
            match reader.read(&mut buf) {
                Ok(0) => {
                    pipe.mark_eof();
                    return;
                }
                Ok(n) => {
                    if pipe.push(&buf[..n], max_buffer) {
                        child.overflow.store(true, Ordering::Release);
                        child.kill_flag.store(true, Ordering::Release);
                        pipe.mark_overflow();
                        return;
                    }
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(_) => {
                    pipe.mark_eof();
                    return;
                }
            }
        }
    })
}

fn spawn_waiter(child: Arc<LiveChild>, timeout_ms: Option<u64>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let deadline =
            timeout_ms.and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms)));
        loop {
            if child.exit.is_done() {
                return;
            }
            let now = Instant::now();
            if deadline.is_some_and(|at| now >= at) || child.kill_flag.load(Ordering::Acquire) {
                if deadline.is_some_and(|at| now >= at) {
                    child.killed.store(true, Ordering::Release);
                    child.kill_flag.store(true, Ordering::Release);
                }
                child.kill_and_reap();
                return;
            }
            let status = {
                let mut guard = child.child.lock().unwrap_or_else(|err| err.into_inner());
                match guard.as_mut() {
                    Some(proc) => proc.try_wait(),
                    None => return,
                }
            };
            match status {
                Ok(Some(status)) => {
                    let mut guard = child.child.lock().unwrap_or_else(|err| err.into_inner());
                    drop(guard.take());
                    drop(guard);
                    child.exit.record(wait_from_status(
                        status,
                        child.overflow.load(Ordering::Acquire),
                    ));
                    return;
                }
                Ok(None) => {
                    let slice = Duration::from_millis(15);
                    let sleep = match deadline {
                        Some(at) => at.saturating_duration_since(Instant::now()).min(slice),
                        None => slice,
                    };
                    if !sleep.is_zero() {
                        std::thread::sleep(sleep);
                    }
                }
                Err(_) => {
                    child.exit.record(wait_io_error());
                    return;
                }
            }
        }
    })
}

fn wait_from_status(status: ExitStatus, overflow: bool) -> WaitResult {
    if overflow {
        WaitResult {
            status: status.code(),
            signal: extract_signal(&status),
            error_code: Some("ERR_CHILD_PROCESS_STDIO_MAXBUFFER"),
            error_message: Some("child stdio exceeded maxBuffer".to_owned()),
        }
    } else {
        WaitResult {
            status: status.code(),
            signal: extract_signal(&status),
            error_code: None,
            error_message: None,
        }
    }
}

fn wait_io_error() -> WaitResult {
    WaitResult {
        status: None,
        signal: None,
        error_code: Some("EIO"),
        error_message: Some("failed while waiting for child".to_owned()),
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
