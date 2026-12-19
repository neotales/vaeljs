//! QuickJS worker-thread bridge over the engine-neutral `node:worker_threads`
//! protocol.
//!
//! `rquickjs::Runtime` is `!Send`: it owns a QuickJS context, `Rc`-backed host
//! state (including the zero-Tokio `HostReactor`), so a live isolate can never
//! be moved to another thread. A `node:worker_threads` `Worker` therefore runs
//! its own QuickJS runtime on a dedicated OS thread that this module spawns.
//! The parent and the worker exchange only the `Send` values defined by
//! [`vaeljs_node_core::worker_threads`]:
//!
//! * [`crate::worker_threads::WorkerGroupState`] holds paired message ports,
//!   broadcast subscribers, and the cloned environment snapshot for one worker
//!   tree.
//! * [`crate::worker_threads::WorkerBudget`] and
//!   [`crate::worker_threads::WorkerSlot`] enforce the tree-wide
//!   `MAX_ACTIVE_WORKERS` limit and `MAX_WORKER_DEPTH`, and join the thread on
//!   drop.
//! * [`crate::worker_threads::WorkerCommand`] and
//!   [`crate::worker_threads::WorkerEvent`] are the bounded parent/worker
//!   control channels (online/error/exit, ref changes, and termination).
//! * [`crate::worker_threads::TerminationToken`] is the cooperative stop flag
//!   that the worker loop checks between JavaScript turns.
//!
//! Each spawn also creates a paired port in the group. The worker endpoint is
//! the worker's `parentPort`; the parent endpoint is the `Worker` object. Both
//! directions carry [`crate::worker_threads::PortMessage`] values, so
//! transferred port identities survive in either direction (unlike
//! [`crate::worker_threads::WorkerEvent::Message`], which carries only a
//! value). Lifecycle and error events use the separate bounded event channel so
//! a flood of data messages cannot starve `online`/`exit`.
//!
//! # Host bridge
//!
//! The shared, engine-neutral `node:worker_threads` JavaScript
//! (`vaeljs-node-core/src/js/worker_threads.js`) owns the public `Worker`,
//! `MessagePort`, and `BroadcastChannel` classes. It reaches the engine through
//! the optional `host.*` contract documented at the top of that file
//! (`workerSpawn`, `workerNextEvent`, `workerTerminate`, `workerRef`,
//! `workerRelease`, `workerChannelCreate`, `workerPort*`, `workerEnvironment*`,
//! and `workerContext`). `install_host` implements that contract for QuickJS:
//!
//! * [`RuntimeOptions::with_worker_host`](crate::RuntimeOptions::with_worker_host)
//!   installs the parent callbacks and shares one `WorkerHost` port/worker
//!   table with every child runtime;
//! * a worker runtime is built with an internal role that sets `workerContext`
//!   (`isMainThread === false`, `threadId`, `threadName`, `workerData`) and the
//!   same port/environment callbacks;
//! * `workerPortNext` and `workerNextEvent` return a rooted QuickJS Promise
//!   whose completion is pushed onto the owning runtime's `HostReactor`, so a
//!   ref'd Worker keeps the runtime alive exactly like Node.
//!
//! The lower-level `spawn` and `spawn_runtime` functions remain available for
//! embedders that want to drive a worker thread without the shared JavaScript
//! class.
//!
//! # Example
//!
//! ```
//! use std::sync::Arc;
//! use vaeljs_lite_core::worker_threads::{
//!     spawn_runtime, WorkerBudget, WorkerEntry, WorkerEvent, WorkerGroupState, WorkerValue,
//! };
//! use vaeljs_lite_core::Runtime;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let group = Arc::new(WorkerGroupState::new());
//! let budget = WorkerBudget::new();
//! let mut worker = spawn_runtime(
//!     &group,
//!     &budget,
//!     1,
//!     Some(WorkerValue::Number(6.0)),
//!     WorkerEntry::Eval("globalThis.probe = 6 * 7;".to_owned()),
//!     |_thread| Runtime::new(),
//! )?;
//! assert!(matches!(worker.recv_event_timeout(std::time::Duration::from_secs(5)),
//!     Some(WorkerEvent::Online { .. })));
//! assert!(matches!(worker.recv_event_timeout(std::time::Duration::from_secs(5)),
//!     Some(WorkerEvent::Exit { code: 0, .. })));
//! worker.join().expect("worker join");
//! # Ok(())
//! # }
//! ```

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rquickjs::{Array, Ctx, IntoJs, Object, String as JsString, Value};

/// The engine-neutral worker protocol this bridge implements.
pub use vaeljs_node_core::worker_threads as protocol;
pub use vaeljs_node_core::worker_threads::{
    PortMessage, PostError, TerminationToken, WorkerBudget, WorkerCommand, WorkerEntry,
    WorkerEntryPolicy, WorkerEvent, WorkerGroupState, WorkerJoinError, WorkerSlot,
    WorkerSpawnError, WorkerValue,
};

use vaeljs_node_core::worker_threads::{MAX_QUEUED_BYTES, MAX_QUEUED_MESSAGES, WorkerContext};

/// A failure to reserve, start, or talk to a QuickJS worker.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorkerBridgeError {
    /// The shared [`WorkerBudget`] refused the thread: the tree is at
    /// `MAX_ACTIVE_WORKERS`, `depth` is out of range, or the OS rejected the
    /// thread.
    #[error("cannot spawn worker thread: {0:?}")]
    Spawn(WorkerSpawnError),
    /// The parent-to-worker port is closed, the payload is not cloneable, or the
    /// destination queue is full.
    #[error("cannot post worker message: {0:?}")]
    Post(PostError),
    /// The worker command channel is closed because the worker thread exited.
    #[error("worker command channel is closed")]
    CommandClosed,
    /// The bounded worker command queue is full.
    #[error(
        "worker command queue is full ({MAX_QUEUED_MESSAGES} entries / {MAX_QUEUED_BYTES} bytes)"
    )]
    CommandQueueFull,
    /// The bounded worker event queue is full.
    #[error(
        "worker event queue is full ({MAX_QUEUED_MESSAGES} entries / {MAX_QUEUED_BYTES} bytes)"
    )]
    EventQueueFull,
    /// The parent dropped the worker event receiver.
    #[error("worker event receiver is closed")]
    EventQueueClosed,
}

/// How a QuickJS worker entrypoint finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerExit {
    /// The worker exited normally with this status code.
    Code(i32),
    /// The worker raised an uncaught error; the bridge reports an
    /// [`WorkerEvent::Error`] followed by an [`WorkerEvent::Exit`] with code
    /// `1`.
    Uncaught {
        /// Error class name, for example `Error` or `TypeError`.
        name: String,
        /// Human-readable message.
        message: String,
        /// Optional JavaScript stack trace.
        stack: Option<String>,
    },
}

/// Maximum byte length preserved for worker error class names.
const MAX_ERROR_NAME_BYTES: usize = 256;
/// Maximum byte length preserved for worker error messages.
const MAX_ERROR_MESSAGE_BYTES: usize = 16 * 1024;
/// Maximum byte length preserved for worker error stack traces.
const MAX_ERROR_STACK_BYTES: usize = 32 * 1024;
const TRUNCATION_SUFFIX: &str = "...[truncated]";
/// Maximum wire-JSON size accepted across `workerPortPost` / `workerData`.
const MAX_WIRE_JSON_BYTES: usize = 32 * 1024 * 1024;
/// Maximum worker name length accepted at `workerSpawn`.
const MAX_WORKER_NAME_BYTES: usize = 4 * 1024;
/// Maximum `resourceLimits` properties accepted at `workerSpawn`.
const MAX_RESOURCE_LIMITS_FIELDS: usize = 16;
/// Maximum length of a transfer grant token string accepted at claim/discard.
const MAX_GRANT_TOKEN_BYTES: usize = 128;
/// Maximum live unconsumed port transfer grants tracked in one worker tree.
const MAX_TOTAL_PORT_GRANTS: usize = 16_384;

fn truncate_diagnostic(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let keep = max_bytes.saturating_sub(TRUNCATION_SUFFIX.len());
    let mut end = keep.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + TRUNCATION_SUFFIX.len());
    out.push_str(&text[..end]);
    out.push_str(TRUNCATION_SUFFIX);
    out
}

impl WorkerExit {
    /// Wraps a QuickJS runtime failure as an uncaught worker error.
    ///
    /// The bridge keeps the `Error` class name because the runtime does not
    /// expose the original JavaScript constructor at this boundary; the
    /// message is the runtime's bounded formatted error.
    pub fn from_runtime_error(error: &crate::Error) -> Self {
        Self::Uncaught {
            name: "Error".to_owned(),
            message: truncate_diagnostic(&error.to_string(), MAX_ERROR_MESSAGE_BYTES),
            stack: None,
        }
    }

    fn from_run(result: Result<(), crate::Error>) -> Self {
        match result {
            Ok(()) => Self::Code(0),
            Err(error) => Self::from_runtime_error(&error),
        }
    }
}

/// Shared cooperative termination state paired with a reactor wake handle so
/// terminating a parked worker (for example, timer-only with no listeners)
/// wakes its `HostReactor` immediately.
#[derive(Debug)]
pub(crate) struct WorkerWakeSignal {
    terminated: Arc<AtomicBool>,
    wake: Mutex<Option<crate::reactor::ReactorWake>>,
}

impl std::fmt::Debug for crate::reactor::ReactorWake {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ReactorWake")
    }
}

impl WorkerWakeSignal {
    pub(crate) fn new(terminated: Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            terminated,
            wake: Mutex::new(None),
        })
    }

    pub(crate) fn flag(&self) -> &Arc<AtomicBool> {
        &self.terminated
    }

    pub(crate) fn is_terminated(&self) -> bool {
        self.terminated.load(Ordering::Acquire)
    }

    pub(crate) fn terminate(&self) {
        self.terminated.store(true, Ordering::Release);
        let wake = self
            .wake
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(wake) = wake {
            wake.wake();
        }
    }

    pub(crate) fn attach_reactor_wake(&self, wake: crate::reactor::ReactorWake) {
        *self.wake.lock().unwrap_or_else(|error| error.into_inner()) = Some(wake.clone());
        if self.terminated.load(Ordering::Acquire) {
            wake.wake();
        }
    }

    pub(crate) fn park_count(&self) -> u64 {
        self.wake
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .map_or(0, crate::reactor::ReactorWake::park_count)
    }
}

fn worker_event_bytes(event: &WorkerEvent) -> usize {
    match event {
        WorkerEvent::Online { .. } | WorkerEvent::Exit { .. } => 16,
        WorkerEvent::Message { value, .. } => value.encoded_len(),
        WorkerEvent::Error {
            name,
            message,
            stack,
            ..
        } => 32usize
            .saturating_add(name.len())
            .saturating_add(message.len())
            .saturating_add(stack.as_ref().map_or(0, String::len)),
    }
}

fn worker_command_bytes(command: &WorkerCommand) -> usize {
    match command {
        WorkerCommand::Message(msg) => msg
            .value
            .encoded_len()
            .saturating_add(msg.transferred_ports.len().saturating_mul(16)),
        WorkerCommand::Ref(_) | WorkerCommand::Terminate => 16,
    }
}

#[derive(Default)]
struct WorkerEventQueueInner {
    queue: VecDeque<(WorkerEvent, usize)>,
    queued_bytes: usize,
    terminal_code: Option<i32>,
    sender_closed: bool,
    receiver_closed: bool,
    exit_delivered: bool,
}

struct WorkerEventQueue {
    inner: Mutex<WorkerEventQueueInner>,
    condvar: Condvar,
}

impl WorkerEventQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(WorkerEventQueueInner::default()),
            condvar: Condvar::new(),
        })
    }

    fn try_push(&self, event: WorkerEvent) -> Result<(), WorkerBridgeError> {
        let bytes = worker_event_bytes(&event);
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if inner.receiver_closed {
            return Err(WorkerBridgeError::EventQueueClosed);
        }
        if matches!(event, WorkerEvent::Exit { .. }) {
            inner.sender_closed = true;
            if inner.exit_delivered
                || inner.terminal_code.is_some()
                || inner
                    .queue
                    .iter()
                    .any(|(queued, _)| matches!(queued, WorkerEvent::Exit { .. }))
            {
                drop(inner);
                self.condvar.notify_all();
                return Ok(());
            }
        }
        if inner.queue.len() >= MAX_QUEUED_MESSAGES
            || inner.queued_bytes.saturating_add(bytes) > MAX_QUEUED_BYTES
        {
            return Err(WorkerBridgeError::EventQueueFull);
        }
        inner.queued_bytes = inner.queued_bytes.saturating_add(bytes);
        inner.queue.push_back((event, bytes));
        drop(inner);
        self.condvar.notify_all();
        Ok(())
    }

    fn publish_exit(&self, thread_id: u64, code: i32) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.sender_closed = true;
        if inner.receiver_closed || inner.exit_delivered || inner.terminal_code.is_some() {
            drop(inner);
            self.condvar.notify_all();
            return;
        }
        if inner
            .queue
            .iter()
            .any(|(queued, _)| matches!(queued, WorkerEvent::Exit { .. }))
        {
            drop(inner);
            self.condvar.notify_all();
            return;
        }
        let event = WorkerEvent::Exit { thread_id, code };
        let bytes = worker_event_bytes(&event);
        if inner.queue.len() < MAX_QUEUED_MESSAGES
            && inner.queued_bytes.saturating_add(bytes) <= MAX_QUEUED_BYTES
        {
            inner.queued_bytes = inner.queued_bytes.saturating_add(bytes);
            inner.queue.push_back((event, bytes));
        } else {
            inner.terminal_code = Some(code);
        }
        drop(inner);
        self.condvar.notify_all();
    }

    fn close_sender(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.sender_closed = true;
        drop(inner);
        self.condvar.notify_all();
    }

    fn close_receiver(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.receiver_closed = true;
        inner.queue.clear();
        inner.queued_bytes = 0;
        inner.terminal_code = None;
        drop(inner);
        self.condvar.notify_all();
    }

    fn take_next_locked(inner: &mut WorkerEventQueueInner, thread_id: u64) -> Option<WorkerEvent> {
        while let Some((event, bytes)) = inner.queue.pop_front() {
            inner.queued_bytes = inner.queued_bytes.saturating_sub(bytes);
            if matches!(event, WorkerEvent::Exit { .. }) {
                if inner.exit_delivered {
                    continue;
                }
                inner.exit_delivered = true;
            }
            return Some(event);
        }
        if let Some(code) = inner.terminal_code.take()
            && !inner.exit_delivered
        {
            inner.exit_delivered = true;
            return Some(WorkerEvent::Exit { thread_id, code });
        }
        None
    }

    fn try_recv(&self, thread_id: u64) -> Option<WorkerEvent> {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        Self::take_next_locked(&mut inner, thread_id)
    }

    fn recv_timeout(&self, thread_id: u64, timeout: Duration) -> Option<WorkerEvent> {
        let deadline = Instant::now().checked_add(timeout);
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if let Some(event) = Self::take_next_locked(&mut inner, thread_id) {
                return Some(event);
            }
            if inner.sender_closed {
                return None;
            }
            let remaining = match deadline {
                Some(dl) => dl.saturating_duration_since(Instant::now()),
                None => timeout,
            };
            if remaining.is_zero() {
                return None;
            }
            let (next_inner, _) = self
                .condvar
                .wait_timeout(inner, remaining)
                .unwrap_or_else(|error| error.into_inner());
            inner = next_inner;
        }
    }
}

#[derive(Default)]
struct WorkerCommandQueueInner {
    queue: VecDeque<(WorkerCommand, usize)>,
    queued_bytes: usize,
    sender_closed: bool,
    receiver_closed: bool,
}

struct WorkerCommandQueue {
    inner: Mutex<WorkerCommandQueueInner>,
    condvar: Condvar,
}

impl WorkerCommandQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(WorkerCommandQueueInner::default()),
            condvar: Condvar::new(),
        })
    }

    fn try_send(&self, command: WorkerCommand) -> Result<(), WorkerBridgeError> {
        let bytes = worker_command_bytes(&command);
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        if inner.receiver_closed {
            return Err(WorkerBridgeError::CommandClosed);
        }
        if inner.queue.len() >= MAX_QUEUED_MESSAGES
            || inner.queued_bytes.saturating_add(bytes) > MAX_QUEUED_BYTES
        {
            return Err(WorkerBridgeError::CommandQueueFull);
        }
        inner.queued_bytes = inner.queued_bytes.saturating_add(bytes);
        inner.queue.push_back((command, bytes));
        drop(inner);
        self.condvar.notify_all();
        Ok(())
    }

    fn try_recv(&self) -> Option<WorkerCommand> {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let (command, bytes) = inner.queue.pop_front()?;
        inner.queued_bytes = inner.queued_bytes.saturating_sub(bytes);
        Some(command)
    }

    fn recv_timeout(&self, timeout: Duration) -> Option<WorkerCommand> {
        let deadline = Instant::now().checked_add(timeout);
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        loop {
            if let Some((command, bytes)) = inner.queue.pop_front() {
                inner.queued_bytes = inner.queued_bytes.saturating_sub(bytes);
                return Some(command);
            }
            if inner.sender_closed {
                return None;
            }
            let remaining = match deadline {
                Some(dl) => dl.saturating_duration_since(Instant::now()),
                None => timeout,
            };
            if remaining.is_zero() {
                return None;
            }
            let (next_inner, _) = self
                .condvar
                .wait_timeout(inner, remaining)
                .unwrap_or_else(|error| error.into_inner());
            inner = next_inner;
        }
    }

    fn close_sender(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.sender_closed = true;
        drop(inner);
        self.condvar.notify_all();
    }

    fn close_receiver(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.receiver_closed = true;
        inner.queue.clear();
        inner.queued_bytes = 0;
        drop(inner);
        self.condvar.notify_all();
    }
}

/// The worker-side half of a spawned QuickJS worker.
///
/// One value is moved into the OS thread closure passed to [`spawn`]. It is not
/// cloneable: only the thread that owns the QuickJS runtime may use it. Every
/// method is safe to call while JavaScript is not executing, which is why the
/// worker loop should poll [`Self::recv_command_timeout`] or
/// [`Self::recv_message_timeout`] between entries.
pub struct WorkerThread {
    thread_id: u64,
    depth: u32,
    termination: TerminationToken,
    wake_signal: Arc<WorkerWakeSignal>,
    group: Arc<WorkerGroupState>,
    port: u64,
    worker_data: Option<WorkerValue>,
    environment: HashMap<String, WorkerValue>,
    commands: Arc<WorkerCommandQueue>,
    events: Arc<WorkerEventQueue>,
}

impl Drop for WorkerThread {
    fn drop(&mut self) {
        self.commands.close_receiver();
    }
}

impl WorkerThread {
    /// Process-unique worker thread identifier (`threadId` in Node).
    pub fn thread_id(&self) -> u64 {
        self.thread_id
    }

    /// Worker nesting depth: a direct child of the main thread is `1`.
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// The cooperative termination flag shared with the parent.
    pub fn termination(&self) -> TerminationToken {
        self.termination.clone()
    }

    /// True once the parent requested termination.
    pub fn is_terminated(&self) -> bool {
        self.termination.is_terminated()
    }

    /// The cloned `workerData` value, if the parent supplied one.
    pub fn worker_data(&self) -> Option<&WorkerValue> {
        self.worker_data.as_ref()
    }

    /// The environment-data snapshot cloned from the parent group at spawn.
    pub fn environment(&self) -> &HashMap<String, WorkerValue> {
        &self.environment
    }

    /// The shared worker group that owns this worker's ports and broadcasts.
    pub fn group(&self) -> &Arc<WorkerGroupState> {
        &self.group
    }

    /// This worker's `parentPort` endpoint identifier.
    pub fn port_id(&self) -> u64 {
        self.port
    }

    /// Publishes a structured-clone value to the parent.
    pub fn post_message(&self, value: WorkerValue) -> Result<(), WorkerBridgeError> {
        self.post_port_message(PortMessage {
            value,
            transferred_ports: Vec::new(),
        })
    }

    /// Publishes a structured-clone value and its transferred port identities.
    pub fn post_port_message(&self, message: PortMessage) -> Result<(), WorkerBridgeError> {
        self.group
            .post_message(self.port, message)
            .map_err(WorkerBridgeError::Post)
    }

    /// Publishes one lifecycle event to the parent without blocking.
    ///
    /// Data messages belong on the worker's `parentPort`; use
    /// [`Self::post_message`] for those. Lifecycle events use the separate
    /// bounded event channel so data traffic cannot starve them.
    pub fn post_event(&self, event: WorkerEvent) -> Result<(), WorkerBridgeError> {
        self.events.try_push(event)
    }

    /// Receives the next parent command, waiting up to `timeout`.
    ///
    /// Returns `None` on timeout or when the parent dropped the command sender.
    /// A worker loop should return from its closure when this returns `None`
    /// and [`Self::is_terminated`] is true.
    pub fn recv_command_timeout(&self, timeout: Duration) -> Option<WorkerCommand> {
        self.commands.recv_timeout(timeout)
    }

    /// Receives the next parent command without blocking.
    pub fn try_recv_command(&self) -> Option<WorkerCommand> {
        self.commands.try_recv()
    }

    /// Dequeues the next inbound message on this worker's `parentPort`,
    /// waiting up to `timeout`.
    ///
    /// The engine-neutral protocol has no cross-thread wake hook exposed to this
    /// crate, so this polls the shared queue at a 1 ms interval. It returns
    /// `None` on timeout or when termination was requested.
    pub fn recv_message_timeout(&self, timeout: Duration) -> Option<PortMessage> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(message) = self.group.receive_message_on_port(self.port) {
                return Some(message);
            }
            if self.termination.is_terminated() || Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Dequeues the next inbound message without blocking.
    pub fn try_recv_message(&self) -> Option<PortMessage> {
        self.group.receive_message_on_port(self.port)
    }
}

/// The parent-side handle for a spawned QuickJS worker.
///
/// Dropping the handle requests termination, discards the worker's port pair,
/// and joins the OS thread through [`WorkerSlot`]. Join with [`Self::join`] or
/// [`Self::shutdown`] to observe a panic.
pub struct WorkerHandle {
    slot: WorkerSlot,
    group: Arc<WorkerGroupState>,
    port: u64,
    worker_port: u64,
    wake_signal: Arc<WorkerWakeSignal>,
    commands: Option<Arc<WorkerCommandQueue>>,
    events: Arc<WorkerEventQueue>,
}

impl WorkerHandle {
    /// Process-unique worker thread identifier (`threadId` in Node).
    pub fn thread_id(&self) -> u64 {
        self.slot.thread_id()
    }

    /// The cooperative termination flag shared with the worker.
    pub fn termination(&self) -> TerminationToken {
        self.slot.termination()
    }

    /// Posts a structured-clone value to the worker's `parentPort`.
    pub fn post_message(&self, value: WorkerValue) -> Result<(), WorkerBridgeError> {
        self.post_port_message(PortMessage {
            value,
            transferred_ports: Vec::new(),
        })
    }

    /// Posts a structured-clone value and its transferred port identities.
    pub fn post_port_message(&self, message: PortMessage) -> Result<(), WorkerBridgeError> {
        self.group
            .post_message(self.port, message)
            .map_err(WorkerBridgeError::Post)
    }

