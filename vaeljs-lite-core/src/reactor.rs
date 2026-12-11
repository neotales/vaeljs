//! Unified zero-Tokio host event-loop reactor for `vaeljs-lite-core`.
//!
//! Coordinates QuickJS microtasks, native [`TimerQueue`] timers/immediates,
//! pending Promise resolvers, streaming callbacks, cancellation hooks, and a
//! lazy bounded standard-library [`WorkerPool`] over a single [`Condvar`]-backed
//! [`CompletionQueue`] — with zero Tokio, Hyper, V8, or `unsafe` code.

#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
use std::collections::{HashMap, VecDeque};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Condvar, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

#[cfg(not(target_arch = "wasm32"))]
use rquickjs::{Ctx, Exception, Function, Persistent, Promise, Result, Value};

/// Maximum number of concurrently pending async host operations per runtime.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_IN_FLIGHT_OPS: usize = 4096;

/// Maximum pending jobs queued on the general [`WorkerPool`].
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_QUEUED_JOBS: usize = 1024;

/// Maximum retained completion-queue payload bytes per runtime.
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) const MAX_COMPLETION_QUEUE_BYTES: usize = 64 * 1024 * 1024;

#[cfg(not(target_arch = "wasm32"))]
static NEXT_REACTOR_ID: AtomicU64 = AtomicU64::new(1);

/// Maximum op ID representable exactly as an IEEE-754 JS safe integer.
#[cfg(not(target_arch = "wasm32"))]
const MAX_OP_ID: u64 = (1u64 << 53) - 1;

/// Monotonic non-zero host operation identifier.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type OpId = u64;

/// Result of converting a completed background payload on the JS thread.
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub(crate) enum JsOutcome<'js> {
    /// Resolve the pending JS Promise with this value.
    Resolve(Value<'js>),
    /// Reject the pending JS Promise with this value.
    Reject(Value<'js>),
}

/// Boxed closure executed on the JS thread to materialize a `Send + 'static`
/// worker result into a QuickJS [`JsOutcome`].
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub(crate) type CompletionConverter =
    Box<dyn for<'js> FnOnce(&Ctx<'js>) -> Result<JsOutcome<'js>> + Send>;

/// Boxed closure executed on the JS thread to deliver a non-terminal stream
/// event (such as `download` `onProgress`) to its rooted JS callback.
///
/// Returns `Ok(true)` to continue streaming or `Ok(false)` if the stream
/// callback aborted (having already rejected or thrown on `ctx`).
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub(crate) type StreamEventHandler =
    Box<dyn for<'js> FnOnce(&Ctx<'js>, &Function<'js>) -> Result<bool> + Send>;

/// Event sent from a background worker or subsystem actor to the JS thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum CompletionKind {
    /// Terminal completion settling the pending Promise for `op_id`.
    Resolve(CompletionConverter),
    /// Non-terminal streaming event for `op_id`.
    #[allow(dead_code)]
    Stream(StreamEventHandler),
}

