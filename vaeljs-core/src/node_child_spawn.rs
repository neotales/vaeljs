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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin};
use tokio::sync::Notify;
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

struct PipeBuf {
    chunks: VecDeque<Vec<u8>>,
    total: usize,
    eof: bool,
    overflow: bool,
}

struct PipeEnd {
    buf: Mutex<PipeBuf>,
    notify: Notify,
}

impl PipeEnd {
    fn new() -> Self {
        Self {
            buf: Mutex::new(PipeBuf {
                chunks: VecDeque::new(),
                total: 0,
                eof: false,
                overflow: false,
            }),
            notify: Notify::new(),
        }
    }

    fn push(&self, bytes: &[u8], max_buffer: usize) -> bool {
        let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
        let next = buf.total.saturating_add(bytes.len());
        if next > max_buffer {
            buf.overflow = true;
            self.notify.notify_waiters();
            return true;
        }
        buf.total = next;
        buf.chunks.push_back(bytes.to_vec());
        self.notify.notify_waiters();
        false
    }

    fn mark_eof(&self) {
        let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
        buf.eof = true;
        self.notify.notify_waiters();
    }

    fn mark_overflow(&self) {
        let mut buf = self.buf.lock().unwrap_or_else(|err| err.into_inner());
        buf.overflow = true;
        buf.eof = true;
        self.notify.notify_waiters();
    }
}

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
    cancel: Arc<Notify>,
    overflow: AtomicBool,
}

impl LiveChild {
    /// Take the process out of the mutex. Poisoned locks are recovered so a
    /// child is never abandoned inside a poisoned guard.
    fn take_child(&self) -> Option<Child> {
        self.child
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take()
    }

    /// Kill and reap without holding `child` across `sleep` or `try_wait`.
    ///
    /// The process is moved out of the mutex first. The reap loop owns the
    /// child until `try_wait` observes it, so `Drop` cannot leave a zombie.
    fn kill_and_reap_blocking(&self) {
        self.kill_flag.store(true, Ordering::Release);
        self.killed.store(true, Ordering::Release);
        self.cancel.notify_waiters();
        let Some(mut child) = self.take_child() else {
            return;
        };
        let _ = child.start_kill();
        let overflow = self.overflow.load(Ordering::Acquire);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.exit.record(wait_from_status(status, overflow));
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
        self.kill_and_reap_blocking();
    }
}

/// Per-isolate streaming child table. `Drop` kills and reaps leftovers.
pub(crate) struct NodeChildTable {
    next_id: u32,
    children: HashMap<u32, Arc<LiveChild>>,
}

impl Default for NodeChildTable {
    fn default() -> Self {
        Self {
            next_id: 1,
            children: HashMap::new(),
        }
    }
}

impl Drop for NodeChildTable {
    fn drop(&mut self) {
        for (_, child) in self.children.drain() {
            child.kill_and_reap_blocking();
        }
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
        if self.children.len() >= MAX_STREAMING_CHILDREN {
            return Err(SpawnStartError::Failed {
                code: "EMFILE",
                message: "too many child processes".to_owned(),
            });
        }
        let resolved = resolve_program_for_spawn(program, opts).map_err(spawn_core_error)?;
        let mut cmd = tokio::process::Command::new(&resolved);
        cmd.args(args);
        cmd.kill_on_drop(true);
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
        let pid = child.id().unwrap_or(0);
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
            stdin: tokio::sync::Mutex::new(stdin),
            stdout: stdout_pipe.clone(),
            stderr: stderr_pipe.clone(),
            exit: Arc::new(ExitSlot::new()),
            kill_flag: AtomicBool::new(false),
            killed: AtomicBool::new(false),
            cancel: Arc::new(Notify::new()),
            overflow: AtomicBool::new(false),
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

    pub(crate) fn kill(&self, id: u32) -> bool {
        let Some(child) = self.children.get(&id) else {
            return false;
        };
        if child.exit.is_done() {
            return false;
        }
        child.killed.store(true, Ordering::Release);
        child.kill_flag.store(true, Ordering::Release);
        child.cancel.notify_waiters();
        true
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
        };
    };
    loop {
        let notified = pipe.notify.notified();
        {
            let mut buf = pipe.buf.lock().unwrap_or_else(|err| err.into_inner());
            if let Some(chunk) = buf.chunks.pop_front() {
                return ReadChunk {
                    bytes: Some(chunk),
                    overflow: false,
                };
            }
            if buf.overflow || child.overflow.load(Ordering::Acquire) {
                return ReadChunk {
                    bytes: None,
                    overflow: true,
                };
            }
            if buf.eof {
                return ReadChunk {
                    bytes: None,
                    overflow: false,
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
                    if pipe.push(&buf[..n], max_buffer) {
                        child.overflow.store(true, Ordering::Release);
                        child.kill_flag.store(true, Ordering::Release);
                        child.cancel.notify_waiters();
                        pipe.mark_overflow();
                        return;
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
    let deadline = timeout_ms
        .and_then(|ms| tokio::time::Instant::now().checked_add(Duration::from_millis(ms)));
    tokio::spawn(async move {
        loop {
            if child.exit.is_done() {
                return;
            }
            let timed_out = deadline.is_some_and(|at| tokio::time::Instant::now() >= at);
            if timed_out {
                child.killed.store(true, Ordering::Release);
                child.kill_flag.store(true, Ordering::Release);
            }
            let kill = child.kill_flag.load(Ordering::Acquire);
            let polled = {
                let mut guard = child.child.lock().unwrap_or_else(|err| err.into_inner());
                let waited = match guard.as_mut() {
                    Some(proc) => {
                        if kill {
                            let _ = proc.start_kill();
                        }
                        proc.try_wait()
                    }
                    None => return,
                };
                match waited {
                    Ok(Some(status)) => {
                        let overflow = child.overflow.load(Ordering::Acquire);
                        drop(guard.take());
                        Some(Ok(wait_from_status(status, overflow)))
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