    /// Dequeues the next value from the worker's `parentPort`, waiting up to
    /// `timeout`.
    ///
    /// The engine-neutral protocol has no cross-thread wake hook exposed to this
    /// crate, so this polls the shared queue at a 1 ms interval.
    pub fn recv_message_timeout(&self, timeout: Duration) -> Option<PortMessage> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(message) = self.group.receive_message_on_port(self.port) {
                return Some(message);
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Dequeues the next value from the worker's `parentPort` without blocking.
    pub fn try_recv_message(&self) -> Option<PortMessage> {
        self.group.receive_message_on_port(self.port)
    }

    /// Sends a control command without blocking.
    pub fn send_command(&self, command: WorkerCommand) -> Result<(), WorkerBridgeError> {
        let Some(commands) = self.commands.as_ref() else {
            return Err(WorkerBridgeError::CommandClosed);
        };
        commands.try_send(command)
    }

    /// Returns the next worker event without blocking.
    ///
    /// The terminal `Exit` event may arrive out of band when the lifecycle
    /// channel was full; it is reported at most once after any queued
    /// `online`/`error` events.
    pub fn try_recv_event(&self) -> Option<WorkerEvent> {
        self.events.try_recv(self.slot.thread_id())
    }

    /// Returns the next worker event, waiting up to `timeout`.
    ///
    /// Returns `None` immediately once the worker thread has finished and all
    /// queued events (including the terminal `Exit`) have drained, or when
    /// `timeout` elapses.
    pub fn recv_event_timeout(&self, timeout: Duration) -> Option<WorkerEvent> {
        self.events.recv_timeout(self.slot.thread_id(), timeout)
    }

    /// Requests cooperative termination. Returns `true` only for the first
    /// request.
    pub fn terminate(&self) -> bool {
        let first = self.slot.terminate();
        self.wake_signal.terminate();
        first
    }

    /// True once the worker OS thread has exited.
    pub fn is_finished(&self) -> bool {
        self.slot.is_finished()
    }

    /// Waits for the worker thread without requesting termination.
    ///
    /// Returns once the closure returns. If the worker is parked on an empty
    /// command queue, drop the handle or call [`Self::shutdown`] instead.
    pub fn join(&mut self) -> Result<(), WorkerJoinError> {
        self.slot.join()
    }

    /// Requests termination, then waits for the worker thread.
    pub fn shutdown(&mut self) -> Result<(), WorkerJoinError> {
        self.wake_signal.terminate();
        self.slot.shutdown()
    }

    /// Number of times the worker's `HostReactor` has entered a parked condvar
    /// wait (hidden test hook for deterministic wake verification).
    #[doc(hidden)]
    pub fn reactor_park_count(&self) -> u64 {
        self.wake_signal.park_count()
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.events.close_receiver();
        if let Some(commands) = self.commands.take() {
            commands.close_sender();
        }
        self.wake_signal.terminate();
        let _ = self.slot.shutdown();
        self.group.discard_channel(self.port, self.worker_port);
    }
}

struct PublicWorkerExitGuard {
    thread_id: u64,
    events: Arc<WorkerEventQueue>,
    published: bool,
}

impl PublicWorkerExitGuard {
    fn publish_code(&mut self, code: i32) {
        if !self.published {
            self.published = true;
            self.events.publish_exit(self.thread_id, code);
        }
    }

    fn publish_uncaught(&mut self, name: String, message: String, stack: Option<String>) {
        if !self.published {
            self.published = true;
            let _ = self.events.try_push(WorkerEvent::Error {
                thread_id: self.thread_id,
                name: truncate_diagnostic(&name, MAX_ERROR_NAME_BYTES),
                message: truncate_diagnostic(&message, MAX_ERROR_MESSAGE_BYTES),
                stack: stack.map(|s| truncate_diagnostic(&s, MAX_ERROR_STACK_BYTES)),
            });
            self.events.publish_exit(self.thread_id, 1);
        }
    }
}

impl Drop for PublicWorkerExitGuard {
    fn drop(&mut self) {
        if !self.published {
            let _ = self.events.try_push(WorkerEvent::Error {
                thread_id: self.thread_id,
                name: "Error".to_owned(),
                message: "worker thread exited unexpectedly".to_owned(),
                stack: None,
            });
            self.events.publish_exit(self.thread_id, 1);
        } else {
            self.events.close_sender();
        }
    }
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        return (*message).to_owned();
    }
    if let Some(message) = payload.downcast_ref::<String>() {
        return message.clone();
    }
    "worker thread panicked".to_owned()
}

/// Spawns one QuickJS worker OS thread and returns its parent-side handle.
///
/// `run` executes on the new thread. It must construct the QuickJS
/// [`Runtime`](crate::Runtime) there (the runtime is `!Send`) and return when
/// the worker is finished. The bridge publishes [`WorkerEvent::Online`] before
/// calling `run`, and [`WorkerEvent::Exit`] after it returns;
/// [`WorkerExit::Uncaught`] additionally publishes [`WorkerEvent::Error`] and
/// exits with code `1`.
///
/// `depth` follows the shared protocol: a direct child of the main thread is
/// `1`, and `MAX_WORKER_DEPTH` is the deepest permitted worker. `worker_data` is
/// handed to the worker verbatim; the environment-data snapshot is cloned from
/// `group` at spawn time.
///
/// # Errors
///
/// Returns [`WorkerBridgeError::Spawn`] when the budget rejects the depth or the
/// tree is already at `MAX_ACTIVE_WORKERS`, or when the OS cannot start the
/// thread. The freshly created port pair is discarded on failure.
pub fn spawn<F>(
    group: &Arc<WorkerGroupState>,
    budget: &WorkerBudget,
    depth: u32,
    worker_data: Option<WorkerValue>,
    run: F,
) -> Result<WorkerHandle, WorkerBridgeError>
where
    F: FnOnce(WorkerThread) -> WorkerExit + Send + 'static,
{
    let reservation = budget.reserve().map_err(WorkerBridgeError::Spawn)?;
    if depth == 0 || depth > vaeljs_node_core::worker_threads::MAX_WORKER_DEPTH {
        drop(reservation);
        return Err(WorkerBridgeError::Spawn(WorkerSpawnError::DepthExceeded));
    }
    // Prime the cached main-thread umask snapshot before the worker starts
    // so a worker 0-arg `process.umask()` read on macOS/BSD (no read-only
    // probe) returns the snapshot instead of failing. Only main-thread
    // spawns (`depth == 1`) prime it, after the depth/budget checks.
    if depth == 1 {
        let _ = vaeljs_node_core::process::umask_for_role(false, None);
    }
    let (worker_port, parent_port) = group.create_message_channel();
    let environment = group.clone_snapshot();
    let commands = WorkerCommandQueue::new();
    let commands_for_worker = Arc::clone(&commands);
    let events = WorkerEventQueue::new();
    let events_for_worker = Arc::clone(&events);
    let group_for_worker = Arc::clone(group);
    let termination = TerminationToken::new();
    let wake_signal = WorkerWakeSignal::new(termination.shared_flag());
    let wake_for_worker = Arc::clone(&wake_signal);
    let slot = match budget.spawn_reserved_with_token(
        reservation,
        depth,
        termination,
        move |context: WorkerContext| {
            let thread = WorkerThread {
                thread_id: context.thread_id,
                depth: context.depth,
                termination: context.termination,
                wake_signal: wake_for_worker,
                group: group_for_worker,
                port: worker_port,
                worker_data,
                environment,
                commands: commands_for_worker,
                events: Arc::clone(&events_for_worker),
            };
            let thread_id = thread.thread_id;
            let mut exit_guard = PublicWorkerExitGuard {
                thread_id,
                events: events_for_worker,
                published: false,
            };
            let _ = thread.post_event(WorkerEvent::Online { thread_id });
            match catch_unwind(AssertUnwindSafe(move || run(thread))) {
                Ok(WorkerExit::Code(code)) => exit_guard.publish_code(code),
                Ok(WorkerExit::Uncaught {
                    name,
                    message,
                    stack,
                }) => exit_guard.publish_uncaught(name, message, stack),
                Err(payload) => {
                    exit_guard.publish_uncaught("Error".to_owned(), panic_message(payload), None)
                }
            }
        },
    ) {
        Ok(slot) => slot,
        Err(error) => {
            group.discard_channel(worker_port, parent_port);
            return Err(WorkerBridgeError::Spawn(error));
        }
    };

    Ok(WorkerHandle {
        slot,
        group: Arc::clone(group),
        port: parent_port,
        worker_port,
        wake_signal,
        commands: Some(commands),
        events,
    })
}

/// Spawns a QuickJS worker and runs one parsed [`WorkerEntry`] on it.
///
/// `build` is called on the worker thread, so it can construct a
/// [`Runtime`](crate::Runtime) with worker-specific options (for example an
/// inherited capability policy or a clamped memory limit) without moving the
/// `!Send` runtime across threads.
///
/// Only [`WorkerEntry::Eval`], [`WorkerEntry::File`], [`WorkerEntry::FileUrl`],
/// and [`WorkerEntry::DataUrl`] are executed. `Remote` and `Npm` entries finish
/// with an uncaught error because the Lite runtime has no worker-entry transport
/// for them; callers that need those transports should use [`spawn`] and prepare
/// the source themselves.
///
/// # Trust boundary
///
/// `spawn_runtime` is a trusted Rust embedding API: it binds only cooperative
/// JavaScript interruption and `HostReactor` termination waking onto the
/// caller-supplied [`Runtime`](crate::Runtime). Unlike JavaScript `new
/// Worker(...)` (which runs under `HostWorkerRole` with a private isolated
/// environment snapshot and capability/filesystem/CJS confinement),
/// caller-constructed runtimes retain whatever host permissions, working
/// directory, and capabilities `build` configures.
///
/// # Errors
///
/// Propagates every [`spawn`] failure. A failure to construct or run the runtime
/// is reported through [`WorkerEvent::Error`] and a non-zero `Exit`, not
/// returned here.
pub fn spawn_runtime<F>(
    group: &Arc<WorkerGroupState>,
    budget: &WorkerBudget,
    depth: u32,
    worker_data: Option<WorkerValue>,
    entry: WorkerEntry,
    build: F,
) -> Result<WorkerHandle, WorkerBridgeError>
where
    F: FnOnce(&WorkerThread) -> Result<crate::Runtime, crate::Error> + Send + 'static,
{
    spawn(group, budget, depth, worker_data, move |thread| {
        let mut runtime = match build(&thread) {
            Ok(runtime) => runtime,
            Err(error) => return WorkerExit::from_runtime_error(&error),
        };
        // A runtime built by the embedder did not receive the worker's
        // cooperative interrupt token and reactor wake hook through
        // `RuntimeOptions`; bind them here so `Worker.terminate()` wakes
        // parked timers and interrupts JavaScript immediately.
        runtime.bind_worker_termination(Arc::clone(&thread.wake_signal));
        let exit = run_entry(&mut runtime, &entry);
        if thread.is_terminated() {
            WorkerExit::Code(1)
        } else {
            exit
        }
    })
}

/// Runs one [`WorkerEntry`] to completion and maps the outcome to a
/// [`WorkerExit`].
///
/// A `data:` URL is strictly decoded as UTF-8 JavaScript: base64 payloads use
/// the bounded [`vaeljs_node_core::buffer`] decoder, and percent escapes are
/// decoded locally. The input was already capped at
/// [`vaeljs_node_core::worker_threads::MAX_WORKER_ENTRY_BYTES`] by
/// [`vaeljs_node_core::worker_threads::resolve_worker_entry`]. A malformed data
/// URL becomes an uncaught `Error`; it never falls back to another transport.
///
/// `Runtime` is single-shot, so call this at most once per runtime.
pub fn run_entry(runtime: &mut crate::Runtime, entry: &WorkerEntry) -> WorkerExit {
    let max_entry = vaeljs_node_core::worker_threads::MAX_WORKER_ENTRY_BYTES;
    let result = match entry {
        WorkerEntry::Eval(source) => runtime.run_source("<worker:eval>", source),
        WorkerEntry::File(path) => runtime.run_bounded_file(Path::new(path), max_entry),
        WorkerEntry::FileUrl(url) => match vaeljs_node_core::url::file_url_to_path(url) {
            Ok(path) => runtime.run_bounded_file(Path::new(&path), max_entry),
            Err(error) => {
                return WorkerExit::Uncaught {
                    name: "TypeError".to_owned(),
                    message: truncate_diagnostic(&error.to_string(), MAX_ERROR_MESSAGE_BYTES),
                    stack: None,
                };
            }
        },
        WorkerEntry::DataUrl(url) => match decode_data_url(url) {
            Ok(source) => runtime.run_source("<worker:data>", &source),
            Err(message) => {
                return WorkerExit::Uncaught {
                    name: "Error".to_owned(),
                    message: truncate_diagnostic(&message, MAX_ERROR_MESSAGE_BYTES),
                    stack: None,
                };
            }
        },
        other => {
            return WorkerExit::Uncaught {
                name: "Error".to_owned(),
                message: format!("worker entry {other:?} is not supported by vaeljs-lite-core yet"),
                stack: None,
            };
        }
    };
    WorkerExit::from_run(result)
}

/// Decodes one `data:` URL into UTF-8 source with bounded allocations.
///
/// The caller (the shared resolver) already enforced the 16 MiB entry limit and
/// the URL scheme, so this only needs to reject malformed payloads. `;base64`
/// uses the node-core decoder, which enforces its own 16 MiB input bound;
/// otherwise only `%XX` escapes are decoded, and a literal `+` stays `+` (unlike
/// form encoding).
fn decode_data_url(url: &str) -> Result<String, String> {
    let rest = url
        .strip_prefix("data:")
        .ok_or_else(|| "malformed worker data URL".to_owned())?;
    let (metadata, data) = rest
        .split_once(',')
        .ok_or_else(|| "malformed worker data URL".to_owned())?;
    let bytes = if metadata
        .get(metadata.len().saturating_sub(7)..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(";base64"))
    {
        vaeljs_node_core::buffer::decode(data, vaeljs_node_core::buffer::Encoding::Base64)
            .map_err(|_| "malformed base64 worker data URL".to_owned())?
    } else {
        decode_percent_bytes(data)?
    };
    String::from_utf8(bytes).map_err(|_| "worker data URL is not valid UTF-8".to_owned())
}

/// Decodes `%XX` escapes, leaving every other byte untouched.
fn decode_percent_bytes(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = bytes
                .get(index + 1)
                .copied()
                .and_then(hex_nibble)
                .ok_or_else(|| "malformed percent escape in worker data URL".to_owned())?;
            let low = bytes
                .get(index + 2)
                .copied()
                .and_then(hex_nibble)
                .ok_or_else(|| "malformed percent escape in worker data URL".to_owned())?;
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    Ok(out)
}

/// Maps one ASCII hex digit to its value.
fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Phase 1B host bridge (`host.*` callbacks consumed by the shared JS)
// ---------------------------------------------------------------------------
//
// The shared `node:worker_threads` JavaScript talks to the engine through the
// `host` object. This section implements that contract for QuickJS:
//
// * wire-v1 messages are opaque JSON strings produced by the shared codec;
// * ports are bounded FIFO endpoints shared by the whole worker tree;
// * a pending `workerPortNext`/`workerNextEvent` is a rooted QuickJS Promise
//   whose completion is pushed onto the owning runtime's `HostReactor`;
// * worker lifecycle events (`online`, `error`, `exit`) use a separate queue;
// * environment data is shared by the tree.

/// Maximum number of queued wire messages on one host port.
const MAX_QUEUED_WIRE_MESSAGES: usize = 1024;
/// Maximum aggregate queued wire bytes on one host port.
const MAX_QUEUED_WIRE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum number of endpoints transferable in one operation.
const MAX_TRANSFER_PORTS: usize = 256;

/// Wire payload paired with single-use native port transfer grant tokens
/// minted specifically for the receiving isolate.
#[derive(Clone, Debug)]
struct HostDelivery {
    wire: String,
    grants: Vec<String>,
}

impl HostDelivery {
    fn entry_bytes(&self) -> usize {
        self.wire
            .len()
            .saturating_add(self.grants.iter().map(String::len).sum::<usize>())
    }
}

/// Per-delivery single-use native transfer grant authorizing `target_isolate`
/// to claim `port_id` at `generation` exactly once.
#[derive(Clone, Debug)]
struct PortTransferGrant {
    port_id: u64,
    generation: u64,
    target_isolate: u64,
}

/// One rooted QuickJS Promise waiting for a host queue to produce a value.
struct HostWaiter {
    op_id: u64,
    isolate_id: u64,
    reactor_id: u64,
    port_generation: u64,
    completions: Arc<crate::reactor::CompletionQueue>,
}

/// One port endpoint owned by a worker tree.
struct HostPort {
    /// Isolate that currently owns this endpoint. Ownership is transferred
    /// explicitly via single-use grants when passed in a `transferList`, so
    /// another isolate can never address an endpoint through a forged numeric id.
    owner: u64,
    generation: u64,
    peer: Option<u64>,
    queue: VecDeque<HostDelivery>,
    bytes: usize,
    closed: bool,
    /// True for a Worker's internal `parentPort` endpoints, which cannot be
    /// re-transferred in a message or nested worker `transferList`.
    non_transferable: bool,
    /// True once the JavaScript pump has polled this endpoint. A closed
    /// endpoint that was never polled cannot drain its queue, so it can be
    /// reclaimed at close time; a polled one is kept until the pump drains it.
    pumped: bool,
    refed: bool,
    waiters: VecDeque<HostWaiter>,
}

/// Maximum total `HostPort` endpoints across one worker tree (open + unpumped
/// closing endpoints). Two endpoints per `MessageChannel` or `Worker`.
const MAX_TREE_PORTS: usize = 2048;
/// Maximum aggregate queued wire bytes retained across ALL ports in one tree.
const MAX_TREE_QUEUED_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct PortTable {
    ports: HashMap<u64, HostPort>,
    grants: HashMap<String, PortTransferGrant>,
    total_queued_bytes: usize,
    next_id: u64,
}

impl PortTable {
    fn create_endpoint(&mut self, owner: u64, refed: bool, non_transferable: bool) -> u64 {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        self.ports.insert(
            id,
            HostPort {
                owner,
                generation: 1,
                peer: None,
                queue: VecDeque::new(),
                bytes: 0,
                closed: false,
                non_transferable,
                pumped: false,
                refed,
                waiters: VecDeque::new(),
            },
        );
        id
    }

    fn create_channel(&mut self, owner: u64, refed: bool) -> Option<(u64, u64)> {
        if self.ports.len().saturating_add(2) > MAX_TREE_PORTS {
            return None;
        }
        let first = self.create_endpoint(owner, refed, false);
        let second = self.create_endpoint(owner, refed, false);
        if let Some(port) = self.ports.get_mut(&first) {
            port.peer = Some(second);
        }
        if let Some(port) = self.ports.get_mut(&second) {
            port.peer = Some(first);
        }
        Some((first, second))
    }

    fn create_worker_channel(
        &mut self,
        worker_owner: u64,
        parent_owner: u64,
    ) -> Option<(u64, u64)> {
        if self.ports.len().saturating_add(2) > MAX_TREE_PORTS {
            return None;
        }
        let worker_port = self.create_endpoint(worker_owner, true, true);
        let parent_port = self.create_endpoint(parent_owner, false, true);
        if let Some(port) = self.ports.get_mut(&worker_port) {
            port.peer = Some(parent_port);
        }
        if let Some(port) = self.ports.get_mut(&parent_port) {
            port.peer = Some(worker_port);
        }
        Some((worker_port, parent_port))
    }

    fn mint_grant_token(&mut self) -> Result<String, PostFailure> {
        if self.grants.len() >= MAX_TOTAL_PORT_GRANTS {
            return Err(PostFailure::QueueFull);
        }
        let bytes = vaeljs_node_core::crypto::envelope::random_bytes(16)
            .map_err(|_| PostFailure::QueueFull)?;
        let mut token = String::with_capacity(32);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(token, "{byte:02x}");
        }
        Ok(token)
    }
}

#[derive(Debug)]
enum PostFailure {
    Closed,
    /// The caller does not own the source endpoint or one of the transferred
    /// endpoints, or supplied a duplicate/non-transferable endpoint.
    Forbidden,
    QueueFull,
}

struct PostOutcome {
    direct: Option<(
        crate::reactor::CompletionReservation,
        u64,
        u64,
        HostDelivery,
    )>,
    revoked_waiters: Vec<HostWaiter>,
    #[cfg_attr(not(test), allow(dead_code))]
    issued_grants: Vec<String>,
}

fn pop_wire(port: &mut HostPort, total_queued_bytes: &mut usize) -> Option<HostDelivery> {
    let delivery = port.queue.pop_front()?;
    let bytes = delivery.entry_bytes();
    port.bytes = port.bytes.saturating_sub(bytes);
    *total_queued_bytes = total_queued_bytes.saturating_sub(bytes);
    Some(delivery)
}

fn drain_port_queue(
    port: &mut HostPort,
    total_queued_bytes: &mut usize,
    pending_grants: &mut Vec<(String, Option<u64>)>,
) {
    *total_queued_bytes = total_queued_bytes.saturating_sub(port.bytes);
    port.bytes = 0;
    for delivery in port.queue.drain(..) {
        pending_grants.extend(delivery.grants.into_iter().map(|t| (t, None)));
    }
}

fn post_wire(
    table: &mut PortTable,
    caller: u64,
    port_id: u64,
    wire: String,
    transfer_ports: &[u64],
    deferred_waiters: &mut Vec<HostWaiter>,
) -> Result<PostOutcome, PostFailure> {
    if wire.len() > MAX_WIRE_JSON_BYTES || transfer_ports.len() > MAX_TRANSFER_PORTS {
        return Err(PostFailure::QueueFull);
    }
    let (peer, receiver_owner) = {
        let source = table.ports.get(&port_id).ok_or(PostFailure::Closed)?;
        if source.owner != caller {
            return Err(PostFailure::Forbidden);
        }
        if source.closed {
            return Err(PostFailure::Closed);
        }
        let peer = source.peer.ok_or(PostFailure::Closed)?;
        let target = table.ports.get(&peer).ok_or(PostFailure::Closed)?;
        if target.closed {
            return Err(PostFailure::Closed);
        }
        (peer, target.owner)
    };
    let mut seen_transfers = HashSet::with_capacity(transfer_ports.len());
    for id in transfer_ports {
        if !seen_transfers.insert(*id) {
            return Err(PostFailure::Forbidden);
        }
        if *id == port_id || *id == peer {
            return Err(PostFailure::Forbidden);
        }
        let port = table.ports.get(id).ok_or(PostFailure::Closed)?;
        if port.owner != caller || port.non_transferable {
            return Err(PostFailure::Forbidden);
        }
        if port.closed {
            return Err(PostFailure::Closed);
        }
    }
    if table.grants.len().saturating_add(transfer_ports.len()) > MAX_TOTAL_PORT_GRANTS {
        return Err(PostFailure::QueueFull);
    }
    let grant_bytes = transfer_ports.len().saturating_mul(32);
    let delivery_bytes = wire.len().saturating_add(grant_bytes);
    if delivery_bytes > MAX_QUEUED_WIRE_BYTES {
        return Err(PostFailure::QueueFull);
    }

    // Verify that either a live waiter exists or both the per-port and
    // tree-wide queued-byte pools have headroom before minting grant tokens.
    {
        let target = table.ports.get(&peer).ok_or(PostFailure::Closed)?;
        if target.waiters.is_empty()
            && (target.queue.len() >= MAX_QUEUED_WIRE_MESSAGES
                || target.bytes.saturating_add(delivery_bytes) > MAX_QUEUED_WIRE_BYTES
                || table.total_queued_bytes.saturating_add(delivery_bytes) > MAX_TREE_QUEUED_BYTES)
        {
            return Err(PostFailure::QueueFull);
        }
    }

    let mut tokens = Vec::with_capacity(transfer_ports.len());
    for _ in transfer_ports {
        tokens.push(table.mint_grant_token()?);
    }

    let direct_reservation = {
        let total_queued_bytes = table.total_queued_bytes;
        let target = table.ports.get_mut(&peer).ok_or(PostFailure::Closed)?;
        let mut chosen = None;
        while let Some(waiter) = target.waiters.pop_front() {
            match waiter.completions.try_reserve(delivery_bytes) {
                Ok(reservation) => {
                    chosen = Some((reservation, waiter.op_id));
                    break;
                }
                Err(crate::reactor::ReserveFailure::Closed) => {
                    // Defer dropping `waiter` until `table` lock is released.
                    deferred_waiters.push(waiter);
                }
                Err(crate::reactor::ReserveFailure::QueueFull) => {
                    // Push back cleanly without altering state.
                    target.waiters.push_front(waiter);
                    return Err(PostFailure::QueueFull);
                }
            }
        }
        if chosen.is_none()
            && (target.queue.len() >= MAX_QUEUED_WIRE_MESSAGES
                || target.bytes.saturating_add(delivery_bytes) > MAX_QUEUED_WIRE_BYTES
                || total_queued_bytes.saturating_add(delivery_bytes) > MAX_TREE_QUEUED_BYTES)
        {
            return Err(PostFailure::QueueFull);
        }
        chosen
    };

    let mut revoked_waiters = Vec::new();
    let transfer_set: HashSet<u64> = transfer_ports.iter().copied().collect();
    if !transfer_set.is_empty() {
        table
            .grants
            .retain(|_, grant| !transfer_set.contains(&grant.port_id));
    }
    for (id, token) in transfer_ports.iter().zip(tokens.iter()) {
        if let Some(port) = table.ports.get_mut(id) {
            while let Some(waiter) = port.waiters.pop_front() {
                revoked_waiters.push(waiter);
            }
            port.generation = port.generation.wrapping_add(1).max(1);
            port.owner = receiver_owner;
            port.pumped = false;
            port.refed = false;
            let generation = port.generation;
            table.grants.insert(
                token.clone(),
                PortTransferGrant {
                    port_id: *id,
                    generation,
                    target_isolate: receiver_owner,
                },
            );
        }
    }

    let delivery = HostDelivery {
        wire,
        grants: tokens.clone(),
    };
    let direct = if let Some((reservation, op_id)) = direct_reservation {
        Some((reservation, op_id, receiver_owner, delivery))
    } else {
        let entry_bytes = delivery.entry_bytes();
        let target = table.ports.get_mut(&peer).ok_or(PostFailure::Closed)?;
        target.bytes = target.bytes.saturating_add(entry_bytes);
        target.queue.push_back(delivery);
        table.total_queued_bytes = table.total_queued_bytes.saturating_add(entry_bytes);
        None
    };

    Ok(PostOutcome {
        direct,
        revoked_waiters,
        issued_grants: tokens,
    })
}