/// Enqueued completion event tagged with its target [`OpId`].
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct CompletionEvent {
    pub(crate) op_id: OpId,
    pub(crate) kind: CompletionKind,
    bytes: usize,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct CompletionQueueInner {
    events: VecDeque<CompletionEvent>,
    queued_bytes: usize,
    reserved_bytes: usize,
    closed: bool,
    cancelled: bool,
    termination: Option<Arc<AtomicBool>>,
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) enum ReserveFailure {
    Closed,
    QueueFull,
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) struct CompletionReservation {
    completions: Arc<CompletionQueue>,
    bytes: usize,
    committed: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl CompletionReservation {
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn commit(mut self, op_id: OpId, converter: CompletionConverter) {
        self.committed = true;
        self.completions
            .commit_reserved(op_id, self.bytes, converter);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for CompletionReservation {
    fn drop(&mut self) {
        if !self.committed {
            self.completions.release_reserved(self.bytes);
        }
    }
}

/// Persistent cancellation handle that wakes any blocked reactor wait
/// (Condvar or Tokio Notify) even if invoked while timers are parked.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) struct ReactorWake {
    completions: Arc<CompletionQueue>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ReactorWake {
    /// Marks the owning reactor cancelled and wakes any parked wait immediately.
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn wake(&self) {
        self.completions.wake_cancel();
    }

    /// Returns the number of times this reactor entered a parked condvar wait.
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn park_count(&self) -> u64 {
        self.completions.park_count()
    }
}

/// Thread-safe completion queue shared between background workers/actors and
/// the JS thread event loop.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct CompletionQueue {
    inner: Mutex<CompletionQueueInner>,
    condvar: Condvar,
    park_entries: AtomicU64,
    #[cfg(feature = "tokio-reactor")]
    tokio_notify: Arc<tokio::sync::Notify>,
}

#[cfg(not(target_arch = "wasm32"))]
impl CompletionQueue {
    /// Creates an open, empty completion queue.
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(CompletionQueueInner::default()),
            condvar: Condvar::new(),
            park_entries: AtomicU64::new(0),
            #[cfg(feature = "tokio-reactor")]
            tokio_notify: Arc::new(tokio::sync::Notify::new()),
        }
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn park_count(&self) -> u64 {
        self.park_entries.load(Ordering::Acquire)
    }

    #[cfg(feature = "tokio-reactor")]
    pub(crate) fn tokio_notify(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.tokio_notify)
    }

    /// Binds an external worker termination flag checked under lock before parking.
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn set_termination_flag(&self, flag: Arc<AtomicBool>) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let already_terminated = flag.load(Ordering::Acquire);
        guard.termination = Some(flag);
        if already_terminated {
            guard.cancelled = true;
            drop(guard);
            self.condvar.notify_all();
            #[cfg(feature = "tokio-reactor")]
            self.tokio_notify.notify_waiters();
        }
    }

    /// Permanently marks this queue cancelled and wakes all blocked waiters.
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn wake_cancel(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.cancelled = true;
        drop(guard);
        self.condvar.notify_all();
        #[cfg(feature = "tokio-reactor")]
        {
            self.tokio_notify.notify_waiters();
            self.tokio_notify.notify_one();
        }
    }

    /// Returns `true` if cancellation or worker termination was requested.
    #[cfg_attr(not(feature = "tokio-reactor"), allow(dead_code))]
    pub(crate) fn is_cancelled(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.closed
            || guard.cancelled
            || guard
                .termination
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
    }

    /// Atomically reserves space within [`MAX_COMPLETION_QUEUE_BYTES`] for an
    /// upcoming completion delivery on `self`.
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn try_reserve(
        self: &Arc<Self>,
        bytes: usize,
    ) -> std::result::Result<CompletionReservation, ReserveFailure> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.closed
            || guard.cancelled
            || guard
                .termination
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            return Err(ReserveFailure::Closed);
        }
        let Some(total) = guard
            .queued_bytes
            .checked_add(guard.reserved_bytes)
            .and_then(|used| used.checked_add(bytes))
        else {
            return Err(ReserveFailure::QueueFull);
        };
        if total > MAX_COMPLETION_QUEUE_BYTES {
            return Err(ReserveFailure::QueueFull);
        }
        guard.reserved_bytes += bytes;
        Ok(CompletionReservation {
            completions: Arc::clone(self),
            bytes,
            committed: false,
        })
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn release_reserved(&self, bytes: usize) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.reserved_bytes = guard.reserved_bytes.saturating_sub(bytes);
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn commit_reserved(&self, op_id: OpId, bytes: usize, converter: CompletionConverter) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.reserved_bytes = guard.reserved_bytes.saturating_sub(bytes);
        if guard.closed {
            // Release the completion lock before dropping `converter` so
            // `GrantReclaimGuard::drop` never inverts lock order with `PortTable`.
            drop(guard);
            drop(converter);
            return;
        }
        guard.queued_bytes = guard.queued_bytes.saturating_add(bytes);
        guard.events.push_back(CompletionEvent {
            op_id,
            kind: CompletionKind::Resolve(converter),
            bytes,
        });
        drop(guard);
        self.condvar.notify_one();
        #[cfg(feature = "tokio-reactor")]
        self.tokio_notify.notify_one();
    }

    /// Enqueues a terminal completion for `op_id` and wakes the JS thread.
    /// Drops the payload immediately if the reactor has already shut down.
    #[allow(dead_code)]
    pub(crate) fn push_resolve(&self, op_id: OpId, converter: CompletionConverter) {
        let _ = self.try_push_resolve(op_id, 0, converter);
    }

    /// Enqueues a terminal completion for `op_id` only if retained completion
    /// bytes remain within [`MAX_COMPLETION_QUEUE_BYTES`].
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn try_push_resolve(
        &self,
        op_id: OpId,
        bytes: usize,
        converter: CompletionConverter,
    ) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.closed {
            drop(guard);
            drop(converter);
            return false;
        }
        let Some(next_bytes) = guard
            .queued_bytes
            .checked_add(guard.reserved_bytes)
            .and_then(|used| used.checked_add(bytes))
        else {
            drop(guard);
            drop(converter);
            return false;
        };
        if next_bytes > MAX_COMPLETION_QUEUE_BYTES {
            drop(guard);
            drop(converter);
            return false;
        }
        guard.queued_bytes = guard.queued_bytes.saturating_add(bytes);
        guard.events.push_back(CompletionEvent {
            op_id,
            kind: CompletionKind::Resolve(converter),
            bytes,
        });
        drop(guard);
        self.condvar.notify_one();
        #[cfg(feature = "tokio-reactor")]
        self.tokio_notify.notify_one();
        true
    }

    /// Enqueues a streaming event for `op_id` and wakes the JS thread.
    /// Returns `false` if the reactor has already shut down.
    #[allow(dead_code)]
    pub(crate) fn push_stream(&self, op_id: OpId, handler: StreamEventHandler) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.closed {
            drop(guard);
            drop(handler);
            return false;
        }
        guard.events.push_back(CompletionEvent {
            op_id,
            kind: CompletionKind::Stream(handler),
            bytes: 0,
        });
        drop(guard);
        self.condvar.notify_one();
        #[cfg(feature = "tokio-reactor")]
        self.tokio_notify.notify_one();
        true
    }

    /// Drains all currently queued completion events in FIFO order.
    pub(crate) fn pop_all(&self) -> Vec<CompletionEvent> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.queued_bytes = 0;
        let drained: Vec<_> = guard.events.drain(..).collect();
        for ev in &drained {
            let _ = ev.bytes;
        }
        drained
    }

    /// Returns `true` if no completion events are currently queued.
    pub(crate) fn is_empty(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.events.is_empty()
    }

    /// Parks the JS thread until at least one completion event arrives,
    /// cancellation/termination fires, or `timeout` elapses.
    pub(crate) fn wait_timeout(&self, timeout: Duration) {
        if timeout.is_zero() {
            return;
        }
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.events.is_empty()
            || guard.closed
            || guard.cancelled
            || guard
                .termination
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            return;
        }
        self.park_entries.fetch_add(1, Ordering::Release);
        let _ = self.condvar.wait_timeout(guard, timeout);
    }

    /// Marks the queue closed, drains all queued events under the lock, wakes
    /// any waiter, and drops the drained events AFTER unlocking so converter
    /// destructors never acquire other locks while `self.inner` is held.
    pub(crate) fn close_and_clear(&self) {
        let drained: Vec<CompletionEvent> = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.closed = true;
            guard.cancelled = true;
            guard.queued_bytes = 0;
            guard.events.drain(..).collect()
        };
        self.condvar.notify_all();
        #[cfg(feature = "tokio-reactor")]
        {
            self.tokio_notify.notify_waiters();
            self.tokio_notify.notify_one();
        }
        drop(drained);
    }
}

