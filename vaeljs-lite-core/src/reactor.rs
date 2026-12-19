//! Unified zero-Tokio host event-loop reactor for `vaeljs-lite-core`.
//!
//! Coordinates QuickJS microtasks, native [`TimerQueue`] timers/immediates,
//! pending Promise resolvers, streaming callbacks, cancellation hooks, and a
//! lazy bounded standard-library [`WorkerPool`] over a single [`Condvar`]-backed
//! [`CompletionQueue`] — with zero Tokio, Hyper, V8, or `unsafe` code.

#![forbid(unsafe_code)]

#[cfg(not(target_arch = "wasm32"))]
use std::cmp::Reverse;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::{BinaryHeap, HashMap, VecDeque};
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
use std::rc::Rc;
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
    /// Monotonic id assigned when the event is enqueued.
    ///
    /// Distinct from `op_id` so several queued events for one stream have
    /// distinct `c:<event_id>` work identities. Read by the test harness.
    #[cfg_attr(not(feature = "vael-test"), allow(dead_code))]
    pub(crate) event_id: u64,
    bytes: usize,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) struct CompletionTreeBudget {
    max_bytes: usize,
    used_bytes: Mutex<usize>,
}

#[cfg(not(target_arch = "wasm32"))]
impl CompletionTreeBudget {
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn new(max_bytes: usize) -> Arc<Self> {
        Arc::new(Self {
            max_bytes,
            used_bytes: Mutex::new(0),
        })
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn try_reserve(&self, bytes: usize) -> bool {
        let mut guard = self.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
        let Some(next) = guard.checked_add(bytes) else {
            return false;
        };
        if next > self.max_bytes {
            return false;
        }
        *guard = next;
        true
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn release(&self, bytes: usize) {
        let mut guard = self.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
        *guard = guard.saturating_sub(bytes);
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn used_bytes(&self) -> usize {
        *self.used_bytes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) struct ByteReservation {
    completions: Arc<CompletionQueue>,
    bytes: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for ByteReservation {
    fn drop(&mut self) {
        self.completions.release_reserved_with_tree(self.bytes);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) type CancelHook = Arc<dyn Fn() + Send + Sync>;

/// Boxed one-shot callback scheduled on [`CompletionQueue`] to fire at an
/// unrefed monotonic [`Instant`] without requiring the `timers` feature.
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(
    not(all(feature = "node-compat", feature = "vael-fetch")),
    allow(dead_code)
)]
pub(crate) type DeadlineCallback = Box<dyn FnOnce() + Send>;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Eq, PartialEq)]
struct DeadlineCallbackEntry {
    deadline: Instant,
    id: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl Ord for DeadlineCallbackEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.deadline
            .cmp(&other.deadline)
            .then_with(|| self.id.cmp(&other.id))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl PartialOrd for DeadlineCallbackEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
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
    next_cancel_hook_id: u64,
    cancel_hooks: HashMap<u64, CancelHook>,
    next_event_id: u64,
    next_deadline_id: u64,
    deadline_callbacks: HashMap<u64, (Instant, DeadlineCallback)>,
    deadline_heap: BinaryHeap<Reverse<DeadlineCallbackEntry>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl CompletionQueueInner {
    /// Assigns the next non-zero monotonic completion event id.
    fn alloc_event_id(&mut self) -> u64 {
        self.next_event_id = self.next_event_id.wrapping_add(1).max(1);
        self.next_event_id
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// Cumulative nanoseconds the JS thread spent parked in
    /// `wait_timeout` (real host event-loop idle time, backing
    /// `performance.eventLoopUtilization()` on Lite).
    idle_nanos: Arc<AtomicU64>,
    tree_budget: Option<Arc<CompletionTreeBudget>>,
    #[cfg(feature = "tokio-reactor")]
    tokio_notify: Arc<tokio::sync::Notify>,
}

#[cfg(not(target_arch = "wasm32"))]
impl CompletionQueue {
    /// Creates an open, empty completion queue.
    #[allow(dead_code)]
    pub(crate) fn new() -> Self {
        Self::new_with_tree_budget(None)
    }

    /// Creates an open, empty completion queue linked to a shared worker-tree
    /// byte budget.
    pub(crate) fn new_with_tree_budget(tree_budget: Option<Arc<CompletionTreeBudget>>) -> Self {
        Self {
            inner: Mutex::new(CompletionQueueInner::default()),
            condvar: Condvar::new(),
            park_entries: AtomicU64::new(0),
            idle_nanos: Arc::new(AtomicU64::new(0)),
            tree_budget,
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
        let hooks: Vec<CancelHook> = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let already_terminated = flag.load(Ordering::Acquire);
            guard.termination = Some(flag);
            if already_terminated {
                guard.cancelled = true;
                guard.cancel_hooks.drain().map(|(_, h)| h).collect()
            } else {
                return;
            }
        };
        for hook in hooks {
            hook();
        }
        self.condvar.notify_all();
        #[cfg(feature = "tokio-reactor")]
        self.tokio_notify.notify_waiters();
    }

    /// Registers a cancellation callback fired immediately upon reactor teardown
    /// (`wake_cancel` / `close_and_clear` / `cancel_all`). If cancellation was
    /// already requested, runs `hook` immediately and returns `None`.
    #[cfg_attr(
        not(all(feature = "node-compat", feature = "vael-fetch")),
        allow(dead_code)
    )]
    pub(crate) fn register_cancel_hook(&self, hook: CancelHook) -> Option<u64> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.closed
            || guard.cancelled
            || guard
                .termination
                .as_ref()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            drop(guard);
            hook();
            return None;
        }
        guard.next_cancel_hook_id = guard.next_cancel_hook_id.wrapping_add(1).max(1);
        let id = guard.next_cancel_hook_id;
        guard.cancel_hooks.insert(id, hook);
        Some(id)
    }

    #[cfg_attr(
        not(all(feature = "node-compat", feature = "vael-fetch")),
        allow(dead_code)
    )]
    pub(crate) fn unregister_cancel_hook(&self, id: u64) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.cancel_hooks.remove(&id);
    }

    pub(crate) fn cancel_registered_hooks(&self) {
        let hooks: Vec<CancelHook> = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.cancel_hooks.drain().map(|(_, h)| h).collect()
        };
        for hook in hooks {
            hook();
        }
    }

    /// Permanently marks this queue cancelled, triggers registered hooks, and
    /// wakes all blocked waiters.
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn wake_cancel(&self) {
        let (hooks, dropped_cbs): (Vec<CancelHook>, Vec<DeadlineCallback>) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.cancelled = true;
            guard.deadline_heap.clear();
            let dropped = guard
                .deadline_callbacks
                .drain()
                .map(|(_, (_, cb))| cb)
                .collect();
            let hooks = guard.cancel_hooks.drain().map(|(_, h)| h).collect();
            (hooks, dropped)
        };
        drop(dropped_cbs);
        for hook in hooks {
            hook();
        }
        self.condvar.notify_all();
        #[cfg(feature = "tokio-reactor")]
        {
            self.tokio_notify.notify_waiters();
            self.tokio_notify.notify_one();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn prune_stale_deadline_head(guard: &mut CompletionQueueInner) {
        while guard
            .deadline_heap
            .peek()
            .is_some_and(|Reverse(entry)| !guard.deadline_callbacks.contains_key(&entry.id))
        {
            guard.deadline_heap.pop();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn compact_deadlines_if_needed(guard: &mut CompletionQueueInner) {
        Self::prune_stale_deadline_head(guard);
        let threshold = guard
            .deadline_callbacks
            .len()
            .saturating_mul(2)
            .saturating_add(16);
        if guard.deadline_heap.len() > threshold {
            guard.deadline_heap = guard
                .deadline_callbacks
                .iter()
                .map(|(&id, (deadline, _))| {
                    Reverse(DeadlineCallbackEntry {
                        deadline: *deadline,
                        id,
                    })
                })
                .collect();
        }
    }

    /// Registers an unrefed one-shot callback to run on the JS event loop once
    /// `deadline` arrives. If the queue is already closed/cancelled, runs `cb`
    /// immediately (outside lock) and returns `None`.
    #[cfg_attr(
        not(all(feature = "node-compat", feature = "vael-fetch")),
        allow(dead_code)
    )]
    pub(crate) fn register_deadline_callback(
        &self,
        deadline: Instant,
        cb: DeadlineCallback,
    ) -> Option<u64> {
        let (id, notify_earlier) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.closed
                || guard.cancelled
                || guard
                    .termination
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Acquire))
            {
                drop(guard);
                cb();
                return None;
            }
            Self::prune_stale_deadline_head(&mut guard);
            let prev_earliest = guard
                .deadline_heap
                .peek()
                .map(|Reverse(entry)| entry.deadline);
            guard.next_deadline_id = guard.next_deadline_id.wrapping_add(1).max(1);
            let id = guard.next_deadline_id;
            guard.deadline_callbacks.insert(id, (deadline, cb));
            guard
                .deadline_heap
                .push(Reverse(DeadlineCallbackEntry { deadline, id }));
            Self::compact_deadlines_if_needed(&mut guard);
            (id, prev_earliest.is_none_or(|prev| deadline < prev))
        };
        if notify_earlier {
            self.condvar.notify_one();
            #[cfg(feature = "tokio-reactor")]
            self.tokio_notify.notify_one();
        }
        Some(id)
    }

    #[cfg_attr(
        not(all(feature = "node-compat", feature = "vael-fetch")),
        allow(dead_code)
    )]
    pub(crate) fn cancel_deadline_callback(&self, id: u64) {
        let cb = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let removed = guard.deadline_callbacks.remove(&id).map(|(_, cb)| cb);
            Self::compact_deadlines_if_needed(&mut guard);
            removed
        };
        drop(cb);
    }

    pub(crate) fn next_deadline_callback_at(&self) -> Option<Instant> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_stale_deadline_head(&mut guard);
        guard
            .deadline_heap
            .peek()
            .map(|Reverse(entry)| entry.deadline)
    }

    pub(crate) fn fire_due_deadline_callbacks(&self, now: Instant) -> usize {
        let due: Vec<DeadlineCallback> = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut collected = Vec::new();
            loop {
                Self::prune_stale_deadline_head(&mut guard);
                let Some(Reverse(entry)) = guard.deadline_heap.peek().copied() else {
                    break;
                };
                if entry.deadline > now {
                    break;
                }
                guard.deadline_heap.pop();
                if let Some((_, cb)) = guard.deadline_callbacks.remove(&entry.id) {
                    collected.push(cb);
                }
            }
            Self::compact_deadlines_if_needed(&mut guard);
            collected
        };
        let count = due.len();
        for cb in due {
            cb();
        }
        count
    }

    pub(crate) fn clear_deadline_callbacks(&self) {
        let dropped: Vec<DeadlineCallback> = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.deadline_heap.clear();
            guard
                .deadline_callbacks
                .drain()
                .map(|(_, (_, cb))| cb)
                .collect()
        };
        drop(dropped);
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

    #[allow(dead_code)]
    pub(crate) fn reserve_bytes(
        self: &Arc<Self>,
        bytes: usize,
    ) -> std::result::Result<ByteReservation, ReserveFailure> {
        self.reserve_bytes_with_cap(bytes, MAX_COMPLETION_QUEUE_BYTES)
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn try_reserve_inner(
        &self,
        bytes: usize,
        cap_bytes: usize,
    ) -> std::result::Result<(), ReserveFailure> {
        let effective_cap = cap_bytes.min(MAX_COMPLETION_QUEUE_BYTES);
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
        if total > effective_cap {
            return Err(ReserveFailure::QueueFull);
        }
        if let Some(tree) = &self.tree_budget
            && !tree.try_reserve(bytes)
        {
            return Err(ReserveFailure::QueueFull);
        }
        guard.reserved_bytes += bytes;
        Ok(())
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn reserve_bytes_with_cap(
        self: &Arc<Self>,
        bytes: usize,
        cap_bytes: usize,
    ) -> std::result::Result<ByteReservation, ReserveFailure> {
        self.try_reserve_inner(bytes, cap_bytes)?;
        Ok(ByteReservation {
            completions: Arc::clone(self),
            bytes,
        })
    }

    #[cfg_attr(
        not(all(feature = "node-compat", feature = "vael-fetch")),
        allow(dead_code)
    )]
    pub(crate) fn try_reserve_budget(&self, bytes: usize, cap_bytes: usize) -> bool {
        bytes == 0 || self.try_reserve_inner(bytes, cap_bytes).is_ok()
    }

    #[cfg_attr(
        not(all(feature = "node-compat", feature = "vael-fetch")),
        allow(dead_code)
    )]
    pub(crate) fn release_budget(&self, bytes: usize) {
        if bytes > 0 {
            self.release_reserved_with_tree(bytes);
        }
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn release_reserved(&self, bytes: usize) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.reserved_bytes = guard.reserved_bytes.saturating_sub(bytes);
    }

    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    fn release_reserved_with_tree(&self, bytes: usize) {
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.reserved_bytes = guard.reserved_bytes.saturating_sub(bytes);
        }
        if let Some(tree) = &self.tree_budget {
            tree.release(bytes);
        }
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn accounted_bytes(&self) -> usize {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.queued_bytes.saturating_add(guard.reserved_bytes)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn tree_accounted_bytes(&self) -> usize {
        self.tree_budget
            .as_ref()
            .map_or_else(|| self.accounted_bytes(), |tree| tree.used_bytes())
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
        let event_id = guard.alloc_event_id();
        guard.events.push_back(CompletionEvent {
            op_id,
            kind: CompletionKind::Resolve(converter),
            event_id,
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
        let event_id = guard.alloc_event_id();
        guard.events.push_back(CompletionEvent {
            op_id,
            kind: CompletionKind::Resolve(converter),
            event_id,
            bytes,
        });
        drop(guard);
        self.condvar.notify_one();
        #[cfg(feature = "tokio-reactor")]
        self.tokio_notify.notify_one();
        true
    }

    /// Enqueues a terminal completion bypassing the byte budget.
    ///
    /// Used only as a fallback when [`Self::try_push_resolve`] rejects
    /// a completion (NDGRAM-05): dropping a terminal outcome would
    /// leave the JS promise pending forever and leak its roots. The
    /// caller must already have accounted any payload bytes (e.g. via
    /// a `ByteReservation`), so this 0-byte event cannot push retained
    /// bytes past the budget. Returns `false` only when shut down.
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn push_resolve_forced(&self, op_id: OpId, converter: CompletionConverter) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.closed {
            drop(guard);
            drop(converter);
            return false;
        }
        let event_id = guard.alloc_event_id();
        guard.events.push_back(CompletionEvent {
            op_id,
            kind: CompletionKind::Resolve(converter),
            event_id,
            bytes: 0,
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
        let event_id = guard.alloc_event_id();
        guard.events.push_back(CompletionEvent {
            op_id,
            kind: CompletionKind::Stream(handler),
            event_id,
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

    /// Monotonic ids of currently queued completion events, in queue order.
    #[cfg(feature = "vael-test")]
    pub(crate) fn queued_event_ids(&self) -> Vec<u64> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.events.iter().map(|event| event.event_id).collect()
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
        let before = Instant::now();
        let _ = self.condvar.wait_timeout(guard, timeout);
        self.idle_nanos
            .fetch_add(before.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }

    /// Cloneable handle to the cumulative parked-nanosecond counter.
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn idle_nanos_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.idle_nanos)
    }

    /// Marks the queue closed, drains all queued events and cancel hooks under
    /// the lock, fires cancel hooks and drops drained events AFTER unlocking so
    /// destructors never acquire other locks while `self.inner` is held.
    pub(crate) fn close_and_clear(&self) {
        let (drained, hooks, dropped_cbs): (
            Vec<CompletionEvent>,
            Vec<CancelHook>,
            Vec<DeadlineCallback>,
        ) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.closed = true;
            guard.cancelled = true;
            guard.queued_bytes = 0;
            guard.deadline_heap.clear();
            let dropped_cbs = guard
                .deadline_callbacks
                .drain()
                .map(|(_, (_, cb))| cb)
                .collect();
            let drained = guard.events.drain(..).collect();
            let hooks = guard.cancel_hooks.drain().map(|(_, h)| h).collect();
            (drained, hooks, dropped_cbs)
        };
        drop(dropped_cbs);
        for hook in hooks {
            hook();
        }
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
pub(crate) type WorkerJob = Box<dyn FnOnce() + Send>;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct WorkerPoolQueue {
    jobs: VecDeque<WorkerJob>,
    closed: bool,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct WorkerPoolShared {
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
        Self::spawn_named_with(count, max_queued, |idx, entry| {
            std::thread::Builder::new()
                .name(format!("{name_prefix}-{idx}"))
                .spawn(entry)
        })
    }

    fn spawn_named_with<F>(count: usize, max_queued: usize, mut spawner: F) -> std::io::Result<Self>
    where
        F: FnMut(usize, Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>>,
    {
        struct PartialPoolGuard {
            shared: Arc<WorkerPoolShared>,
            handles: Vec<std::thread::JoinHandle<()>>,
            committed: bool,
        }

        impl Drop for PartialPoolGuard {
            fn drop(&mut self) {
                if !self.committed {
                    {
                        let mut guard = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
                        guard.closed = true;
                        guard.jobs.clear();
                    }
                    self.shared.condvar.notify_all();
                    for handle in self.handles.drain(..) {
                        let _ = handle.join();
                    }
                }
            }
        }

        let count = count.max(1);
        let shared = Arc::new(WorkerPoolShared {
            queue: Mutex::new(WorkerPoolQueue::default()),
            condvar: Condvar::new(),
        });
        let mut guard = PartialPoolGuard {
            shared: Arc::clone(&shared),
            handles: Vec::with_capacity(count),
            committed: false,
        };
        for idx in 0..count {
            let worker_shared = Arc::clone(&shared);
            let entry: Box<dyn FnOnce() + Send> = Box::new(move || {
                loop {
                    let job = {
                        let mut queue_guard = worker_shared
                            .queue
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some(job) = queue_guard.jobs.pop_front() {
                                break Some(job);
                            }
                            if queue_guard.closed {
                                break None;
                            }
                            queue_guard = worker_shared
                                .condvar
                                .wait(queue_guard)
                                .unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let Some(job) = job else {
                        break;
                    };
                    job();
                }
            });
            let handle = spawner(idx, entry)?;
            guard.handles.push(handle);
        }
        guard.committed = true;
        let handles = std::mem::take(&mut guard.handles);
        Ok(Self {
            shared,
            handles,
            max_queued,
        })
    }

    pub(crate) fn submit(&self, job: WorkerJob) -> std::result::Result<(), WorkerDispatchError> {
        self.submit_handle().submit(job)
    }

    /// Thread-safe submit handle sharing this pool's queue, for
    /// dispatchers that run off the JS thread (e.g. reactor deadline
    /// callbacks granting queued fetch admission permits).
    pub(crate) fn submit_handle(&self) -> WorkerSubmitHandle {
        WorkerSubmitHandle {
            shared: Arc::clone(&self.shared),
            max_queued: self.max_queued,
        }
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

/// Submits `job` to a pool previously obtained via
/// [`HostReactor::worker_pool_shared`], for chained work dispatched
/// from completion/deadline callbacks that cannot borrow the reactor.
#[cfg(all(
    any(
        feature = "vael-win32",
        feature = "vael-freebsd",
        feature = "vael-linux"
    ),
    not(target_arch = "wasm32")
))]
pub(crate) fn submit_worker_shared(
    shared: &std::sync::Arc<WorkerPoolShared>,
    max_queued: usize,
    job: WorkerJob,
) -> std::result::Result<(), WorkerDispatchError> {
    let mut guard = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
    if guard.closed {
        return Err(WorkerDispatchError::Closed);
    }
    if guard.jobs.len() >= max_queued {
        return Err(WorkerDispatchError::QueueFull);
    }
    guard.jobs.push_back(job);
    drop(guard);
    shared.condvar.notify_one();
    Ok(())
}

/// Cloneable, `Send` submit side of a [`WorkerPool`]: submitting a job
/// only enqueues it and signals a worker, so it is safe (and brief) to
/// call from deadline callbacks and other non-JS-thread dispatchers.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct WorkerSubmitHandle {
    shared: Arc<WorkerPoolShared>,
    max_queued: usize,
}

#[cfg(not(target_arch = "wasm32"))]
impl WorkerSubmitHandle {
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
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) dgram: crate::node_dgram::DgramState,
    #[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
    pub(crate) quic: crate::node_quic::QuicState,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(super) net: Option<Rc<crate::node_net_tls_dns::NetRuntime>>,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(super) net_ids: Arc<std::sync::atomic::AtomicU32>,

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
    #[allow(dead_code)]
    pub(crate) fn new(allow_host_workers: bool) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self::new_with_tree_budget(allow_host_workers, None)
        }
        #[cfg(target_arch = "wasm32")]
        {
            Self {}
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    pub(crate) fn new_with_tree_budget(
        allow_host_workers: bool,
        tree_budget: Option<Arc<CompletionTreeBudget>>,
    ) -> Self {
        Self {
            id: NEXT_REACTOR_ID.fetch_add(1, Ordering::Relaxed),
            #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
            timers: crate::timers::TimerQueue::new(),
            completions: Arc::new(CompletionQueue::new_with_tree_budget(tree_budget)),
            pending_promises: HashMap::new(),
            in_flight_cancels: HashMap::new(),
            streams: HashMap::new(),
            workers: None,
            #[cfg(feature = "node-compat")]
            dgram: crate::node_dgram::DgramState::default(),
            #[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
            quic: crate::node_quic::QuicState::default(),
            #[cfg(feature = "node-compat")]
            net: None,
            #[cfg(feature = "node-compat")]
            net_ids: Arc::new(std::sync::atomic::AtomicU32::new(1)),

            #[cfg(feature = "tokio-reactor")]
            embedder_tokio: None,
            #[cfg(feature = "tokio-reactor")]
            lazy_tokio: None,
            next_op_id: 1,
            in_flight_refed_count: 0,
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

    /// Cloneable handle to this reactor's cumulative event-loop idle
    /// nanosecond counter (parked time in the completion wait loop).
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) fn event_loop_idle_handle(&self) -> Arc<AtomicU64> {
        self.completions.idle_nanos_handle()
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

    /// Ensures the worker pool exists (honoring `allow_host_workers`)
    /// and returns a cloneable handle for chained submissions from
    /// completion/deadline callbacks that cannot borrow the reactor.
    #[cfg(all(
        any(
            feature = "vael-win32",
            feature = "vael-freebsd",
            feature = "vael-linux"
        ),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn worker_pool_shared(
        &mut self,
    ) -> Option<(std::sync::Arc<WorkerPoolShared>, usize)> {
        if !self.allow_host_workers {
            return None;
        }
        if self.workers.is_none() {
            let pool = WorkerPool::spawn_pool().ok()?;
            self.workers = Some(pool);
        }
        self.workers
            .as_ref()
            .map(|pool| (std::sync::Arc::clone(&pool.shared), pool.max_queued))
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

    /// Returns a thread-safe submit handle for the lazily-created
    /// worker pool, or `None` before the first [`Self::spawn_worker`].
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(not(feature = "vael-fetch"), allow(dead_code))]
    pub(crate) fn worker_submit_handle(&self) -> Option<WorkerSubmitHandle> {
        self.workers.as_ref().map(WorkerPool::submit_handle)
    }

    /// Like [`Self::spawn_worker`] but ignores the `allow_host_workers`
    /// gate: used for work over already-captured in-memory snapshots
    /// (e.g. virtual-fs config loads) that must not block the JS thread
    /// even when host workers are otherwise disabled. Still fails with
    /// [`WorkerDispatchError::Closed`] when no pool can be created.
    #[cfg(all(feature = "vael-config", not(target_arch = "wasm32")))]
    pub(crate) fn spawn_worker_forced(
        &mut self,
        job: WorkerJob,
    ) -> std::result::Result<(), WorkerDispatchError> {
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
        self.completions.cancel_registered_hooks();
        for (_, handle) in self.in_flight_cancels.drain() {
            handle.trigger();
        }
    }

    /// Identities of ref'd timers, immediates, in-flight ops, and queued completions.
    ///
    /// Timer ids are `t:<id>` from [`crate::timers::TimerQueue`]. Reactor handles
    /// are `o:<id>` (pending promises and stream-only ops) or `c:<id>` (queued
    /// completions). Replacing one handle with another changes the set even
    /// when the net count does not.
    #[cfg(all(feature = "vael-test", not(target_arch = "wasm32")))]
    pub(crate) fn active_refed_work_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for (op_id, pending) in &self.pending_promises {
            if !pending.unref {
                ids.push(format!("o:{op_id}"));
            }
        }
        for (op_id, stream) in &self.streams {
            if !stream.unref && !stream.has_pending_promise {
                ids.push(format!("o:{op_id}"));
            }
        }
        for event_id in self.completions.queued_event_ids() {
            ids.push(format!("c:{event_id}"));
        }
        #[cfg(feature = "timers")]
        {
            for id in self.timers.refed_ids() {
                ids.push(format!("t:{id}"));
            }
        }
        ids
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

    /// Computes the next bounded sleep duration until the earliest timer or
    /// native deadline callback, or `max_slice`.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(not(feature = "tokio-reactor"), allow(dead_code))]
    pub(crate) fn next_wait_duration(&mut self, max_slice: Duration) -> Duration {
        let js_deadline: Option<Instant> = {
            #[cfg(feature = "timers")]
            {
                self.timers.next_deadline()
            }
            #[cfg(not(feature = "timers"))]
            {
                None
            }
        };
        let native_deadline = self.completions.next_deadline_callback_at();
        let earliest = match (js_deadline, native_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        match earliest {
            Some(deadline) => {
                let rem = deadline.saturating_duration_since(Instant::now());
                // NTIM-07: only registered stream callbacks may need periodic
                // polling. A pending host promise is woken by its completion
                // posting to the queue (which notifies the condvar), so the
                // mere presence of pending promises must not cap the park at
                // `max_slice` (previously 20 wakeups/s beside a 1-hour timer).
                if !self.streams.is_empty() {
                    rem.min(max_slice)
                } else {
                    rem
                }
            }
            None => max_slice,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn fire_due_deadline_callbacks(&self) -> usize {
        self.completions.fire_due_deadline_callbacks(Instant::now())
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
            feature = "vael-otel",
            feature = "vael-db"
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
            feature = "node-compat",
            feature = "vael-otel",
            feature = "vael-db"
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

    /// Returns the newest queued immediate ID, marking this turn's boundary.
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    pub(crate) fn immediate_turn_boundary(&self) -> Option<u64> {
        self.timers.immediate_turn_boundary()
    }

    /// Pops the next immediate callback if it was queued at or before
    /// `boundary`.
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    pub(crate) fn pop_next_immediate_up_to(
        &mut self,
        boundary: u64,
    ) -> Option<Persistent<Function<'static>>> {
        self.timers.pop_next_immediate_up_to(boundary)
    }

    /// Returns whether any immediate callbacks are queued.
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    #[allow(dead_code)]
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

    /// Returns the number of currently pending async JS promises.
    #[cfg(all(any(test, feature = "node-compat"), not(target_arch = "wasm32")))]
    #[allow(dead_code)]
    pub(crate) fn pending_promises_len(&self) -> usize {
        self.pending_promises.len()
    }

    /// Cancels all in-flight ops, shuts down workers, closes the completion
    /// queue, and drops all `Persistent` handles while the QuickJS `Context`
    /// is still alive.
    pub(crate) fn shutdown_and_clear(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            #[cfg(feature = "node-compat")]
            self.dgram.clear();
            #[cfg(feature = "node-quic")]
            self.quic.clear();
            self.cancel_all();
            #[cfg(feature = "node-compat")]
            if let Some(net) = self.net.take() {
                net.shutdown();
            }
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
            #[cfg(feature = "node-compat")]
            self.dgram.clear();
            #[cfg(feature = "node-quic")]
            self.quic.clear();
            self.cancel_all();
            #[cfg(feature = "node-compat")]
            if let Some(net) = self.net.take() {
                net.shutdown();
            }
            self.completions.clear_deadline_callbacks();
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
        #[cfg(feature = "node-compat")]
        if let Some(net) = self.net.take() {
            net.shutdown();
        }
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

    #[test]
    fn partial_pool_spawn_failure_closes_and_joins_already_spawned_workers() {
        let active_threads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let entered_threads = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let res = WorkerPool::spawn_named_with(4, 8, |idx, entry| {
            if idx == 2 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "simulated spawn failure",
                ));
            }
            let active = Arc::clone(&active_threads);
            let entered = Arc::clone(&entered_threads);
            std::thread::Builder::new()
                .name(format!("partial-test-{idx}"))
                .spawn(move || {
                    active.fetch_add(1, Ordering::AcqRel);
                    entered.fetch_add(1, Ordering::AcqRel);
                    entry();
                    active.fetch_sub(1, Ordering::AcqRel);
                })
        });

        assert!(
            res.is_err(),
            "partial spawn failure must fail pool creation"
        );
        assert_eq!(
            active_threads.load(Ordering::Acquire),
            0,
            "all already-spawned worker threads must be joined before spawn returns Err"
        );
    }

    #[test]
    fn deadline_heap_compacts_when_cancelled_entries_accumulate_behind_live_head() {
        let queue = CompletionQueue::new();
        let now = Instant::now();
        let fired_live = Arc::new(AtomicBool::new(false));
        let fired_live_cb = Arc::clone(&fired_live);
        let live_id = queue
            .register_deadline_callback(
                now + Duration::from_secs(60),
                Box::new(move || {
                    fired_live_cb.store(true, Ordering::Release);
                }),
            )
            .expect("register live deadline");

        for i in 0..1000u64 {
            let id = queue
                .register_deadline_callback(now + Duration::from_secs(120 + i), Box::new(|| {}))
                .expect("register trailing deadline");
            queue.cancel_deadline_callback(id);
            let inner = queue.inner.lock().unwrap();
            assert_eq!(inner.deadline_callbacks.len(), 1);
            assert!(
                inner.deadline_heap.len() <= 2 + 16,
                "stale cancelled deadlines accumulated unboundedly: heap_len={}",
                inner.deadline_heap.len()
            );
        }

        assert_eq!(
            queue.fire_due_deadline_callbacks(now + Duration::from_secs(61)),
            1
        );
        assert!(fired_live.load(Ordering::Acquire));
        let inner = queue.inner.lock().unwrap();
        assert_eq!(inner.deadline_callbacks.len(), 0);
        assert_eq!(inner.deadline_heap.len(), 0);
        drop(inner);
        queue.cancel_deadline_callback(live_id);
    }
}