fn close_endpoint(
    port: &mut HostPort,
    total_queued_bytes: &mut usize,
    out: &mut Vec<(HostWaiter, Option<HostDelivery>)>,
) {
    port.closed = true;
    while let Some(waiter) = port.waiters.pop_front() {
        out.push((waiter, pop_wire(port, total_queued_bytes)));
    }
}

/// Bounded per-isolate `worker_threads.getEnvironmentData` store with O(1)
/// aggregate byte tracking. NWT-04: capped at the dedicated
/// 1024-entry / 1 MiB bounds, with copy-on-write `Arc` snapshots so a
/// spawn does not deep-copy the parent's map.
#[derive(Clone, Default)]
struct WorkerEnvironmentData {
    entries: Arc<HashMap<String, String>>,
    total_bytes: usize,
}

impl WorkerEnvironmentData {
    #[cfg(test)]
    fn from_map(entries: HashMap<String, String>) -> Self {
        let total_bytes = entries.iter().fold(0usize, |acc, (k, v)| {
            acc.saturating_add(k.len()).saturating_add(v.len())
        });
        Self {
            entries: Arc::new(entries),
            total_bytes,
        }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    fn insert(&mut self, key: String, value: String) -> Result<(), ()> {
        let entry_bytes = key.len().checked_add(value.len()).ok_or(())?;
        let next_total = if let Some(existing) = self.entries.get(&key) {
            let old_bytes = key.len().saturating_add(existing.len());
            self.total_bytes
                .saturating_sub(old_bytes)
                .checked_add(entry_bytes)
                .ok_or(())?
        } else {
            if self.entries.len() >= vaeljs_node_core::worker_threads::MAX_ENV_DATA_ENTRIES {
                return Err(());
            }
            self.total_bytes.checked_add(entry_bytes).ok_or(())?
        };
        if next_total > vaeljs_node_core::worker_threads::MAX_ENV_DATA_BYTES {
            return Err(());
        }
        Arc::make_mut(&mut self.entries).insert(key, value);
        self.total_bytes = next_total;
        Ok(())
    }

    fn remove(&mut self, key: &str) {
        if let Some(old) = Arc::make_mut(&mut self.entries).remove(key) {
            let old_bytes = key.len().saturating_add(old.len());
            self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
        }
    }
}

/// One cross-isolate `BroadcastChannel` subscription (NWT-14).
struct BroadcastSub {
    name: String,
    owner: u64,
    queue: VecDeque<HostDelivery>,
    bytes: usize,
    waiters: VecDeque<HostWaiter>,
}

/// Subscription table for cross-isolate broadcasts in one worker tree.
#[derive(Default)]
struct BroadcastTable {
    subs: HashMap<u64, BroadcastSub>,
    by_name: HashMap<String, Vec<u64>>,
    next_id: u64,
    /// Aggregate bytes of distinct channel names in the tree.
    name_bytes: usize,
}

const MAX_BROADCAST_SUBS_PER_NAME: usize = 256;
const MAX_BROADCAST_SUBS_TOTAL: usize = 4096;
const MAX_BROADCAST_NAME_BYTES_LITE: usize = 16 * 1024 * 1024;
const MAX_BROADCAST_NAMES_LITE: usize = 1024;
const MAX_BROADCAST_QUEUED_BYTES_LITE: usize = 64 * 1024 * 1024;

/// A worker's lifecycle queue and the parent-side handles that wait on it.
#[derive(Default)]
struct WorkerMailbox {
    events: VecDeque<WorkerEvent>,
    waiters: VecDeque<HostWaiter>,
    exit_waiters: Vec<HostWaiter>,
    exit_code: i32,
    exited: bool,
}

/// State shared by one worker tree: ports, per-isolate environment data, and
/// the live worker table.
pub(crate) struct WorkerHost {
    budget: WorkerBudget,
    fetch_tree_budget: Arc<crate::reactor::CompletionTreeBudget>,
    ports: Arc<Mutex<PortTable>>,
    workers: Mutex<HashMap<u64, Arc<WorkerRecord>>>,
    slots: Mutex<HashMap<u64, WorkerSlot>>,
    /// Application environment data, one bounded map per isolate.
    environments: Mutex<HashMap<u64, WorkerEnvironmentData>>,
    /// Cross-isolate BroadcastChannel subscriptions (NWT-14).
    broadcasts: Mutex<BroadcastTable>,
    /// The root isolate's identity.
    isolate_id: u64,
    next_worker_id: AtomicU64,
    next_isolate_id: AtomicU64,
    /// Effective root policy. Nested spawns use the immediate parent role's
    /// policy instead, so an intermediate cap survives into grandchildren.
    policy: WorkerPolicy,
}

impl std::fmt::Debug for WorkerHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("WorkerHost")
    }
}

impl WorkerHost {
    pub(crate) fn new(policy: WorkerPolicy) -> Self {
        let isolate_id = 1;
        let mut environments = HashMap::new();
        environments.insert(isolate_id, WorkerEnvironmentData::default());
        Self {
            budget: WorkerBudget::new(),
            fetch_tree_budget: crate::reactor::CompletionTreeBudget::new(
                crate::reactor::MAX_COMPLETION_QUEUE_BYTES,
            ),
            ports: Arc::new(Mutex::new(PortTable::default())),
            workers: Mutex::new(HashMap::new()),
            slots: Mutex::new(HashMap::new()),
            environments: Mutex::new(environments),
            broadcasts: Mutex::new(BroadcastTable::default()),
            isolate_id,
            next_worker_id: AtomicU64::new(1),
            next_isolate_id: AtomicU64::new(isolate_id + 1),
            policy,
        }
    }

    pub(crate) fn fetch_tree_budget(&self) -> Arc<crate::reactor::CompletionTreeBudget> {
        Arc::clone(&self.fetch_tree_budget)
    }

    /// The root isolate's identity.
    fn isolate_id(&self) -> u64 {
        self.isolate_id
    }

    /// Allocates a fresh isolate identity for a spawned worker.
    fn allocate_isolate(&self) -> u64 {
        self.next_isolate_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Clones the given isolate's environment map for a new child.
    fn snapshot_environment(&self, isolate: u64) -> WorkerEnvironmentData {
        self.lock_environments()
            .get(&isolate)
            .cloned()
            .unwrap_or_default()
    }

    /// Installs a bounded snapshot as a child isolate's environment map.
    fn install_environment(&self, isolate: u64, environment: WorkerEnvironmentData) {
        self.lock_environments().insert(isolate, environment);
    }

    /// Reclaims one isolate's environment map after its worker exits.
    fn drop_environment(&self, isolate: u64) {
        self.lock_environments().remove(&isolate);
        self.drop_broadcasts_for_isolate(isolate);
    }

    fn lock_broadcasts(&self) -> std::sync::MutexGuard<'_, BroadcastTable> {
        self.broadcasts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Removes every broadcast subscription owned by a dead isolate
    /// (NWT-14). Parked waiters belong to the dead isolate's reactor and
    /// are simply discarded with the subscription.
    fn drop_broadcasts_for_isolate(&self, isolate: u64) {
        let mut table = self.lock_broadcasts();
        let stale: Vec<u64> = table
            .subs
            .iter()
            .filter(|(_, sub)| sub.owner == isolate)
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            if let Some(sub) = table.subs.remove(&id)
                && let Some(ids) = table.by_name.get_mut(&sub.name)
            {
                ids.retain(|item| *item != id);
                if ids.is_empty() {
                    table.by_name.remove(&sub.name);
                    table.name_bytes = table.name_bytes.saturating_sub(sub.name.len());
                }
            }
        }
    }

    fn lock_ports(&self) -> std::sync::MutexGuard<'_, PortTable> {
        self.ports.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn lock_workers(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Arc<WorkerRecord>>> {
        self.workers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn lock_environments(&self) -> std::sync::MutexGuard<'_, HashMap<u64, WorkerEnvironmentData>> {
        self.environments
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn worker(&self, id: u64) -> Option<Arc<WorkerRecord>> {
        self.lock_workers().get(&id).cloned()
    }

    /// Terminates every worker in the tree and joins their OS threads.
    ///
    /// Called when the runtime that owns the tree is dropped so a ref'd worker
    /// cannot outlive its parent.
    pub(crate) fn shutdown(&self) {
        let workers: Vec<Arc<WorkerRecord>> = self.lock_workers().values().cloned().collect();
        for record in &workers {
            record.terminate.terminate();
        }
        let mut slots = self.slots.lock().unwrap_or_else(|error| error.into_inner());
        for slot in slots.values() {
            slot.terminate();
        }
        let drained: Vec<WorkerSlot> = slots.drain().map(|(_, slot)| slot).collect();
        drop(slots);
        drop(drained);
        for record in &workers {
            self.sweep_isolate_ports(record.isolate);
            self.drop_environment(record.isolate);
        }
        self.lock_workers().clear();
        self.lock_environments()
            .retain(|id, _| *id == self.isolate_id);
        let mut table = self.lock_ports();
        table.ports.clear();
        table.grants.clear();
        table.total_queued_bytes = 0;
    }

    /// Terminates and joins every worker spawned below `root`.
    ///
    /// A worker exits only after its descendants are stopped, so terminating a
    /// parent cannot leave orphaned children holding budget permits. The call
    /// runs on the exiting worker thread and never joins that thread itself.
    fn terminate_subtree(&self, root: u64) {
        let mut descendants = Vec::new();
        let mut frontier = vec![root];
        while let Some(id) = frontier.pop() {
            let children: Vec<u64> = {
                let workers = self.lock_workers();
                workers
                    .iter()
                    .filter_map(|(child_id, record)| {
                        (record.parent == Some(id)).then_some(*child_id)
                    })
                    .collect()
            };
            for child in children {
                if !descendants.contains(&child) {
                    descendants.push(child);
                    frontier.push(child);
                }
            }
        }
        if descendants.is_empty() {
            return;
        }
        for id in &descendants {
            if let Some(record) = self.worker(*id) {
                record.terminate.terminate();
                resolve_port_waiters(&self.ports, self.close_port_pair(record.port));
            }
        }
        let mut drained = Vec::new();
        {
            let mut slots = self.slots.lock().unwrap_or_else(|error| error.into_inner());
            for id in &descendants {
                if let Some(slot) = slots.remove(id) {
                    slot.terminate();
                    drained.push(slot);
                }
            }
        }
        // Dropping the slots joins the descendant threads before removing
        // their state.
        drop(drained);
        let records: Vec<Arc<WorkerRecord>> = {
            let mut workers = self.lock_workers();
            descendants
                .iter()
                .filter_map(|id| workers.remove(id))
                .collect()
        };
        for record in records {
            self.sweep_isolate_ports(record.isolate);
            self.drop_environment(record.isolate);
        }
    }

    /// Reclaims unreachable transferred ports (and their peers / nested unread
    /// grants) when transfer grant tokens are discarded without claiming.
    fn retire_grants_locked(
        table: &mut PortTable,
        mut pending_grants: Vec<(String, Option<u64>)>,
        waiters_out: &mut Vec<(HostWaiter, Option<HostDelivery>)>,
    ) {
        let mut reclaimed_ports: Vec<u64> = Vec::new();
        while !pending_grants.is_empty() || !reclaimed_ports.is_empty() {
            while let Some((token, caller_filter)) = pending_grants.pop() {
                let matches = table.grants.get(&token).is_some_and(|grant| {
                    caller_filter.is_none_or(|iso| grant.target_isolate == iso)
                });
                if !matches {
                    continue;
                }
                if let Some(grant) = table.grants.remove(&token)
                    && let Some(port) = table.ports.get(&grant.port_id)
                    && port.generation == grant.generation
                    && grant.target_isolate == port.owner
                {
                    reclaimed_ports.push(grant.port_id);
                }
            }
            while let Some(pid) = reclaimed_ports.pop() {
                table.grants.retain(|_, grant| grant.port_id != pid);
                let Some(mut port) = table.ports.remove(&pid) else {
                    continue;
                };
                while let Some(waiter) = port.waiters.pop_front() {
                    waiters_out.push((waiter, None));
                }
                drain_port_queue(
                    &mut port,
                    &mut table.total_queued_bytes,
                    &mut pending_grants,
                );
                let peer_id = port.peer;
                drop(port);
                if let Some(peer_id) = peer_id
                    && let Some(mut peer) = table.ports.remove(&peer_id)
                {
                    let peer_has_unclaimed_grant = table.grants.values().any(|grant| {
                        grant.port_id == peer_id && grant.generation == peer.generation
                    });
                    table.grants.retain(|_, grant| grant.port_id != peer_id);
                    if peer_has_unclaimed_grant {
                        while let Some(waiter) = peer.waiters.pop_front() {
                            waiters_out.push((waiter, None));
                        }
                        drain_port_queue(
                            &mut peer,
                            &mut table.total_queued_bytes,
                            &mut pending_grants,
                        );
                        drop(peer);
                    } else {
                        close_endpoint(&mut peer, &mut table.total_queued_bytes, waiters_out);
                        if peer.pumped && !peer.queue.is_empty() {
                            let _ = table.ports.insert(peer_id, peer);
                        } else {
                            drain_port_queue(
                                &mut peer,
                                &mut table.total_queued_bytes,
                                &mut pending_grants,
                            );
                            drop(peer);
                        }
                    }
                }
            }
        }
    }

    fn retire_discarded_grants_in_ports(
        ports: &Arc<Mutex<PortTable>>,
        caller_isolate: Option<u64>,
        tokens: Vec<String>,
    ) {
        if tokens.is_empty() {
            return;
        }
        let mut waiters = Vec::new();
        {
            let mut table = ports.lock().unwrap_or_else(|error| error.into_inner());
            let pending = tokens.into_iter().map(|t| (t, caller_isolate)).collect();
            Self::retire_grants_locked(&mut table, pending, &mut waiters);
        }
        resolve_port_waiters(ports, waiters);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn retire_discarded_grants(&self, caller_isolate: Option<u64>, tokens: Vec<String>) {
        Self::retire_discarded_grants_in_ports(&self.ports, caller_isolate, tokens);
    }

    /// Closes both endpoints of the `port_id` channel, releasing their pending
    /// waiters and reclaiming the table entries once nothing can still be read.
    fn close_port_pair(&self, port_id: u64) -> Vec<(HostWaiter, Option<HostDelivery>)> {
        let mut out = Vec::new();
        {
            let mut table = self.lock_ports();
            let peer = table.ports.get(&port_id).and_then(|port| port.peer);
            let mut endpoints = Vec::with_capacity(2);
            endpoints.push(port_id);
            if let Some(peer) = peer {
                endpoints.push(peer);
            }
            let closed_set: HashSet<u64> = endpoints.iter().copied().collect();
            table
                .grants
                .retain(|_, grant| !closed_set.contains(&grant.port_id));
            let mut pending_grants = Vec::new();
            for id in endpoints {
                let Some(mut port) = table.ports.remove(&id) else {
                    continue;
                };
                close_endpoint(&mut port, &mut table.total_queued_bytes, &mut out);
                if port.pumped && !port.queue.is_empty() {
                    let _ = table.ports.insert(id, port);
                } else {
                    drain_port_queue(
                        &mut port,
                        &mut table.total_queued_bytes,
                        &mut pending_grants,
                    );
                }
            }
            if !pending_grants.is_empty() {
                Self::retire_grants_locked(&mut table, pending_grants, &mut out);
            }
        }
        out
    }

    /// Closes and removes every port and grant owned by `isolate` (discarding
    /// unread bytes queued for the dead isolate), closes live peer endpoints,
    /// and resolves any live peer waiters cleanly.
    fn sweep_isolate_ports(&self, isolate: u64) {
        let mut peer_waiters = Vec::new();
        let mut dropped_waiters = Vec::new();
        {
            let mut table = self.lock_ports();
            let owned_ids: HashSet<u64> = table
                .ports
                .iter()
                .filter_map(|(id, port)| (port.owner == isolate).then_some(*id))
                .collect();
            let mut peers = Vec::new();
            let mut pending_grants = Vec::new();
            for &id in &owned_ids {
                if let Some(mut port) = table.ports.remove(&id) {
                    if let Some(peer) = port.peer
                        && !owned_ids.contains(&peer)
                    {
                        peers.push(peer);
                    }
                    while let Some(waiter) = port.waiters.pop_front() {
                        dropped_waiters.push(waiter);
                    }
                    drain_port_queue(
                        &mut port,
                        &mut table.total_queued_bytes,
                        &mut pending_grants,
                    );
                    drop(port);
                }
            }
            for peer_id in peers {
                if let Some(mut peer) = table.ports.remove(&peer_id) {
                    close_endpoint(&mut peer, &mut table.total_queued_bytes, &mut peer_waiters);
                    if peer.pumped && !peer.queue.is_empty() {
                        let _ = table.ports.insert(peer_id, peer);
                    } else {
                        drain_port_queue(
                            &mut peer,
                            &mut table.total_queued_bytes,
                            &mut pending_grants,
                        );
                    }
                }
            }
            for port in table.ports.values_mut() {
                let mut kept = VecDeque::with_capacity(port.waiters.len());
                while let Some(waiter) = port.waiters.pop_front() {
                    if waiter.isolate_id == isolate {
                        dropped_waiters.push(waiter);
                    } else {
                        kept.push_back(waiter);
                    }
                }
                port.waiters = kept;
            }
            let orphaned_target_grants: Vec<String> = table
                .grants
                .iter()
                .filter(|(_, grant)| grant.target_isolate == isolate)
                .map(|(tok, _)| tok.clone())
                .collect();
            for tok in orphaned_target_grants {
                pending_grants.push((tok, None));
            }
            if !pending_grants.is_empty() {
                Self::retire_grants_locked(&mut table, pending_grants, &mut peer_waiters);
            }
            let PortTable { ports, grants, .. } = &mut *table;
            grants.retain(|_, grant| {
                grant.target_isolate != isolate
                    && ports
                        .get(&grant.port_id)
                        .is_some_and(|p| p.generation == grant.generation && !p.closed)
            });
        }
        drop(dropped_waiters);
        resolve_port_waiters(&self.ports, peer_waiters);
        // R2 H3: broadcast subscriptions owned by a dead isolate are
        // reclaimed on every sweep path, not only via drop_environment.
        self.drop_broadcasts_for_isolate(isolate);
    }

    /// Closes one endpoint from JavaScript, which closes its peer as well.
    fn close_single_port(&self, port_id: u64) -> Vec<(HostWaiter, Option<HostDelivery>)> {
        self.close_port_pair(port_id)
    }
}

/// Effective capability and resource policy inherited by one worker isolate.
#[derive(Clone, Debug)]
pub(crate) struct WorkerPolicy {
    /// Effective QuickJS heap cap, enforced to at least
    /// [`crate::runtime::MIN_LITE_HEAP_LIMIT_BYTES`] (64 KiB).
    memory_limit: Option<usize>,
    /// Effective native/VM stack cap.
    max_stack_size: Option<usize>,
    /// Effective interrupt poll budget.
    interrupt_budget: Option<u64>,
    /// Effective TypeScript source cap.
    max_ts_file_bytes: Option<usize>,
    /// Whether `node:*` compatibility is installed in this isolate.
    node_compat: bool,
    /// Whether opt-in Node globals are installed in this isolate.
    node_globals: bool,
    /// Entrypoint transport policy inherited down nested worker spawns.
    entry_policy: WorkerEntryPolicy,
    /// Shipped built-in specifiers overridden in an ancestor runtime.
    blocked_builtins: Vec<String>,
    /// Native FFI capability inherited by this worker's runtime.
    ffi_allowed: bool,
    /// Parent runtime stdout/stderr sinks so worker output stays captured.
    stdout: Option<crate::runtime::StdoutSink>,
    stderr: Option<crate::runtime::StdoutSink>,
    /// Parent runtime forced-TTY policy (NWT-01), inherited verbatim.
    force_tty: Option<bool>,
    /// Parent runtime exec argv (NWT-02); a worker's exec argv is this
    /// followed by its own `options.execArgv`.
    exec_argv: Vec<String>,
    /// SEA bundle inherited from the parent runtime (NSEA-04), shared by
    /// refcount across the whole worker tree.
    sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
    /// Parent runtime permission engine (the identical `Arc`): a child can
    /// never widen rights beyond its parent, and a parent `revokeSync`
    /// narrows this worker immediately.
    permissions: Arc<vaeljs_module_policy::permissions::PermissionEngine>,
}

impl WorkerPolicy {
    /// Builds the root policy from the effective runtime options.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn root(
        memory_limit: Option<usize>,
        max_stack_size: Option<usize>,
        interrupt_budget: Option<u64>,
        max_ts_file_bytes: Option<usize>,
        node_compat: bool,
        node_globals: bool,
        entry_policy: WorkerEntryPolicy,
        blocked_builtins: Vec<String>,
    ) -> Self {
        Self {
            memory_limit: memory_limit.map(crate::runtime::effective_lite_memory_limit),
            max_stack_size,
            interrupt_budget,
            max_ts_file_bytes,
            node_compat,
            node_globals,
            entry_policy,
            blocked_builtins,
            ffi_allowed: true,
            stdout: None,
            stderr: None,
            force_tty: None,
            exec_argv: Vec::new(),
            sea_assets: None,
            permissions: Arc::new(vaeljs_module_policy::permissions::PermissionEngine::allow_all()),
        }
    }

    /// Sets the inherited parent permission engine (shared by refcount).
    #[must_use]
    pub(crate) fn with_permissions_arc(
        mut self,
        permissions: Arc<vaeljs_module_policy::permissions::PermissionEngine>,
    ) -> Self {
        self.permissions = permissions;
        self
    }

    /// Sets the SEA bundle workers inherit from this runtime (NSEA-04).
    #[must_use]
    pub(crate) fn with_sea_assets(
        mut self,
        assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
    ) -> Self {
        if assets.is_some() {
            self.sea_assets = assets;
        }
        self
    }

    /// Sets the inherited native FFI capability.
    #[must_use]
    pub(crate) fn with_ffi_allowed(mut self, allowed: bool) -> Self {
        self.ffi_allowed = allowed;
        self
    }

    /// Sets the inherited parent output sinks.
    #[must_use]
    pub(crate) fn with_output_sinks(
        mut self,
        stdout: Option<crate::runtime::StdoutSink>,
        stderr: Option<crate::runtime::StdoutSink>,
    ) -> Self {
        self.stdout = stdout;
        self.stderr = stderr;
        self
    }

    /// Sets the inherited forced-TTY policy (NWT-01).
    #[must_use]
    pub(crate) fn with_force_tty(mut self, force_tty: Option<bool>) -> Self {
        self.force_tty = force_tty;
        self
    }

    /// Sets the parent runtime exec argv (NWT-02).
    #[must_use]
    pub(crate) fn with_parent_exec_argv(mut self, exec_argv: Vec<String>) -> Self {
        self.exec_argv = exec_argv;
        self
    }

    /// Derives this spawn's policy from the immediate parent.
    ///
    /// An omitted `resourceLimits.maxOldGenerationSizeMb` inherits the parent
    /// heap cap. An explicit value is clamped to QuickJS's 64 KiB floor and
    /// never widens the parent cap.
    fn inherit(&self, requested_megabytes: Option<f64>) -> Self {
        let memory_limit = match requested_megabytes {
            Some(megabytes) => memory_limit_bytes(megabytes, self.memory_limit),
            None => self.memory_limit,
        };
        Self {
            memory_limit,
            max_stack_size: self.max_stack_size,
            interrupt_budget: self.interrupt_budget,
            max_ts_file_bytes: self.max_ts_file_bytes,
            node_compat: self.node_compat,
            node_globals: self.node_globals,
            entry_policy: self.entry_policy,
            blocked_builtins: self.blocked_builtins.clone(),
            ffi_allowed: self.ffi_allowed,
            stdout: self.stdout.clone(),
            stderr: self.stderr.clone(),
            force_tty: self.force_tty,
            exec_argv: self.exec_argv.clone(),
            sea_assets: self.sea_assets.clone(),
            permissions: self.permissions.child_overlay(),
        }
    }
}

/// Converts a requested `resourceLimits.maxOldGenerationSizeMb` to bytes,
/// enforcing QuickJS's 64 KiB heap floor and parent cap.
fn memory_limit_bytes(megabytes: f64, parent: Option<usize>) -> Option<usize> {
    let parent_effective = parent.map(crate::runtime::effective_lite_memory_limit);
    if !megabytes.is_finite() || megabytes <= 0.0 {
        return parent_effective;
    }
    let bytes = (megabytes * 1024.0 * 1024.0).floor();
    if bytes >= usize::MAX as f64 {
        return parent_effective;
    }
    let clamped = crate::runtime::effective_lite_memory_limit(bytes as usize);
    Some(parent_effective.map_or(clamped, |limit| limit.min(clamped)))
}

/// The QuickJS-side role of a runtime that runs inside a worker.
#[derive(Clone, Debug)]
pub(crate) struct WorkerRuntimeRole {
    pub(crate) host: Arc<WorkerHost>,
    /// This isolate's identity, used to authorize every native worker/port op.
    pub(crate) isolate_id: u64,
    pub(crate) worker_id: u64,
    pub(crate) thread_id: u64,
    pub(crate) thread_name: String,
    pub(crate) depth: u32,
    /// NWT-03: taken by `install_host` once the worker context is built.
    pub(crate) worker_data_json: Arc<Mutex<Option<String>>>,
    /// NWT-03: taken by `install_host` alongside `worker_data_json`.
    pub(crate) worker_data_grants: Arc<Mutex<Option<Vec<String>>>>,
    /// Worker `process.argv` decided at spawn time (NWT-02).
    pub(crate) script_argv: Vec<String>,
    /// Worker `process.execArgv` decided at spawn time (NWT-02).
    pub(crate) exec_argv: Vec<String>,
    pub(crate) parent_port: u64,
    pub(crate) resource_limits: Vec<(String, f64)>,
    pub(crate) process_env: HashMap<String, String>,
    /// Effective policy this isolate runs with, inherited by its children.
    policy: WorkerPolicy,
}

/// Worker-host installation selected when a runtime is built.
pub(crate) enum WorkerInstall {
    /// Main thread: real `Worker` spawning plus the port/environment bridge.
    Main(Arc<WorkerHost>),
    /// Worker thread: `workerContext`, parent port, and the port/environment
    /// bridge, without `workerSpawn`.
    Worker(Arc<WorkerRuntimeRole>),
}

/// One live worker in the parent runtime.
pub(crate) struct WorkerRecord {
    parent: Option<u64>,
    /// Isolate that owns this record and may drive its lifecycle.
    owner_isolate_id: u64,
    /// The worker isolate's own identity.
    isolate: u64,
    port: u64,
    terminate: Arc<WorkerWakeSignal>,
    mailbox: Mutex<WorkerMailbox>,
    refed: AtomicBool,
    exited: AtomicBool,
    exit_code: AtomicI32,
}

impl WorkerRecord {
    fn new(
        parent: Option<u64>,
        owner_isolate_id: u64,
        isolate: u64,
        port: u64,
        terminate: Arc<WorkerWakeSignal>,
    ) -> Self {
        Self {
            parent,
            owner_isolate_id,
            isolate,
            port,
            terminate,
            mailbox: Mutex::new(WorkerMailbox::default()),
            refed: AtomicBool::new(true),
            exited: AtomicBool::new(false),
            exit_code: AtomicI32::new(0),
        }
    }

    fn lock_mailbox(&self) -> std::sync::MutexGuard<'_, WorkerMailbox> {
        self.mailbox
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Publishes one lifecycle event, resolving a parked `workerNextEvent`.
    /// Terminal `Exit` is published at most once.
    fn push_event(&self, host: &WorkerHost, event: WorkerEvent) {
        let mut direct = None;
        let mut exit_waiters = Vec::new();
        let mut closed = false;
        {
            let mut mailbox = self.lock_mailbox();
            if let WorkerEvent::Exit { code, .. } = event {
                if mailbox.exited {
                    return;
                }
                mailbox.exited = true;
                mailbox.exit_code = code;
                self.exited.store(true, Ordering::Release);
                self.exit_code.store(code, Ordering::Release);
                exit_waiters.append(&mut mailbox.exit_waiters);
                closed = true;
            }
            if let Some(waiter) = mailbox.waiters.pop_front() {
                direct = Some((waiter, event));
            } else {
                mailbox.events.push_back(event);
            }
        }
        if let Some((waiter, event)) = direct {
            let _ = waiter
                .completions
                .try_push_resolve(waiter.op_id, 0, event_converter(event));
        }
        if closed {
            resolve_port_waiters(&host.ports, host.close_port_pair(self.port));
        }
        let code = self.exit_code.load(Ordering::Acquire);
        for waiter in exit_waiters {
            let _ = waiter
                .completions
                .try_push_resolve(waiter.op_id, 0, exit_code_converter(code));
        }
    }
}

fn event_value<'js>(ctx: &Ctx<'js>, event: &WorkerEvent) -> rquickjs::Result<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    crate::native::set_null_proto(ctx, &object)?;
    match event {
        WorkerEvent::Online { .. } => object.set("type", "online")?,
        WorkerEvent::Message { value, .. } => {
            object.set("type", "message")?;
            object.set("value", format!("{value:?}"))?;
        }
        WorkerEvent::Error {
            name,
            message,
            stack,
            ..
        } => {
            object.set("type", "error")?;
            object.set("name", truncate_diagnostic(name, MAX_ERROR_NAME_BYTES))?;
            object.set(
                "message",
                truncate_diagnostic(message, MAX_ERROR_MESSAGE_BYTES),
            )?;
            match stack {
                Some(stack) => {
                    object.set("stack", truncate_diagnostic(stack, MAX_ERROR_STACK_BYTES))?
                }
                None => object.set("stack", Value::new_null(ctx.clone()))?,
            }
        }
        WorkerEvent::Exit { code, .. } => {
            object.set("type", "exit")?;
            object.set("code", *code)?;
        }
    }
    Ok(object.into_value())
}