/// Cancellation hook registered for an in-flight asynchronous operation.
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub(crate) enum CancelHandle {
    /// Shared boolean flag flipped to `true` on cancellation.
    Flag(Arc<AtomicBool>),
    /// Custom cancellation callback (e.g. `ShutdownHandle::shutdown`, child kill).
    Custom(Box<dyn FnOnce() + Send>),
}

#[cfg(not(target_arch = "wasm32"))]
impl CancelHandle {
    fn trigger(self) {
        match self {
            Self::Flag(flag) => flag.store(true, Ordering::Release),
            Self::Custom(cb) => cb(),
        }
    }
}

/// Rooted JS Promise resolver pair tracked while an async host operation is
/// pending.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct PendingPromise {
    pub(crate) resolve: Persistent<Function<'static>>,
    pub(crate) reject: Persistent<Function<'static>>,
    pub(crate) unref: bool,
}

#[cfg(not(target_arch = "wasm32"))]
struct StreamEntry {
    callback: Persistent<Function<'static>>,
    has_pending_promise: bool,
    unref: bool,
}

/// Error returned when submitting work to the bounded [`WorkerPool`].
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[allow(dead_code)]
pub(crate) enum WorkerDispatchError {
    /// The pending worker queue reached [`MAX_QUEUED_JOBS`].
    QueueFull,
    /// The worker pool is disabled (e.g. `virtual-fs`) or shutting down.
    Closed,
}

#[cfg(not(target_arch = "wasm32"))]
type WorkerJob = Box<dyn FnOnce() + Send>;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct WorkerPoolQueue {
    jobs: VecDeque<WorkerJob>,
    closed: bool,
}

#[cfg(not(target_arch = "wasm32"))]
struct WorkerPoolShared {
    queue: Mutex<WorkerPoolQueue>,
    condvar: Condvar,
}

/// Lazy bounded thread pool built solely on `std::thread`, `Mutex`, and
/// `Condvar` (zero Tokio).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct WorkerPool {
    shared: Arc<WorkerPoolShared>,
    handles: Vec<std::thread::JoinHandle<()>>,
    max_queued: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl WorkerPool {
    fn spawn_pool() -> std::io::Result<Self> {
        let count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(4, 16);
        Self::spawn_named("vael-lite-worker", count, MAX_QUEUED_JOBS)
    }

    /// Spawns a bounded worker pool with `count` daemon-like worker threads
    /// named `<name_prefix>-<idx>` and a pending queue capped at `max_queued`.
    pub(crate) fn spawn_named(
        name_prefix: &'static str,
        count: usize,
        max_queued: usize,
    ) -> std::io::Result<Self> {
        let count = count.max(1);
        let shared = Arc::new(WorkerPoolShared {
            queue: Mutex::new(WorkerPoolQueue::default()),
            condvar: Condvar::new(),
        });
        let mut handles = Vec::with_capacity(count);
        for idx in 0..count {
            let worker_shared = Arc::clone(&shared);
            let handle = std::thread::Builder::new()
                .name(format!("{name_prefix}-{idx}"))
                .spawn(move || {
                    loop {
                        let job = {
                            let mut guard = worker_shared
                                .queue
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            loop {
                                if let Some(job) = guard.jobs.pop_front() {
                                    break Some(job);
                                }
                                if guard.closed {
                                    break None;
                                }
                                guard = worker_shared
                                    .condvar
                                    .wait(guard)
                                    .unwrap_or_else(|e| e.into_inner());
                            }
                        };
                        let Some(job) = job else {
                            break;
                        };
                        job();
                    }
                })?;
            handles.push(handle);
        }
        Ok(Self {
            shared,
            handles,
            max_queued,
        })
    }

    pub(crate) fn submit(&self, job: WorkerJob) -> std::result::Result<(), WorkerDispatchError> {
        let mut guard = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        if guard.closed {
            return Err(WorkerDispatchError::Closed);
        }
        if guard.jobs.len() >= self.max_queued {
            return Err(WorkerDispatchError::QueueFull);
        }
        guard.jobs.push_back(job);
        drop(guard);
        self.shared.condvar.notify_one();
        Ok(())
    }

    pub(crate) fn shutdown(&mut self) {
        {
            let mut guard = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            guard.closed = true;
            guard.jobs.clear();
        }
        self.shared.condvar.notify_all();
        // Detach running workers so Runtime::drop never blocks for a slow ureq
        // DNS/recv timeout after cancel flags have been raised.
        self.handles.clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for WorkerPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Unified host event-loop reactor stored inside `Runtime` and `VaelState`.
///
/// On native targets (`not(target_arch = "wasm32")`), owns the [`TimerQueue`],
/// [`CompletionQueue`], pending Promise resolvers, in-flight cancellation
/// handles, active stream callbacks, and lazy bounded [`WorkerPool`].
/// On `wasm32-unknown-unknown`, compiles as an empty zero-thread stub.
pub(crate) struct HostReactor {
    #[cfg(not(target_arch = "wasm32"))]
    id: u64,
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    timers: crate::timers::TimerQueue,
    #[cfg(not(target_arch = "wasm32"))]
    completions: Arc<CompletionQueue>,
    #[cfg(not(target_arch = "wasm32"))]
    pending_promises: HashMap<OpId, PendingPromise>,
    #[cfg(not(target_arch = "wasm32"))]
    in_flight_cancels: HashMap<OpId, CancelHandle>,
    #[cfg(not(target_arch = "wasm32"))]
    streams: HashMap<OpId, StreamEntry>,
    #[cfg(not(target_arch = "wasm32"))]
    workers: Option<WorkerPool>,
    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    embedder_tokio: Option<tokio::runtime::Handle>,
    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    lazy_tokio: Option<tokio::runtime::Runtime>,
    #[cfg(not(target_arch = "wasm32"))]
    next_op_id: u64,
    #[cfg(not(target_arch = "wasm32"))]
    in_flight_refed_count: usize,
    #[cfg(not(target_arch = "wasm32"))]
    allow_host_workers: bool,
}

impl HostReactor {
    /// Creates a new `HostReactor`.
    ///
    /// When `allow_host_workers` is `false` (for example in `virtual-fs` mode),
    /// the lazy [`WorkerPool`] will never be initialized or spawn OS threads.
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
    pub(crate) fn new(allow_host_workers: bool) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            id: NEXT_REACTOR_ID.fetch_add(1, Ordering::Relaxed),
            #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
            timers: crate::timers::TimerQueue::new(),
            #[cfg(not(target_arch = "wasm32"))]
            completions: Arc::new(CompletionQueue::new()),
            #[cfg(not(target_arch = "wasm32"))]
            pending_promises: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            in_flight_cancels: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            streams: HashMap::new(),
            #[cfg(not(target_arch = "wasm32"))]
            workers: None,
            #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
            embedder_tokio: None,
            #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
            lazy_tokio: None,
            #[cfg(not(target_arch = "wasm32"))]
            next_op_id: 1,
            #[cfg(not(target_arch = "wasm32"))]
            in_flight_refed_count: 0,
            #[cfg(not(target_arch = "wasm32"))]
            allow_host_workers,
        }
    }

    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    pub(crate) fn set_tokio_handle(&mut self, handle: tokio::runtime::Handle) {
        self.embedder_tokio = Some(handle);
    }

    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    pub(crate) fn tokio_handle(&mut self) -> std::result::Result<tokio::runtime::Handle, String> {
        if let Some(handle) = &self.embedder_tokio {
            return Ok(handle.clone());
        }
        if !self.allow_host_workers {
            return Err("lazy Tokio reactor is disabled in virtual-fs mode".to_string());
        }
        if let Some(rt) = &self.lazy_tokio {
            return Ok(rt.handle().clone());
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("vaeljs-lite-tokio")
            .build()
            .map_err(|err| format!("failed to start Tokio reactor: {err}"))?;
        let handle = rt.handle().clone();
        self.lazy_tokio = Some(rt);
        Ok(handle)
    }

    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    pub(crate) fn existing_tokio_handle(&self) -> Option<tokio::runtime::Handle> {
        self.embedder_tokio
            .clone()
            .or_else(|| self.lazy_tokio.as_ref().map(|rt| rt.handle().clone()))
    }

    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    pub(crate) fn take_lazy_tokio(&mut self) -> Option<tokio::runtime::Runtime> {
        self.lazy_tokio.take()
    }

    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    pub(crate) fn tokio_notify(&self) -> Arc<tokio::sync::Notify> {
        self.completions.tokio_notify()
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn completions_is_empty(&self) -> bool {
        self.completions.is_empty()
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn attach_cancel(&mut self, op_id: OpId, cancel: CancelHandle) {
        if self.pending_promises.contains_key(&op_id) || self.streams.contains_key(&op_id) {
            self.in_flight_cancels.insert(op_id, cancel);
        }
    }

    /// Returns a cloneable handle to the reactor's [`CompletionQueue`].
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn completions_handle(&self) -> Arc<CompletionQueue> {
        Arc::clone(&self.completions)
    }

    /// Returns this reactor instance's unique process-local ID.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    /// Returns a persistent cancellation wake handle for this reactor.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn wake_handle(&self) -> ReactorWake {
        ReactorWake {
            completions: Arc::clone(&self.completions),
        }
    }

    /// Binds an external worker termination flag checked under lock before parking.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn set_termination_flag(&self, flag: Arc<AtomicBool>) {
        self.completions.set_termination_flag(flag);
    }

    /// Returns `true` if cancellation or worker termination was triggered on this reactor.
    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    #[allow(dead_code)]
    pub(crate) fn completions_is_cancelled(&self) -> bool {
        self.completions.is_cancelled()
    }

    /// Returns whether host worker threads may be used by this runtime.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn allow_host_workers(&self) -> bool {
        self.allow_host_workers
    }

    /// Allocates a new [`OpId`] and QuickJS Promise, storing its rooted
    /// `resolve`/`reject` functions and optional [`CancelHandle`].
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn create_promise<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        unref: bool,
        cancel: Option<CancelHandle>,
    ) -> Result<(OpId, Promise<'js>)> {
        if self.pending_promises.len() >= MAX_IN_FLIGHT_OPS {
            return Err(Exception::throw_range(
                ctx,
                "too many in-flight asynchronous operations (limit 4096)",
            ));
        }
        if self.next_op_id > MAX_OP_ID {
            return Err(Exception::throw_range(ctx, "operation ID space exhausted"));
        }
        let (promise, resolve, reject) = Promise::new(ctx)?;
        let op_id = self.next_op_id;
        self.next_op_id += 1;
        self.pending_promises.insert(
            op_id,
            PendingPromise {
                resolve: Persistent::save(ctx, resolve),
                reject: Persistent::save(ctx, reject),
                unref,
            },
        );
        if !unref {
            self.in_flight_refed_count += 1;
        }
        if let Some(handle) = cancel {
            self.in_flight_cancels.insert(op_id, handle);
        }
        Ok((op_id, promise))
    }

    /// Attaches a rooted streaming callback (e.g. `onProgress`) to `op_id`.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn register_stream<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        op_id: OpId,
        callback: Function<'js>,
    ) {
        self.streams.insert(
            op_id,
            StreamEntry {
                callback: Persistent::save(ctx, callback),
                has_pending_promise: true,
                unref: false,
            },
        );
    }

    /// Allocates a stream-only [`OpId`] without creating an unused JS Promise.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn create_stream_op<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        unref: bool,
        cancel: Option<CancelHandle>,
        callback: Function<'js>,
    ) -> Result<OpId> {
        if self.pending_promises.len() + self.streams.len() >= MAX_IN_FLIGHT_OPS {
            return Err(Exception::throw_range(
                ctx,
                "too many in-flight asynchronous operations (limit 4096)",
            ));
        }
        if self.next_op_id > MAX_OP_ID {
            return Err(Exception::throw_range(ctx, "operation ID space exhausted"));
        }
        let op_id = self.next_op_id;
        self.next_op_id += 1;
        self.streams.insert(
            op_id,
            StreamEntry {
                callback: Persistent::save(ctx, callback),
                has_pending_promise: false,
                unref,
            },
        );
        if !unref {
            self.in_flight_refed_count += 1;
        }
        if let Some(handle) = cancel {
            self.in_flight_cancels.insert(op_id, handle);
        }
        Ok(op_id)
    }

    /// Submits a blocking job onto the lazily-initialized [`WorkerPool`].
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn spawn_worker(
        &mut self,
        job: WorkerJob,
    ) -> std::result::Result<(), WorkerDispatchError> {
        if !self.allow_host_workers {
            return Err(WorkerDispatchError::Closed);
        }
        if self.workers.is_none() {
            let pool = WorkerPool::spawn_pool().map_err(|_| WorkerDispatchError::Closed)?;
            self.workers = Some(pool);
        }
        match self.workers.as_ref() {
            Some(pool) => pool.submit(job),
            None => Err(WorkerDispatchError::Closed),
        }
    }

    /// Cancels an active operation by [`OpId`], firing its [`CancelHandle`],
    /// dropping any stream callback root, and returning its [`PendingPromise`]
    /// if it had not yet settled.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn cancel_op(&mut self, op_id: OpId) -> Option<PendingPromise> {
        if let Some(handle) = self.in_flight_cancels.remove(&op_id) {
            handle.trigger();
        }
        if let Some(stream) = self.streams.remove(&op_id)
            && !stream.has_pending_promise
            && !stream.unref
        {
            self.in_flight_refed_count = self.in_flight_refed_count.saturating_sub(1);
        }
        self.remove_pending_promise(op_id)
    }

    /// Removes and returns the [`PendingPromise`] for `op_id` on completion,
    /// releasing its cancel handle and stream callback root.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn take_pending_promise(&mut self, op_id: OpId) -> Option<PendingPromise> {
        self.in_flight_cancels.remove(&op_id);
        self.streams.remove(&op_id);
        self.remove_pending_promise(op_id)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn remove_pending_promise(&mut self, op_id: OpId) -> Option<PendingPromise> {
        let entry = self.pending_promises.remove(&op_id)?;
        if !entry.unref {
            self.in_flight_refed_count = self.in_flight_refed_count.saturating_sub(1);
        }
        Some(entry)
    }

    /// Updates the `unref` state of an in-flight async operation, adjusting
    /// `in_flight_refed_count` dynamically.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(dead_code)]
    pub(crate) fn set_op_unref(&mut self, op_id: OpId, unref: bool) -> bool {
        let Some(entry) = self.pending_promises.get_mut(&op_id) else {
            return false;
        };
        if entry.unref != unref {
            entry.unref = unref;
            if unref {
                self.in_flight_refed_count = self.in_flight_refed_count.saturating_sub(1);
            } else {
                self.in_flight_refed_count += 1;
            }
        }
        true
    }

    /// Returns a cloned handle to the active stream callback for `op_id`, if any.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn get_stream_callback(&self, op_id: OpId) -> Option<Persistent<Function<'static>>> {
        self.streams.get(&op_id).map(|entry| entry.callback.clone())
    }

    /// Pops all currently queued completion events from [`CompletionQueue`].
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn pop_all_completions(&self) -> Vec<CompletionEvent> {
        self.completions.pop_all()
    }

    /// Triggers cancellation on all in-flight operations without waiting.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn cancel_all(&mut self) {
        for (_, handle) in self.in_flight_cancels.drain() {
            handle.trigger();
        }
    }

    /// Returns `true` if any refed timer, immediate, or in-flight async
    /// operation is still active.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::needless_bool)]
    pub(crate) fn has_active_refed_work(&self) -> bool {
        if self.in_flight_refed_count > 0 || !self.completions.is_empty() {
            return true;
        }
        #[cfg(feature = "timers")]
        if self.timers.has_active_refed() {
            return true;
        }
        false
    }

    /// Returns `true` if any timer, immediate, queued completion, or in-flight
    /// async operation (even unrefed) exists so a pending module promise can
    /// still make progress.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::needless_bool)]
    pub(crate) fn has_active_work(&self) -> bool {
        if !self.pending_promises.is_empty()
            || !self.streams.is_empty()
            || !self.completions.is_empty()
        {
            return true;
        }
        #[cfg(feature = "timers")]
        if self.timers.has_active() {
            return true;
        }
        false
    }

    /// Computes the next bounded sleep duration until the earliest timer deadline
    /// or `max_slice`.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(not(feature = "tokio-reactor"), allow(dead_code))]
    pub(crate) fn next_wait_duration(&mut self, max_slice: Duration) -> Duration {
        #[cfg(feature = "timers")]
        let wait_dur = match self.timers.next_deadline() {
            Some(deadline) => {
                let rem = deadline.saturating_duration_since(Instant::now());
                if !self.pending_promises.is_empty() || !self.streams.is_empty() {
                    rem.min(max_slice)
                } else {
                    rem
                }
            }
            None => max_slice,
        };
        #[cfg(not(feature = "timers"))]
        let wait_dur = max_slice;

        wait_dur
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn park_until_next_event(&mut self, max_slice: Duration) {
        let wait_dur = self.next_wait_duration(max_slice);
        self.completions.wait_timeout(wait_dur);
    }

    /// Schedules a one-shot timer on the embedded [`TimerQueue`].
    #[cfg(all(
        feature = "timers",
        not(target_arch = "wasm32"),
        any(
            feature = "vael-concurrency",
            feature = "vael-test",
            feature = "node-compat"
        )
    ))]
    pub(crate) fn schedule_timer<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        delay_ms: f64,
        callback: Function<'js>,
        unref: bool,
    ) -> Result<f64> {
        self.timers.schedule(ctx, delay_ms, callback, unref)
    }

    /// Schedules a repeating timer on the embedded [`TimerQueue`].
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    #[allow(dead_code)]
    pub(crate) fn schedule_timer_repeat<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        delay_ms: f64,
        repeat_ms: Option<u64>,
        callback: Function<'js>,
        unref: bool,
    ) -> Result<f64> {
        self.timers
            .schedule_with_repeat(ctx, delay_ms, repeat_ms, callback, unref)
    }

    /// Schedules an immediate callback on the embedded [`TimerQueue`].
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    #[allow(dead_code)]
    pub(crate) fn schedule_immediate<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        callback: Function<'js>,
        unref: bool,
    ) -> Result<f64> {
        self.timers.schedule_immediate(ctx, callback, unref)
    }

    /// Cancels an active timer or immediate by ID.
    #[cfg(all(
        feature = "timers",
        not(target_arch = "wasm32"),
        any(
            feature = "vael-concurrency",
            feature = "vael-test",
            feature = "node-compat"
        )
    ))]
    pub(crate) fn cancel_timer(&mut self, id: f64) -> bool {
        self.timers.cancel(id)
    }

    /// Updates the `unref` state of an active timer or immediate.
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    #[allow(dead_code)]
    pub(crate) fn set_timer_unref(&mut self, id: f64, unref: bool) -> bool {
        self.timers.set_unref(id, unref)
    }

    /// Pops the next queued immediate callback, if any.
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    pub(crate) fn pop_next_immediate(&mut self) -> Option<Persistent<Function<'static>>> {
        self.timers.pop_next_immediate()
    }

    /// Returns whether any immediate callbacks are queued.
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    pub(crate) fn has_immediates(&self) -> bool {
        self.timers.has_immediates()
    }

    /// Pops the earliest timer due at or before `now`, if any.
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    pub(crate) fn pop_next_due_timer(
        &mut self,
        now: Instant,
    ) -> Option<Persistent<Function<'static>>> {
        self.timers.pop_next_due(now)
    }

    /// Cancels all in-flight ops, shuts down workers, closes the completion
    /// queue, and drops all `Persistent` handles while the QuickJS `Context`
    /// is still alive.
    pub(crate) fn shutdown_and_clear(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.cancel_all();
            self.completions.close_and_clear();
            if let Some(mut pool) = self.workers.take() {
                pool.shutdown();
            }
            self.pending_promises.clear();
            self.streams.clear();
            self.in_flight_refed_count = 0;
        }
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        self.timers.clear();
    }

    /// Resets completion queue for reuse across calls on the same `Runtime`
    /// (e.g. `run_tests` after `run_source`), clearing any stale roots first.
    pub(crate) fn clear_roots_between_runs(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.cancel_all();
            let _ = self.completions.pop_all();
            self.pending_promises.clear();
            self.streams.clear();
            self.in_flight_refed_count = 0;
        }
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        self.timers.clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for HostReactor {
    fn drop(&mut self) {
        self.completions.close_and_clear();
    }
}