fn delivery_value<'js>(ctx: &Ctx<'js>, delivery: HostDelivery) -> rquickjs::Result<Value<'js>> {
    let object = Object::new(ctx.clone())?;
    crate::native::set_null_proto(ctx, &object)?;
    object.set("wire", JsString::from_str(ctx.clone(), &delivery.wire)?)?;
    let grants = Array::new(ctx.clone())?;
    for (idx, token) in delivery.grants.iter().enumerate() {
        grants.set(idx, token.as_str())?;
    }
    crate::native::freeze_native(ctx, grants.as_object())?;
    object.set("grants", grants)?;
    Ok(object.into_value())
}

fn event_converter(event: WorkerEvent) -> crate::reactor::CompletionConverter {
    Box::new(move |ctx| {
        Ok(crate::reactor::JsOutcome::Resolve(event_value(
            ctx, &event,
        )?))
    })
}

struct GrantReclaimGuard {
    ports: Arc<Mutex<PortTable>>,
    isolate: u64,
    grants: Vec<String>,
    armed: bool,
}

impl Drop for GrantReclaimGuard {
    fn drop(&mut self) {
        if self.armed && !self.grants.is_empty() {
            WorkerHost::retire_discarded_grants_in_ports(
                &self.ports,
                Some(self.isolate),
                std::mem::take(&mut self.grants),
            );
        }
    }
}

fn delivery_converter(
    ports: &Arc<Mutex<PortTable>>,
    isolate: u64,
    delivery: Option<HostDelivery>,
) -> crate::reactor::CompletionConverter {
    let mut guard = delivery.as_ref().and_then(|item| {
        (!item.grants.is_empty()).then(|| GrantReclaimGuard {
            ports: Arc::clone(ports),
            isolate,
            grants: item.grants.clone(),
            armed: true,
        })
    });
    Box::new(move |ctx| {
        let value = match delivery {
            Some(delivery) => delivery_value(ctx, delivery)?,
            None => Value::new_null(ctx.clone()),
        };
        if let Some(ref mut active) = guard {
            active.armed = false;
        }
        Ok(crate::reactor::JsOutcome::Resolve(value))
    })
}

fn exit_code_converter(code: i32) -> crate::reactor::CompletionConverter {
    Box::new(move |ctx| Ok(crate::reactor::JsOutcome::Resolve(code.into_js(ctx)?)))
}

/// Resolves every parked port waiter with the value left in its queue, or
/// `null` when the channel closed.
fn resolve_port_waiters(
    ports: &Arc<Mutex<PortTable>>,
    waiters: Vec<(HostWaiter, Option<HostDelivery>)>,
) {
    for (waiter, delivery) in waiters {
        let bytes = delivery.as_ref().map_or(0, HostDelivery::entry_bytes);
        let waiter_isolate = waiter.isolate_id;
        let converter = delivery_converter(ports, waiter_isolate, delivery);
        if !waiter
            .completions
            .try_push_resolve(waiter.op_id, bytes, converter)
        {
            // Dropping `converter` already retired any undelivered grants cleanly.
            waiter.completions.push_resolve(
                waiter.op_id,
                delivery_converter(ports, waiter_isolate, None),
            );
        }
    }
}

fn read_bounded_js_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    max_bytes: usize,
    code: Option<&str>,
    what: &str,
) -> rquickjs::Result<String> {
    match crate::native::js_string_to_bounded_utf8(ctx, value, max_bytes) {
        Ok(text) => Ok(text),
        Err(crate::native::BoundedStringError::NotString) => {
            Err(super::node_compat::throw_with_code(
                ctx,
                Some("TypeError"),
                Some("ERR_INVALID_ARG_TYPE"),
                &format!("{what} must be a string"),
            ))
        }
        Err(crate::native::BoundedStringError::TooLarge) => {
            Err(super::node_compat::throw_with_code(
                ctx,
                Some("RangeError"),
                code,
                &format!("{what} exceeds maximum length ({max_bytes} bytes)"),
            ))
        }
        Err(crate::native::BoundedStringError::Engine) => {
            if ctx.has_exception() {
                Err(rquickjs::Error::Exception)
            } else {
                Err(super::node_compat::throw_with_code(
                    ctx,
                    Some("TypeError"),
                    Some("ERR_INVALID_ARG_TYPE"),
                    &format!("{what} must be a string"),
                ))
            }
        }
    }
}

fn read_bounded_optional_js_string<'js>(
    ctx: &Ctx<'js>,
    value: Option<Value<'js>>,
    max_bytes: usize,
    code: Option<&str>,
    what: &str,
) -> rquickjs::Result<Option<String>> {
    let Some(val) = value else {
        return Ok(None);
    };
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    read_bounded_js_string(ctx, &val, max_bytes, code, what).map(Some)
}

fn host_port_id(ctx: &Ctx<'_>, id: f64) -> rquickjs::Result<u64> {
    if !id.is_finite() || id <= 0.0 || id.fract() != 0.0 || id > u64::MAX as f64 {
        return Err(super::node_compat::throw_with_code(
            ctx,
            Some("TypeError"),
            Some("ERR_INVALID_ARG_VALUE"),
            "port id must be a positive integer",
        ));
    }
    Ok(id as u64)
}

fn host_worker_id(ctx: &Ctx<'_>, id: f64) -> rquickjs::Result<u64> {
    if !id.is_finite() || id <= 0.0 || id.fract() != 0.0 || id > u64::MAX as f64 {
        return Err(super::node_compat::throw_with_code(
            ctx,
            Some("TypeError"),
            Some("ERR_INVALID_ARG_VALUE"),
            "worker id must be a positive integer",
        ));
    }
    Ok(id as u64)
}

fn unknown_port(ctx: &Ctx<'_>) -> rquickjs::Error {
    super::node_compat::throw_with_code(
        ctx,
        None,
        Some("ERR_CLOSED_MESSAGE_PORT"),
        "MessagePort is closed",
    )
}

fn foreign_port(ctx: &Ctx<'_>) -> rquickjs::Error {
    super::node_compat::throw_with_code(
        ctx,
        None,
        Some("ERR_INVALID_ARG_VALUE"),
        "MessagePort is not owned by this isolate",
    )
}

fn unknown_worker(ctx: &Ctx<'_>) -> rquickjs::Error {
    super::node_compat::throw_with_code(ctx, None, Some("ERR_INVALID_ARG_VALUE"), "unknown worker")
}

fn foreign_worker(ctx: &Ctx<'_>) -> rquickjs::Error {
    super::node_compat::throw_with_code(
        ctx,
        None,
        Some("ERR_INVALID_ARG_VALUE"),
        "worker is not owned by this isolate",
    )
}

fn release_before_exit(ctx: &Ctx<'_>) -> rquickjs::Error {
    super::node_compat::throw_with_code(
        ctx,
        None,
        Some("ERR_WORKER_NOT_RUNNING"),
        "worker cannot be released before it has exited",
    )
}

/// Validates that `isolate` owns the given port id.
fn owned_port<'js>(
    ctx: &Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    id: u64,
) -> rquickjs::Result<()> {
    let table = host.lock_ports();
    match table.ports.get(&id) {
        None => Err(unknown_port(ctx)),
        Some(port) if port.owner != isolate => Err(foreign_port(ctx)),
        Some(_) => Ok(()),
    }
}

/// Validates that `isolate` owns the given worker record.
fn owned_worker<'js>(
    ctx: &Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    id: u64,
) -> rquickjs::Result<Arc<WorkerRecord>> {
    let record = host.worker(id).ok_or_else(|| unknown_worker(ctx))?;
    if record.owner_isolate_id != isolate {
        return Err(foreign_worker(ctx));
    }
    Ok(record)
}

fn host_port_post<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    port_id: f64,
    wire_val: Value<'js>,
    transfer_ports: Vec<f64>,
) -> rquickjs::Result<()> {
    let id = host_port_id(&ctx, port_id)?;
    let wire = read_bounded_js_string(
        &ctx,
        &wire_val,
        MAX_WIRE_JSON_BYTES,
        Some("ERR_OUT_OF_RANGE"),
        "message payload",
    )?;
    if transfer_ports.len() > MAX_TRANSFER_PORTS {
        return Err(super::node_compat::throw_with_code(
            &ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            "transferList exceeds maximum length",
        ));
    }
    owned_port(&ctx, host, isolate, id)?;
    let mut transfers = Vec::with_capacity(transfer_ports.len());
    for transfer in transfer_ports {
        transfers.push(host_port_id(&ctx, transfer)?);
    }
    let mut deferred_waiters = Vec::new();
    let delivery = {
        let mut table = host.lock_ports();
        post_wire(
            &mut table,
            isolate,
            id,
            wire,
            &transfers,
            &mut deferred_waiters,
        )
    };
    drop(deferred_waiters);
    match delivery {
        Ok(outcome) => {
            for waiter in outcome.revoked_waiters {
                let waiter_iso = waiter.isolate_id;
                if !waiter.completions.try_push_resolve(
                    waiter.op_id,
                    0,
                    delivery_converter(&host.ports, waiter_iso, None),
                ) {
                    waiter.completions.push_resolve(
                        waiter.op_id,
                        delivery_converter(&host.ports, waiter_iso, None),
                    );
                }
            }
            if let Some((reservation, op_id, receiver_isolate, delivery)) = outcome.direct {
                reservation.commit(
                    op_id,
                    delivery_converter(&host.ports, receiver_isolate, Some(delivery)),
                );
            }
            Ok(())
        }
        Err(PostFailure::Closed) => Err(unknown_port(&ctx)),
        Err(PostFailure::Forbidden) => Err(foreign_port(&ctx)),
        Err(PostFailure::QueueFull) => Err(super::node_compat::throw_with_code(
            &ctx,
            None,
            Some("ERR_WORKER_MESSAGE_QUEUE_FULL"),
            "MessagePort queue is full",
        )),
    }
}

fn host_port_claim<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    token_val: Value<'js>,
) -> rquickjs::Result<u64> {
    let token = read_bounded_js_string(
        &ctx,
        &token_val,
        MAX_GRANT_TOKEN_BYTES,
        Some("ERR_INVALID_ARG_VALUE"),
        "port transfer grant",
    )?;
    let mut table = host.lock_ports();
    let Some(grant) = table.grants.get(&token).cloned() else {
        return Err(foreign_port(&ctx));
    };
    if grant.target_isolate != isolate {
        return Err(foreign_port(&ctx));
    }
    let _ = table.grants.remove(&token);
    let Some(port) = table.ports.get(&grant.port_id) else {
        return Err(unknown_port(&ctx));
    };
    if port.closed {
        return Err(unknown_port(&ctx));
    }
    if port.owner != isolate || port.generation != grant.generation {
        return Err(foreign_port(&ctx));
    }
    Ok(grant.port_id)
}

fn host_port_discard_grants<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    tokens: rquickjs::Array<'js>,
) -> rquickjs::Result<()> {
    let count = tokens.len().min(MAX_TRANSFER_PORTS);
    let mut parsed = Vec::with_capacity(count);
    for idx in 0..count {
        if let Ok(val) = tokens.get::<Value<'js>>(idx)
            && val.is_string()
            && let Ok(token) = read_bounded_js_string(
                &ctx,
                &val,
                MAX_GRANT_TOKEN_BYTES,
                Some("ERR_INVALID_ARG_VALUE"),
                "port transfer grant",
            )
        {
            parsed.push(token);
        }
    }
    if !parsed.is_empty() {
        host.retire_discarded_grants(Some(isolate), parsed);
    }
    Ok(())
}

/// NWT-14: cross-isolate BroadcastChannel host functions (wire mode).
fn host_broadcast_subscribe<'js>(
    ctx: &Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    name_val: Value<'js>,
) -> rquickjs::Result<f64> {
    // Bounded read before allocating the Rust String (R2 M4).
    let name = read_bounded_js_string(
        ctx,
        &name_val,
        MAX_BROADCAST_NAME_BYTES_LITE,
        Some("ERR_OUT_OF_RANGE"),
        "BroadcastChannel name",
    )?;
    let mut table = host.lock_broadcasts();
    let per_name = table.by_name.get(&name).map_or(0, Vec::len);
    let is_new_name = !table.by_name.contains_key(&name);
    if per_name >= MAX_BROADCAST_SUBS_PER_NAME
        || table.subs.len() >= MAX_BROADCAST_SUBS_TOTAL
        || (is_new_name
            && (table.by_name.len() >= MAX_BROADCAST_NAMES_LITE
                || table.name_bytes.saturating_add(name.len()) > MAX_BROADCAST_NAME_BYTES_LITE))
    {
        return Err(super::node_compat::throw_with_code(
            ctx,
            None,
            Some("ERR_WORKER_MESSAGE_QUEUE_FULL"),
            "BroadcastChannel subscriber limit exceeded",
        ));
    }
    if is_new_name {
        table.name_bytes = table.name_bytes.saturating_add(name.len());
    }
    table.next_id = table.next_id.wrapping_add(1).max(1);
    let id = table.next_id;
    table.subs.insert(
        id,
        BroadcastSub {
            name: name.clone(),
            owner: isolate,
            queue: VecDeque::new(),
            bytes: 0,
            waiters: VecDeque::new(),
        },
    );
    table.by_name.entry(name).or_default().push(id);
    Ok(id as f64)
}

fn host_broadcast_has_remote<'js>(
    ctx: &Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    name_val: Value<'js>,
) -> bool {
    let Ok(name) = read_bounded_js_string(
        ctx,
        &name_val,
        MAX_BROADCAST_NAME_BYTES_LITE,
        Some("ERR_OUT_OF_RANGE"),
        "BroadcastChannel name",
    ) else {
        return false;
    };
    let table = host.lock_broadcasts();
    table.by_name.get(&name).is_some_and(|ids| {
        ids.iter()
            .any(|id| table.subs.get(id).is_some_and(|sub| sub.owner != isolate))
    })
}

fn host_broadcast_post<'js>(
    ctx: &Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    name_val: Value<'js>,
    id: f64,
    wire: Value<'js>,
) -> rquickjs::Result<()> {
    let name = read_bounded_js_string(
        ctx,
        &name_val,
        MAX_BROADCAST_NAME_BYTES_LITE,
        Some("ERR_OUT_OF_RANGE"),
        "BroadcastChannel name",
    )?;
    let wire = read_bounded_js_string(
        ctx,
        &wire,
        MAX_WIRE_JSON_BYTES,
        Some("ERR_OUT_OF_RANGE"),
        "broadcast message",
    )?;
    let sender = host_port_id(ctx, id)?;
    let mut to_resolve: Vec<(HostWaiter, Option<HostDelivery>)> = Vec::new();
    {
        let mut table = host.lock_broadcasts();
        let valid_sender = table
            .subs
            .get(&sender)
            .is_some_and(|sub| sub.owner == isolate && sub.name == name);
        if !valid_sender {
            return Err(foreign_port(ctx));
        }
        // Native owner filtering (R2 M1): same-isolate channels are
        // delivered by the JS local path; the host only fans out to
        // other isolates, eliminating in-band origin envelopes.
        let targets: Vec<u64> = table
            .by_name
            .get(&name)
            .map(|ids| {
                ids.iter()
                    .copied()
                    .filter(|item| *item != sender)
                    .filter(|item| table.subs.get(item).is_some_and(|sub| sub.owner != isolate))
                    .collect()
            })
            .unwrap_or_default();
        let mut tree_queued_bytes: usize = table.subs.values().map(|sub| sub.bytes).sum();
        for target in targets {
            if tree_queued_bytes.saturating_add(wire.len()) > MAX_BROADCAST_QUEUED_BYTES_LITE {
                break;
            }
            let Some(sub) = table.subs.get_mut(&target) else {
                continue;
            };
            if sub.queue.len() >= MAX_QUEUED_WIRE_MESSAGES
                || sub.bytes.saturating_add(wire.len()) > MAX_QUEUED_WIRE_BYTES
            {
                continue;
            }
            tree_queued_bytes = tree_queued_bytes.saturating_add(wire.len());
            sub.bytes = sub.bytes.saturating_add(wire.len());
            sub.queue.push_back(HostDelivery {
                wire: wire.clone(),
                grants: Vec::new(),
            });
            while !sub.waiters.is_empty() && !sub.queue.is_empty() {
                let waiter = sub.waiters.pop_front().expect("waiter checked");
                let delivery = sub.queue.pop_front().expect("delivery checked");
                sub.bytes = sub.bytes.saturating_sub(delivery.entry_bytes());
                to_resolve.push((waiter, Some(delivery)));
            }
        }
    }
    resolve_port_waiters(&host.ports, to_resolve);
    Ok(())
}

fn host_broadcast_next<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    id: f64,
) -> rquickjs::Result<Value<'js>> {
    let id = host_port_id(&ctx, id)?;
    enum NextOutcome<'js> {
        Delivery(HostDelivery),
        Promise(Value<'js>),
    }
    let outcome = {
        let mut table = host.lock_broadcasts();
        let Some(sub) = table.subs.get_mut(&id) else {
            return Ok(Value::new_null(ctx));
        };
        if sub.owner != isolate {
            return Err(foreign_port(&ctx));
        }
        if let Some(delivery) = sub.queue.pop_front() {
            sub.bytes = sub.bytes.saturating_sub(delivery.entry_bytes());
            NextOutcome::Delivery(delivery)
        } else {
            let mut reactor_ref = reactor.borrow_mut();
            // Broadcast pumps are unref'd by default (like the previous
            // isolate-local behavior): a pending next() alone does not
            // keep the process alive.
            let (op_id, promise) = reactor_ref.create_promise(&ctx, true, None)?;
            sub.waiters.push_back(HostWaiter {
                op_id,
                isolate_id: isolate,
                reactor_id: reactor_ref.id(),
                port_generation: 0,
                completions: reactor_ref.completions_handle(),
            });
            NextOutcome::Promise(promise.into_value())
        }
    };
    match outcome {
        NextOutcome::Promise(promise) => Ok(promise),
        NextOutcome::Delivery(delivery) => delivery_value(&ctx, delivery),
    }
}