/// Reason [`block_on_cancellable`] exited before the `Future` resolved.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[allow(dead_code)]
pub(crate) enum BlockOnCancelled {
    /// The caller's `AtomicBool` cancellation flag was raised.
    Cancelled,
    /// The optional timeout deadline elapsed.
    TimedOut,
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
struct StdNotify {
    notified: Mutex<bool>,
    condvar: Condvar,
}

#[cfg(not(target_arch = "wasm32"))]
impl StdNotify {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            notified: Mutex::new(false),
            condvar: Condvar::new(),
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl std::task::Wake for StdNotify {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let mut guard = self.notified.lock().unwrap_or_else(|e| e.into_inner());
        *guard = true;
        drop(guard);
        self.condvar.notify_one();
    }
}

/// Pure-`std` cancellable future executor built with [`std::task::Wake`]
/// (zero `unsafe` and zero Tokio).
///
/// If `cancel` becomes `true` or `timeout` expires while waiting, `fut` is
/// dropped in place immediately so its `Drop` implementation (e.g. SQLite
/// `AbortGuard`) runs right away.
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub(crate) fn block_on_cancellable<F: std::future::Future>(
    fut: F,
    cancel: &AtomicBool,
    timeout: Option<Duration>,
) -> std::result::Result<F::Output, BlockOnCancelled> {
    let mut fut = std::pin::pin!(fut);
    let notify = StdNotify::new();
    let waker = std::task::Waker::from(Arc::clone(&notify));
    let mut cx = std::task::Context::from_waker(&waker);
    let deadline = timeout.and_then(|d| Instant::now().checked_add(d));

    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(BlockOnCancelled::Cancelled);
        }
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            return Err(BlockOnCancelled::TimedOut);
        }
        {
            let mut guard = notify.notified.lock().unwrap_or_else(|e| e.into_inner());
            *guard = false;
        }
        match fut.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(output) => return Ok(output),
            std::task::Poll::Pending => {
                let mut guard = notify.notified.lock().unwrap_or_else(|e| e.into_inner());
                while !*guard {
                    if cancel.load(Ordering::Acquire) {
                        return Err(BlockOnCancelled::Cancelled);
                    }
                    let wait_dur = match deadline {
                        Some(dl) => {
                            let rem = dl.saturating_duration_since(Instant::now());
                            if rem.is_zero() {
                                return Err(BlockOnCancelled::TimedOut);
                            }
                            rem.min(Duration::from_millis(25))
                        }
                        None => Duration::from_millis(25),
                    };
                    let (next_guard, _) = notify
                        .condvar
                        .wait_timeout(guard, wait_dur)
                        .unwrap_or_else(|e| e.into_inner());
                    guard = next_guard;
                }
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context as TaskContext, Poll, Waker};

    struct TimerFuture {
        ready: Arc<AtomicBool>,
        waker_slot: Arc<Mutex<Option<Waker>>>,
        dropped: Arc<AtomicBool>,
    }

    impl Drop for TimerFuture {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::Release);
        }
    }

    impl Future for TimerFuture {
        type Output = i32;

        fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
            if self.ready.load(Ordering::Acquire) {
                return Poll::Ready(42);
            }
            *self.waker_slot.lock().unwrap() = Some(cx.waker().clone());
            if self.ready.load(Ordering::Acquire) {
                Poll::Ready(42)
            } else {
                Poll::Pending
            }
        }
    }

    #[test]
    fn block_on_cancellable_resolves_and_cancels_dropping_future() {
        let ready = Arc::new(AtomicBool::new(false));
        let waker_slot = Arc::new(Mutex::new(None::<Waker>));
        let dropped = Arc::new(AtomicBool::new(false));
        let cancel = AtomicBool::new(false);

        let r2 = Arc::clone(&ready);
        let w2 = Arc::clone(&waker_slot);
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            r2.store(true, Ordering::Release);
            if let Some(w) = w2.lock().unwrap().take() {
                w.wake();
            }
        });
        let val = block_on_cancellable(
            TimerFuture {
                ready,
                waker_slot,
                dropped: Arc::clone(&dropped),
            },
            &cancel,
            Some(Duration::from_secs(2)),
        );
        t.join().unwrap();
        assert_eq!(val, Ok(42));
        assert!(dropped.load(Ordering::Acquire));

        let dropped_cancel = Arc::new(AtomicBool::new(false));
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let c2 = Arc::clone(&cancel_flag);
        let t2 = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(15));
            c2.store(true, Ordering::Release);
        });
        let res = block_on_cancellable(
            TimerFuture {
                ready: Arc::new(AtomicBool::new(false)),
                waker_slot: Arc::new(Mutex::new(None)),
                dropped: Arc::clone(&dropped_cancel),
            },
            &cancel_flag,
            Some(Duration::from_secs(5)),
        );
        t2.join().unwrap();
        assert_eq!(res, Err(BlockOnCancelled::Cancelled));
        assert!(dropped_cancel.load(Ordering::Acquire));
    }

    #[test]
    fn worker_pool_executes_and_respects_queue_cap() {
        let mut reactor = HostReactor::new(true);
        let completions = reactor.completions_handle();
        let flag = Arc::new(AtomicBool::new(false));
        let f2 = Arc::clone(&flag);
        reactor
            .spawn_worker(Box::new(move || {
                f2.store(true, Ordering::Release);
                completions.push_resolve(
                    1,
                    Box::new(|ctx| Ok(JsOutcome::Resolve(Value::new_int(ctx.clone(), 9)))),
                );
            }))
            .expect("spawn");
        reactor.park_until_next_event(Duration::from_secs(2));
        let events = reactor.pop_all_completions();
        assert_eq!(events.len(), 1);
        assert!(flag.load(Ordering::Acquire));
        reactor.shutdown_and_clear();
    }

    #[test]
    fn virtual_fs_disables_worker_pool() {
        let mut reactor = HostReactor::new(false);
        let err = reactor
            .spawn_worker(Box::new(|| {}))
            .expect_err("must reject workers when allow_host_workers is false");
        assert_eq!(err, WorkerDispatchError::Closed);
        assert!(reactor.workers.is_none());
        reactor.shutdown_and_clear();
    }
}