fn host_broadcast_receive<'js>(
    ctx: &Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    id: f64,
) -> rquickjs::Result<Value<'js>> {
    let id = host_port_id(ctx, id)?;
    let delivery = {
        let mut table = host.lock_broadcasts();
        let Some(sub) = table.subs.get_mut(&id) else {
            return Ok(Value::new_null(ctx.clone()));
        };
        if sub.owner != isolate {
            return Err(foreign_port(ctx));
        }
        let delivery = sub.queue.pop_front();
        if let Some(entry) = &delivery {
            sub.bytes = sub.bytes.saturating_sub(entry.entry_bytes());
        }
        delivery
    };
    match delivery {
        Some(delivery) => delivery_value(ctx, delivery),
        None => Ok(Value::new_null(ctx.clone())),
    }
}

fn host_broadcast_close<'js>(
    ctx: &Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    name_val: Value<'js>,
    id: f64,
) -> rquickjs::Result<()> {
    let name = read_bounded_js_string(
        ctx,
        &name_val,
        MAX_BROADCAST_NAME_BYTES_LITE,
        Some("ERR_OUT_OF_RANGE"),
        "BroadcastChannel name",
    )?;
    let id = host_port_id(ctx, id)?;
    let waiters: Vec<HostWaiter> = {
        let mut table = host.lock_broadcasts();
        let owned = table
            .subs
            .get(&id)
            .is_some_and(|sub| sub.owner == isolate && sub.name == name);
        if !owned {
            if table.subs.contains_key(&id) {
                return Err(foreign_port(ctx));
            }
            return Ok(());
        }
        let sub = table.subs.remove(&id).expect("checked above");
        if let Some(ids) = table.by_name.get_mut(&name) {
            ids.retain(|item| *item != id);
            if ids.is_empty() {
                table.by_name.remove(&name);
                table.name_bytes = table.name_bytes.saturating_sub(name.len());
            }
        }
        sub.waiters.into_iter().collect()
    };
    resolve_port_waiters(
        &host.ports,
        waiters.into_iter().map(|waiter| (waiter, None)).collect(),
    );
    Ok(())
}

fn host_port_next<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    port_id: f64,
) -> rquickjs::Result<Value<'js>> {
    let id = host_port_id(&ctx, port_id)?;
    enum NextOutcome<'js> {
        Closed,
        Delivery(HostDelivery),
        Promise(Value<'js>),
    }
    let outcome = {
        let mut table = host.lock_ports();
        let PortTable {
            ports,
            total_queued_bytes,
            ..
        } = &mut *table;
        let Some(port) = ports.get_mut(&id) else {
            return Ok(Value::new_null(ctx));
        };
        if port.owner != isolate {
            return Err(foreign_port(&ctx));
        }
        port.pumped = true;
        let closed = port.closed;
        if let Some(delivery) = pop_wire(port, total_queued_bytes) {
            if closed && port.queue.is_empty() {
                let _ = ports.remove(&id);
            }
            NextOutcome::Delivery(delivery)
        } else if closed {
            let _ = ports.remove(&id);
            NextOutcome::Closed
        } else {
            let mut reactor_ref = reactor.borrow_mut();
            let (op_id, promise) = reactor_ref.create_promise(&ctx, !port.refed, None)?;
            port.waiters.push_back(HostWaiter {
                op_id,
                isolate_id: isolate,
                reactor_id: reactor_ref.id(),
                port_generation: port.generation,
                completions: reactor_ref.completions_handle(),
            });
            NextOutcome::Promise(promise.into_value())
        }
    };
    match outcome {
        NextOutcome::Closed => Ok(Value::new_null(ctx)),
        NextOutcome::Promise(promise) => Ok(promise),
        NextOutcome::Delivery(delivery) => {
            let grants = delivery.grants.clone();
            match delivery_value(&ctx, delivery) {
                Ok(value) => Ok(value),
                Err(error) => {
                    host.retire_discarded_grants(Some(isolate), grants);
                    Err(error)
                }
            }
        }
    }
}

fn host_port_receive<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    port_id: f64,
) -> rquickjs::Result<Value<'js>> {
    let id = host_port_id(&ctx, port_id)?;
    let delivery = {
        let mut table = host.lock_ports();
        let PortTable {
            ports,
            total_queued_bytes,
            ..
        } = &mut *table;
        let Some(port) = ports.get_mut(&id) else {
            return Err(unknown_port(&ctx));
        };
        if port.owner != isolate {
            return Err(foreign_port(&ctx));
        }
        let delivery = pop_wire(port, total_queued_bytes);
        if port.closed && port.queue.is_empty() {
            let _ = ports.remove(&id);
        }
        delivery
    };
    match delivery {
        Some(delivery) => {
            let grants = delivery.grants.clone();
            match delivery_value(&ctx, delivery) {
                Ok(value) => Ok(value),
                Err(error) => {
                    host.retire_discarded_grants(Some(isolate), grants);
                    Err(error)
                }
            }
        }
        None => Ok(Value::new_undefined(ctx)),
    }
}

fn host_port_close<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    port_id: f64,
) -> rquickjs::Result<()> {
    let id = host_port_id(&ctx, port_id)?;
    owned_port(&ctx, host, isolate, id)?;
    let waiters = host.close_single_port(id);
    resolve_port_waiters(&host.ports, waiters);
    Ok(())
}

fn host_port_ref<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    port_id: f64,
    refed: bool,
) -> rquickjs::Result<()> {
    let id = host_port_id(&ctx, port_id)?;
    let reactor_id = reactor.borrow().id();
    let matching_ops: Vec<u64> = {
        let mut table = host.lock_ports();
        let Some(port) = table.ports.get_mut(&id) else {
            return Ok(());
        };
        if port.owner != isolate {
            return Err(foreign_port(&ctx));
        }
        port.refed = refed;
        let generation = port.generation;
        port.waiters
            .iter()
            .filter_map(|waiter| {
                (waiter.isolate_id == isolate
                    && waiter.reactor_id == reactor_id
                    && waiter.port_generation == generation)
                    .then_some(waiter.op_id)
            })
            .collect()
    };
    let mut reactor_ref = reactor.borrow_mut();
    for op_id in matching_ops {
        reactor_ref.set_op_unref(op_id, !refed);
    }
    Ok(())
}

fn host_channel_create<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
) -> rquickjs::Result<Object<'js>> {
    let Some((first, second)) = host.lock_ports().create_channel(isolate, false) else {
        return Err(super::node_compat::throw_with_code(
            &ctx,
            None,
            Some("ERR_WORKER_MESSAGE_QUEUE_FULL"),
            "MessagePort limit reached in worker tree",
        ));
    };
    let object = Object::new(ctx.clone())?;
    crate::native::set_null_proto(&ctx, &object)?;
    object.set("port1", first)?;
    object.set("port2", second)?;
    Ok(object)
}

fn host_worker_next_event<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    worker_id: f64,
) -> rquickjs::Result<Value<'js>> {
    let id = host_worker_id(&ctx, worker_id)?;
    let record = owned_worker(&ctx, host, isolate, id)?;
    let mut mailbox = record.lock_mailbox();
    if let Some(event) = mailbox.events.pop_front() {
        return event_value(&ctx, &event);
    }
    if mailbox.exited {
        return Ok(Value::new_null(ctx));
    }
    let mut reactor_ref = reactor.borrow_mut();
    let unref = !record.refed.load(Ordering::Acquire);
    let (op_id, promise) = reactor_ref.create_promise(&ctx, unref, None)?;
    mailbox.waiters.push_back(HostWaiter {
        op_id,
        isolate_id: isolate,
        reactor_id: reactor_ref.id(),
        port_generation: 0,
        completions: reactor_ref.completions_handle(),
    });
    Ok(promise.into_value())
}

fn host_worker_terminate<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    worker_id: f64,
) -> rquickjs::Result<Value<'js>> {
    let id = host_worker_id(&ctx, worker_id)?;
    let record = owned_worker(&ctx, host, isolate, id)?;
    record.terminate.terminate();
    if let Some(slot) = host
        .slots
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&id)
    {
        slot.terminate();
    }
    let waiters = host.close_port_pair(record.port);
    resolve_port_waiters(&host.ports, waiters);
    let mut mailbox = record.lock_mailbox();
    if mailbox.exited {
        return mailbox.exit_code.into_js(&ctx);
    }
    let mut reactor_ref = reactor.borrow_mut();
    let (op_id, promise) = reactor_ref.create_promise(&ctx, false, None)?;
    mailbox.exit_waiters.push(HostWaiter {
        op_id,
        isolate_id: isolate,
        reactor_id: reactor_ref.id(),
        port_generation: 0,
        completions: reactor_ref.completions_handle(),
    });
    Ok(promise.into_value())
}

fn host_worker_ref<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    worker_id: f64,
    refed: bool,
) -> rquickjs::Result<()> {
    let id = host_worker_id(&ctx, worker_id)?;
    let Some(record) = host.worker(id) else {
        return Ok(());
    };
    if record.owner_isolate_id != isolate {
        return Err(foreign_worker(&ctx));
    }
    let reactor_id = reactor.borrow().id();
    record.refed.store(refed, Ordering::Release);
    let op_ids: Vec<u64> = record
        .lock_mailbox()
        .waiters
        .iter()
        .filter_map(|waiter| {
            (waiter.isolate_id == isolate && waiter.reactor_id == reactor_id)
                .then_some(waiter.op_id)
        })
        .collect();
    {
        let mut reactor_ref = reactor.borrow_mut();
        for op_id in op_ids {
            reactor_ref.set_op_unref(op_id, !refed);
        }
    }
    // `Worker.unref()` must also release the ref held by its parent-port pump.
    let port_ops: Vec<u64> = {
        let mut table = host.lock_ports();
        let Some(port) = table.ports.get_mut(&record.port) else {
            return Ok(());
        };
        if port.owner != isolate {
            return Ok(());
        }
        port.refed = refed;
        let generation = port.generation;
        port.waiters
            .iter()
            .filter_map(|waiter| {
                (waiter.isolate_id == isolate
                    && waiter.reactor_id == reactor_id
                    && waiter.port_generation == generation)
                    .then_some(waiter.op_id)
            })
            .collect()
    };
    let mut reactor_ref = reactor.borrow_mut();
    for op_id in port_ops {
        reactor_ref.set_op_unref(op_id, !refed);
    }
    Ok(())
}

fn host_worker_release<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    worker_id: f64,
) -> rquickjs::Result<()> {
    let id = host_worker_id(&ctx, worker_id)?;
    let record = owned_worker(&ctx, host, isolate, id)?;
    if !record.exited.load(Ordering::Acquire) {
        return Err(release_before_exit(&ctx));
    }
    let removed = host.lock_workers().remove(&id);
    let slot = host
        .slots
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&id);
    if let Some(record) = removed {
        host.sweep_isolate_ports(record.isolate);
        host.drop_environment(record.isolate);
        let waiters = host.close_port_pair(record.port);
        resolve_port_waiters(&host.ports, waiters);
        drop(record);
    }
    // Joining here is safe: release runs on the parent thread after `exit`.
    drop(slot);
    Ok(())
}

/// Confinement decision over native script names (R2 C2). Frames come
/// from QuickJS `script_or_module_name`, never from JS `Error.stack`
/// text: a confined CJS function named `"f (file:///ok.mjs:1:1)\n at g"`
/// used to inject a forged benign-looking stack line that the old text
/// parser trusted. Deny when ANY frame is confined or untrusted, and
/// fail closed when the native walk was truncated at the cap while a
/// confined module has loaded. Internal bootstrap frames are skipped;
/// a stack with only internal frames fails closed under confinement.
fn caller_is_confined_with_policy(
    policy: Option<&crate::npm_cjs::NpmCjsPolicy>,
    frames: &[String],
    reached_cap: bool,
) -> bool {
    let has_require_esm = policy.is_some_and(|p| p.require_esm.has_confined());
    let has_local_cjs = policy.is_some_and(crate::npm_cjs::NpmCjsPolicy::has_local_cjs_loaded);
    // `loaded_cjs` covers CJS wrappers compiled under their real
    // filename by `evalFunctionWithFilename` (NVM-06), which may be
    // the only confinement record for that load.
    let has_loaded_cjs = policy.is_some_and(|p| p.require_esm.has_loaded_cjs());
    let has_confined = has_require_esm || has_local_cjs || has_loaded_cjs;
    if reached_cap && has_confined {
        return true;
    }
    let mut saw_external = false;
    for name in frames {
        if name.is_empty() {
            // Unnamed engine frames carry no provenance either way.
            continue;
        }
        if name == "<vaeljs:npm-cjs>" {
            return true;
        }
        if vaeljs_node_core::cjs_caller::is_internal_caller_frame(name) {
            continue;
        }
        saw_external = true;
        if policy.is_some_and(|p| {
            p.require_esm.confines(name) || p.require_esm.confines_loaded_cjs(name)
        }) {
            return true;
        }
        if vaeljs_node_core::cjs_caller::is_untrusted_frame(name) {
            return true;
        }
        if has_confined && name.starts_with("npm://") {
            return true;
        }
    }
    if saw_external { false } else { has_confined }
}

/// Native caller walk: same QuickJS C API as npm_cjs `canCreateRequire`.
fn caller_is_confined(ctx: &Ctx<'_>, max_stack_size: Option<usize>) -> bool {
    const MAX_STACK_FRAMES: usize = 128;
    const MAX_EXTENDED_PROBE: usize = 65_536;
    // R4 H1: resolve confinement first. `script_or_module_name` returns
    // `None` for BOTH C frames and end-of-stack, so a bounded probe past
    // the window (the old 64-frame probe) is bypassed by ~192 nested
    // `Reflect.apply` C frames padding levels `3..195` with `None` and
    // hiding the confined caller at level 196. Only when a confined
    // module has loaded do we pay for an exhaustive walk sized to the
    // physical QuickJS stack: each C frame consumes >=128 bytes, so
    // `effective_max_stack / 128` bounds the possible frame count.
    let runtime = ctx.userdata::<crate::npm_cjs::NpmCjsRuntime>();
    let policy = runtime.as_deref().map(|r| r.policy.as_ref());
    let has_confined = policy.is_some_and(|p| {
        p.require_esm.has_confined() || p.has_local_cjs_loaded() || p.require_esm.has_loaded_cjs()
    });
    let mut frames = Vec::new();
    let mut reached_cap = false;
    // R3 C2: `script_or_module_name` returns `None` for EVERY C/bound/
    // closure frame (`[0].map(spawnFn)`, `Reflect.apply`, `.call()`),
    // not just at end-of-stack, so never `break` on `None` — that let
    // a confined CJS caller hide below a C trampoline frame. Scan the
    // full window skipping `None`.
    for level in 0..MAX_STACK_FRAMES {
        if let Some(atom) = ctx.script_or_module_name(level as isize) {
            frames.push(atom.to_string().unwrap_or_default());
            if level + 1 == MAX_STACK_FRAMES {
                reached_cap = true;
            }
        }
    }
    if !reached_cap && has_confined {
        // Default QuickJS `JS_DEFAULT_STACK_SIZE` is 1 MiB.
        let effective_max_stack = max_stack_size.unwrap_or(1024 * 1024);
        let max_possible_frames = effective_max_stack.saturating_div(128).max(8192);
        if max_possible_frames > MAX_EXTENDED_PROBE {
            // Embedder configured a huge (>8 MiB) stack: exhaustive
            // probing is unbounded, so fail closed immediately.
            reached_cap = true;
        } else {
            // For an empty/shallow stack each probe terminates in a
            // few pointer hops; for padded `Reflect.apply` frames this
            // breaks on the first script frame past the window.
            for level in MAX_STACK_FRAMES..max_possible_frames {
                if ctx.script_or_module_name(level as isize).is_some() {
                    reached_cap = true;
                    break;
                }
            }
        }
    }
    caller_is_confined_with_policy(policy, &frames, reached_cap)
}

struct SpawnSlotRollback<'a> {
    host: &'a Arc<WorkerHost>,
    worker_id: u64,
    child_isolate: u64,
    record: Option<Arc<WorkerRecord>>,
    slot: Option<WorkerSlot>,
    committed: bool,
}

impl Drop for SpawnSlotRollback<'_> {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if let Some(record) = &self.record {
            record.terminate.terminate();
        }
        if let Some(slot) = &self.slot {
            slot.terminate();
        }
        let _ = self.host.lock_workers().remove(&self.worker_id);
        let removed_slot = self
            .host
            .slots
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.worker_id);
        drop(self.slot.take());
        drop(removed_slot);
        self.host.terminate_subtree(self.worker_id);
        self.host.sweep_isolate_ports(self.child_isolate);
        self.host.drop_environment(self.child_isolate);
    }
}

/// Reads a bounded string-array worker option (`argv` / `execArgv`, NWT-02).
fn read_worker_string_array<'js>(
    ctx: &Ctx<'js>,
    options: &Object<'js>,
    name: &str,
) -> rquickjs::Result<Vec<String>> {
    let Some(values) = options.get::<_, Option<Array<'js>>>(name)? else {
        return Ok(Vec::new());
    };
    if values.len() > 1024 {
        return Err(super::node_compat::throw_with_code(
            ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            "worker argv exceeds supported limits",
        ));
    }
    let mut out = Vec::new();
    let mut bytes = 0usize;
    for value in values.iter::<Value<'js>>() {
        let value = value?;
        let text = read_bounded_js_string(
            ctx,
            &value,
            1024 * 1024,
            Some("ERR_OUT_OF_RANGE"),
            "worker argv",
        )?;
        bytes = bytes.saturating_add(text.len());
        if bytes > 1024 * 1024 {
            return Err(super::node_compat::throw_with_code(
                ctx,
                Some("RangeError"),
                Some("ERR_OUT_OF_RANGE"),
                "worker argv exceeds supported limits",
            ));
        }
        out.push(text);
    }
    Ok(out)
}

fn host_worker_spawn<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    depth: u32,
    parent: Option<u64>,
    parent_policy: &WorkerPolicy,
    options: Object<'js>,
) -> rquickjs::Result<Value<'js>> {
    // R2 C2: caller provenance is resolved natively from QuickJS stack
    // frames; the JS-supplied `callerStack` text option is ignored.
    if caller_is_confined(&ctx, host.policy.max_stack_size) {
        return Err(super::node_compat::throw_with_code(
            &ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            "Confined CJS or require(esm) modules cannot spawn workers",
        ));
    }
    if parent_policy
        .blocked_builtins
        .iter()
        .any(|spec| spec == "node:worker_threads")
    {
        return Err(super::node_compat::throw_with_code(
            &ctx,
            None,
            Some("ERR_ACCESS_DENIED"),
            "cannot spawn worker: node:worker_threads is disabled",
        ));
    }

    let env: Object<'js> = options.get("env")?;
    let mut process_env = HashMap::new();
    let mut env_bytes = 0usize;
    for key_res in env.keys::<Value<'js>>() {
        let key_val = key_res?;
        let remaining =
            vaeljs_node_core::worker_threads::MAX_WORKER_VALUE_BYTES.saturating_sub(env_bytes);
        if process_env.len() >= vaeljs_node_core::worker_threads::MAX_WORKER_VALUE_NODES {
            return Err(super::node_compat::throw_with_code(
                &ctx,
                None,
                Some("ERR_OUT_OF_RANGE"),
                "Worker environment exceeds supported limits",
            ));
        }
        let key = read_bounded_js_string(
            &ctx,
            &key_val,
            remaining,
            Some("ERR_OUT_OF_RANGE"),
            "Worker environment key",
        )?;
        let val: Value<'js> = env.get(&key)?;
        let value = read_bounded_js_string(
            &ctx,
            &val,
            remaining.saturating_sub(key.len()),
            Some("ERR_OUT_OF_RANGE"),
            "Worker environment value",
        )?;
        env_bytes = env_bytes
            .saturating_add(key.len())
            .saturating_add(value.len());
        process_env.insert(key, value);
    }
    if let Err(error) = crate::vael::validate_process_env_snapshot(&process_env) {
        return Err(super::node_compat::throw_with_code(
            &ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            &error.to_string(),
        ));
    }

    let entry_val: Value<'js> = options.get("entry")?;
    let entry_spec = read_bounded_js_string(
        &ctx,
        &entry_val,
        vaeljs_node_core::worker_threads::MAX_WORKER_ENTRY_BYTES,
        Some("ERR_OUT_OF_RANGE"),
        "worker entrypoint",
    )?;
    let eval = options.get::<_, Option<bool>>("eval")?.unwrap_or(false);
    let worker_data_val: Value<'js> = options.get("workerData")?;
    let worker_data_json = read_bounded_js_string(
        &ctx,
        &worker_data_val,
        MAX_WIRE_JSON_BYTES,
        Some("ERR_OUT_OF_RANGE"),
        "workerData",
    )?;
    let name_val: Option<Value<'js>> = options.get("name").ok();
    let name = read_bounded_optional_js_string(
        &ctx,
        name_val,
        MAX_WORKER_NAME_BYTES,
        Some("ERR_OUT_OF_RANGE"),
        "worker name",
    )?
    .unwrap_or_default();
    // NWT-02: honor options.argv / options.execArgv (bounded).
    let worker_argv = read_worker_string_array(&ctx, &options, "argv")?;
    let worker_exec_argv = read_worker_string_array(&ctx, &options, "execArgv")?;
    if worker_argv.len().saturating_add(worker_exec_argv.len()) > 1024 {
        return Err(super::node_compat::throw_with_code(
            &ctx,
            Some("RangeError"),
            Some("ERR_OUT_OF_RANGE"),
            "worker argv exceeds supported limits",
        ));
    }

    let mut resource_limits = Vec::new();
    if let Some(limits) = options.get::<_, Option<Object<'js>>>("resourceLimits")? {
        for key in limits.keys::<String>() {
            if resource_limits.len() >= MAX_RESOURCE_LIMITS_FIELDS {
                return Err(super::node_compat::throw_with_code(
                    &ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "resourceLimits has too many fields",
                ));
            }
            let key = key?;
            if let Some(value) = limits.get::<_, Option<f64>>(&key)? {
                resource_limits.push((key, value));
            }
        }
    }
    let requested_memory_mb = resource_limits
        .iter()
        .find(|(key, _)| key == "maxOldGenerationSizeMb")
        .map(|(_, megabytes)| *megabytes);
    let mut spawn_policy = parent_policy.inherit(requested_memory_mb);
    // NWT-02: worker execArgv = parent exec argv ++ options.execArgv.
    spawn_policy.exec_argv.extend(worker_exec_argv);
    // R2 L2/M4: re-validate the merged execArgv and the combined
    // argv+execArgv byte budget in Rust across nested workers.
    {
        let exec_bytes: usize = spawn_policy.exec_argv.iter().map(String::len).sum();
        let argv_bytes: usize = worker_argv.iter().map(String::len).sum();
        if spawn_policy.exec_argv.len() > 1024
            || exec_bytes > 1024 * 1024
            || worker_argv
                .len()
                .saturating_add(spawn_policy.exec_argv.len())
                > 1024
            || argv_bytes.saturating_add(exec_bytes) > 1024 * 1024
        {
            return Err(super::node_compat::throw_with_code(
                &ctx,
                Some("RangeError"),
                Some("ERR_OUT_OF_RANGE"),
                "worker argv exceeds supported limits",
            ));
        }
    }
    let effective_limits: Vec<(String, f64)> = spawn_policy
        .memory_limit
        .map(|bytes| {
            vec![(
                "maxOldGenerationSizeMb".to_owned(),
                bytes as f64 / (1024.0 * 1024.0),
            )]
        })
        .unwrap_or_default();

    let transfer_ids = {
        let mut ids = Vec::new();
        let mut seen = HashSet::new();
        if let Some(values) = options.get::<_, Option<rquickjs::Array<'js>>>("transferPorts")? {
            if values.len() > MAX_TRANSFER_PORTS {
                return Err(super::node_compat::throw_with_code(
                    &ctx,
                    Some("RangeError"),
                    Some("ERR_OUT_OF_RANGE"),
                    "transferList exceeds maximum length",
                ));
            }
            for value in values.iter::<f64>() {
                let id = host_port_id(&ctx, value?)?;
                if !seen.insert(id) {
                    return Err(super::node_compat::throw_with_code(
                        &ctx,
                        None,
                        Some("ERR_INVALID_ARG_VALUE"),
                        "transferList contains duplicate MessagePort",
                    ));
                }
                ids.push(id);
            }
        }
        ids
    };
    {
        let table = host.lock_ports();
        for id in &transfer_ids {
            match table.ports.get(id) {
                None => return Err(unknown_port(&ctx)),
                Some(port) if port.closed => return Err(unknown_port(&ctx)),
                Some(port) if port.owner != isolate || port.non_transferable => {
                    return Err(foreign_port(&ctx));
                }
                Some(_) => {}
            }
        }
    }

    let entry = match vaeljs_node_core::worker_threads::resolve_worker_entry(
        &entry_spec,
        eval,
        parent_policy.entry_policy,
    ) {
        Ok(entry) => entry,
        Err(error) => {
            let (code, message) = worker_entry_error(error);
            return Err(super::node_compat::throw_with_code(
                &ctx,
                None,
                Some(code),
                message,
            ));
        }
    };

    // NWT-02: worker process.argv is [execPath, entry, ...options.argv],
    // never the parent process's command line.
    let worker_script_argv = {
        let exec_path = std::env::current_exe()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "vjs-lite".to_owned());
        let entry_name = match &entry {
            WorkerEntry::Eval(_) => "[worker eval]".to_owned(),
            WorkerEntry::File(path) => path.clone(),
            WorkerEntry::FileUrl(url) | WorkerEntry::DataUrl(url) => url.clone(),
            WorkerEntry::Remote(url) | WorkerEntry::Npm(url) => url.clone(),
        };
        let mut argv = Vec::with_capacity(worker_argv.len() + 2);
        argv.push(exec_path);
        argv.push(entry_name);
        argv.extend(worker_argv);
        argv
    };

    // Reserve worker budget and check depth BEFORE allocating ports or
    // transferring endpoint ownership.
    let reservation = match host.budget.reserve() {
        Ok(res) => res,
        Err(error) => {
            let message = match error {
                WorkerSpawnError::LimitReached => "worker thread limit reached",
                WorkerSpawnError::DepthExceeded => "worker nesting-depth limit exceeded",
                WorkerSpawnError::ThreadSpawn => "cannot start the worker OS thread",
                WorkerSpawnError::ForeignReservation => {
                    "worker reservation belongs to another budget"
                }
            };
            return Err(super::node_compat::throw_with_code(
                &ctx,
                None,
                Some("ERR_WORKER_SPAWN"),
                message,
            ));
        }
    };
    if depth == 0 || depth > vaeljs_node_core::worker_threads::MAX_WORKER_DEPTH {
        drop(reservation);
        return Err(super::node_compat::throw_with_code(
            &ctx,
            None,
            Some("ERR_WORKER_SPAWN"),
            "worker nesting-depth limit exceeded",
        ));
    }
    // R2-SEC-H2 (Lite JS spawn path): prime the cached main-thread
    // umask snapshot before the worker starts so a worker 0-arg
    // `process.umask()` read on macOS/BSD (no read-only probe) returns
    // the snapshot instead of failing with EIO. Only main-thread
    // spawns (`depth == 1`) prime it, after the depth/budget checks —
    // mirroring `spawn` above and V8's `spawn_worker_inner`.
    if depth == 1 {
        let _ = vaeljs_node_core::process::umask_for_role(false, None);
    }

    struct SavedTransferPort {
        port_id: u64,
        owner: u64,
        generation: u64,
        pumped: bool,
        refed: bool,
        waiters: Vec<HostWaiter>,
    }

    let id = host.next_worker_id.fetch_add(1, Ordering::Relaxed);
    let child_isolate = host.allocate_isolate();
    let environment = host.snapshot_environment(isolate);
    let (worker_port, parent_port, worker_data_grants, saved_transfers) = {
        let mut table = host.lock_ports();
        // Re-verify tree-wide port cap and all transferred ports under lock
        // before mutating anything.
        if table.ports.len().saturating_add(2) > MAX_TREE_PORTS {
            return Err(super::node_compat::throw_with_code(
                &ctx,
                None,
                Some("ERR_WORKER_MESSAGE_QUEUE_FULL"),
                "MessagePort limit reached in worker tree",
            ));
        }
        for port_id in &transfer_ids {
            match table.ports.get(port_id) {
                None => return Err(unknown_port(&ctx)),
                Some(port) if port.closed => return Err(unknown_port(&ctx)),
                Some(port) if port.owner != isolate || port.non_transferable => {
                    return Err(foreign_port(&ctx));
                }
                Some(_) => {}
            }
        }
        if table.grants.len().saturating_add(transfer_ids.len()) > MAX_TOTAL_PORT_GRANTS {
            return Err(super::node_compat::throw_with_code(
                &ctx,
                None,
                Some("ERR_WORKER_MESSAGE_QUEUE_FULL"),
                "MessagePort grant limit reached",
            ));
        }
        let mut tokens = Vec::with_capacity(transfer_ids.len());
        for _ in &transfer_ids {
            match table.mint_grant_token() {
                Ok(t) => tokens.push(t),
                Err(_) => {
                    return Err(super::node_compat::throw_with_code(
                        &ctx,
                        None,
                        Some("ERR_WORKER_MESSAGE_QUEUE_FULL"),
                        "cannot mint transfer grant",
                    ));
                }
            }
        }
        let mut saved: Vec<SavedTransferPort> = Vec::with_capacity(transfer_ids.len());
        let transfer_set: HashSet<u64> = transfer_ids.iter().copied().collect();
        if !transfer_set.is_empty() {
            table
                .grants
                .retain(|_, grant| !transfer_set.contains(&grant.port_id));
        }
        for (port_id, token) in transfer_ids.iter().zip(tokens.iter()) {
            if let Some(port) = table.ports.get_mut(port_id) {
                let mut port_waiters = Vec::new();
                while let Some(w) = port.waiters.pop_front() {
                    port_waiters.push(w);
                }
                saved.push(SavedTransferPort {
                    port_id: *port_id,
                    owner: port.owner,
                    generation: port.generation,
                    pumped: port.pumped,
                    refed: port.refed,
                    waiters: port_waiters,
                });
                port.generation = port.generation.wrapping_add(1).max(1);
                port.owner = child_isolate;
                port.pumped = false;
                port.refed = false;
                let generation = port.generation;
                table.grants.insert(
                    token.clone(),
                    PortTransferGrant {
                        port_id: *port_id,
                        generation,
                        target_isolate: child_isolate,
                    },
                );
            }
        }
        let Some((worker_port, parent_port)) = table.create_worker_channel(child_isolate, isolate)
        else {
            return Err(super::node_compat::throw_with_code(
                &ctx,
                None,
                Some("ERR_WORKER_MESSAGE_QUEUE_FULL"),
                "MessagePort limit reached in worker tree",
            ));
        };
        (worker_port, parent_port, tokens, saved)
    };

    let terminate = WorkerWakeSignal::new(Arc::new(AtomicBool::new(false)));
    let record = Arc::new(WorkerRecord::new(
        parent,
        isolate,
        child_isolate,
        parent_port,
        Arc::clone(&terminate),
    ));
    host.lock_workers().insert(id, Arc::clone(&record));
    host.install_environment(child_isolate, environment);

    let host_for_thread = Arc::clone(host);
    let record_for_thread = Arc::clone(&record);
    let thread_name = name.clone();
    let role_resource_limits = effective_limits.clone();
    let response_limits = effective_limits;
    let slot =
        match host
            .budget
            .spawn_reserved(reservation, depth, move |context: WorkerContext| {
                let role = Arc::new(WorkerRuntimeRole {
                    host: Arc::clone(&host_for_thread),
                    isolate_id: child_isolate,
                    worker_id: id,
                    thread_id: context.thread_id,
                    thread_name: thread_name.clone(),
                    depth: context.depth,
                    worker_data_json: Arc::new(Mutex::new(Some(worker_data_json))),
                    worker_data_grants: Arc::new(Mutex::new(Some(worker_data_grants))),
                    script_argv: worker_script_argv,
                    exec_argv: spawn_policy.exec_argv.clone(),
                    parent_port: worker_port,
                    resource_limits: role_resource_limits.clone(),
                    process_env,
                    policy: spawn_policy,
                });
                run_worker_thread(&record_for_thread, role, entry);
            }) {
            Ok(slot) => slot,
            Err(error) => {
                host.lock_workers().remove(&id);
                host.drop_environment(child_isolate);
                {
                    let mut table = host.lock_ports();
                    table
                        .grants
                        .retain(|_, grant| grant.target_isolate != child_isolate);
                    for saved in saved_transfers {
                        if let Some(port) = table.ports.get_mut(&saved.port_id) {
                            port.owner = saved.owner;
                            port.generation = saved.generation;
                            port.pumped = saved.pumped;
                            port.refed = saved.refed;
                            for w in saved.waiters.into_iter().rev() {
                                port.waiters.push_front(w);
                            }
                        }
                    }
                    let _ = table.ports.remove(&worker_port);
                    let _ = table.ports.remove(&parent_port);
                }
                let message = match error {
                    WorkerSpawnError::LimitReached => "worker thread limit reached",
                    WorkerSpawnError::DepthExceeded => "worker nesting-depth limit exceeded",
                    WorkerSpawnError::ThreadSpawn => "cannot start the worker OS thread",
                    WorkerSpawnError::ForeignReservation => {
                        "worker reservation belongs to another budget"
                    }
                };
                return Err(super::node_compat::throw_with_code(
                    &ctx,
                    None,
                    Some("ERR_WORKER_SPAWN"),
                    message,
                ));
            }
        };

    // Spawn succeeded: settle any waiters that belonged to the previous owner.
    for saved in saved_transfers {
        for waiter in saved.waiters {
            let waiter_iso = waiter.isolate_id;
            if !waiter.completions.try_push_resolve(
                waiter.op_id,
                0,
                delivery_converter(&host.ports, waiter_iso, None),
            ) {
                waiter.completions.push_resolve(
                    waiter.op_id,
                    delivery_converter(&host.ports, waiter_iso, None),
                );
            }
        }
    }

    let thread_id = slot.thread_id();
    let mut guard = SpawnSlotRollback {
        host,
        worker_id: id,
        child_isolate,
        record: Some(record),
        slot: Some(slot),
        committed: false,
    };

    let object = Object::new(ctx.clone())?;
    crate::native::set_null_proto(&ctx, &object)?;
    object.set("id", id)?;
    object.set("threadId", thread_id)?;
    object.set("portId", parent_port)?;
    object.set("threadName", name)?;
    let limits = Object::new(ctx.clone())?;
    crate::native::set_null_proto(&ctx, &limits)?;
    for (key, value) in &response_limits {
        limits.set(key.clone(), *value)?;
    }
    crate::native::freeze_native(&ctx, &limits)?;
    object.set("resourceLimits", limits)?;

    if let Some(slot) = guard.slot.take() {
        host.slots
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id, slot);
    }
    guard.committed = true;
    Ok(object.into_value())
}

fn worker_entry_error(
    error: vaeljs_node_core::worker_threads::WorkerEntryError,
) -> (&'static str, &'static str) {
    use vaeljs_node_core::worker_threads::WorkerEntryError;
    match error {
        WorkerEntryError::Empty => (
            "ERR_INVALID_ARG_VALUE",
            "worker entrypoint must not be empty",
        ),
        WorkerEntryError::Invalid => ("ERR_INVALID_ARG_VALUE", "worker entrypoint is invalid"),
        WorkerEntryError::InvalidUrl => ("ERR_INVALID_URL", "worker entrypoint URL is invalid"),
        WorkerEntryError::Forbidden => (
            "ERR_ACCESS_DENIED",
            "worker entrypoint transport is disabled",
        ),
        WorkerEntryError::UnsupportedScheme => (
            "ERR_UNSUPPORTED_ESM_URL_SCHEME",
            "worker entrypoint scheme is not supported",
        ),
    }
}

fn host_environment_set<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    key_val: Value<'js>,
    wire_val: Option<Value<'js>>,
) -> rquickjs::Result<()> {
    let key = read_bounded_js_string(
        &ctx,
        &key_val,
        vaeljs_node_core::worker_threads::MAX_ENV_DATA_BYTES,
        Some("ERR_OUT_OF_RANGE"),
        "environmentData key",
    )?;
    let wire = read_bounded_optional_js_string(
        &ctx,
        wire_val,
        vaeljs_node_core::worker_threads::MAX_ENV_DATA_BYTES,
        Some("ERR_OUT_OF_RANGE"),
        "environmentData value",
    )?;
    let mut environments = host.lock_environments();
    let environment = environments.entry(isolate).or_default();
    match wire {
        Some(wire) => {
            if environment.insert(key, wire).is_err() {
                return Err(super::node_compat::throw_with_code(
                    &ctx,
                    None,
                    Some("ERR_OUT_OF_RANGE"),
                    "Worker environment data exceeds supported limits",
                ));
            }
        }
        None => {
            environment.remove(&key);
        }
    }
    Ok(())
}

fn host_environment_get<'js>(
    ctx: Ctx<'js>,
    host: &Arc<WorkerHost>,
    isolate: u64,
    key_val: Value<'js>,
) -> rquickjs::Result<Option<String>> {
    let key = read_bounded_js_string(
        &ctx,
        &key_val,
        vaeljs_node_core::worker_threads::MAX_ENV_DATA_BYTES,
        Some("ERR_OUT_OF_RANGE"),
        "environmentData key",
    )?;
    Ok(host
        .lock_environments()
        .get(&isolate)
        .and_then(|environment| environment.get(&key).map(str::to_owned)))
}

struct WorkerThreadCompletionGuard {
    host: Arc<WorkerHost>,
    record: Arc<WorkerRecord>,
    role: Arc<WorkerRuntimeRole>,
    finished: bool,
}

impl WorkerThreadCompletionGuard {
    fn finalize(&mut self, failure: Option<(String, String, Option<String>)>, mut exit_code: i32) {
        if self.finished {
            return;
        }
        self.finished = true;
        let thread_id = self.role.thread_id;
        self.host.terminate_subtree(self.role.worker_id);
        self.host.sweep_isolate_ports(self.role.isolate_id);
        self.host.drop_environment(self.role.isolate_id);
        if !self.record.terminate.is_terminated()
            && let Some((name, message, stack)) = failure
        {
            self.record.push_event(
                &self.host,
                WorkerEvent::Error {
                    thread_id,
                    name: truncate_diagnostic(&name, MAX_ERROR_NAME_BYTES),
                    message: truncate_diagnostic(&message, MAX_ERROR_MESSAGE_BYTES),
                    stack: stack.map(|s| truncate_diagnostic(&s, MAX_ERROR_STACK_BYTES)),
                },
            );
            exit_code = 1;
        } else if self.record.terminate.is_terminated() {
            exit_code = 1;
        }
        self.record.push_event(
            &self.host,
            WorkerEvent::Exit {
                thread_id,
                code: exit_code,
            },
        );
    }
}

impl Drop for WorkerThreadCompletionGuard {
    fn drop(&mut self) {
        if !self.finished {
            let failure = (!self.record.terminate.is_terminated()).then(|| {
                (
                    "Error".to_owned(),
                    "worker thread panicked".to_owned(),
                    None,
                )
            });
            self.finalize(failure, 1);
        }
    }
}

/// Runs one worker runtime on its dedicated OS thread.
fn run_worker_thread(record: &Arc<WorkerRecord>, role: Arc<WorkerRuntimeRole>, entry: WorkerEntry) {
    let thread_id = role.thread_id;
    let host = Arc::clone(&role.host);
    let policy = role.policy.clone();
    let mut guard = WorkerThreadCompletionGuard {
        host: Arc::clone(&host),
        record: Arc::clone(record),
        role: Arc::clone(&role),
        finished: false,
    };

    let mut options = crate::RuntimeOptions::new();
    // A worker must never regain npm authority or CJS facade access.
    #[cfg(feature = "npm")]
    {
        options = options.without_npm().with_npm_cjs(false);
    }
    options = options
        .with_node_compat(policy.node_compat)
        .with_node_globals(policy.node_globals)
        .with_worker_entry_policy(policy.entry_policy)
        .with_blocked_builtins(policy.blocked_builtins.clone())
        .with_worker_role(Arc::clone(&role))
        .with_permissions_arc(Arc::clone(&policy.permissions))
        .with_worker_termination(Arc::clone(&record.terminate))
        .with_output_sinks(policy.stdout.clone(), policy.stderr.clone())
        .with_allow_ffi(policy.ffi_allowed)
        // NWT-01/NWT-02: inherited forced-TTY + worker argv/execArgv.
        .with_script_argv(role.script_argv.clone())
        .with_exec_argv(role.exec_argv.clone());
    if let Some(force_tty) = policy.force_tty {
        options = options.with_force_tty(force_tty);
    }
    if let Some(bytes) = policy.max_stack_size {
        options = options.with_max_stack_size(bytes);
    }
    if let Some(ticks) = policy.interrupt_budget {
        options = options.with_interrupt_budget(ticks);
    }
    if let Some(bytes) = policy.max_ts_file_bytes {
        options = options.with_max_ts_file_bytes(bytes);
    }
    if let Some(limit) = policy.memory_limit {
        options = options.with_memory_limit(limit);
    }
    // NSEA-04: workers inherit the parent's SEA bundle (process-global in
    // Node), shared by refcount rather than copied.
    #[cfg(feature = "node-compat")]
    if let Some(assets) = &policy.sea_assets {
        options = options.with_sea_assets_arc(Arc::clone(assets));
    }

    let mut failure: Option<(String, String, Option<String>)> = None;
    let mut exit_code = 1;
    let run_outcome = catch_unwind(AssertUnwindSafe(|| {
        match crate::Runtime::with_options(options) {
            Ok(mut runtime) => {
                record.push_event(&host, WorkerEvent::Online { thread_id });
                let outcome = run_entry(&mut runtime, &entry);
                if !record.terminate.is_terminated() {
                    match outcome {
                        WorkerExit::Code(_) => {
                            exit_code = runtime.exit_code().unwrap_or(0);
                        }
                        WorkerExit::Uncaught {
                            name,
                            message,
                            stack,
                        } => failure = Some((name, message, stack)),
                    }
                }
            }
            Err(error) => {
                failure = Some(("Error".to_owned(), error.to_string(), None));
            }
        }
        (failure, exit_code)
    }));
    match run_outcome {
        Ok((f, code)) => guard.finalize(f, code),
        Err(payload) => guard.finalize(Some(("Error".to_owned(), panic_message(payload), None)), 1),
    }
}

/// Installs the `host.*` worker callbacks on the node-compat bootstrap object.
pub(crate) fn install_host<'js>(
    ctx: &Ctx<'js>,
    host_object: &Object<'js>,
    install: &WorkerInstall,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
) -> rquickjs::Result<()> {
    let (shared, isolate_id, spawn_depth, spawn_parent, spawn_policy) = match install {
        WorkerInstall::Main(host) => (
            Arc::clone(host),
            host.isolate_id(),
            1u32,
            None,
            host.policy.clone(),
        ),
        WorkerInstall::Worker(role) => {
            let context = Object::new(ctx.clone())?;
            crate::native::set_null_proto(ctx, &context)?;
            context.set("threadId", role.thread_id)?;
            context.set("threadName", role.thread_name.clone())?;
            // NWT-03: take (release) the retained copies once installed.
            let worker_data_json = role
                .worker_data_json
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .take()
                .unwrap_or_default();
            context.set("workerDataJson", worker_data_json)?;
            let worker_data_grants = role
                .worker_data_grants
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .take()
                .unwrap_or_default();
            let grants = Array::new(ctx.clone())?;
            for (idx, token) in worker_data_grants.iter().enumerate() {
                grants.set(idx, token.as_str())?;
            }
            crate::native::freeze_native(ctx, grants.as_object())?;
            context.set("workerDataGrants", grants)?;
            context.set("parentPortId", role.parent_port)?;
            context.set("isInternalThread", false)?;
            let limits = Object::new(ctx.clone())?;
            crate::native::set_null_proto(ctx, &limits)?;
            for (key, value) in &role.resource_limits {
                limits.set(key.clone(), *value)?;
            }
            crate::native::freeze_native(ctx, &limits)?;
            context.set("resourceLimits", limits)?;
            host_object.set("workerContext", context)?;
            (
                Arc::clone(&role.host),
                role.isolate_id,
                role.depth.saturating_add(1),
                Some(role.worker_id),
                role.policy.clone(),
            )
        }
    };

    let spawn_state = Arc::clone(&shared);
    host_object.set(
        "workerSpawn",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, options: Object<'js>| {
            host_worker_spawn(
                ctx,
                &spawn_state,
                isolate_id,
                spawn_depth,
                spawn_parent,
                &spawn_policy,
                options,
            )
        })?,
    )?;
    let next_state = Arc::clone(&shared);
    let next_reactor = Rc::clone(reactor);
    host_object.set(
        "workerNextEvent",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| {
            host_worker_next_event(ctx, &next_state, isolate_id, &next_reactor, id)
        })?,
    )?;
    let terminate_state = Arc::clone(&shared);
    let terminate_reactor = Rc::clone(reactor);
    host_object.set(
        "workerTerminate",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| {
            host_worker_terminate(ctx, &terminate_state, isolate_id, &terminate_reactor, id)
        })?,
    )?;
    let ref_state = Arc::clone(&shared);
    let ref_reactor = Rc::clone(reactor);
    host_object.set(
        "workerRef",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64, refed: bool| {
            host_worker_ref(ctx, &ref_state, isolate_id, &ref_reactor, id, refed)
        })?,
    )?;
    let release_state = Arc::clone(&shared);
    host_object.set(
        "workerRelease",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| {
            host_worker_release(ctx, &release_state, isolate_id, id)
        })?,
    )?;

    let channel_state = Arc::clone(&shared);
    host_object.set(
        "workerChannelCreate",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
            host_channel_create(ctx, &channel_state, isolate_id)
        })?,
    )?;
    let post_state = Arc::clone(&shared);
    host_object.set(
        "workerPortPost",
        rquickjs::Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, id: f64, wire: Value<'js>, transfers: Vec<f64>| {
                host_port_post(ctx, &post_state, isolate_id, id, wire, transfers)
            },
        )?,
    )?;
    let claim_state = Arc::clone(&shared);
    host_object.set(
        "workerPortClaim",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, token: Value<'js>| {
            host_port_claim(ctx, &claim_state, isolate_id, token)
        })?,
    )?;
    let discard_state = Arc::clone(&shared);
    host_object.set(
        "workerPortDiscardGrants",
        rquickjs::Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, tokens: rquickjs::Array<'js>| {
                host_port_discard_grants(ctx, &discard_state, isolate_id, tokens)
            },
        )?,
    )?;
    let next_port_state = Arc::clone(&shared);
    let next_port_reactor = Rc::clone(reactor);
    host_object.set(
        "workerPortNext",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| {
            host_port_next(ctx, &next_port_state, isolate_id, &next_port_reactor, id)
        })?,
    )?;
    let receive_state = Arc::clone(&shared);
    host_object.set(
        "workerPortReceive",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| {
            host_port_receive(ctx, &receive_state, isolate_id, id)
        })?,
    )?;
    let close_state = Arc::clone(&shared);
    host_object.set(
        "workerPortClose",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| {
            host_port_close(ctx, &close_state, isolate_id, id)
        })?,
    )?;
    let ref_port_state = Arc::clone(&shared);
    let ref_port_reactor = Rc::clone(reactor);
    host_object.set(
        "workerPortRef",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64, refed: bool| {
            host_port_ref(
                ctx,
                &ref_port_state,
                isolate_id,
                &ref_port_reactor,
                id,
                refed,
            )
        })?,
    )?;
    let env_set_state = Arc::clone(&shared);
    host_object.set(
        "workerEnvironmentSet",
        rquickjs::Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, key: Value<'js>, wire: Option<Value<'js>>| {
                host_environment_set(ctx, &env_set_state, isolate_id, key, wire)
            },
        )?,
    )?;
    let env_get_state = Arc::clone(&shared);
    host_object.set(
        "workerEnvironmentGet",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, key: Value<'js>| {
            host_environment_get(ctx, &env_get_state, isolate_id, key)
        })?,
    )?;
    // NWT-14: cross-isolate BroadcastChannel (wire mode).
    host_object.set("workerBroadcastMode", "wire")?;
    let bc_sub_state = Arc::clone(&shared);
    host_object.set(
        "workerBroadcastSubscribe",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: Value<'js>| {
            host_broadcast_subscribe(&ctx, &bc_sub_state, isolate_id, name)
        })?,
    )?;
    let bc_remote_state = Arc::clone(&shared);
    host_object.set(
        "workerBroadcastHasRemote",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: Value<'js>| {
            host_broadcast_has_remote(&ctx, &bc_remote_state, isolate_id, name)
        })?,
    )?;
    let bc_post_state = Arc::clone(&shared);
    host_object.set(
        "workerBroadcastPost",
        rquickjs::Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: Value<'js>, id: f64, wire: Value<'js>| {
                host_broadcast_post(&ctx, &bc_post_state, isolate_id, name, id, wire)
            },
        )?,
    )?;
    let bc_next_state = Arc::clone(&shared);
    let bc_next_reactor = Rc::clone(reactor);
    host_object.set(
        "workerBroadcastNext",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| {
            host_broadcast_next(ctx, &bc_next_state, isolate_id, &bc_next_reactor, id)
        })?,
    )?;
    let bc_receive_state = Arc::clone(&shared);
    host_object.set(
        "workerBroadcastReceive",
        rquickjs::Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| {
            host_broadcast_receive(&ctx, &bc_receive_state, isolate_id, id)
        })?,
    )?;
    let bc_close_state = Arc::clone(&shared);
    host_object.set(
        "workerBroadcastClose",
        rquickjs::Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: Value<'js>, id: f64| {
                host_broadcast_close(&ctx, &bc_close_state, isolate_id, name, id)
            },
        )?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_ERROR_MESSAGE_BYTES, MAX_ERROR_NAME_BYTES, MAX_ERROR_STACK_BYTES,
        MAX_QUEUED_WIRE_BYTES, PortTable, PostFailure, WorkerBudget, WorkerEntryPolicy,
        WorkerEvent, WorkerExit, WorkerGroupState, WorkerHost, WorkerPolicy, WorkerRecord,
        WorkerWakeSignal, decode_data_url, host_port_claim, host_port_ref, host_worker_release,
        memory_limit_bytes, post_wire, spawn, truncate_diagnostic,
    };
    use rquickjs::{Context, Runtime as QjsRuntime, Value};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    const MIB: usize = 1024 * 1024;
    const KIB64: usize = 64 * 1024;

    #[test]
    fn port_operations_are_owner_scoped_and_transfer_once() {
        let mut table = PortTable::default();
        let (sender, receiver) = table.create_channel(1, true).unwrap();
        table.ports.get_mut(&receiver).unwrap().owner = 2;
        let (transferred, _transferred_peer) = table.create_channel(1, true).unwrap();

        assert!(
            matches!(
                post_wire(&mut table, 2, sender, "{}".to_owned(), &[], &mut Vec::new()),
                Err(PostFailure::Forbidden)
            ),
            "a foreign isolate must not post through another isolate's endpoint"
        );
        assert!(
            matches!(
                post_wire(
                    &mut table,
                    2,
                    sender,
                    "{}".to_owned(),
                    &[transferred],
                    &mut Vec::new()
                ),
                Err(PostFailure::Forbidden)
            ),
            "a foreign isolate must not transfer another isolate's endpoint"
        );
        let outcome = post_wire(
            &mut table,
            1,
            sender,
            "{}".to_owned(),
            &[transferred],
            &mut Vec::new(),
        )
        .expect("owner post with transfer");
        assert_eq!(outcome.issued_grants.len(), 1);
        assert_eq!(
            table.ports.get(&transferred).unwrap().owner,
            2,
            "a committed transfer moves the endpoint to the receiving isolate"
        );
        assert!(
            matches!(
                post_wire(
                    &mut table,
                    1,
                    sender,
                    "{}".to_owned(),
                    &[transferred],
                    &mut Vec::new()
                ),
                Err(PostFailure::Forbidden)
            ),
            "ownership is one-time: the former owner cannot transfer it again"
        );
    }

    #[test]
    fn duplicate_port_in_transfer_list_is_rejected() {
        let mut table = PortTable::default();
        let (sender, receiver) = table.create_channel(1, true).unwrap();
        table.ports.get_mut(&receiver).unwrap().owner = 2;
        let (port_a, _) = table.create_channel(1, true).unwrap();
        assert!(matches!(
            post_wire(
                &mut table,
                1,
                sender,
                "{}".to_owned(),
                &[port_a, port_a],
                &mut Vec::new()
            ),
            Err(PostFailure::Forbidden)
        ));
        assert_eq!(table.ports.get(&port_a).unwrap().owner, 1);
        assert!(table.grants.is_empty());
    }

    #[test]
    fn waiter_path_still_enforces_the_port_byte_cap() {
        let mut table = PortTable::default();
        let (sender, receiver) = table.create_channel(1, true).unwrap();
        table
            .ports
            .get_mut(&receiver)
            .unwrap()
            .waiters
            .push_back(super::HostWaiter {
                op_id: 1,
                isolate_id: 1,
                reactor_id: 1,
                port_generation: 1,
                completions: Arc::new(crate::reactor::CompletionQueue::new()),
            });
        let oversized = "x".repeat(MAX_QUEUED_WIRE_BYTES + 1);
        assert!(
            matches!(
                post_wire(&mut table, 1, sender, oversized, &[], &mut Vec::new()),
                Err(PostFailure::QueueFull)
            ),
            "an oversized message must be rejected before it is handed to a waiter"
        );
    }

    #[test]
    fn port_transfer_revokes_previous_owner_waiter_and_mints_single_use_grant() {
        let qjs = QjsRuntime::new().unwrap();
        let ctx = Context::full(&qjs).unwrap();
        let host = Arc::new(WorkerHost::new(WorkerPolicy::root(
            None,
            None,
            None,
            None,
            true,
            false,
            WorkerEntryPolicy::local(),
            Vec::new(),
        )));
        let reactor1 = Rc::new(RefCell::new(crate::reactor::HostReactor::new(false)));
        let comp1 = reactor1.borrow().completions_handle();
        let (sender, receiver, transferred, token) = {
            let mut table = host.lock_ports();
            let (s, r) = table.create_channel(1, true).unwrap();
            table.ports.get_mut(&r).unwrap().owner = 2;
            let (x, _) = table.create_channel(1, true).unwrap();
            table
                .ports
                .get_mut(&x)
                .unwrap()
                .waiters
                .push_back(super::HostWaiter {
                    op_id: 77,
                    isolate_id: 1,
                    reactor_id: reactor1.borrow().id(),
                    port_generation: 1,
                    completions: Arc::clone(&comp1),
                });
            let out = post_wire(
                &mut table,
                1,
                s,
                "{\"p\":0}".to_owned(),
                &[x],
                &mut Vec::new(),
            )
            .unwrap();
            assert_eq!(out.revoked_waiters.len(), 1);
            assert!(table.ports.get(&x).unwrap().waiters.is_empty());
            assert_eq!(table.ports.get(&x).unwrap().generation, 2);
            (s, r, x, out.issued_grants[0].clone())
        };
        let _ = (sender, receiver);

        ctx.with(|c| {
            // Forged numeric / unknown grant fails closed.
            let forged = Value::from(rquickjs::String::from_str(c.clone(), "0000").unwrap());
            assert!(host_port_claim(c.clone(), &host, 2, forged).is_err());

            // Wrong isolate cannot claim or consume the grant.
            let wrong = Value::from(rquickjs::String::from_str(c.clone(), &token).unwrap());
            assert!(host_port_claim(c.clone(), &host, 1, wrong).is_err());

            // Target isolate claims exactly once.
            let valid = Value::from(rquickjs::String::from_str(c.clone(), &token).unwrap());
            let claimed = host_port_claim(c.clone(), &host, 2, valid).unwrap();
            assert_eq!(claimed, transferred);

            // Replay fails closed.
            let replay = Value::from(rquickjs::String::from_str(c.clone(), &token).unwrap());
            assert!(host_port_claim(c.clone(), &host, 2, replay).is_err());

            // Former owner's ref() against transferred port fails cleanly.
            assert!(
                host_port_ref(c.clone(), &host, 1, &reactor1, transferred as f64, true).is_err()
            );
        });
    }

    #[test]
    fn dead_isolate_sweep_reclaims_ports_unread_bytes_and_grants() {
        let host = Arc::new(WorkerHost::new(WorkerPolicy::root(
            None,
            None,
            None,
            None,
            true,
            false,
            WorkerEntryPolicy::local(),
            Vec::new(),
        )));
        let (dead_port, live_peer, grant) = {
            let mut table = host.lock_ports();
            let (s, r) = table.create_channel(1, true).unwrap();
            table.ports.get_mut(&r).unwrap().owner = 2;
            let (t, peer) = table.create_channel(1, true).unwrap();
            let out = post_wire(
                &mut table,
                1,
                s,
                "{\"t\":\"s\",\"v\":\"abc\"}".to_owned(),
                &[t],
                &mut Vec::new(),
            )
            .unwrap();
            let grant = out.issued_grants[0].clone();
            // Enqueue extra payload directly onto dead isolate's endpoint that is never read.
            let msg = "payload".repeat(1024);
            post_wire(&mut table, 1, peer, msg, &[], &mut Vec::new()).unwrap();
            (t, peer, grant)
        };
        let _ = grant;
        host.sweep_isolate_ports(2);
        let table = host.lock_ports();
        assert!(!table.ports.contains_key(&dead_port));
        assert!(!table.ports.contains_key(&live_peer));
        assert!(table.grants.is_empty());
    }

    #[test]
    fn environments_are_snapshotted_per_isolate() {
        let host = WorkerHost::new(WorkerPolicy::root(
            None,
            None,
            None,
            None,
            false,
            false,
            WorkerEntryPolicy::local(),
            Vec::new(),
        ));
        let mut parent_map = std::collections::HashMap::new();
        parent_map.insert("key".to_owned(), "parent".to_owned());
        host.install_environment(2, super::WorkerEnvironmentData::from_map(parent_map));
        let child = host.snapshot_environment(2);
        assert_eq!(child.get("key"), Some("parent"));
        host.install_environment(3, child);
        host.drop_environment(2);
        assert_eq!(host.snapshot_environment(2).get("key"), None);
        assert_eq!(
            host.snapshot_environment(3).get("key"),
            Some("parent"),
            "a grandchild keeps the snapshot taken at spawn"
        );
        assert_eq!(
            host.snapshot_environment(1).get("key"),
            None,
            "the root map is never mutated by a child"
        );
    }

    #[test]
    fn native_release_rejects_running_worker_and_succeeds_after_exit() {
        let qjs = QjsRuntime::new().unwrap();
        let ctx = Context::full(&qjs).unwrap();
        let host = Arc::new(WorkerHost::new(WorkerPolicy::root(
            None,
            None,
            None,
            None,
            true,
            false,
            WorkerEntryPolicy::local(),
            Vec::new(),
        )));
        let (worker_port, parent_port) = host.lock_ports().create_worker_channel(2, 1).unwrap();
        let _ = worker_port;
        let record = Arc::new(WorkerRecord::new(
            None,
            1,
            2,
            parent_port,
            WorkerWakeSignal::new(Arc::new(AtomicBool::new(false))),
        ));
        host.lock_workers().insert(42, Arc::clone(&record));
        ctx.with(|c| {
            assert!(
                host_worker_release(c.clone(), &host, 1, 42.0).is_err(),
                "native workerRelease must reject while worker has not exited"
            );
            record.push_event(
                &host,
                WorkerEvent::Exit {
                    thread_id: 1,
                    code: 0,
                },
            );
            host_worker_release(c.clone(), &host, 1, 42.0)
                .expect("native workerRelease succeeds once exited");
            assert!(
                host_worker_release(c, &host, 1, 42.0).is_err(),
                "duplicate workerRelease after removal fails closed"
            );
        });
    }

    #[test]
    fn concurrent_exit_receivers_deliver_at_most_once_and_disconnect_returns_fast() {
        let group = Arc::new(WorkerGroupState::new());
        let budget = WorkerBudget::new();
        let mut handle = spawn(&group, &budget, 1, None, |_thread| WorkerExit::Code(0))
            .expect("spawn quick worker");
        handle.join().expect("worker joined");
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let handle = Arc::new(std::sync::Mutex::new(handle));
        let mut threads = Vec::new();
        for _ in 0..4 {
            let h = Arc::clone(&handle);
            let evs = Arc::clone(&events);
            threads.push(std::thread::spawn(move || {
                loop {
                    let ev = h.lock().unwrap().try_recv_event();
                    match ev {
                        Some(item) => evs.lock().unwrap().push(item),
                        None => break,
                    }
                }
            }));
        }
        for t in threads {
            t.join().unwrap();
        }
        let collected = events.lock().unwrap();
        let exit_count = collected
            .iter()
            .filter(|e| matches!(e, WorkerEvent::Exit { .. }))
            .count();
        assert_eq!(exit_count, 1, "Exit must be delivered once across threads");

        let start = Instant::now();
        let drained = handle
            .lock()
            .unwrap()
            .recv_event_timeout(Duration::from_secs(5));
        assert!(drained.is_none());
        assert!(
            start.elapsed() < Duration::from_millis(250),
            "recv_event_timeout must return immediately on disconnected/drained channel"
        );
    }

    #[test]
    fn worker_panic_publishes_terminal_exit_once() {
        let group = Arc::new(WorkerGroupState::new());
        let budget = WorkerBudget::new();
        let mut handle = spawn(&group, &budget, 1, None, |_thread| {
            panic!("deliberate worker panic")
        })
        .expect("spawn panicking worker");
        let mut saw_error = false;
        let mut exits = 0usize;
        while let Some(ev) = handle.recv_event_timeout(Duration::from_secs(5)) {
            match ev {
                WorkerEvent::Error { message, .. } => {
                    saw_error = message.contains("deliberate worker panic");
                }
                WorkerEvent::Exit { code, .. } => {
                    assert_eq!(code, 1);
                    exits += 1;
                }
                WorkerEvent::Online { .. } | WorkerEvent::Message { .. } => {}
            }
        }
        assert!(saw_error);
        assert_eq!(exits, 1);
        let _ = handle.join();
    }

    #[test]
    fn memory_limit_enforces_64kib_floor_and_parent_cap() {
        assert_eq!(memory_limit_bytes(0.0, Some(64 * MIB)), Some(64 * MIB));
        assert_eq!(memory_limit_bytes(f64::NAN, Some(64 * MIB)), Some(64 * MIB));
        assert_eq!(
            memory_limit_bytes(f64::INFINITY, Some(64 * MIB)),
            Some(64 * MIB)
        );
        assert_eq!(memory_limit_bytes(-1.0, None), None);
        assert_eq!(memory_limit_bytes(64.0, None), Some(64 * MIB));
        assert_eq!(memory_limit_bytes(0.001, None), Some(KIB64));
        assert_eq!(memory_limit_bytes(0.001, Some(32 * 1024)), Some(KIB64));
        assert_eq!(memory_limit_bytes(32.0, Some(64 * MIB)), Some(32 * MIB));
        assert_eq!(memory_limit_bytes(128.0, Some(64 * MIB)), Some(64 * MIB));
        assert_eq!(memory_limit_bytes(f64::MAX, Some(64 * MIB)), Some(64 * MIB));
        assert_eq!(memory_limit_bytes(1.9, None), Some(1_992_294));
    }

    #[test]
    fn diagnostic_truncation_respects_bounds() {
        assert_eq!(truncate_diagnostic("short", MAX_ERROR_NAME_BYTES), "short");
        let long_msg = "a".repeat(MAX_ERROR_MESSAGE_BYTES + 100);
        let cut = truncate_diagnostic(&long_msg, MAX_ERROR_MESSAGE_BYTES);
        assert_eq!(cut.len(), MAX_ERROR_MESSAGE_BYTES);
        assert!(cut.ends_with("...[truncated]"));
        let long_stack = "b".repeat(MAX_ERROR_STACK_BYTES + 50);
        assert!(
            truncate_diagnostic(&long_stack, MAX_ERROR_STACK_BYTES).len() <= MAX_ERROR_STACK_BYTES
        );
    }

    #[test]
    fn data_url_decodes_percent_escapes_without_form_plus_rules() {
        assert_eq!(
            decode_data_url("data:text/javascript,globalThis.answer%20%3D%2042%3B").unwrap(),
            "globalThis.answer = 42;"
        );
        assert_eq!(decode_data_url("data:text/javascript,1+1").unwrap(), "1+1");
        assert!(decode_data_url("data:text/javascript,1%2").is_err());
        assert!(decode_data_url("data:text/javascript,1%zz").is_err());
        assert!(decode_data_url("not-a-data-url").is_err());
    }

    #[test]
    fn data_url_decodes_bounded_base64() {
        assert_eq!(
            decode_data_url("data:text/javascript;base64,Z2xvYmFsVGhpcy5hbnN3ZXIgPSA0Mjs=")
                .unwrap(),
            "globalThis.answer = 42;"
        );
        assert_eq!(
            decode_data_url("data:text/javascript;BASE64,Z2xvYmFsVGhpcy5hbnN3ZXIgPSA0Mjs=")
                .unwrap(),
            "globalThis.answer = 42;"
        );
        assert!(decode_data_url("data:text/javascript;base64,not base64!").is_err());
        assert!(decode_data_url("data:text/javascript;base64,/w==").is_err());
    }

    #[test]
    fn tree_port_ceiling_is_enforced_and_reclaimed_on_close() {
        let host = Arc::new(WorkerHost::new(WorkerPolicy::root(
            None,
            None,
            None,
            None,
            true,
            false,
            WorkerEntryPolicy::local(),
            Vec::new(),
        )));
        let mut created = Vec::new();
        {
            let mut table = host.lock_ports();
            for _ in 0..(super::MAX_TREE_PORTS / 2) {
                created.push(table.create_channel(1, false).expect("within port cap"));
            }
            assert!(
                table.create_channel(1, false).is_none(),
                "exceeding MAX_TREE_PORTS must fail cleanly"
            );
            assert!(
                table.create_worker_channel(2, 1).is_none(),
                "worker channel creation must also enforce MAX_TREE_PORTS"
            );
        }
        let first_pair = created[0];
        drop(host.close_port_pair(first_pair.0));
        let mut table = host.lock_ports();
        assert!(
            table.create_channel(1, false).is_some(),
            "closing a channel must free capacity under MAX_TREE_PORTS"
        );
    }

    #[test]
    fn discarding_unclaimed_grants_reclaims_both_peers_and_unread_bytes() {
        let host = Arc::new(WorkerHost::new(WorkerPolicy::root(
            None,
            None,
            None,
            None,
            true,
            false,
            WorkerEntryPolicy::local(),
            Vec::new(),
        )));
        let (sender_r, grant_p1, grant_p2, p1, p2) = {
            let mut table = host.lock_ports();
            let (s, r) = table.create_channel(1, true).unwrap();
            table.ports.get_mut(&r).unwrap().owner = 2;
            let (p1, p2) = table.create_channel(1, false).unwrap();
            // Queue large unread payload on both endpoints before transferring both.
            let payload = "unread-data-".repeat(256);
            post_wire(&mut table, 1, p1, payload.clone(), &[], &mut Vec::new()).unwrap();
            post_wire(&mut table, 1, p2, payload, &[], &mut Vec::new()).unwrap();
            let out = post_wire(
                &mut table,
                1,
                s,
                "{\"v\":1}".to_owned(),
                &[p1, p2],
                &mut Vec::new(),
            )
            .unwrap();
            assert_eq!(out.issued_grants.len(), 2);
            (
                r,
                out.issued_grants[0].clone(),
                out.issued_grants[1].clone(),
                p1,
                p2,
            )
        };
        let _ = sender_r;
        // Isolate 2 drops the message / refuses decode without claiming grants.
        host.retire_discarded_grants(Some(2), vec![grant_p1, grant_p2]);
        let table = host.lock_ports();
        assert!(!table.ports.contains_key(&p1));
        assert!(!table.ports.contains_key(&p2));
        assert!(table.grants.is_empty());
        let retained_transferred_bytes: usize = [p1, p2]
            .into_iter()
            .filter_map(|id| table.ports.get(&id).map(|p| p.bytes))
            .sum();
        assert_eq!(retained_transferred_bytes, 0);
    }

    #[test]
    fn post_wire_preserves_waiter_when_grant_table_ceiling_rejects_mint() {
        let mut table = PortTable::default();
        let (s, r) = table.create_channel(1, true).unwrap();
        table.ports.get_mut(&r).unwrap().owner = 2;
        let (x, _) = table.create_channel(1, true).unwrap();
        let reactor = Rc::new(RefCell::new(crate::reactor::HostReactor::new(false)));
        table
            .ports
            .get_mut(&r)
            .unwrap()
            .waiters
            .push_back(super::HostWaiter {
                op_id: 99,
                isolate_id: 2,
                reactor_id: reactor.borrow().id(),
                port_generation: 1,
                completions: reactor.borrow().completions_handle(),
            });
        // Fill grant table to MAX_TOTAL_PORT_GRANTS so transfer post fails.
        for i in 0..super::MAX_TOTAL_PORT_GRANTS {
            table.grants.insert(
                format!("dummy-{i}"),
                super::PortTransferGrant {
                    port_id: x,
                    generation: 1,
                    target_isolate: 2,
                },
            );
        }
        assert!(matches!(
            post_wire(&mut table, 1, s, "{}".to_owned(), &[x], &mut Vec::new()),
            Err(PostFailure::QueueFull)
        ));
        assert_eq!(
            table.ports.get(&r).unwrap().waiters.len(),
            1,
            "failed post must preserve live waiter"
        );
        assert_eq!(table.ports.get(&x).unwrap().owner, 1);
    }

    #[test]
    fn post_wire_defers_closed_waiters_even_when_returning_queue_full() {
        let mut table = PortTable::default();
        let (s, r) = table.create_channel(1, true).unwrap();
        table.ports.get_mut(&r).unwrap().owner = 2;

        let mut closed_reactor = crate::reactor::HostReactor::new(false);
        let closed_completions = closed_reactor.completions_handle();
        closed_reactor.shutdown_and_clear();

        let full_completions = Arc::new(crate::reactor::CompletionQueue::new());
        let res = full_completions
            .try_reserve(crate::reactor::MAX_COMPLETION_QUEUE_BYTES)
            .expect("reserve full completion queue");

        {
            let waiters = &mut table.ports.get_mut(&r).unwrap().waiters;
            waiters.push_back(super::HostWaiter {
                op_id: 1,
                isolate_id: 2,
                reactor_id: closed_reactor.id(),
                port_generation: 1,
                completions: closed_completions,
            });
            waiters.push_back(super::HostWaiter {
                op_id: 2,
                isolate_id: 2,
                reactor_id: 99,
                port_generation: 1,
                completions: Arc::clone(&full_completions),
            });
        }

        let mut deferred = Vec::new();
        assert!(matches!(
            post_wire(&mut table, 1, s, "{}".to_owned(), &[], &mut deferred),
            Err(PostFailure::QueueFull)
        ));
        assert_eq!(
            deferred.len(),
            1,
            "closed waiter must be returned to caller deferred_waiters on QueueFull error"
        );
        assert_eq!(deferred[0].op_id, 1);
        assert_eq!(table.ports.get(&r).unwrap().waiters.len(), 1);
        assert_eq!(table.ports.get(&r).unwrap().waiters[0].op_id, 2);
        drop(res);
    }

    #[test]
    fn caller_is_confined_fails_closed_on_empty_forged_and_deep_stacks() {
        let policy = crate::npm_cjs::NpmCjsPolicy::new(
            #[cfg(feature = "npm")]
            None,
            None,
        );
        policy.set_local_cjs_loaded_for_test();

        // R2 C2: decisions run over native script names, never text.
        assert!(super::caller_is_confined_with_policy(
            Some(&policy),
            &[],
            false
        ));
        assert!(super::caller_is_confined_with_policy(
            Some(&policy),
            &["<vaeljs:node>".to_owned()],
            false
        ));
        let benign = vec!["file:///app/index.mjs".to_owned()];
        assert!(!super::caller_is_confined_with_policy(
            Some(&policy),
            &benign,
            false
        ));
        // Truncation at the native cap fails closed under confinement.
        assert!(super::caller_is_confined_with_policy(
            Some(&policy),
            &benign,
            true
        ));
        // ANY untrusted/confined frame below a benign trampoline denies.
        assert!(super::caller_is_confined_with_policy(
            Some(&policy),
            &["file:///app/index.mjs".to_owned(), "<input>".to_owned(),],
            false
        ));
        assert!(super::caller_is_confined_with_policy(
            Some(&policy),
            &["<eval>".to_owned()],
            false
        ));
        assert!(super::caller_is_confined_with_policy(
            Some(&policy),
            &[
                "node:internal/worker".to_owned(),
                "<vaeljs:npm-cjs>".to_owned()
            ],
            false
        ));
        let deep = vec!["file:///app/index.mjs".to_owned(); 64];
        assert!(!super::caller_is_confined_with_policy(
            Some(&policy),
            &deep,
            false
        ));
        assert!(super::caller_is_confined_with_policy(
            Some(&policy),
            &deep,
            true
        ));
        assert!(!super::caller_is_confined_with_policy(None, &benign, true));
        assert!(!super::caller_is_confined_with_policy(None, &deep, true));

        // NVM-06: CJS wrappers compiled under their real filename are
        // recorded in `loaded_cjs`; that membership alone (no local/npm
        // flag, no `npm://`) must confine the caller and fail closed.
        let loaded_only = crate::npm_cjs::NpmCjsPolicy::new(
            #[cfg(feature = "npm")]
            None,
            None,
        );
        loaded_only
            .require_esm
            .note_cjs_module(r"C:\app\helper.cjs");
        assert!(super::caller_is_confined_with_policy(
            Some(&loaded_only),
            &[r"C:\app\helper.cjs".to_owned()],
            false
        ));
        assert!(super::caller_is_confined_with_policy(
            Some(&loaded_only),
            &[r"\\?\C:\app\helper.cjs".to_owned()],
            false
        ));
        assert!(!super::caller_is_confined_with_policy(
            Some(&loaded_only),
            &benign,
            false
        ));
        assert!(super::caller_is_confined_with_policy(
            Some(&loaded_only),
            &[],
            false
        ));
        assert!(super::caller_is_confined_with_policy(
            Some(&loaded_only),
            &benign,
            true
        ));

        policy.authorize_for_test(r"C:\app\entry.mjs");
        assert!(policy.is_authorized(r"\\?\C:\app\entry.mjs"));
        // Authorization alone (e.g. an ESM entry that called
        // createRequire) does not confine the caller; confined CJS
        // bodies are identified by `<input>` / `loaded_cjs` frames.
        assert!(!super::caller_is_confined_with_policy(
            Some(&policy),
            &[r"\\?\C:\app\entry.mjs".to_owned()],
            false
        ));
        policy.authorize_for_test(r"\\?\D:\app\other.mjs");
        assert!(policy.is_authorized(r"D:\app\other.mjs"));
        assert!(policy.is_authorized(r"\\?\D:\app\other.mjs"));
        assert!(!policy.is_authorized(r"C:\app\other.mjs"));
        policy.authorize_for_test(r"\\?\UNC\server\share\entry.mjs");
        assert!(!policy.is_authorized(r"\\server\share\entry.mjs"));
        assert!(policy.is_authorized(r"\\?\UNC\server\share\entry.mjs"));
    }

    #[test]
    fn esm_caller_spawns_worker_after_loading_confined_cjs() {
        // NWT-09 (Lite): loading a confined CJS module must not poison
        // later spawns from ESM (sync or deferred); spawns from inside
        // the CJS module itself stay denied.
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("helper.cjs"),
            r#"
            const { Worker } = require("node:worker_threads");
            exports.value = 42;
            exports.trySpawn = () => {
                try {
                    new Worker("1 + 1", { eval: true });
                    return "spawned";
                } catch (error) {
                    return error && error.code ? error.code : String(error);
                }
            };
            // R2 C1/C2 (Lite): native-frame confinement must deny the
            // ESM trampoline and the forged-stack-line function name.
            exports.spawnViaEsm = (spawnFn) => {
                try { spawnFn(); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            const spoof = () => {
                try { new Worker("1 + 1", { eval: true }); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            Object.defineProperty(spoof, "name", {
                value: "f (file:///ok.mjs:1:1)\n    at g",
            });
            exports.trySpawnSpoofedName = spoof;
            // R3 C2 (Lite): C trampoline frames (map/apply/call) report
            // no script name; the walk must skip them, not stop there.
            exports.spawnViaMap = (spawnFn) => {
                try { [0].map(spawnFn); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            exports.spawnViaReflectApply = (spawnFn) => {
                try { Reflect.apply(spawnFn, null, []); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            exports.spawnViaCall = (spawnFn) => {
                try { spawnFn.call(null); return "spawned"; }
                catch (error) { return error && error.code ? error.code : String(error); }
            };
            // R4 H1 (Lite): 250 nested Reflect.apply C frames pad the
            // native stack with None script names past the old
            // 128+64 probe window, hiding this confined caller.
            exports.spawnViaPaddedReflectApply = (spawnFn) => {
                try {
                    let a = [spawnFn, null, []];
                    for (let i = 0; i < 250; i += 1) a = [Reflect.apply, null, a];
                    Reflect.apply(Reflect.apply, null, a);
                    return "spawned";
                } catch (error) { return error && error.code ? error.code : String(error); }
            };
            // Parameterized padding depth: 140 frames may already
            // overflow the default 1 MiB debug C stack on macOS/
            // Windows before spawnFn runs (see main140 below); the
            // 250-frame run uses an explicitly sized thread and a
            // 7 MiB stack (see the host test below).
            exports.spawnViaPaddedReflectApplyN = (spawnFn, count) => {
                try {
                    let a = [spawnFn, null, []];
                    for (let i = 0; i < count; i += 1) a = [Reflect.apply, null, a];
                    Reflect.apply(Reflect.apply, null, a);
                    return "spawned";
                } catch (error) { return error && error.code ? error.code : String(error); }
            };
            "#,
        )
        .expect("write helper cjs");
        let main = dir.path().join("main.mjs");
        std::fs::write(
            &main,
            r#"
            import { Worker } from "node:worker_threads";
            import { createRequire } from "node:module";
            const requireFn = createRequire(import.meta.url);
            const helper = requireFn("./helper.cjs");
            if (helper.value !== 42) throw new Error("helper.cjs did not load");
            const fromCjs = helper.trySpawn();
            if (fromCjs !== "ERR_ACCESS_DENIED") {
                throw new Error("confined CJS spawn not denied: " + fromCjs);
            }
            const viaEsm = helper.spawnViaEsm(() => new Worker("1 + 1", { eval: true }));
            if (viaEsm !== "ERR_ACCESS_DENIED") {
                throw new Error("ESM trampoline spawn not denied: " + viaEsm);
            }
            const spoofed = helper.trySpawnSpoofedName();
            if (spoofed !== "ERR_ACCESS_DENIED") {
                throw new Error("spoofed-name spawn not denied: " + spoofed);
            }
            const trampolineSpawn = () => new Worker("1 + 1", { eval: true });
            const viaMap = helper.spawnViaMap(trampolineSpawn);
            if (viaMap !== "ERR_ACCESS_DENIED") {
                throw new Error("[0].map trampoline spawn not denied: " + viaMap);
            }
            const viaReflect = helper.spawnViaReflectApply(trampolineSpawn);
            if (viaReflect !== "ERR_ACCESS_DENIED") {
                throw new Error("Reflect.apply trampoline spawn not denied: " + viaReflect);
            }
            const viaCall = helper.spawnViaCall(trampolineSpawn);
            if (viaCall !== "ERR_ACCESS_DENIED") {
                throw new Error(".call trampoline spawn not denied: " + viaCall);
            }
            // R3 C2: 130-frame ESM recursion from confined CJS probes
            // past the 128-frame cap and stays denied.
            const dive = (n) => {
                if (n > 0) return dive(n - 1);
                return helper.spawnViaEsm(() => new Worker("1 + 1", { eval: true }));
            };
            const viaDeep = dive(130);
            if (viaDeep !== "ERR_ACCESS_DENIED") {
                throw new Error("deep ESM recursion spawn not denied: " + viaDeep);
            }
            // R4 H1: 250 nested Reflect.apply C frames must not hide
            // the confined caller past the native probe window.
            const viaPadded = helper.spawnViaPaddedReflectApply(trampolineSpawn);
            if (viaPadded !== "ERR_ACCESS_DENIED") {
                throw new Error("padded Reflect.apply spawn not denied: " + viaPadded);
            }
            const workerSource = `
                import { parentPort } from "node:worker_threads";
                parentPort.postMessage("alive");
                parentPort.close();
            `;
            const first = new Worker(workerSource, { eval: true });
            const firstMessage = await new Promise((resolve, reject) => {
                first.once("message", resolve);
                first.once("error", reject);
            });
            if (firstMessage !== "alive") throw new Error("bad first worker message");
            const firstCode = await new Promise((resolve) => first.once("exit", resolve));
            if (firstCode !== 0) throw new Error(`first worker exit ${firstCode}`);
            await new Promise((resolve) => setTimeout(resolve, 5));
            const second = new Worker(workerSource, { eval: true });
            const secondCode = await new Promise((resolve) => second.once("exit", resolve));
            if (secondCode !== 0) throw new Error(`second worker exit ${secondCode}`);
            "#,
        )
        .expect("write main mjs");
        // Default 1 MiB stack: 140 nested Reflect.apply frames are
        // past MAX_STACK_FRAMES = 128 and must never spawn. On Linux
        // they reach the spawn and stay denied; on macOS/Windows
        // debug builds QuickJS may reject the recursion with a
        // RangeError before `new Worker` can execute -- either way
        // the spawn must not happen (`viaPadded140 !== "spawned"`).
        let main140 = dir.path().join("main140.mjs");
        std::fs::write(
            &main140,
            r#"
            import { Worker } from "node:worker_threads";
            import { createRequire } from "node:module";
            const requireFn = createRequire(import.meta.url);
            const helper = requireFn("./helper.cjs");
            if (helper.value !== 42) throw new Error("helper.cjs did not load");
            let reachedSpawn = false;
            const trampolineSpawn = () => { reachedSpawn = true; return new Worker("1 + 1", { eval: true }); };
            const viaPadded140 = helper.spawnViaPaddedReflectApplyN(trampolineSpawn, 140);
            if (reachedSpawn) {
                if (viaPadded140 !== "ERR_ACCESS_DENIED") {
                    throw new Error("140-frame padded Reflect.apply spawn not denied: " + viaPadded140);
                }
            } else if (!String(viaPadded140).startsWith("RangeError:")) {
                throw new Error("140-frame padded Reflect.apply spawn not denied: " + viaPadded140);
            }
            "#,
        )
        .expect("write main140 mjs");
        let mut runtime140 = crate::Runtime::with_options(
            crate::RuntimeOptions::new()
                .with_local_cjs_root(dir.path())
                .with_node_compat(true)
                .with_worker_host(true),
        )
        .expect("esm+cjs runtime (default stack)");
        runtime140
            .run_file(&main140)
            .expect("140-frame padded spawn denied under default stack");
        drop(runtime140);
        // 250 nested Reflect.apply C frames overflow the default
        // 1 MiB debug C stack on macOS/Windows before reaching the
        // spawn, and default OS test threads have smaller stacks
        // there than on Linux. On Windows MSVC debug builds they
        // also overflow an 8 MiB OS stack / 4 MiB QuickJS stack.
        // Run the full scenario on an explicit 16 MiB-stack thread
        // with a 7 MiB max stack size (still <= 8 MiB, so the
        // extended probe runs) so all 250 real frames actually
        // execute `new Worker` and stay denied on Linux, macOS, and
        // Windows alike.
        let local_root = dir.path().to_owned();
        let handle = std::thread::Builder::new()
            .name("wt-confined-250".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let mut runtime = crate::Runtime::with_options(
                    crate::RuntimeOptions::new()
                        .with_local_cjs_root(local_root)
                        .with_node_compat(true)
                        .with_worker_host(true)
                        .with_max_stack_size(7 * 1024 * 1024),
                )
                .expect("esm+cjs runtime");
                runtime
                    .run_file(&main)
                    .expect("ESM spawns after confined CJS load must succeed");
            })
            .expect("spawn wt-confined-250 thread");
        handle
            .join()
            .unwrap_or_else(|p| std::panic::resume_unwind(p));
    }

    #[test]
    fn worker_inherits_stdout_sink_and_force_tty() {
        // NWT-01 (Lite): worker output stays inside the embedder's
        // captured sinks, including the forced-TTY policy.
        let dir = tempfile::tempdir().expect("tempdir");
        let main = dir.path().join("main.mjs");
        std::fs::write(
            &main,
            r#"
            import { Worker } from "node:worker_threads";
            import process from "node:process";
            const worker = new Worker(`
                import { parentPort } from "node:worker_threads";
                import process from "node:process";
                console.log("marker-from-worker");
                parentPort.postMessage(process.stdout.isTTY === true);
                parentPort.close();
            `, { eval: true });
            const isTty = await new Promise((resolve, reject) => {
                worker.once("message", resolve);
                worker.once("error", reject);
            });
            if (isTty !== true) throw new Error("worker did not inherit force_tty");
            const code = await new Promise((resolve) => worker.once("exit", resolve));
            if (code !== 0) throw new Error(`worker exit ${code}`);
            "#,
        )
        .expect("write main");
        let sink = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        let mut runtime = crate::Runtime::with_options(
            crate::RuntimeOptions::new()
                .with_node_compat(true)
                .with_worker_host(true)
                .with_stdout(std::sync::Arc::clone(&sink))
                .with_force_tty(true),
        )
        .expect("sink runtime");
        runtime.run_file(&main).expect("worker io sink inheritance");
        let captured = sink.lock().unwrap_or_else(|err| err.into_inner());
        let text = String::from_utf8_lossy(&captured);
        assert!(
            text.contains("marker-from-worker"),
            "worker console output bypassed the embedder sink: {text:?}"
        );
    }

    #[test]
    fn command_and_event_queues_enforce_byte_bounds() {
        let event_q = super::WorkerEventQueue::new();
        let big_event = WorkerEvent::Message {
            thread_id: 1,
            value: vaeljs_node_core::worker_threads::WorkerValue::String(
                "a".repeat(super::MAX_QUEUED_BYTES + 1),
            ),
        };
        assert!(matches!(
            event_q.try_push(big_event),
            Err(super::WorkerBridgeError::EventQueueFull)
        ));

        let cmd_q = super::WorkerCommandQueue::new();
        let big_cmd = vaeljs_node_core::worker_threads::WorkerCommand::Message(
            vaeljs_node_core::worker_threads::PortMessage {
                value: vaeljs_node_core::worker_threads::WorkerValue::String(
                    "b".repeat(super::MAX_QUEUED_BYTES + 1),
                ),
                transferred_ports: Vec::new(),
            },
        );
        assert!(matches!(
            cmd_q.try_send(big_cmd),
            Err(super::WorkerBridgeError::CommandQueueFull)
        ));

        let mut deep = vaeljs_node_core::worker_threads::WorkerValue::Null;
        for _ in 0..(vaeljs_node_core::worker_threads::MAX_WORKER_VALUE_DEPTH * 2) {
            deep = vaeljs_node_core::worker_threads::WorkerValue::Array(vec![deep]);
        }
        assert!(matches!(
            event_q.try_push(WorkerEvent::Message {
                thread_id: 1,
                value: deep.clone(),
            }),
            Err(super::WorkerBridgeError::EventQueueFull)
        ));
        assert!(matches!(
            cmd_q.try_send(vaeljs_node_core::worker_threads::WorkerCommand::Message(
                vaeljs_node_core::worker_threads::PortMessage {
                    value: deep,
                    transferred_ports: Vec::new(),
                },
            )),
            Err(super::WorkerBridgeError::CommandQueueFull)
        ));
    }

    #[test]
    fn tree_queued_byte_pool_enforces_64mib_cap_and_recovers() {
        let host = Arc::new(WorkerHost::new(WorkerPolicy::root(
            None,
            None,
            None,
            None,
            true,
            false,
            WorkerEntryPolicy::local(),
            Vec::new(),
        )));
        let chunk = "x".repeat(super::MAX_QUEUED_WIRE_BYTES);
        let small = "y".repeat(1024);

        let ((s1, r1), (s2, r2), (s3, _r3), (s4, _r4), (s5, _r5)) = {
            let mut table = host.lock_ports();
            let c1 = table.create_channel(1, false).unwrap();
            let c2 = table.create_channel(2, false).unwrap();
            let c3 = table.create_channel(3, false).unwrap();
            let c4 = table.create_channel(4, false).unwrap();
            let c5 = table.create_channel(5, false).unwrap();
            post_wire(&mut table, 1, c1.0, chunk.clone(), &[], &mut Vec::new())
                .expect("channel 1 within 64 MiB");
            post_wire(&mut table, 2, c2.0, chunk.clone(), &[], &mut Vec::new())
                .expect("channel 2 within 64 MiB");
            post_wire(&mut table, 3, c3.0, chunk.clone(), &[], &mut Vec::new())
                .expect("channel 3 within 64 MiB");
            post_wire(&mut table, 4, c4.0, chunk, &[], &mut Vec::new())
                .expect("channel 4 hits exact 64 MiB");
            assert_eq!(table.total_queued_bytes, super::MAX_TREE_QUEUED_BYTES);
            assert!(
                matches!(
                    post_wire(&mut table, 5, c5.0, small.clone(), &[], &mut Vec::new()),
                    Err(PostFailure::QueueFull)
                ),
                "5th channel must be rejected once tree pool hits 64 MiB"
            );
            (c1, c2, c3, c4, c5)
        };

        // 1) Dequeue subtracts accurately and restores headroom.
        {
            let mut table = host.lock_ports();
            let super::PortTable {
                ports,
                total_queued_bytes,
                ..
            } = &mut *table;
            let popped = super::pop_wire(ports.get_mut(&r1).unwrap(), total_queued_bytes)
                .expect("queued delivery on r1");
            assert_eq!(popped.wire.len(), super::MAX_QUEUED_WIRE_BYTES);
            assert_eq!(*total_queued_bytes, 3 * super::MAX_QUEUED_WIRE_BYTES);
            post_wire(&mut table, 5, s5, small.clone(), &[], &mut Vec::new())
                .expect("freed after pop_wire");
            assert_eq!(
                table.total_queued_bytes,
                3 * super::MAX_QUEUED_WIRE_BYTES + small.len()
            );
        }

        // 2) Close subtracts unpumped unread bytes accurately.
        drop(host.close_port_pair(s2));
        assert_eq!(
            host.lock_ports().total_queued_bytes,
            2 * super::MAX_QUEUED_WIRE_BYTES + small.len()
        );
        let _ = r2;

        // 3) Isolate sweep subtracts owned unread bytes accurately.
        host.sweep_isolate_ports(3);
        assert_eq!(
            host.lock_ports().total_queued_bytes,
            super::MAX_QUEUED_WIRE_BYTES + small.len()
        );

        // 4) Unclaimed grant retirement subtracts unread bytes on reclaimed endpoints.
        let grant_token = {
            let mut table = host.lock_ports();
            let (t_src, t_dst) = table.create_channel(6, false).unwrap();
            table.ports.get_mut(&t_dst).unwrap().owner = 7;
            let (orphan, orphan_peer) = table.create_channel(6, false).unwrap();
            let _ = orphan_peer;
            let _ = s1;
            let extra = "z".repeat(4096);
            post_wire(&mut table, 6, orphan_peer, extra, &[], &mut Vec::new()).unwrap();
            assert_eq!(
                table.total_queued_bytes,
                super::MAX_QUEUED_WIRE_BYTES + small.len() + 4096
            );
            let out = post_wire(
                &mut table,
                6,
                t_src,
                "{}".to_owned(),
                &[orphan],
                &mut Vec::new(),
            )
            .unwrap();
            (out.issued_grants[0].clone(), t_dst)
        };
        let (grant_token, t_dst) = grant_token;
        host.retire_discarded_grants(Some(7), vec![grant_token]);
        {
            let mut table = host.lock_ports();
            let grant_msg_bytes = table.ports.get(&t_dst).unwrap().bytes;
            assert!(grant_msg_bytes > 0);
            let expected: usize = table.ports.values().map(|p| p.bytes).sum();
            assert_eq!(table.total_queued_bytes, expected);
            assert_eq!(
                table.total_queued_bytes,
                super::MAX_QUEUED_WIRE_BYTES + small.len() + grant_msg_bytes
            );
            let super::PortTable {
                ports,
                total_queued_bytes,
                ..
            } = &mut *table;
            let _ = super::pop_wire(ports.get_mut(&t_dst).unwrap(), total_queued_bytes);
            assert_eq!(
                *total_queued_bytes,
                super::MAX_QUEUED_WIRE_BYTES + small.len()
            );
        }
        let _ = s3;
        let _ = s4;
    }

    #[test]
    fn concurrent_reactor_shutdown_with_pending_grant_guard_and_post_wire_does_not_deadlock() {
        let started = Instant::now();
        for _ in 0..64 {
            let host = Arc::new(WorkerHost::new(WorkerPolicy::root(
                None,
                None,
                None,
                None,
                true,
                false,
                WorkerEntryPolicy::local(),
                Vec::new(),
            )));
            let mut reactor = crate::reactor::HostReactor::new(false);
            let completions = reactor.completions_handle();
            let (transferred, s2) = {
                let mut table = host.lock_ports();
                let (s1, r1) = table.create_channel(1, true).unwrap();
                table.ports.get_mut(&r1).unwrap().owner = 2;
                let (transferred, _peer) = table.create_channel(1, false).unwrap();
                table
                    .ports
                    .get_mut(&r1)
                    .unwrap()
                    .waiters
                    .push_back(super::HostWaiter {
                        op_id: 1,
                        isolate_id: 2,
                        reactor_id: reactor.id(),
                        port_generation: 1,
                        completions: Arc::clone(&completions),
                    });
                let out = post_wire(
                    &mut table,
                    1,
                    s1,
                    "{\"t\":\"p\",\"v\":0}".to_owned(),
                    &[transferred],
                    &mut Vec::new(),
                )
                .expect("direct delivery with grant");
                let (reservation, op_id, receiver_iso, delivery) =
                    out.direct.expect("waiter must receive direct delivery");
                drop(table);
                reservation.commit(
                    op_id,
                    super::delivery_converter(&host.ports, receiver_iso, Some(delivery)),
                );
                let mut table = host.lock_ports();
                let (s2, r2) = table.create_channel(1, true).unwrap();
                table.ports.get_mut(&r2).unwrap().owner = 2;
                table
                    .ports
                    .get_mut(&r2)
                    .unwrap()
                    .waiters
                    .push_back(super::HostWaiter {
                        op_id: 2,
                        isolate_id: 2,
                        reactor_id: reactor.id(),
                        port_generation: 1,
                        completions: Arc::clone(&completions),
                    });
                (transferred, s2)
            };

            let barrier = Arc::new(std::sync::Barrier::new(2));
            let host_bg = Arc::clone(&host);
            let barrier_bg = Arc::clone(&barrier);
            let bg = std::thread::spawn(move || {
                barrier_bg.wait();
                let mut deferred_waiters = Vec::new();
                let mut table = host_bg.lock_ports();
                let _ = post_wire(
                    &mut table,
                    1,
                    s2,
                    "{}".to_owned(),
                    &[],
                    &mut deferred_waiters,
                );
            });

            barrier.wait();
            reactor.shutdown_and_clear();
            bg.join().expect("concurrent post_wire thread");

            let table = host.lock_ports();
            assert!(
                !table.ports.contains_key(&transferred),
                "dropped GrantReclaimGuard must reclaim transferred endpoint after reactor unlock"
            );
            assert!(table.grants.is_empty());
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "concurrent shutdown + post_wire took too long: {:?}",
            started.elapsed()
        );
    }
}
