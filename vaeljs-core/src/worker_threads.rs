//! V8-side `node:worker_threads` worker host bridge.
//!
//! The engine-neutral protocol lives in
//! [`vaeljs_node_core::worker_threads`]: structured-clone values, bounded
//! message queues, the shared worker budget/depth, entry classification, and
//! termination tokens. This module is the V8 half of that protocol. It owns the
//! parts QuickJS cannot share:
//!
//! * a fresh [`Runtime`] constructed and driven on one
//!   dedicated OS thread, because V8 and `deno_core` are `!Send`;
//! * graph-aware conversion between JavaScript values and the shared worker
//!   wire format for messages that cross an isolate boundary, preserving cycles
//!   and shared references;
//! * asynchronous delivery through `deno_core` ops, so a ref'd worker port keeps
//!   the event loop alive exactly while a JavaScript listener is attached;
//! * `v8::IsolateHandle::terminate_execution` for cooperative `terminate()`;
//! * per-runtime worker identity (`isMainThread`, `threadId`, `threadName`,
//!   `workerData`, `parentPort`) patched into the shared
//!   `node:worker_threads` module object before its ESM facades are built.
//!
//! The host is enabled by default, like Node: `new Worker(...)` runs real code
//! without an opt-in. [`RuntimeOptions::with_worker_host`]`(false)` is only an
//! explicit downgrade back to the shared Phase 1A in-isolate transport (used by
//! engines whose worker bridge has not landed). A runtime created inside a
//! worker inherits the parent's setting, and a worker can never widen the
//! parent's entrypoint policy.
//!
//! Message values are copied, not shared: cycles and shared references are
//! preserved *within one structured clone* through the worker wire graph, but
//! not across separate messages. This module does not implement cross-thread
//! `MessagePort` transfer, `SharedArrayBuffer`, `Atomics`, or `locks`; those
//! stay rejected or unimplemented.
//!
//! # Filesystem authority
//!
//! `vaeljs-core` has no filesystem permission model: a runtime, and therefore a
//! worker runtime, runs with the process's filesystem authority. A worker's
//! `vael:fs` calls are neither widened nor clamped because there is no parent
//! filesystem capability to inherit. What *is* inherited is
//! [`WorkerEntryPolicy`]: `allow_file`, `allow_file_url`, `allow_data_url`,
//! `allow_eval`, and the remote/npm flags are copied into every nested worker,
//! so an embedder that restricts worker entrypoints cannot have a child widen
//! them. The root policy defaults to local paths, `file:`, `data:`, and inline
//! source; remote and `npm:` stay denied.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::panic::AssertUnwindSafe;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use deno_core::OpState;
use deno_core::op2;
use deno_core::url::Url;
use deno_core::v8;
use serde::Deserialize;
use tokio::sync::Notify;

use vaeljs_node_core::worker_threads::{
    BroadcastError, CloneLimitError, GroupMessageReservation, MAIN_THREAD_ID, MAX_ENV_DATA_BYTES,
    MAX_ENV_DATA_ENTRIES, MAX_QUEUED_BYTES, MAX_QUEUED_MESSAGES, MAX_WORKER_DEPTH,
    MAX_WORKER_ENTRY_BYTES, MAX_WORKER_NAME_BYTES, MAX_WORKER_VALUE_BYTES, MAX_WORKER_VALUE_DEPTH,
    MAX_WORKER_VALUE_NODES, PortMessage, PostError, WorkerBudget, WorkerEntry, WorkerEntryError,
    WorkerEntryPolicy, WorkerEvent, WorkerGraph, WorkerGroupState, WorkerSpawnError, WorkerValue,
    resolve_worker_entry,
};

use crate::error::Error as RuntimeError;
use crate::runtime::{Runtime, RuntimeOptions};

/// Marks a worker runtime as a broker for the shared JavaScript installer.
pub(crate) const HOST_INSTALLER_SOURCE: &str =
    concat!("(\n", include_str!("js/worker_threads_host.js"), "\n)");
const MAX_TRANSFER_LIST: usize = 256;
const MAX_DIAGNOSTIC_NAME_BYTES: usize = 256;
const MAX_DIAGNOSTIC_MESSAGE_BYTES: usize = 16 * 1024;
const MAX_DIAGNOSTIC_STACK_BYTES: usize = 32 * 1024;
const TRUNCATED_SUFFIX: &str = "...[truncated]";
const UNCLONEABLE_PRIVATE_NAME: &str = "vaeljs:worker_threads#uncloneable";
const UNTRANSFERABLE_PRIVATE_NAME: &str = "vaeljs:worker_threads#untransferable";

#[derive(Clone)]
struct InstallConfig {
    host_enabled: bool,
    node_globals: bool,
    memory_limit: Option<usize>,
    entry_policy: WorkerEntryPolicy,
    blocked_builtins: Vec<String>,
    ffi_allowed: bool,
    /// SEA bundle inherited by every worker this runtime spawns (NSEA-04).
    sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
}

thread_local! {
    static INSTALL_CONFIG: RefCell<Option<InstallConfig>> = const { RefCell::new(None) };
    static CURRENT_ROLE: RefCell<Option<Arc<WorkerRuntimeRole>>> = const { RefCell::new(None) };
}

/// Restores the previous per-thread install configuration on drop.
pub(crate) struct InstallContextGuard {
    previous: Option<InstallConfig>,
}

impl Drop for InstallContextGuard {
    fn drop(&mut self) {
        INSTALL_CONFIG.with(|slot| *slot.borrow_mut() = self.previous.take());
    }
}

pub(crate) fn install_context(
    host_enabled: bool,
    node_globals: bool,
    memory_limit: Option<usize>,
    entry_policy: WorkerEntryPolicy,
    blocked_builtins: Vec<String>,
    ffi_allowed: bool,
    sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
) -> InstallContextGuard {
    let config = InstallConfig {
        host_enabled,
        node_globals,
        memory_limit,
        entry_policy,
        blocked_builtins,
        ffi_allowed,
        sea_assets,
    };
    let previous = INSTALL_CONFIG.with(|slot| slot.replace(Some(config)));
    InstallContextGuard { previous }
}

struct RoleGuard {
    previous: Option<Arc<WorkerRuntimeRole>>,
}

impl Drop for RoleGuard {
    fn drop(&mut self) {
        CURRENT_ROLE.with(|slot| *slot.borrow_mut() = self.previous.take());
    }
}

fn enter_role(role: Arc<WorkerRuntimeRole>) -> RoleGuard {
    let previous = CURRENT_ROLE.with(|slot| slot.replace(Some(role)));
    RoleGuard { previous }
}

fn current_role() -> Option<Arc<WorkerRuntimeRole>> {
    CURRENT_ROLE.with(|slot| slot.borrow().clone())
}

pub(crate) fn is_worker() -> bool {
    current_role().is_some()
}

/// An uncaught-error shutdown can interrupt V8 without setting the explicit
/// terminate() signal. VM deadline handlers must not cancel that interruption.
pub(crate) fn is_current_worker_closing() -> bool {
    current_role().is_some_and(|role| role.shared.closed.load(Ordering::Acquire))
}

pub(crate) fn current_process_env() -> HashMap<String, String> {
    current_role()
        .map(|role| role.process_env.clone())
        .unwrap_or_default()
}

/// State shared by the parent handle and the worker thread.
struct WorkerShared {
    wake: Notify,
    unref: Notify,
    isolate: Mutex<Option<v8::IsolateHandle>>,
    closed: AtomicBool,
    released: AtomicBool,
    is_ref: AtomicBool,
    termination: crate::runtime::WorkerTermination,
}

impl Default for WorkerShared {
    fn default() -> Self {
        Self {
            wake: Notify::new(),
            unref: Notify::new(),
            isolate: Mutex::new(None),
            closed: AtomicBool::new(false),
            released: AtomicBool::new(false),
            is_ref: AtomicBool::new(true),
            termination: crate::runtime::WorkerTermination::new(),
        }
    }
}

impl WorkerShared {
    fn interrupt_isolate(&self) {
        if let Some(handle) = self
            .isolate
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
        {
            handle.terminate_execution();
        }
    }
}

struct UncaughtError {
    name: String,
    message: String,
    stack: Option<String>,
}

/// NWT-04: bounded (1024 entries / 1 MiB) environment-data store.
/// Entries live behind an `Arc` so spawning a worker shares the
/// parent's snapshot copy-on-write instead of deep-copying it: the
/// first mutation after a spawn clones the map once.
#[derive(Clone, Default)]
struct WorkerEnvironmentData {
    entries: Arc<HashMap<String, WorkerValue>>,
    total_bytes: usize,
}

impl WorkerEnvironmentData {
    fn get(&self, key: &str) -> Option<&WorkerValue> {
        self.entries.get(key)
    }

    fn insert(&mut self, key: String, value: WorkerValue) -> Result<(), ()> {
        let entry_bytes = key.len().checked_add(value.encoded_len()).ok_or(())?;
        let next_total = if let Some(existing) = self.entries.get(&key) {
            let old_bytes = key.len().saturating_add(existing.encoded_len());
            self.total_bytes
                .saturating_sub(old_bytes)
                .checked_add(entry_bytes)
                .ok_or(())?
        } else {
            if self.entries.len() >= MAX_ENV_DATA_ENTRIES {
                return Err(());
            }
            self.total_bytes.checked_add(entry_bytes).ok_or(())?
        };
        if next_total > MAX_ENV_DATA_BYTES {
            return Err(());
        }
        Arc::make_mut(&mut self.entries).insert(key, value);
        self.total_bytes = next_total;
        Ok(())
    }

    fn remove(&mut self, key: &str) {
        if let Some(old) = Arc::make_mut(&mut self.entries).remove(key) {
            let old_bytes = key.len().saturating_add(old.encoded_len());
            self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
        }
    }
}

struct WorkerRuntimeRole {
    thread_id: u64,
    thread_name: String,
    depth: u32,
    /// NWT-03: taken (and dropped) by `install()` as soon as the value
    /// has been materialized into the worker isolate, instead of being
    /// retained for the worker's whole life.
    worker_data: Mutex<Option<WorkerValue>>,
    group: Arc<WorkerGroupState>,
    endpoint: u64,
    shared: Arc<WorkerShared>,
    termination: vaeljs_node_core::worker_threads::TerminationToken,
    delivery: Arc<WorkerDelivery>,
    budget: WorkerBudget,
    host_enabled: bool,
    node_globals: bool,
    memory_limit: Option<usize>,
    web_fetch_tree_budget: Arc<crate::node_compat::WebFetchTreeBudget>,
    environment: Mutex<WorkerEnvironmentData>,
    process_env: HashMap<String, String>,
    uncaught: Mutex<Option<UncaughtError>>,
    pending: Mutex<VecDeque<WorkerValue>>,
    entry_policy: WorkerEntryPolicy,
    blocked_builtins: Vec<String>,
    /// Native FFI policy inherited from the spawning runtime. Workers must
    /// never widen it back to the default-allow value.
    ffi_allowed: bool,
    /// SEA bundle inherited from the parent runtime (NSEA-04): workers see
    /// the same `node:sea` assets as their parent.
    sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
    /// Parent runtime permission engine (the identical `Arc`): a child can
    /// never widen rights beyond its parent, and a parent `revokeSync`
    /// narrows this worker immediately.
    permissions: Arc<vaeljs_module_policy::permissions::PermissionEngine>,
    /// Parent runtime stdout/stderr sinks so worker console/stdio output stays
    /// inside embedder capture.
    stdout: Option<crate::host_bridge::OutputSink>,
    stderr: Option<crate::host_bridge::OutputSink>,
    /// Parent runtime forced-TTY policy (NWT-01), inherited verbatim.
    force_tty: Option<bool>,
    /// Worker `process.argv` (exec path, entry, `options.argv`): built
    /// by the spawner so the worker never observes the parent's argv
    /// (NWT-02).
    script_argv: Vec<String>,
    /// Worker `process.execArgv`: parent exec argv followed by
    /// `options.execArgv`, stored for introspection only (the flags are
    /// never applied to the worker runtime) (NWT-02).
    exec_argv: Vec<String>,
    /// Broadcast owner token for this worker isolate, minted at spawn so
    /// `finish_worker` can sweep its subscriptions from the shared group.
    broadcast_token: u64,
}

/// One worker's lifecycle/message event queue.
///
/// Lifecycle events (`online`, `error`, `exit`) and messages are kept in
/// separate bounded deques. A worker can post messages before the parent
/// attaches a listener; those stay in the native queue and are never moved into
/// an unbounded JavaScript backlog.
pub(crate) struct WorkerDelivery {
    queue: Mutex<DeliveryQueue>,
    cv: Condvar,
    lifecycle_notify: Arc<Notify>,
    message_notify: Arc<Notify>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum DeliveryWaitState {
    Ready,
    Closed,
}

#[derive(Default)]
struct DeliveryQueue {
    lifecycle: VecDeque<WorkerEvent>,
    messages: VecDeque<WorkerEvent>,
    message_count: usize,
    message_bytes: usize,
    reserved_count: usize,
    reserved_bytes: usize,
    closed: bool,
}

struct DeliveryReservation<'a> {
    delivery: &'a WorkerDelivery,
    bytes: usize,
    committed: bool,
}

impl<'a> DeliveryReservation<'a> {
    fn commit_message(mut self, thread_id: u64, value: WorkerValue) {
        self.committed = true;
        {
            let mut queue = self
                .delivery
                .queue
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            queue.reserved_count = queue.reserved_count.saturating_sub(1);
            queue.reserved_bytes = queue.reserved_bytes.saturating_sub(self.bytes);
            queue.message_count += 1;
            queue.message_bytes = queue.message_bytes.saturating_add(self.bytes);
            queue
                .messages
                .push_back(WorkerEvent::Message { thread_id, value });
        }
        self.delivery.cv.notify_all();
        self.delivery.message_notify.notify_one();
    }
}

impl Drop for DeliveryReservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let mut queue = self
                .delivery
                .queue
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            queue.reserved_count = queue.reserved_count.saturating_sub(1);
            queue.reserved_bytes = queue.reserved_bytes.saturating_sub(self.bytes);
        }
    }
}

impl WorkerDelivery {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(DeliveryQueue::default()),
            cv: Condvar::new(),
            lifecycle_notify: Arc::new(Notify::new()),
            message_notify: Arc::new(Notify::new()),
        })
    }

    fn reserve_message(&self, bytes: usize) -> Option<DeliveryReservation<'_>> {
        let mut queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        if queue.message_count.saturating_add(queue.reserved_count) >= MAX_QUEUED_MESSAGES
            || queue
                .message_bytes
                .saturating_add(queue.reserved_bytes)
                .saturating_add(bytes)
                > MAX_QUEUED_BYTES
        {
            return None;
        }
        queue.reserved_count += 1;
        queue.reserved_bytes = queue.reserved_bytes.saturating_add(bytes);
        Some(DeliveryReservation {
            delivery: self,
            bytes,
            committed: false,
        })
    }

    /// Queues one delivery event, enforcing the protocol's message and byte
    /// bounds for worker-to-parent messages. Returns `false` when a message
    /// would exceed either bound; lifecycle events are never rejected.
    fn push(&self, event: WorkerEvent) -> bool {
        let is_exit = matches!(event, WorkerEvent::Exit { .. });
        let message_bytes = match &event {
            WorkerEvent::Message { value, .. } => Some(value.encoded_len()),
            _ => None,
        };
        let is_message = message_bytes.is_some();
        {
            let mut queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
            match message_bytes {
                Some(bytes) => {
                    if queue.message_count.saturating_add(queue.reserved_count)
                        >= MAX_QUEUED_MESSAGES
                        || queue
                            .message_bytes
                            .saturating_add(queue.reserved_bytes)
                            .saturating_add(bytes)
                            > MAX_QUEUED_BYTES
                    {
                        return false;
                    }
                    queue.message_count += 1;
                    queue.message_bytes = queue.message_bytes.saturating_add(bytes);
                    queue.messages.push_back(event);
                }
                None => {
                    queue.lifecycle.push_back(event);
                    if is_exit {
                        queue.closed = true;
                    }
                }
            }
        }
        self.cv.notify_all();
        // Each queue has exactly one async waiter. `notify_one` stores a permit
        // when the waiter is not yet polled, so neither pump can steal the
        // other's wakeup. Exit wakes the message pump so it observes closure.
        if is_message {
            self.message_notify.notify_one();
        } else {
            self.lifecycle_notify.notify_one();
            if is_exit {
                self.message_notify.notify_one();
            }
        }
        true
    }

    fn pop_lifecycle(queue: &mut DeliveryQueue) -> Option<WorkerEvent> {
        queue.lifecycle.pop_front()
    }

    fn pop_message(queue: &mut DeliveryQueue) -> Option<WorkerEvent> {
        let event = queue.messages.pop_front()?;
        if let WorkerEvent::Message { value, .. } = &event {
            queue.message_count = queue.message_count.saturating_sub(1);
            queue.message_bytes = queue.message_bytes.saturating_sub(value.encoded_len());
        }
        Some(event)
    }

    /// Chronological dequeue for the combined public Rust stream: `Online`
    /// arrives first, followed by all buffered `Message`s before terminal
    /// `Error` and `Exit`.
    fn pop_combined(queue: &mut DeliveryQueue) -> Option<WorkerEvent> {
        if matches!(queue.lifecycle.front(), Some(WorkerEvent::Online { .. })) {
            return queue.lifecycle.pop_front();
        }
        Self::pop_message(queue).or_else(|| Self::pop_lifecycle(queue))
    }

    fn try_pop_lifecycle(&self) -> Option<WorkerEvent> {
        let mut queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        Self::pop_lifecycle(&mut queue)
    }

    fn try_pop_message(&self) -> Option<WorkerEvent> {
        let mut queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        Self::pop_message(&mut queue)
    }

    fn try_pop(&self) -> Option<WorkerEvent> {
        let mut queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        Self::pop_combined(&mut queue)
    }

    fn recv_timeout(&self, timeout: Duration) -> Option<WorkerEvent> {
        let queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        let (mut queue, _) = self
            .cv
            .wait_timeout_while(queue, timeout, |queue| {
                queue.lifecycle.is_empty() && queue.messages.is_empty() && !queue.closed
            })
            .unwrap_or_else(|err| err.into_inner());
        Self::pop_combined(&mut queue)
    }

    fn poll_lifecycle(&self) -> Option<DeliveryWaitState> {
        let queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        if !queue.lifecycle.is_empty() {
            Some(DeliveryWaitState::Ready)
        } else if queue.closed {
            Some(DeliveryWaitState::Closed)
        } else {
            None
        }
    }

    fn poll_message(&self) -> Option<DeliveryWaitState> {
        let queue = self.queue.lock().unwrap_or_else(|err| err.into_inner());
        if !queue.messages.is_empty() {
            Some(DeliveryWaitState::Ready)
        } else if queue.closed {
            Some(DeliveryWaitState::Closed)
        } else {
            None
        }
    }

    fn is_closed(&self) -> bool {
        self.queue
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .closed
    }
}

/// Options for one V8 worker spawn.
///
/// The caller has already classified `entry` with
/// [`resolve_worker_entry`]. Capability inheritance is deliberately conservative:
/// a worker gets `node:worker_threads` host support, `node:*` compatibility, and
/// optional Node globals from the parent; remote, `npm:`, import maps, host
/// plugins, and local CommonJS are not inherited in this phase.
pub struct V8WorkerSpawn {
    /// Classified worker entrypoint.
    pub entry: WorkerEntry,
    /// Structured-clone value exposed as `workerData`.
    pub worker_data: WorkerValue,
    /// `threadName` inside the worker; empty by default.
    pub name: String,
    /// V8 managed-heap limit, already clamped by the caller.
    pub memory_limit: Option<usize>,
    /// Whether the worker installs opt-in Node globals.
    pub node_globals: bool,
    /// Whether the worker itself may create nested workers.
    pub host_enabled: bool,
    /// Worker depth, from `1` to `MAX_WORKER_DEPTH`.
    pub depth: u32,
}

/// A live V8 worker and the parent end of its transport.
pub struct V8Worker {
    thread_id: u64,
    slot: vaeljs_node_core::worker_threads::WorkerSlot,
    delivery: Arc<WorkerDelivery>,
    group: Arc<WorkerGroupState>,
    endpoint: u64,
    peer_endpoint: u64,
    shared: Arc<WorkerShared>,
}

impl V8Worker {
    /// Process-unique worker thread identifier.
    pub fn thread_id(&self) -> u64 {
        self.thread_id
    }

    /// Posts one structured-clone message to the worker.
    pub fn post_message(&self, value: WorkerValue) -> Result<(), WorkerBridgeError> {
        self.group
            .post_message(
                self.endpoint,
                PortMessage {
                    value,
                    transferred_ports: Vec::new(),
                },
            )
            .map_err(|_| WorkerBridgeError::Closed)?;
        self.shared.wake.notify_one();
        Ok(())
    }

    fn reserve_post_message(
        &self,
        value: &WorkerValue,
    ) -> Result<(GroupMessageReservation, Arc<WorkerShared>), PostError> {
        // NWT-06: values reaching here were produced and validated by
        // the local graph encoder; measure once and reserve with the
        // precomputed size instead of re-validating and re-measuring.
        let bytes = value.encoded_len();
        let reservation = self
            .group
            .reserve_message_sized(self.endpoint, bytes, &[])?;
        Ok((reservation, Arc::clone(&self.shared)))
    }

    /// Non-blocking dequeue of one lifecycle/message event.
    ///
    /// Messages produced by the JavaScript bridge are returned as a tree for
    /// Rust inspection: cycles become [`WorkerValue::Node`] back-references and
    /// shared objects are expanded, because a bare [`WorkerValue`] cannot carry
    /// a graph. JavaScript callers keep full identity and cycle fidelity through
    /// the wire transport.
    pub fn try_recv(&self) -> Option<WorkerEvent> {
        self.delivery.try_pop().map(unwrap_wire_event)
    }

    /// Waits up to `timeout` for one lifecycle/message event.
    ///
    /// See [`V8Worker::try_recv`] for the Rust-side message representation.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<WorkerEvent> {
        self.delivery.recv_timeout(timeout).map(unwrap_wire_event)
    }

    /// Requests termination and interrupts running JavaScript.
    pub fn terminate(&self) {
        self.slot.terminate();
        self.shared
            .termination
            .terminate(|| self.shared.interrupt_isolate());
        self.shared.wake.notify_one();
        self.shared.unref.notify_one();
    }

    /// True once the worker thread has exited.
    pub fn is_finished(&self) -> bool {
        self.slot.is_finished()
    }

    /// Requests termination, then joins the worker thread.
    pub fn shutdown(&mut self) -> Result<(), vaeljs_node_core::worker_threads::WorkerJoinError> {
        self.shared.released.store(true, Ordering::Release);
        self.terminate();
        self.slot.shutdown()
    }
}

impl Drop for V8Worker {
    fn drop(&mut self) {
        self.shared.released.store(true, Ordering::Release);
        self.terminate();
        // Reclaim both endpoints and every unread byte once the parent handle
        // is gone; no observer can drain them after this point.
        self.group
            .discard_channel(self.endpoint, self.peer_endpoint);
    }
}

/// Failure to post a message or reach a worker from the parent side.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerBridgeError {
    /// The worker or its transport is closed.
    Closed,
}

/// Spawns a V8 worker against a shared tree budget.
///
/// The new thread constructs its own [`Runtime`]; the parent's options are not
/// moved across threads. `depth` is validated by [`WorkerBudget::spawn`].
pub fn spawn_worker(
    budget: &WorkerBudget,
    group: Arc<WorkerGroupState>,
    options: V8WorkerSpawn,
) -> Result<V8Worker, WorkerSpawnError> {
    spawn_worker_inner(
        budget,
        group,
        options,
        default_worker_entry_policy(),
        WorkerEnvironmentData::default(),
        HashMap::new(),
        Vec::new(),
        crate::node_compat::WebFetchTreeBudget::new(crate::node_compat::MAX_WEB_FETCH_NATIVE_BYTES),
        true,
        None,
        None,
        None,
        Vec::new(),
        Vec::new(),
        None,
        std::sync::Arc::new(vaeljs_module_policy::permissions::PermissionEngine::allow_all()),
    )
}

/// Default worker entrypoint transport for direct embedder spawns.
fn default_worker_entry_policy() -> WorkerEntryPolicy {
    WorkerEntryPolicy {
        allow_eval: true,
        allow_file: true,
        allow_file_url: true,
        allow_data_url: true,
        ..WorkerEntryPolicy::deny_all()
    }
}

/// Spawns a V8 worker with an explicit inherited entrypoint policy.
pub fn spawn_worker_with_policy(
    budget: &WorkerBudget,
    group: Arc<WorkerGroupState>,
    options: V8WorkerSpawn,
    entry_policy: WorkerEntryPolicy,
) -> Result<V8Worker, WorkerSpawnError> {
    spawn_worker_inner(
        budget,
        group,
        options,
        entry_policy,
        WorkerEnvironmentData::default(),
        HashMap::new(),
        Vec::new(),
        crate::node_compat::WebFetchTreeBudget::new(crate::node_compat::MAX_WEB_FETCH_NATIVE_BYTES),
        true,
        None,
        None,
        None,
        Vec::new(),
        Vec::new(),
        None,
        std::sync::Arc::new(vaeljs_module_policy::permissions::PermissionEngine::allow_all()),
    )
}

/// Builds a worker's `process.argv` (NWT-02): `[execPath, entry, ...argv]`,
/// matching Node (`[worker eval]` for eval workers).
fn worker_script_argv(entry: &WorkerEntry, argv: Vec<String>) -> Vec<String> {
    let exec_path = std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "vjs".to_owned());
    let entry_name = match entry {
        WorkerEntry::Eval(_) => "[worker eval]".to_owned(),
        WorkerEntry::File(path) => path.clone(),
        WorkerEntry::FileUrl(url) | WorkerEntry::DataUrl(url) => url.clone(),
        WorkerEntry::Remote(url) | WorkerEntry::Npm(url) => url.clone(),
    };
    let mut script_argv = Vec::with_capacity(argv.len() + 2);
    script_argv.push(exec_path);
    script_argv.push(entry_name);
    script_argv.extend(argv);
    script_argv
}

#[allow(clippy::too_many_arguments)]
fn spawn_worker_inner(
    budget: &WorkerBudget,
    group: Arc<WorkerGroupState>,
    mut options: V8WorkerSpawn,
    entry_policy: WorkerEntryPolicy,
    environment: WorkerEnvironmentData,
    process_env: HashMap<String, String>,
    blocked_builtins: Vec<String>,
    web_fetch_tree_budget: Arc<crate::node_compat::WebFetchTreeBudget>,
    ffi_allowed: bool,
    stdout: Option<crate::host_bridge::OutputSink>,
    stderr: Option<crate::host_bridge::OutputSink>,
    force_tty: Option<bool>,
    argv: Vec<String>,
    exec_argv: Vec<String>,
    sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
    permissions: Arc<vaeljs_module_policy::permissions::PermissionEngine>,
) -> Result<V8Worker, WorkerSpawnError> {
    if options.depth == 0 || options.depth > MAX_WORKER_DEPTH {
        return Err(WorkerSpawnError::DepthExceeded);
    }
    // NWT-02: the worker's process.argv never leaks the parent's command
    // line; it is [execPath, entry, ...options.argv] like Node.
    let script_argv = worker_script_argv(&options.entry, argv);
    options.memory_limit = options
        .memory_limit
        .map(crate::runtime::effective_v8_memory_limit);
    // Reserve the worker slot before allocating any transport state so a
    // rejected spawn never leaves unreachable port records behind.
    let reservation = budget.reserve()?;
    // Prime the cached main-thread umask snapshot before the worker starts
    // so a worker 0-arg `process.umask()` read on macOS/BSD (no read-only
    // probe) returns the snapshot instead of failing. Only main-thread
    // spawns (`depth == 1`) prime it, after the depth/budget checks;
    // nested spawns must not re-snapshot.
    if options.depth == 1 {
        let _ = vaeljs_node_core::process::umask_for_role(false, None);
    }
    let (worker_endpoint, parent_endpoint) = group.create_message_channel();
    let delivery = WorkerDelivery::new();
    let shared = Arc::new(WorkerShared::default());
    let thread_name = options.name.clone();
    let broadcast_token = next_broadcast_token();
    let slot = match budget.spawn_reserved(reservation, options.depth, {
        let group = Arc::clone(&group);
        let delivery = Arc::clone(&delivery);
        let shared = Arc::clone(&shared);
        move |context| {
            // NWT-03: move workerData into the role (taken at install
            // time) instead of cloning it, and leave only an Undefined
            // placeholder in the long-lived spawn options.
            let mut options = options;
            let worker_data = std::mem::replace(&mut options.worker_data, WorkerValue::Undefined);
            let role = Arc::new(WorkerRuntimeRole {
                thread_id: context.thread_id,
                thread_name: thread_name.clone(),
                depth: context.depth,
                worker_data: Mutex::new(Some(worker_data)),
                group,
                endpoint: worker_endpoint,
                shared,
                termination: context.termination,
                delivery,
                budget: context.budget,
                host_enabled: options.host_enabled,
                node_globals: options.node_globals,
                memory_limit: options.memory_limit,
                web_fetch_tree_budget,
                environment: Mutex::new(environment.clone()),
                process_env,
                uncaught: Mutex::new(None),
                pending: Mutex::new(VecDeque::new()),
                entry_policy,
                blocked_builtins,
                ffi_allowed,
                sea_assets,
                permissions,
                stdout,
                stderr,
                force_tty,
                script_argv,
                exec_argv,
                broadcast_token,
            });
            run_worker_thread(role, options);
        }
    }) {
        Ok(slot) => slot,
        Err(error) => {
            // Roll back the transport pair, discarding any queued bytes.
            group.discard_channel(worker_endpoint, parent_endpoint);
            return Err(error);
        }
    };
    let thread_id = slot.thread_id();
    Ok(V8Worker {
        thread_id,
        slot,
        delivery,
        group,
        endpoint: parent_endpoint,
        peer_endpoint: worker_endpoint,
        shared,
    })
}

fn run_worker_thread(role: Arc<WorkerRuntimeRole>, options: V8WorkerSpawn) {
    let _role_guard = enter_role(Arc::clone(&role));
    let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| run_worker_inner(&role, &options)));
    match outcome {
        Ok(Ok(code)) => {
            finish_worker(&role);
            let _ = role.delivery.push(WorkerEvent::Exit {
                thread_id: role.thread_id,
                code,
            });
        }
        Ok(Err(failure)) => {
            finish_worker(&role);
            // An intentional `worker.terminate()` is not a user exception.
            if !role.termination.is_terminated() {
                let _ = role.delivery.push(WorkerEvent::Error {
                    thread_id: role.thread_id,
                    name: failure.name.clone(),
                    message: failure.message.clone(),
                    stack: failure.stack.clone(),
                });
            }
            let _ = role.delivery.push(WorkerEvent::Exit {
                thread_id: role.thread_id,
                code: 1,
            });
        }
        Err(payload) => {
            finish_worker(&role);
            if !role.termination.is_terminated() {
                let message =
                    truncate_diagnostic(&panic_message(payload), MAX_DIAGNOSTIC_MESSAGE_BYTES);
                let _ = role.delivery.push(WorkerEvent::Error {
                    thread_id: role.thread_id,
                    name: "Error".to_owned(),
                    message,
                    stack: None,
                });
            }
            let _ = role.delivery.push(WorkerEvent::Exit {
                thread_id: role.thread_id,
                code: 1,
            });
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

fn finish_worker(role: &WorkerRuntimeRole) {
    *role
        .shared
        .isolate
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = None;
    role.shared.closed.store(true, Ordering::Release);
    role.shared.unref.notify_one();
    // R2 H3: reclaim every broadcast subscription this isolate owned so
    // a dead worker cannot reserve tree-wide name/subscriber budget or
    // accumulate queued broadcasts forever.
    role.group.remove_broadcasts_for_owner(role.broadcast_token);
    role.group.close_port(role.endpoint);
}

struct RunFailure {
    name: String,
    message: String,
    stack: Option<String>,
}

impl RunFailure {
    fn new(message: impl Into<String>) -> Self {
        Self {
            name: "Error".to_owned(),
            message: truncate_diagnostic(&message.into(), MAX_DIAGNOSTIC_MESSAGE_BYTES),
            stack: None,
        }
    }
}

impl From<RuntimeError> for RunFailure {
    fn from(error: RuntimeError) -> Self {
        match error {
            RuntimeError::Core(core_err) => {
                let deno_core::error::CoreError(kind) = core_err;
                match *kind {
                    deno_core::error::CoreErrorKind::Js(js) => {
                        let raw_name = js.name.as_deref().unwrap_or("Error");
                        let raw_msg = js.message.as_deref().unwrap_or(&js.exception_message);
                        Self {
                            name: truncate_diagnostic(raw_name, MAX_DIAGNOSTIC_NAME_BYTES),
                            message: truncate_diagnostic(raw_msg, MAX_DIAGNOSTIC_MESSAGE_BYTES),
                            stack: js
                                .stack
                                .as_deref()
                                .map(|s| truncate_diagnostic(s, MAX_DIAGNOSTIC_STACK_BYTES)),
                        }
                    }
                    other => Self::new(deno_core::error::CoreError(Box::new(other)).to_string()),
                }
            }
            other => Self::new(other.to_string()),
        }
    }
}

fn truncate_diagnostic(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let keep = max_bytes.saturating_sub(TRUNCATED_SUFFIX.len());
    let mut end = keep.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + TRUNCATED_SUFFIX.len());
    out.push_str(&text[..end]);
    out.push_str(TRUNCATED_SUFFIX);
    out
}

fn run_worker_inner(role: &WorkerRuntimeRole, options: &V8WorkerSpawn) -> Result<i32, RunFailure> {
    if role.termination.is_terminated() {
        return Ok(1);
    }
    let mut runtime_options = RuntimeOptions::new()
        .with_node_compat(true)
        .with_node_globals(role.node_globals)
        .with_worker_host(role.host_enabled)
        .with_worker_entry_policy(role.entry_policy)
        .with_blocked_builtins(role.blocked_builtins.clone());
    // Inherit, never widen, the parent's native FFI capability.
    #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
    {
        runtime_options = runtime_options.with_allow_ffi(role.ffi_allowed);
    }
    // Inherit the parent's exact permission engine: the child can never
    // widen rights, and parent revocations apply immediately.
    runtime_options =
        runtime_options.with_permissions_arc(std::sync::Arc::clone(&role.permissions));
    // A worker inherits the parent's authority and never widens it. The
    // parent's npm/remote/local-CJS policy is not carried across the thread
    // boundary in this phase, so npm stays unavailable inside a worker rather
    // than silently re-enabling the default policy.
    #[cfg(feature = "npm")]
    {
        runtime_options = runtime_options.without_npm().with_npm_cjs(false);
    }
    if let Some(limit) = role.memory_limit {
        runtime_options = runtime_options.with_memory_limit(limit);
    }
    runtime_options = runtime_options.with_output_sinks(role.stdout.clone(), role.stderr.clone());
    // NWT-01/NWT-02: inherit the embedder's forced-TTY policy and the
    // worker argv/execArgv decided at spawn time.
    if let Some(force_tty) = role.force_tty {
        runtime_options = runtime_options.with_force_tty(force_tty);
    }
    // NSEA-04: workers inherit the parent's SEA bundle (process-global in
    // Node), shared by refcount rather than copied.
    #[cfg(feature = "node-compat")]
    if let Some(assets) = &role.sea_assets {
        runtime_options = runtime_options.with_sea_assets_arc(Arc::clone(assets));
    }
    runtime_options = runtime_options
        .with_script_argv(role.script_argv.clone())
        .with_exec_argv(role.exec_argv.clone());
    runtime_options = runtime_options.with_worker_termination(role.shared.termination.clone());
    let mut runtime = Runtime::with_options(runtime_options).map_err(RunFailure::from)?;
    *role
        .shared
        .isolate
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = Some(runtime.isolate_handle());
    role.shared.termination.serialize_interrupt(|| {
        if role.shared.termination.is_terminated() {
            role.shared.interrupt_isolate();
        }
    });

    let _ = role.delivery.push(WorkerEvent::Online {
        thread_id: role.thread_id,
    });

    let run_result = run_entry(&mut runtime, &options.entry);
    let exit_code = runtime.exit_code().unwrap_or(0);
    if role.termination.is_terminated() {
        // Intentional termination: no error event, exit code 1.
        return Ok(1);
    }
    if let Some(uncaught) = role
        .uncaught
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .take()
        && !role.termination.is_terminated()
    {
        return Err(RunFailure {
            name: truncate_diagnostic(&uncaught.name, MAX_DIAGNOSTIC_NAME_BYTES),
            message: truncate_diagnostic(&uncaught.message, MAX_DIAGNOSTIC_MESSAGE_BYTES),
            stack: uncaught
                .stack
                .map(|s| truncate_diagnostic(&s, MAX_DIAGNOSTIC_STACK_BYTES)),
        });
    }
    match run_result {
        Ok(()) => Ok(exit_code),
        Err(failure) => Err(failure),
    }
}

fn run_local_worker_file(runtime: &mut Runtime, path: &std::path::Path) -> Result<(), RunFailure> {
    let absolute = std::path::absolute(path)
        .map_err(|err| RunFailure::new(format!("invalid worker entrypoint: {err}")))?;
    let bytes =
        vaeljs_std::fs::read_regular_file(&absolute, MAX_WORKER_ENTRY_BYTES).map_err(|err| {
            match err {
                vaeljs_std::fs::FsError::IsADirectory { .. }
                | vaeljs_std::fs::FsError::InvalidArgument { .. } => {
                    RunFailure::new("worker entrypoint must be a regular file")
                }
                other => RunFailure::new(format!("cannot read worker entrypoint: {other}")),
            }
        })?;
    let source = String::from_utf8(bytes)
        .map_err(|_| RunFailure::new("worker entrypoint is not valid UTF-8"))?;
    let specifier = Url::from_file_path(&absolute).map_err(|()| {
        RunFailure::new("worker entrypoint path cannot be represented as file URL")
    })?;
    runtime
        .run_source(specifier.as_str(), &source)
        .map_err(RunFailure::from)
}

fn run_entry(runtime: &mut Runtime, entry: &WorkerEntry) -> Result<(), RunFailure> {
    match entry {
        WorkerEntry::Eval(source) => runtime
            .run_source("<vaeljs:worker-eval>.mjs", source)
            .map_err(RunFailure::from),
        WorkerEntry::File(path) => run_local_worker_file(runtime, std::path::Path::new(path)),
        WorkerEntry::FileUrl(url) => {
            let path = vaeljs_node_core::url::file_url_to_path(url)
                .map_err(|err| RunFailure::new(err.to_string()))?;
            run_local_worker_file(runtime, std::path::Path::new(&path))
        }
        WorkerEntry::DataUrl(url) => {
            let source = decode_data_url(url)?;
            runtime
                .run_source("<vaeljs:worker-data>.mjs", &source)
                .map_err(RunFailure::from)
        }
        WorkerEntry::Remote(_) | WorkerEntry::Npm(_) => Err(RunFailure::new(
            "the V8 worker bridge does not inherit remote or npm entrypoints",
        )),
    }
}

fn decode_data_url(url: &str) -> Result<String, RunFailure> {
    let rest = url
        .strip_prefix("data:")
        .ok_or_else(|| RunFailure::new("malformed data URL"))?;
    let (metadata, data) = rest
        .split_once(',')
        .ok_or_else(|| RunFailure::new("malformed data URL"))?;
    let bytes = if metadata.ends_with(";base64") {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| RunFailure::new("malformed base64 data URL"))?
    } else {
        percent_decode(data)?
    };
    String::from_utf8(bytes).map_err(|_| RunFailure::new("data URL is not valid UTF-8"))
}

fn percent_decode(input: &str) -> Result<Vec<u8>, RunFailure> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err(RunFailure::new("malformed percent escape in data URL"));
                }
                let high = hex_value(bytes[index + 1])
                    .ok_or_else(|| RunFailure::new("malformed percent escape in data URL"))?;
                let low = hex_value(bytes[index + 2])
                    .ok_or_else(|| RunFailure::new("malformed percent escape in data URL"))?;
                out.push((high << 4) | low);
                index += 3;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    Ok(out)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Per-runtime worker table used by the parent-side ops.
pub(crate) struct WorkerHostState {
    workers: RefCell<HashMap<u64, V8Worker>>,
    budget: WorkerBudget,
    group: Arc<WorkerGroupState>,
    host_enabled: bool,
    node_globals: bool,
    memory_limit: Option<usize>,
    web_fetch_tree_budget: Arc<crate::node_compat::WebFetchTreeBudget>,
    entry_policy: WorkerEntryPolicy,
    environment: WorkerEnvironmentData,
    blocked_builtins: Vec<String>,
    ffi_allowed: bool,
    /// SEA bundle this isolate inherited (NSEA-04), forwarded to children.
    sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
    /// This isolate's broadcast subscriptions (NWT-14): subscription id
    /// -> (channel name, wakeup). Presence in this map is the ownership
    /// proof for post/receive/close ops in this isolate.
    broadcast_notifies: RefCell<HashMap<u64, (String, Arc<Notify>)>>,
    /// This isolate's broadcast owner token (NWT-14); unique per
    /// WorkerHostState instance.
    broadcast_token: u64,
    /// R3 H2-B: boot-captured intrinsic `RegExp.prototype` flag
    /// getters, in `REGEXP_FLAG_PROPS` order.
    regexp_flag_getters: [Option<v8::Global<v8::Function>>; 8],
}

/// R3 H2-B: the eight `RegExp.prototype` flag accessors, in wire order.
const REGEXP_FLAG_PROPS: [(&str, char); 8] = [
    ("hasIndices", 'd'),
    ("global", 'g'),
    ("ignoreCase", 'i'),
    ("multiline", 'm'),
    ("dotAll", 's'),
    ("unicode", 'u'),
    ("unicodeSets", 'v'),
    ("sticky", 'y'),
];

/// Captures the intrinsic `RegExp.prototype` flag getters from the
/// current realm's descriptors. Called during bootstrap (`install`)
/// before guest code can tamper with prototypes; the returned handles
/// are later invoked directly on `RegExp` receivers, so no prototype
/// walk, proxy hazard, or mutable-prototype spoofing is possible at
/// clone time.
fn capture_regexp_flag_getters(
    scope: &mut v8::PinScope<'_, '_>,
) -> [Option<v8::Global<v8::Function>>; 8] {
    let mut out: [Option<v8::Global<v8::Function>>; 8] = std::array::from_fn(|_| None);
    v8::tc_scope!(let tc, scope);
    let context = tc.get_current_context();
    let global = context.global(tc);
    let Some(reg_exp_key) = v8::String::new(tc, "RegExp") else {
        return out;
    };
    let Some(reg_exp_value) = global.get(tc, reg_exp_key.into()) else {
        return out;
    };
    let Ok(reg_exp_ctor) = v8::Local::<v8::Object>::try_from(reg_exp_value) else {
        return out;
    };
    let Some(proto_key) = v8::String::new(tc, "prototype") else {
        return out;
    };
    let Some(proto_value) = reg_exp_ctor.get(tc, proto_key.into()) else {
        return out;
    };
    let Ok(proto) = v8::Local::<v8::Object>::try_from(proto_value) else {
        return out;
    };
    let get_key = v8::String::new(tc, "get");
    for (index, (prop, _letter)) in REGEXP_FLAG_PROPS.iter().enumerate() {
        let Some(get_key) = get_key else { break };
        let Some(prop_key) = v8::String::new(tc, prop) else {
            continue;
        };
        let Some(descriptor) = proto.get_own_property_descriptor(tc, prop_key.into()) else {
            continue;
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor) else {
            continue;
        };
        let Some(getter_value) = descriptor.get(tc, get_key.into()) else {
            continue;
        };
        let Ok(func) = v8::Local::<v8::Function>::try_from(getter_value) else {
            continue;
        };
        out[index] = Some(v8::Global::new(tc, func));
    }
    if tc.has_caught() {
        tc.reset();
    }
    out
}

static NEXT_BROADCAST_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_broadcast_token() -> u64 {
    NEXT_BROADCAST_TOKEN.fetch_add(1, Ordering::Relaxed)
}

impl Drop for WorkerHostState {
    fn drop(&mut self) {
        // R2 H3: an isolate's subscriptions must not outlive it.
        self.group.remove_broadcasts_for_owner(self.broadcast_token);
    }
}

pub(crate) fn web_fetch_limits(
    state: &OpState,
) -> (Option<usize>, Arc<crate::node_compat::WebFetchTreeBudget>) {
    if let Some(role) = current_role() {
        return (role.memory_limit, Arc::clone(&role.web_fetch_tree_budget));
    }
    if let Some(host) = state.try_borrow::<WorkerHostState>() {
        return (host.memory_limit, Arc::clone(&host.web_fetch_tree_budget));
    }
    (
        None,
        crate::node_compat::WebFetchTreeBudget::new(crate::node_compat::MAX_WEB_FETCH_NATIVE_BYTES),
    )
}

/// Installs worker identity into the shared `node:worker_threads` module and,
/// when the host is enabled, the V8 `Worker` class.
///
/// Called by `node_compat::install` after the shared factory has produced its
/// bootstrap object and before the ESM facades capture exports.
pub(crate) fn install(js: &mut deno_core::JsRuntime) -> Result<(), String> {
    let config = INSTALL_CONFIG
        .with(|slot| slot.borrow().clone())
        .unwrap_or(InstallConfig {
            host_enabled: false,
            node_globals: false,
            memory_limit: None,
            entry_policy: WorkerEntryPolicy::deny_all(),
            blocked_builtins: Vec::new(),
            ffi_allowed: false,
            sea_assets: None,
        });
    let role = current_role();
    // R3 H2-B: capture RegExp flag getters at bootstrap, before guest
    // code runs in this isolate.
    let regexp_flag_getters = {
        let context = js.main_context();
        v8::scope!(let scope, js.v8_isolate());
        let context_local = v8::Local::new(scope, context);
        let scope = &mut v8::ContextScope::new(scope, context_local);
        capture_regexp_flag_getters(scope)
    };
    {
        let state = js.op_state();
        let mut state = state.borrow_mut();
        if state.try_borrow::<WorkerHostState>().is_none() {
            state.put(WorkerHostState {
                workers: RefCell::new(HashMap::new()),
                budget: role
                    .as_ref()
                    .map_or_else(WorkerBudget::new, |role| role.budget.clone()),
                group: role
                    .as_ref()
                    .map_or_else(WorkerGroupState::new, |role| Arc::clone(&role.group)),
                host_enabled: config.host_enabled,
                node_globals: config.node_globals,
                memory_limit: config.memory_limit,
                web_fetch_tree_budget: role.as_ref().map_or_else(
                    || {
                        crate::node_compat::WebFetchTreeBudget::new(
                            crate::node_compat::MAX_WEB_FETCH_NATIVE_BYTES,
                        )
                    },
                    |r| Arc::clone(&r.web_fetch_tree_budget),
                ),
                entry_policy: config.entry_policy,
                environment: WorkerEnvironmentData::default(),
                blocked_builtins: role.as_ref().map_or_else(
                    || config.blocked_builtins.clone(),
                    |r| r.blocked_builtins.clone(),
                ),
                ffi_allowed: role.as_ref().map_or(config.ffi_allowed, |r| r.ffi_allowed),
                sea_assets: role
                    .as_ref()
                    .map_or_else(|| config.sea_assets.clone(), |r| r.sea_assets.clone()),
                broadcast_notifies: RefCell::new(HashMap::new()),
                broadcast_token: role
                    .as_ref()
                    .map_or_else(next_broadcast_token, |role| role.broadcast_token),
                regexp_flag_getters,
            });
        }
    }
    if !config.host_enabled && role.is_none() {
        return Ok(());
    }
    let thread_id = role.as_ref().map_or(MAIN_THREAD_ID, |role| role.thread_id);
    let thread_name = role
        .as_ref()
        .map_or_else(String::new, |role| role.thread_name.clone());
    let resource_limits = role
        .as_ref()
        .and_then(|role| role.memory_limit)
        .map_or_else(
            || serde_json::json!({}),
            |bytes| {
                serde_json::json!({
                    "maxOldGenerationSizeMb": bytes as f64 / (1024.0 * 1024.0),
                })
            },
        );
    let config_json = serde_json::json!({
        "hostEnabled": config.host_enabled,
        "isMainThread": role.is_none(),
        "threadId": thread_id,
        "threadName": thread_name,
        "resourceLimits": resource_limits,
    });
    let script = format!(
        r#"((root, config) => {{
    const eventsMod = root["node:events"];
    const processMod = root["node:process"];
    const wtEnv = root.__vaelWorkerEnv;
    const loadHost = root.__vaelLoadWorkerHost;
    const bootEventEmitter = wtEnv && typeof wtEnv.EventEmitterCtor === "function"
        ? wtEnv.EventEmitterCtor
        : eventsMod.EventEmitter;
    root.__vaelSetWorkerHostInit((wtMod) => {{
        const installer = loadHost();
        installer({{ __proto__: null, "node:worker_threads": wtMod, "node:events": eventsMod, "node:process": processMod, EventEmitter: bootEventEmitter }}, config, wtEnv);
    }});
    {eager_worker_init}
}})(globalThis.{bootstrap}, {config});"#,
        bootstrap = crate::node_compat::NODE_BOOTSTRAP_GLOBAL,
        config = config_json,
        eager_worker_init = if role.is_some() {
            r#"root["node:worker_threads"] = root.__vaelGetBuiltin("node:worker_threads");"#
        } else {
            ""
        }
    );
    js.execute_script("<vaeljs:worker-threads-host>", script)
        .map_err(|err| err.to_string())?;
    if let Some(role) = role {
        // NWT-03: take (release) the Rust copy now that it is installed
        // into the isolate; the role must not retain it for its lifetime.
        let worker_data = role
            .worker_data
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
        if let Some(worker_data) = worker_data {
            install_worker_data(js, &worker_data)?;
        }
    }
    Ok(())
}

fn install_worker_data(
    js: &mut deno_core::JsRuntime,
    worker_data: &WorkerValue,
) -> Result<(), String> {
    let context = js.main_context();
    v8::scope!(let scope, js.v8_isolate());
    let context_local = v8::Local::new(scope, context);
    let scope = &mut v8::ContextScope::new(scope, context_local);
    let global = scope.get_current_context().global(scope);
    let root_key = v8::String::new(scope, crate::node_compat::NODE_BOOTSTRAP_GLOBAL)
        .ok_or_else(|| "cannot allocate worker bootstrap key".to_owned())?;
    let root = global
        .get(scope, root_key.into())
        .ok_or_else(|| "missing node compat bootstrap global".to_owned())?;
    let root = v8::Local::<v8::Object>::try_from(root)
        .map_err(|_| "node compat bootstrap is not an object".to_owned())?;
    let module_key = v8::String::new(scope, "node:worker_threads")
        .ok_or_else(|| "cannot allocate worker_threads key".to_owned())?;
    let module = root
        .get(scope, module_key.into())
        .ok_or_else(|| "missing node:worker_threads module".to_owned())?;
    let module = v8::Local::<v8::Object>::try_from(module)
        .map_err(|_| "node:worker_threads module is not an object".to_owned())?;
    let value = transport_value_to_v8(scope, worker_data).map_err(|err| err.message)?;
    let data_key = v8::String::new(scope, "workerData")
        .ok_or_else(|| "cannot allocate workerData key".to_owned())?;
    if module.set(scope, data_key.into(), value) != Some(true) {
        return Err("cannot install workerData".to_owned());
    }
    Ok(())
}

#[derive(Deserialize)]
struct SpawnDescriptor {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "memoryLimitBytes")]
    memory_limit_bytes: Option<u64>,
    #[serde(default)]
    env: HashMap<String, String>,
    /// `options.argv` tail appended after `[execPath, entry]` (NWT-02).
    #[serde(default)]
    argv: Vec<String>,
    /// `options.execArgv` appended after the parent exec argv (NWT-02).
    #[serde(default, rename = "execArgv")]
    exec_argv: Vec<String>,
}

/// Bounds for worker `argv`/`execArgv` arrays (NWT-02).
const MAX_WORKER_ARGV_ENTRIES: usize = 1024;
const MAX_WORKER_ARGV_BYTES: usize = 1024 * 1024;

fn worker_argv_within_limits(argv: &[String], exec_argv: &[String]) -> bool {
    argv.len().saturating_add(exec_argv.len()) <= MAX_WORKER_ARGV_ENTRIES
        && argv
            .iter()
            .chain(exec_argv.iter())
            .try_fold(0usize, |sum, item| sum.checked_add(item.len()))
            .is_some_and(|total| total <= MAX_WORKER_ARGV_BYTES)
}

fn bridge_error_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    class: &str,
    code: Option<&str>,
    name: &str,
    message: &str,
) -> v8::Local<'s, v8::Value> {
    let object = null_object(scope);
    let error = null_object(scope);
    set_string(scope, error, "class", class);
    if let Some(code) = code {
        set_string(scope, error, "code", code);
    }
    set_string(scope, error, "name", name);
    set_string(scope, error, "message", message);
    set(scope, object, "error", error.into());
    object.into()
}

fn try_set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: &str,
    value: v8::Local<'s, v8::Value>,
) -> bool {
    let Some(key) = v8::String::new(scope, key) else {
        return false;
    };
    object.create_data_property(scope, key.into(), value) == Some(true)
}

fn try_set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: &str,
    value: &str,
) -> bool {
    let Some(value) = v8::String::new(scope, value) else {
        return false;
    };
    try_set(scope, object, key, value.into())
}

fn try_set_number<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: &str,
    value: f64,
) -> bool {
    try_set(scope, object, key, v8::Number::new(scope, value).into())
}

fn set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: &str,
    value: &str,
) {
    let _ = try_set_string(scope, object, key, value);
}

fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: &str,
    value: v8::Local<'s, v8::Value>,
) {
    let _ = try_set(scope, object, key, value);
}

fn null_object<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let prototype = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[])
}

fn set_number<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    key: &str,
    value: f64,
) {
    let _ = try_set_number(scope, object, key, value);
}

fn build_spawn_result_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    thread_id: u64,
    thread_name: &str,
    memory_limit: Option<usize>,
) -> Option<v8::Local<'s, v8::Object>> {
    let object = null_object(scope);
    if !try_set_number(scope, object, "threadId", thread_id as f64)
        || !try_set_string(scope, object, "threadName", thread_name)
    {
        return None;
    }
    let limits = null_object(scope);
    if let Some(bytes) = memory_limit
        && !try_set_number(
            scope,
            limits,
            "maxOldGenerationSizeMb",
            bytes as f64 / (1024.0 * 1024.0),
        )
    {
        return None;
    }
    if !try_set(scope, object, "resourceLimits", limits.into()) {
        return None;
    }
    Some(object)
}

fn event_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    event: &WorkerEvent,
) -> v8::Local<'s, v8::Value> {
    let object = null_object(scope);
    match event {
        WorkerEvent::Online { .. } => set_string(scope, object, "kind", "online"),
        WorkerEvent::Message { value, .. } => {
            set_string(scope, object, "kind", "message");
            match transport_value_to_v8(scope, value) {
                Ok(value) => set(scope, object, "value", value),
                Err(err) => {
                    set_string(scope, object, "kind", "error");
                    set_string(scope, object, "name", err.name);
                    set_string(scope, object, "message", &err.message);
                }
            }
        }
        WorkerEvent::Error {
            name,
            message,
            stack,
            ..
        } => {
            set_string(scope, object, "kind", "error");
            set_string(scope, object, "name", name);
            set_string(scope, object, "message", message);
            if let Some(stack) = stack {
                set_string(scope, object, "stack", stack);
            }
        }
        WorkerEvent::Exit { code, .. } => {
            set_string(scope, object, "kind", "exit");
            set_number(scope, object, "code", f64::from(*code));
        }
    }
    object.into()
}

fn worker_by_id(state: &OpState, id: u32) -> Option<(Arc<WorkerDelivery>, Arc<WorkerShared>)> {
    let host = state.try_borrow::<WorkerHostState>()?;
    let workers = host.workers.borrow();
    workers
        .get(&u64::from(id))
        .map(|worker| (Arc::clone(&worker.delivery), Arc::clone(&worker.shared)))
}

fn read_bounded_v8_string(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max_utf8_bytes: usize,
    type_err: &'static str,
    range_code: &'static str,
    range_err: &'static str,
) -> Result<String, ValueCloneError> {
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(ValueCloneError::type_error(
            "ERR_INVALID_ARG_TYPE",
            type_err,
        ));
    };
    if string.utf8_length(scope) > max_utf8_bytes {
        return Err(ValueCloneError::range_error(range_code, range_err));
    }
    Ok(string.to_rust_string_lossy(scope))
}

fn read_truncated_utf8(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max_bytes: usize,
    fallback: &str,
) -> String {
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return fallback.to_owned();
    };
    let len = string.utf8_length(scope);
    if len <= max_bytes {
        return string.to_rust_string_lossy(scope);
    }
    let keep = max_bytes.saturating_sub(TRUNCATED_SUFFIX.len());
    let mut buf = vec![0u8; keep];
    let written = string.write_utf8_v2(scope, &mut buf, v8::WriteFlags::kReplaceInvalidUtf8, None);
    let prefix = match std::str::from_utf8(&buf[..written]) {
        Ok(valid) => valid,
        Err(err) => std::str::from_utf8(&buf[..err.valid_up_to()]).unwrap_or(""),
    };
    let mut out = String::with_capacity(prefix.len() + TRUNCATED_SUFFIX.len());
    out.push_str(prefix);
    out.push_str(TRUNCATED_SUFFIX);
    out
}

fn caller_is_confined(scope: &mut v8::PinScope<'_, '_>, state: &OpState) -> bool {
    const MAX_STACK_FRAMES: usize = 128;
    let policy = state.try_borrow::<std::rc::Rc<crate::npm_cjs::NpmCjsPolicy>>();
    let has_local_cjs = policy.is_some_and(|p| p.has_local_cjs_loaded());
    // `loaded_cjs` covers CJS wrappers compiled under their real
    // filename by `op_npm_cjs_eval_function` (NMOD-04), which may be
    // the only confinement record for that load (Lite parity).
    let has_loaded_cjs = policy.is_some_and(|p| p.require_esm_scope().has_loaded_cjs());
    let has_confined = policy.is_some_and(|p| p.require_esm_scope().has_confined())
        || has_local_cjs
        || has_loaded_cjs;
    let Some(trace) = v8::StackTrace::current_stack_trace(scope, MAX_STACK_FRAMES) else {
        return has_confined;
    };
    let count = trace.get_frame_count();
    if count == 0 {
        return has_confined;
    }
    // R2 C1: scan EVERY frame. Deciding on the first non-internal frame
    // let a confined CJS module (or require(esm) graph) launder the
    // spawn through an unconfined ESM trampoline, vm.runInThisContext /
    // vm.compileFunction code, or a helper in an ordinary ESM file:
    // the trampoline frame looked benign and stopped the walk before
    // the confined caller below it. Internal bootstrap frames
    // (`<vaeljs:*>`, `vael-npm-cjs:*`, `node:`) are skipped; a spawn is
    // denied when ANY remaining frame is confined, eval-origin, or
    // classified untrusted by the shared cjs_caller rules. A stack with
    // no external frame at all still fails closed once any confined
    // module has loaded, and ordinary ESM spawns (sync or deferred)
    // still succeed after a confined CJS module merely loaded.
    // R3 C1: a stack at/over the inspection cap may hide a confined
    // frame below the window (e.g. 130-frame ESM recursion launched
    // from confined CJS); fail closed whenever confinement is armed.
    if count >= MAX_STACK_FRAMES && has_confined {
        return true;
    }
    let inspect = count.min(MAX_STACK_FRAMES);
    let mut saw_external = false;
    for index in 0..inspect {
        let Some(frame) = trace.get_frame(scope, index) else {
            continue;
        };
        if frame.is_wasm() {
            return true;
        }
        let script_name = frame
            .get_script_name(scope)
            .map(|s| s.to_rust_string_lossy(scope));
        let Some(name) = script_name.as_deref() else {
            // Unnamed frames are the host installer (not eval: skip) or
            // eval-compiled bodies such as confined CJS modules (eval
            // with no script name: fail closed when any confined module
            // has loaded).
            if frame.is_eval() && has_confined {
                return true;
            }
            continue;
        };
        if name == "<vaeljs:npm-cjs>" {
            return true;
        }
        if vaeljs_node_core::cjs_caller::is_internal_frame(name) {
            continue;
        }
        // R3 C1: empty names carry no provenance and must not mark the
        // stack as external before the eval/npm checks below.
        if name.is_empty() {
            if frame.is_eval() && has_confined {
                return true;
            }
            continue;
        }
        saw_external = true;
        if policy.is_some_and(|p| p.require_esm_scope().confines(name)) {
            return true;
        }
        // NMOD-04 compiles CJS wrappers under their canonical id
        // (an `npm://` URL or a plain local path such as
        // `/tmp/root/helper.cjs`), so their frames are named,
        // non-eval frames that the `confines`, `npm://`, untrusted,
        // and eval checks below all miss. Membership in the
        // loaded-CJS set is the record that a frame is confined
        // (Lite parity: `confines_loaded_cjs`). ESM frames arrive
        // as `file://` URLs and never match a recorded CJS id.
        if policy.is_some_and(|p| p.require_esm_scope().confines_loaded_cjs(name)) {
            return true;
        }
        // R3 C1: unify npm:// handling before the eval branch so an
        // eval-origin npm:// frame cannot `continue` past the guard.
        if has_confined && name.starts_with("npm://") {
            return true;
        }
        if vaeljs_node_core::cjs_caller::is_untrusted_frame(name) {
            return true;
        }
        if frame.is_eval() {
            // npm:// ESM modules are reported eval-origin by V8 module
            // compilation even without confinement; keep scanning so a
            // confined frame below still denies, but do not trust the
            // eval mark alone for them.
            if name.starts_with("npm://") {
                continue;
            }
            return true;
        }
    }
    if saw_external { false } else { has_confined }
}

#[op2(reentrant)]
fn op_vael_worker_spawn<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<RefCell<OpState>>,
    specifier_val: v8::Local<'s, v8::Value>,
    eval: bool,
    options_json_val: v8::Local<'s, v8::Value>,
    worker_data: v8::Local<'s, v8::Value>,
    transfer_list: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    // Reentrant (R2 H2): graph encoding below can run guest getters that
    // re-enter ops; no OpState borrow is held across it.
    if caller_is_confined(scope, &state.borrow()) {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_ACCESS_DENIED"),
            "Error",
            "Confined CJS or require(esm) modules cannot spawn workers",
        );
    }
    let specifier = match read_bounded_v8_string(
        scope,
        specifier_val,
        MAX_WORKER_ENTRY_BYTES,
        "The \"filename\" argument must be a string",
        "ERR_INVALID_ARG_VALUE",
        "worker entrypoint is invalid",
    ) {
        Ok(s) => s,
        Err(err) => return bridge_clone_error(scope, err),
    };
    let options_json = match read_bounded_v8_string(
        scope,
        options_json_val,
        MAX_WORKER_VALUE_BYTES,
        "The \"options\" argument must serialize to a string",
        "ERR_OUT_OF_RANGE",
        "Worker environment exceeds supported limits",
    ) {
        Ok(s) => s,
        Err(err) => return bridge_clone_error(scope, err),
    };
    let descriptor: SpawnDescriptor = match serde_json::from_str(&options_json) {
        Ok(descriptor) => descriptor,
        Err(err) => {
            return bridge_error_object(
                scope,
                "TypeError",
                Some("ERR_INVALID_ARG_VALUE"),
                "TypeError",
                &format!("invalid worker options: {err}"),
            );
        }
    };
    // NWT-05: cap the worker name at the same 4 KiB bound as Lite.
    if descriptor.name.len() > MAX_WORKER_NAME_BYTES {
        return bridge_error_object(
            scope,
            "RangeError",
            Some("ERR_OUT_OF_RANGE"),
            "RangeError",
            "Worker name exceeds supported limits",
        );
    }
    // NWT-02: bound options.argv / options.execArgv.
    if !worker_argv_within_limits(&descriptor.argv, &descriptor.exec_argv) {
        return bridge_error_object(
            scope,
            "RangeError",
            Some("ERR_OUT_OF_RANGE"),
            "RangeError",
            "Worker argv exceeds supported limits",
        );
    }
    if descriptor.env.len() > MAX_WORKER_VALUE_NODES
        || descriptor
            .env
            .iter()
            .try_fold(0usize, |sum, (key, value)| {
                sum.checked_add(key.len())?.checked_add(value.len())
            })
            .is_none_or(|bytes| bytes > MAX_WORKER_VALUE_BYTES)
    {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_OUT_OF_RANGE"),
            "Error",
            "Worker environment exceeds supported limits",
        );
    }
    if let Err(error) = crate::runtime::validate_process_env_snapshot(&descriptor.env) {
        return bridge_error_object(
            scope,
            "RangeError",
            Some("ERR_OUT_OF_RANGE"),
            "RangeError",
            error.message(),
        );
    }
    let role = current_role();
    let policy = role.as_ref().map_or_else(
        || default_entry_policy(&state.borrow()),
        |role| role.entry_policy,
    );
    let entry = match resolve_worker_entry(&specifier, eval, policy) {
        Ok(entry) => entry,
        Err(error) => {
            return bridge_error_object(
                scope,
                "Error",
                Some(worker_entry_error_code(error)),
                "Error",
                worker_entry_error_message(error),
            );
        }
    };
    let captured_transfers = match capture_transfer_list(scope, transfer_list) {
        Ok(list) => list,
        Err(err) => return bridge_clone_error(scope, err),
    };
    let worker_data = match worker_graph_from_v8(scope, worker_data).map(wrap_wire_value) {
        Ok(value) => value,
        Err(err) => return bridge_clone_error(scope, err),
    };
    if let Err(err) = captured_transfers.verify_ready(scope) {
        return bridge_clone_error(scope, err);
    }

    let (parent_stdout, parent_stderr, parent_force_tty) = {
        let borrowed = state.borrow();
        borrowed
            .try_borrow::<crate::host_bridge::HostIoSinks>()
            .map(|sinks| (sinks.stdout.clone(), sinks.stderr.clone(), sinks.force_tty))
            .unwrap_or((None, None, None))
    };
    // NWT-02: the worker's execArgv is the parent's followed by
    // options.execArgv (introspection only; flags are never applied).
    let parent_exec_argv = {
        let borrowed = state.borrow();
        borrowed
            .try_borrow::<crate::runtime::ScriptExecArgv>()
            .map_or_else(Vec::new, |argv| argv.0.clone())
    };
    let mut worker_exec_argv = parent_exec_argv;
    worker_exec_argv.extend(descriptor.exec_argv.iter().cloned());
    // R2 L2: the merged parent+option execArgv must itself stay within
    // the entry/byte caps across nested workers.
    if worker_exec_argv.len() > MAX_WORKER_ARGV_ENTRIES
        || worker_exec_argv
            .iter()
            .try_fold(0usize, |sum, item| sum.checked_add(item.len()))
            .is_none_or(|bytes| bytes > MAX_WORKER_ARGV_BYTES)
    {
        return bridge_error_object(
            scope,
            "RangeError",
            Some("ERR_OUT_OF_RANGE"),
            "RangeError",
            "Worker argv exceeds supported limits",
        );
    }
    let (
        budget,
        group,
        host_enabled,
        node_globals,
        host_memory_limit,
        web_fetch_tree_budget,
        depth,
        environment,
        entry_policy,
        blocked_builtins,
        ffi_allowed,
        sea_assets,
        permissions,
    ) = {
        let borrowed = state.borrow();
        let host = match borrowed.try_borrow::<WorkerHostState>() {
            Some(host) => host,
            None => {
                return bridge_error_object(
                    scope,
                    "Error",
                    Some("ERR_WORKER_INIT_FAILED"),
                    "Error",
                    "worker host is not installed",
                );
            }
        };
        let depth = match role.as_ref() {
            Some(role) => role.depth.saturating_add(1),
            None => 1,
        };
        // Use the spawning isolate's canonical environment map so a nested
        // worker sees its immediate parent's latest updates and deletions.
        let environment = match role.as_ref() {
            Some(role) => role
                .environment
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .clone(),
            None => host.environment.clone(),
        };
        (
            host.budget.clone(),
            Arc::clone(&host.group),
            host.host_enabled,
            host.node_globals,
            host.memory_limit,
            Arc::clone(&host.web_fetch_tree_budget),
            depth,
            environment,
            host.entry_policy,
            host.blocked_builtins.clone(),
            host.ffi_allowed,
            match role.as_ref() {
                Some(role) => role.sea_assets.clone(),
                None => host.sea_assets.clone(),
            },
            // The child gets a narrowing overlay of the spawning isolate's
            // permission engine: ancestor revocations always block it,
            // while its own revocations/seal never affect the parent.
            match role.as_ref() {
                Some(role) => role.permissions.child_overlay(),
                None => match borrowed.try_borrow::<crate::perm_state::PermissionRuntimeState>() {
                    Some(perm) => perm.engine.child_overlay(),
                    None => std::sync::Arc::new(
                        vaeljs_module_policy::permissions::PermissionEngine::deny_all(),
                    ),
                },
            },
        )
    };
    if blocked_builtins
        .iter()
        .any(|spec| spec == "node:worker_threads")
    {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_ACCESS_DENIED"),
            "Error",
            "node:worker_threads is disabled because an embedder host module overrode it",
        );
    }
    let memory_limit = match descriptor.memory_limit_bytes {
        Some(requested) => {
            let requested = crate::runtime::effective_v8_memory_limit(
                usize::try_from(requested).unwrap_or(usize::MAX),
            );
            Some(host_memory_limit.map_or(requested, |limit| {
                crate::runtime::effective_v8_memory_limit(limit).min(requested)
            }))
        }
        None => host_memory_limit.map(crate::runtime::effective_v8_memory_limit),
    };
    let thread_name = descriptor.name.clone();
    let options = V8WorkerSpawn {
        entry,
        worker_data,
        name: descriptor.name,
        memory_limit,
        node_globals,
        host_enabled,
        depth,
    };
    match spawn_worker_inner(
        &budget,
        group,
        options,
        entry_policy,
        environment,
        descriptor.env,
        blocked_builtins,
        web_fetch_tree_budget,
        ffi_allowed,
        parent_stdout,
        parent_stderr,
        parent_force_tty,
        descriptor.argv,
        worker_exec_argv,
        sea_assets,
        permissions,
    ) {
        Ok(mut worker) => {
            let thread_id = worker.thread_id();
            // Build and verify the null-prototype JS result and detach every
            // pre-captured transfer buffer BEFORE publishing the worker into the
            // host table so partial spawn state cannot outlive a failure.
            let Some(object) =
                build_spawn_result_object(scope, thread_id, &thread_name, memory_limit)
            else {
                let _ = worker.shutdown();
                return bridge_error_object(
                    scope,
                    "Error",
                    Some("ERR_WORKER_INIT_FAILED"),
                    "Error",
                    "failed to construct worker spawn result",
                );
            };
            // Detach only the pre-captured native handles without re-reading JS.
            if let Err(err) = captured_transfers.detach_all() {
                let _ = worker.shutdown();
                return bridge_clone_error(scope, err);
            }
            let host_present = {
                let borrowed = state.borrow();
                borrowed.try_borrow::<WorkerHostState>().is_some()
            };
            if !host_present {
                let _ = worker.shutdown();
                return bridge_error_object(
                    scope,
                    "Error",
                    Some("ERR_WORKER_INIT_FAILED"),
                    "Error",
                    "worker host is not installed",
                );
            }
            {
                let borrowed = state.borrow();
                let host = borrowed
                    .try_borrow::<WorkerHostState>()
                    .expect("host presence checked above");
                host.workers.borrow_mut().insert(thread_id, worker);
            }
            object.into()
        }
        Err(error) => bridge_error_object(
            scope,
            "Error",
            Some("ERR_WORKER_INIT_FAILED"),
            "Error",
            spawn_error_message(error),
        ),
    }
}

fn default_entry_policy(state: &OpState) -> WorkerEntryPolicy {
    state
        .try_borrow::<WorkerHostState>()
        .map_or_else(WorkerEntryPolicy::deny_all, |host| host.entry_policy)
}

fn worker_entry_error_code(error: WorkerEntryError) -> &'static str {
    match error {
        WorkerEntryError::Empty | WorkerEntryError::Invalid => "ERR_INVALID_ARG_VALUE",
        WorkerEntryError::InvalidUrl => "ERR_INVALID_URL",
        WorkerEntryError::Forbidden => "ERR_ACCESS_DENIED",
        WorkerEntryError::UnsupportedScheme => "ERR_UNSUPPORTED_ESM_URL_SCHEME",
    }
}

fn worker_entry_error_message(error: WorkerEntryError) -> &'static str {
    match error {
        WorkerEntryError::Empty => "worker entrypoint must not be empty",
        WorkerEntryError::Invalid => "worker entrypoint is invalid",
        WorkerEntryError::InvalidUrl => "worker entrypoint URL is invalid",
        WorkerEntryError::Forbidden => "worker entrypoint transport is disabled",
        WorkerEntryError::UnsupportedScheme => "worker entrypoint scheme is not supported",
    }
}

fn spawn_error_message(error: WorkerSpawnError) -> &'static str {
    match error {
        WorkerSpawnError::LimitReached => "worker tree reached its active-worker limit",
        WorkerSpawnError::DepthExceeded => "worker tree reached its nesting-depth limit",
        WorkerSpawnError::ThreadSpawn => "the OS refused to start the worker thread",
        WorkerSpawnError::ForeignReservation => "worker reservation belongs to another budget",
    }
}

#[op2(reentrant)]
fn op_vael_worker_post<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<RefCell<OpState>>,
    #[smi] id: u32,
    value: v8::Local<'s, v8::Value>,
    transfer_list: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    // Reentrant (R2 H2): encoding runs guest getters; OpState is only
    // borrowed after encoding finishes.
    let captured_transfers = match capture_transfer_list(scope, transfer_list) {
        Ok(list) => list,
        Err(err) => return bridge_clone_error(scope, err),
    };
    let value = match worker_graph_from_v8(scope, value).map(wrap_wire_value) {
        Ok(value) => value,
        Err(err) => return bridge_clone_error(scope, err),
    };
    if let Err(err) = captured_transfers.verify_ready(scope) {
        return bridge_clone_error(scope, err);
    }
    let reservation = {
        let borrowed = state.borrow();
        let host = match borrowed.try_borrow::<WorkerHostState>() {
            Some(host) => host,
            None => {
                return bridge_error_object(
                    scope,
                    "Error",
                    Some("ERR_WORKER_INIT_FAILED"),
                    "Error",
                    "worker host is not installed",
                );
            }
        };
        let workers = host.workers.borrow();
        match workers.get(&u64::from(id)) {
            Some(worker) => worker.reserve_post_message(&value),
            None => Err(PostError::Closed),
        }
    };
    let (reservation, shared) = match reservation {
        Ok(res) => res,
        Err(PostError::Closed) => {
            return bridge_error_object(
                scope,
                "Error",
                Some("ERR_CLOSED_MESSAGE_PORT"),
                "Error",
                "worker is closed",
            );
        }
        Err(PostError::Queue(_)) => {
            return bridge_error_object(
                scope,
                "Error",
                Some("ERR_WORKER_MESSAGE_QUEUE_FULL"),
                "Error",
                "worker message queue is full",
            );
        }
        Err(PostError::Invalid) => {
            return bridge_clone_error(
                scope,
                ValueCloneError::data_clone("Value cannot be cloned"),
            );
        }
    };
    // Prepare the JS return object before detaching buffers or committing so no
    // fallible JS allocation occurs after irreversible transfer/enqueue effects.
    let object = null_object(scope);
    if !try_set(scope, object, "ok", v8::Boolean::new(scope, true).into()) {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_WORKER_INIT_FAILED"),
            "Error",
            "failed to construct post result",
        );
    }
    // Detach only after queue capacity is reserved; if detach fails, dropping
    // `reservation` releases the reserved slot without publishing any message.
    if let Err(err) = captured_transfers.detach_all() {
        return bridge_clone_error(scope, err);
    }
    reservation.commit(PortMessage {
        value,
        transferred_ports: Vec::new(),
    });
    shared.wake.notify_one();
    object.into()
}

#[op2]
fn op_vael_worker_recv<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: u32,
) -> v8::Local<'s, v8::Value> {
    let event = {
        let host = match state.try_borrow::<WorkerHostState>() {
            Some(host) => host,
            None => return v8::null(scope).into(),
        };
        let workers = host.workers.borrow();
        match workers.get(&u64::from(id)) {
            // Keep the wire form for JS: `try_recv` unwraps graphs into a
            // diagnostic tree for Rust callers, which would lose identity.
            Some(worker) => worker.delivery.try_pop_lifecycle(),
            None => None,
        }
    };
    match event {
        Some(event) => event_to_v8(scope, &event),
        None => v8::null(scope).into(),
    }
}

fn release_host_worker(host: &WorkerHostState, id: u32) -> bool {
    // NWT-16: end the RefCell borrow before dropping the owned worker
    // (whose drop joins the worker thread), so a stalled join cannot
    // block every other worker op on this isolate.
    let worker = {
        let mut workers = host.workers.borrow_mut();
        let key = u64::from(id);
        let can_release = workers
            .get(&key)
            .is_some_and(|worker| worker.delivery.is_closed() || worker.is_finished());
        if !can_release {
            return false;
        }
        workers.remove(&key)
    };
    let Some(worker) = worker else {
        return false;
    };
    worker.shared.released.store(true, Ordering::Release);
    worker.shared.unref.notify_one();
    drop(worker);
    true
}

#[op2(fast)]
fn op_vael_worker_release(state: &mut OpState, #[smi] id: u32) -> bool {
    let Some(host) = state.try_borrow::<WorkerHostState>() else {
        return false;
    };
    release_host_worker(host, id)
}

#[op2(fast)]
fn op_vael_worker_rollback(state: &mut OpState, #[smi] id: u32) -> bool {
    let Some(host) = state.try_borrow::<WorkerHostState>() else {
        return false;
    };
    let Some(mut worker) = host.workers.borrow_mut().remove(&u64::from(id)) else {
        return false;
    };
    let _ = worker.shutdown();
    true
}

#[op2]
async fn op_vael_worker_wait(state: std::rc::Rc<RefCell<OpState>>, #[smi] id: u32) -> bool {
    let delivery = {
        let state = state.borrow();
        worker_by_id(&state, id).map(|(delivery, _)| delivery)
    };
    let Some(delivery) = delivery else {
        return false;
    };
    loop {
        let notified = delivery.lifecycle_notify.notified();
        match delivery.poll_lifecycle() {
            Some(DeliveryWaitState::Ready) => return true,
            Some(DeliveryWaitState::Closed) => return false,
            None => {}
        }
        notified.await;
    }
}

#[op2]
fn op_vael_worker_recv_message<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    #[smi] id: u32,
) -> v8::Local<'s, v8::Value> {
    let event = {
        let host = match state.try_borrow::<WorkerHostState>() {
            Some(host) => host,
            None => return v8::null(scope).into(),
        };
        let workers = host.workers.borrow();
        match workers.get(&u64::from(id)) {
            Some(worker) => worker.delivery.try_pop_message(),
            None => None,
        }
    };
    match event {
        Some(event) => event_to_v8(scope, &event),
        None => v8::null(scope).into(),
    }
}

#[op2]
async fn op_vael_worker_wait_message(state: std::rc::Rc<RefCell<OpState>>, #[smi] id: u32) -> bool {
    let delivery = {
        let state = state.borrow();
        worker_by_id(&state, id).map(|(delivery, _)| delivery)
    };
    let Some(delivery) = delivery else {
        return false;
    };
    loop {
        let notified = delivery.message_notify.notified();
        match delivery.poll_message() {
            Some(DeliveryWaitState::Ready) => return true,
            Some(DeliveryWaitState::Closed) => return false,
            None => {}
        }
        notified.await;
    }
}

#[op2]
async fn op_vael_worker_hold(state: std::rc::Rc<RefCell<OpState>>, #[smi] id: u32) -> bool {
    let shared = {
        let state = state.borrow();
        worker_by_id(&state, id).map(|(_, shared)| shared)
    };
    let Some(shared) = shared else {
        return false;
    };
    loop {
        let notified = shared.unref.notified();
        if !shared.is_ref.load(Ordering::Acquire) || shared.released.load(Ordering::Acquire) {
            return false;
        }
        notified.await;
    }
}
#[op2(fast)]
fn op_vael_worker_terminate(state: &mut OpState, #[smi] id: u32) -> bool {
    let host = match state.try_borrow::<WorkerHostState>() {
        Some(host) => host,
        None => return false,
    };
    let workers = host.workers.borrow();
    match workers.get(&u64::from(id)) {
        Some(worker) => {
            worker.terminate();
            true
        }
        None => false,
    }
}

#[op2(fast)]
fn op_vael_worker_set_ref(state: &mut OpState, #[smi] id: u32, is_ref: bool) -> bool {
    let shared = {
        let host = match state.try_borrow::<WorkerHostState>() {
            Some(host) => host,
            None => return false,
        };
        let workers = host.workers.borrow();
        workers
            .get(&u64::from(id))
            .map(|worker| Arc::clone(&worker.shared))
    };
    match shared {
        Some(shared) => {
            shared.is_ref.store(is_ref, Ordering::Release);
            shared.unref.notify_one();
            true
        }
        None => false,
    }
}

// ---------------------------------------------------------------------------
// worker-side parentPort ops
// ---------------------------------------------------------------------------

#[op2(reentrant)]
fn op_vael_worker_parent_post<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<RefCell<OpState>>,
    value: v8::Local<'s, v8::Value>,
    transfer_list: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    // R3 H2-A: reentrant because graph encoding below can run guest
    // getters that re-enter ops (e.g. `console.log` or another
    // parentPort.postMessage). No OpState borrow is held across
    // `capture_transfer_list` / `worker_graph_from_v8`; the state
    // handle is taken only to satisfy the reentrant-op contract.
    drop(state);
    let Some(role) = current_role() else {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_WORKER_INIT_FAILED"),
            "Error",
            "not running inside a worker",
        );
    };
    if role.shared.closed.load(Ordering::Acquire) || role.termination.is_terminated() {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_CLOSED_MESSAGE_PORT"),
            "Error",
            "parentPort is closed",
        );
    }
    let captured_transfers = match capture_transfer_list(scope, transfer_list) {
        Ok(list) => list,
        Err(err) => return bridge_clone_error(scope, err),
    };
    let value = match worker_graph_from_v8(scope, value).map(wrap_wire_value) {
        Ok(value) => value,
        Err(err) => return bridge_clone_error(scope, err),
    };
    if let Err(err) = captured_transfers.verify_ready(scope) {
        return bridge_clone_error(scope, err);
    }
    // R3 H2-A: guest getters above may have closed/terminated this
    // worker re-entrantly; re-check before reserving/committing so a
    // post that raced a close cannot enqueue into a dead delivery.
    if role.shared.closed.load(Ordering::Acquire) || role.termination.is_terminated() {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_CLOSED_MESSAGE_PORT"),
            "Error",
            "parentPort is closed",
        );
    }
    let Some(reservation) = role.delivery.reserve_message(value.encoded_len()) else {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_WORKER_MESSAGE_QUEUE_FULL"),
            "Error",
            "worker message queue is full",
        );
    };
    // Prepare the JS return object before detaching buffers or committing so no
    // fallible JS allocation occurs after irreversible transfer/enqueue effects.
    let object = null_object(scope);
    if !try_set(scope, object, "ok", v8::Boolean::new(scope, true).into()) {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_WORKER_INIT_FAILED"),
            "Error",
            "failed to construct parent post result",
        );
    }
    // Detach before publishing so a failed transfer never delivers a partial event.
    if let Err(err) = captured_transfers.detach_all() {
        return bridge_clone_error(scope, err);
    }
    reservation.commit_message(role.thread_id, value);
    object.into()
}

#[op2]
fn op_vael_worker_parent_try_recv<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
) -> v8::Local<'s, v8::Value> {
    let envelope = null_object(scope);
    let Some(role) = current_role() else {
        set(
            scope,
            envelope,
            "hasMessage",
            v8::Boolean::new(scope, false).into(),
        );
        return envelope.into();
    };
    let value = role
        .pending
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .pop_front()
        .or_else(|| {
            role.group
                .receive_message_on_port(role.endpoint)
                .map(|message| message.value)
        });
    match value {
        Some(value) => match transport_value_to_v8(scope, &value) {
            Ok(value) => {
                set(scope, envelope, "value", value);
                set(
                    scope,
                    envelope,
                    "hasMessage",
                    v8::Boolean::new(scope, true).into(),
                );
            }
            Err(err) => {
                return bridge_error_object(
                    scope,
                    err.class,
                    Some(err.code),
                    err.name,
                    &err.message,
                );
            }
        },
        None => set(
            scope,
            envelope,
            "hasMessage",
            v8::Boolean::new(scope, false).into(),
        ),
    }
    envelope.into()
}

#[op2]
async fn op_vael_worker_parent_wait() -> bool {
    let Some(role) = current_role() else {
        return false;
    };
    loop {
        let notified = role.shared.wake.notified();
        if !role
            .pending
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .is_empty()
        {
            return true;
        }
        if let Some(message) = role.group.receive_message_on_port(role.endpoint) {
            role.pending
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .push_back(message.value);
            return true;
        }
        if role.shared.closed.load(Ordering::Acquire) || role.termination.is_terminated() {
            return false;
        }
        notified.await;
    }
}

#[op2(fast)]
fn op_vael_worker_parent_close() -> bool {
    let Some(role) = current_role() else {
        return false;
    };
    role.shared.closed.store(true, Ordering::Release);
    role.group.close_port(role.endpoint);
    role.shared.wake.notify_one();
    true
}

#[op2(reentrant)]
fn op_vael_worker_env_set<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<RefCell<OpState>>,
    key_val: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    // R2 H2/M4: key and value are bounded to the 1 MiB environment cap
    // during read/encode, and no OpState borrow is held while guest
    // getters may run during encoding.
    let key = match read_bounded_v8_string(
        scope,
        key_val,
        MAX_ENV_DATA_BYTES,
        "Worker environment key must be a string",
        "ERR_OUT_OF_RANGE",
        "Worker environment data exceeds supported limits",
    ) {
        Ok(key) => key,
        Err(err) => return bridge_clone_error(scope, err),
    };
    let value = match worker_graph_from_v8_with_limit(scope, value, MAX_ENV_DATA_BYTES)
        .map(wrap_wire_value)
    {
        Ok(value) => value,
        Err(mut err) => {
            // R2 M4: hitting the 1 MiB encode budget is a range error,
            // not a data-clone error.
            if err.message.contains("maximum payload size") {
                err = ValueCloneError::range_error(
                    "ERR_OUT_OF_RANGE",
                    "Worker environment data exceeds supported limits",
                );
            }
            return bridge_clone_error(scope, err);
        }
    };
    let result = if let Some(role) = current_role() {
        let mut environment = role
            .environment
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        environment.insert(key, value)
    } else {
        let mut borrowed = state.borrow_mut();
        match borrowed.try_borrow_mut::<WorkerHostState>() {
            Some(host) => host.environment.insert(key, value),
            None => {
                return bridge_error_object(
                    scope,
                    "Error",
                    Some("ERR_WORKER_INIT_FAILED"),
                    "Error",
                    "worker host is not installed",
                );
            }
        }
    };
    if result.is_err() {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_OUT_OF_RANGE"),
            "Error",
            "Worker environment data exceeds supported limits",
        );
    }
    let object = null_object(scope);
    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
    object.into()
}

#[op2(fast)]
fn op_vael_worker_env_delete<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    key_val: v8::Local<'s, v8::Value>,
) -> bool {
    let Ok(key_str) = v8::Local::<v8::String>::try_from(key_val) else {
        return false;
    };
    if key_str.utf8_length(scope) > MAX_ENV_DATA_BYTES {
        return false;
    }
    let key = key_str.to_rust_string_lossy(scope);
    if let Some(role) = current_role() {
        role.environment
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .remove(&key);
        return true;
    }
    if let Some(host) = state.try_borrow_mut::<WorkerHostState>() {
        host.environment.remove(&key);
        return true;
    }
    false
}

#[op2]
fn op_vael_worker_env_get<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    key_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let value = (|| {
        let key_str = v8::Local::<v8::String>::try_from(key_val).ok()?;
        if key_str.utf8_length(scope) > MAX_ENV_DATA_BYTES {
            return None;
        }
        let key = key_str.to_rust_string_lossy(scope);
        if let Some(role) = current_role() {
            role.environment
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .get(&key)
                .cloned()
        } else if let Some(host) = state.try_borrow::<WorkerHostState>() {
            host.environment.get(&key).cloned()
        } else {
            None
        }
    })();
    let object = null_object(scope);
    match value {
        Some(value) => {
            set(scope, object, "found", v8::Boolean::new(scope, true).into());
            match transport_value_to_v8(scope, &value) {
                Ok(value) => set(scope, object, "value", value),
                Err(err) => {
                    set(
                        scope,
                        object,
                        "found",
                        v8::Boolean::new(scope, false).into(),
                    );
                    set_string(scope, object, "message", &err.message);
                }
            }
        }
        None => set(
            scope,
            object,
            "found",
            v8::Boolean::new(scope, false).into(),
        ),
    }
    object.into()
}

// ---------------------------------------------------------------------------
// Cross-isolate BroadcastChannel (NWT-14)
//
// Subscriptions live in the shared WorkerGroupState (the same table the
// Rust broadcast API uses); each isolate only ever touches subscriptions
// it created itself (tracked in WorkerHostState::broadcast_notifies).
// ---------------------------------------------------------------------------

fn broadcast_name(
    scope: &mut v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<String, ValueCloneError> {
    read_bounded_v8_string(
        scope,
        value,
        16 * 1024 * 1024,
        "BroadcastChannel name must be a string",
        "ERR_OUT_OF_RANGE",
        "BroadcastChannel name exceeds supported limits",
    )
}

#[op2]
fn op_vael_broadcast_subscribe<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    name_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let name = match broadcast_name(scope, name_val) {
        Ok(name) => name,
        Err(err) => return bridge_clone_error(scope, err),
    };
    let Some(host) = state.try_borrow::<WorkerHostState>() else {
        return bridge_error_object(
            scope,
            "Error",
            Some("ERR_WORKER_INIT_FAILED"),
            "Error",
            "worker host is not installed",
        );
    };
    match host
        .group
        .subscribe_owned(name.clone(), host.broadcast_token)
    {
        Ok(id) => {
            let notify = Arc::new(Notify::new());
            let wake_notify = Arc::clone(&notify);
            host.group.set_port_wake(
                id,
                Box::new(move || {
                    wake_notify.notify_one();
                }),
            );
            host.broadcast_notifies
                .borrow_mut()
                .insert(id, (name, notify));
            let object = null_object(scope);
            set_number(scope, object, "id", id as f64);
            object.into()
        }
        Err(BroadcastError::SubscriberLimit) => bridge_error_object(
            scope,
            "Error",
            Some("ERR_WORKER_MESSAGE_QUEUE_FULL"),
            "Error",
            "BroadcastChannel subscriber limit exceeded",
        ),
    }
}

/// Validates a broadcast subscription id arriving as a JS number (R2 L3:
/// ids are u64 in the group table, so they cross the op boundary as
/// validated safe-integer f64 values instead of truncating smi u32s).
fn broadcast_id(id: f64) -> Option<u64> {
    if id.is_finite() && id >= 0.0 && id.fract() == 0.0 && id <= 9_007_199_254_740_991.0 {
        Some(id as u64)
    } else {
        None
    }
}

#[op2(fast)]
fn op_vael_broadcast_has_remote<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    name_val: v8::Local<'s, v8::Value>,
) -> bool {
    // Bounded read before allocating a Rust String (R2 M4).
    let Ok(name) = broadcast_name(scope, name_val) else {
        return false;
    };
    let Some(host) = state.try_borrow::<WorkerHostState>() else {
        return false;
    };
    host.group.has_broadcast_remote(&name, host.broadcast_token)
}

#[op2(reentrant)]
fn op_vael_broadcast_post<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: Rc<RefCell<OpState>>,
    name_val: v8::Local<'s, v8::Value>,
    id: f64,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    // R2 H2: reentrant op. Ownership is checked, ALL OpState borrows are
    // dropped before graph encoding (guest getters may re-enter ops,
    // including bc.close()/bc.postMessage()/console.log), then ownership
    // is re-checked after encoding before publishing (closes the TOCTOU
    // where a getter closed the channel mid-encode).
    let name = match broadcast_name(scope, name_val) {
        Ok(name) => name,
        Err(err) => return bridge_clone_error(scope, err),
    };
    let Some(id) = broadcast_id(id) else {
        return bridge_error_object(
            scope,
            "TypeError",
            Some("ERR_INVALID_ARG_VALUE"),
            "TypeError",
            "Invalid broadcast subscription",
        );
    };
    let (group, token) = {
        let borrowed = state.borrow();
        let Some(host) = borrowed.try_borrow::<WorkerHostState>() else {
            return bridge_error_object(
                scope,
                "Error",
                Some("ERR_WORKER_INIT_FAILED"),
                "Error",
                "worker host is not installed",
            );
        };
        let own = host
            .broadcast_notifies
            .borrow()
            .get(&id)
            .is_some_and(|(own_name, _)| own_name == &name);
        if !own {
            return bridge_error_object(
                scope,
                "TypeError",
                Some("ERR_INVALID_ARG_VALUE"),
                "TypeError",
                "Invalid broadcast subscription",
            );
        }
        (Arc::clone(&host.group), host.broadcast_token)
    };
    let graph = match worker_graph_from_v8(scope, value).map(wrap_wire_value) {
        Ok(value) => value,
        Err(err) => return bridge_clone_error(scope, err),
    };
    let still_own = {
        let borrowed = state.borrow();
        borrowed
            .try_borrow::<WorkerHostState>()
            .is_some_and(|host| {
                host.broadcast_notifies
                    .borrow()
                    .get(&id)
                    .is_some_and(|(own_name, _)| own_name == &name)
            })
    };
    if !still_own {
        return bridge_error_object(
            scope,
            "TypeError",
            Some("ERR_INVALID_ARG_VALUE"),
            "TypeError",
            "Invalid broadcast subscription",
        );
    }
    // Native owner filtering: same-isolate delivery is the JS layer's
    // job; the group only fans out to other isolates' subscriptions.
    let delivered = group.broadcast_post_owned(&name, id, token, graph);
    let object = null_object(scope);
    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
    set_number(scope, object, "delivered", delivered as f64);
    object.into()
}

#[op2]
async fn op_vael_broadcast_next(state: std::rc::Rc<RefCell<OpState>>, id: f64) -> bool {
    let Some(id) = broadcast_id(id) else {
        return false;
    };
    let (group, name, notify) = {
        let state = state.borrow();
        let Some(host) = state.try_borrow::<WorkerHostState>() else {
            return false;
        };
        let notifies = host.broadcast_notifies.borrow();
        let Some(entry) = notifies.get(&id) else {
            return false;
        };
        (
            Arc::clone(&host.group),
            entry.0.clone(),
            Arc::clone(&entry.1),
        )
    };
    loop {
        let notified = notify.notified();
        if group.queued_message_count(id) > 0 {
            return true;
        }
        if !group.has_broadcast_subscriber(&name, id) {
            return false;
        }
        notified.await;
    }
}

#[op2]
fn op_vael_broadcast_receive<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    state: &mut OpState,
    id: f64,
) -> v8::Local<'s, v8::Value> {
    let Some(id) = broadcast_id(id) else {
        let object = null_object(scope);
        set(
            scope,
            object,
            "found",
            v8::Boolean::new(scope, false).into(),
        );
        return object.into();
    };
    let Some(host) = state.try_borrow::<WorkerHostState>() else {
        let object = null_object(scope);
        set(
            scope,
            object,
            "found",
            v8::Boolean::new(scope, false).into(),
        );
        return object.into();
    };
    if !host.broadcast_notifies.borrow().contains_key(&id) {
        let object = null_object(scope);
        set(
            scope,
            object,
            "found",
            v8::Boolean::new(scope, false).into(),
        );
        return object.into();
    }
    let object = null_object(scope);
    match host.group.receive_message_on_port(id) {
        Some(message) => {
            set(scope, object, "found", v8::Boolean::new(scope, true).into());
            match transport_value_to_v8(scope, &message.value) {
                Ok(value) => set(scope, object, "value", value),
                Err(err) => {
                    set(
                        scope,
                        object,
                        "found",
                        v8::Boolean::new(scope, false).into(),
                    );
                    set_string(scope, object, "message", &err.message);
                }
            }
        }
        None => set(
            scope,
            object,
            "found",
            v8::Boolean::new(scope, false).into(),
        ),
    }
    object.into()
}

#[op2(fast)]
fn op_vael_broadcast_close(state: &mut OpState, id: f64) -> bool {
    let Some(id) = broadcast_id(id) else {
        return false;
    };
    let Some(host) = state.try_borrow::<WorkerHostState>() else {
        return false;
    };
    let Some((name, notify)) = host.broadcast_notifies.borrow_mut().remove(&id) else {
        return false;
    };
    host.group.broadcast_close(&name, id);
    notify.notify_one();
    true
}

fn private_symbol<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str) -> v8::Local<'s, v8::Private> {
    let key = v8::String::new(scope, name);
    v8::Private::for_api(scope, key)
}

fn has_private_mark(
    scope: &mut v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
) -> bool {
    let sym = private_symbol(scope, name);
    object.has_private(scope, sym) == Some(true)
}

#[op2(fast)]
fn op_vael_worker_mark_uncloneable<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> bool {
    let Ok(object) = v8::Local::<v8::Object>::try_from(value) else {
        return false;
    };
    let sym = private_symbol(scope, UNCLONEABLE_PRIVATE_NAME);
    let truthy = v8::Boolean::new(scope, true);
    object.set_private(scope, sym, truthy.into()) == Some(true)
}

#[op2(fast)]
fn op_vael_worker_mark_untransferable<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> bool {
    let Ok(object) = v8::Local::<v8::Object>::try_from(value) else {
        return false;
    };
    let sym = private_symbol(scope, UNTRANSFERABLE_PRIVATE_NAME);
    let truthy = v8::Boolean::new(scope, true);
    object.set_private(scope, sym, truthy.into()) == Some(true)
}

#[op2(fast)]
fn op_vael_worker_is_untransferable<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    value: v8::Local<'s, v8::Value>,
) -> bool {
    let Ok(object) = v8::Local::<v8::Object>::try_from(value) else {
        return false;
    };
    has_private_mark(scope, object, UNTRANSFERABLE_PRIVATE_NAME)
}

struct CapturedTransferList<'s> {
    buffers: Vec<v8::Local<'s, v8::ArrayBuffer>>,
}

impl<'s> CapturedTransferList<'s> {
    fn verify_ready(&self, scope: &mut v8::PinScope<'s, '_>) -> Result<(), ValueCloneError> {
        for buffer in &self.buffers {
            if buffer.was_detached() {
                return Err(ValueCloneError::data_clone("ArrayBuffer is detached"));
            }
            if buffer.get_backing_store().is_shared() {
                return Err(ValueCloneError::data_clone(
                    "SharedArrayBuffer cannot be transferred",
                ));
            }
            if !buffer.is_detachable() {
                return Err(ValueCloneError::data_clone(
                    "ArrayBuffer is not transferable",
                ));
            }
            let object: v8::Local<'s, v8::Object> = (*buffer).into();
            if has_private_mark(scope, object, UNTRANSFERABLE_PRIVATE_NAME) {
                return Err(ValueCloneError::data_clone(
                    "Value is marked as untransferable",
                ));
            }
        }
        Ok(())
    }

    fn detach_all(&self) -> Result<(), ValueCloneError> {
        for buffer in &self.buffers {
            if buffer.was_detached() {
                return Err(ValueCloneError::data_clone("ArrayBuffer is detached"));
            }
            if buffer.get_backing_store().is_shared() {
                return Err(ValueCloneError::data_clone(
                    "SharedArrayBuffer cannot be transferred",
                ));
            }
            if !buffer.is_detachable() {
                return Err(ValueCloneError::data_clone(
                    "ArrayBuffer is not transferable",
                ));
            }
        }
        for buffer in &self.buffers {
            if buffer.was_detached() {
                return Err(ValueCloneError::data_clone("ArrayBuffer is detached"));
            }
            if !buffer.is_detachable() {
                return Err(ValueCloneError::data_clone(
                    "ArrayBuffer is not transferable",
                ));
            }
            if buffer.detach(None) != Some(true) || !buffer.was_detached() {
                return Err(ValueCloneError::data_clone("ArrayBuffer failed to detach"));
            }
        }
        Ok(())
    }
}

/// Snapshots and validates `transferList` once into native `ArrayBuffer` handles
/// before message serialization or commit, using hash-bucket identity dedupe.
fn capture_transfer_list<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    transfer_list: v8::Local<'s, v8::Value>,
) -> Result<CapturedTransferList<'s>, ValueCloneError> {
    if transfer_list.is_undefined() {
        return Ok(CapturedTransferList {
            buffers: Vec::new(),
        });
    }
    let array = v8::Local::<v8::Array>::try_from(transfer_list).map_err(|_| {
        ValueCloneError::type_error(
            "ERR_INVALID_ARG_TYPE",
            "The \"transferList\" argument must be an array",
        )
    })?;
    let length = array.length() as usize;
    if length > MAX_TRANSFER_LIST {
        return Err(ValueCloneError::data_clone(
            "transferList exceeds supported limits",
        ));
    }
    let mut buffers = Vec::with_capacity(length);
    let mut seen: HashMap<i32, Vec<v8::Local<'s, v8::Object>>> = HashMap::new();
    for index in 0..length {
        let item = {
            v8::tc_scope!(let tc, scope);
            match array.get_index(tc, index as u32) {
                Some(item) => item,
                None => {
                    if tc.has_caught() {
                        let exc = tc.exception();
                        return Err(ValueCloneError::from_tc(tc, exc));
                    }
                    return Err(ValueCloneError::data_clone(
                        "transferList contains an empty entry",
                    ));
                }
            }
        };
        if item.is_shared_array_buffer() {
            return Err(ValueCloneError::data_clone(
                "SharedArrayBuffer cannot be transferred",
            ));
        }
        if item.is_array_buffer_view() {
            return Err(ValueCloneError::data_clone(
                "transferList contains a view that is not transferable",
            ));
        }
        let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(item) else {
            return Err(ValueCloneError::data_clone(
                "transferList contains a value that is not transferable",
            ));
        };
        let object: v8::Local<'s, v8::Object> = buffer.into();
        if has_private_mark(scope, object, UNTRANSFERABLE_PRIVATE_NAME) {
            return Err(ValueCloneError::data_clone(
                "Value is marked as untransferable",
            ));
        }
        let identity = object.get_identity_hash().get();
        let bucket = seen.entry(identity).or_default();
        if bucket.iter().any(|previous| previous.strict_equals(item)) {
            return Err(ValueCloneError::data_clone(
                "Transfer list contains duplicate entries",
            ));
        }
        bucket.push(object);
        if buffer.was_detached() {
            return Err(ValueCloneError::data_clone("ArrayBuffer is detached"));
        }
        if buffer.get_backing_store().is_shared() {
            return Err(ValueCloneError::data_clone(
                "SharedArrayBuffer cannot be transferred",
            ));
        }
        if !buffer.is_detachable() {
            return Err(ValueCloneError::data_clone(
                "ArrayBuffer is not transferable",
            ));
        }
        buffers.push(buffer);
    }
    Ok(CapturedTransferList { buffers })
}

#[op2(fast)]
fn op_vael_worker_uncaught<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    name_val: v8::Local<'s, v8::Value>,
    message_val: v8::Local<'s, v8::Value>,
    stack_val: v8::Local<'s, v8::Value>,
) {
    let Some(role) = current_role() else {
        return;
    };
    if role.termination.is_terminated() {
        return;
    }
    let name = read_truncated_utf8(scope, name_val, MAX_DIAGNOSTIC_NAME_BYTES, "Error");
    let message = read_truncated_utf8(scope, message_val, MAX_DIAGNOSTIC_MESSAGE_BYTES, "");
    let stack = read_truncated_utf8(scope, stack_val, MAX_DIAGNOSTIC_STACK_BYTES, "");
    let mut slot = role.uncaught.lock().unwrap_or_else(|err| err.into_inner());
    if slot.is_none() {
        *slot = Some(UncaughtError {
            name,
            message,
            stack: (!stack.is_empty()).then_some(stack),
        });
    }
    drop(slot);
    // Node exits a worker on an uncaught exception. Close the parent port and
    // interrupt the isolate so a still-pending ref'd op cannot keep the worker
    // alive after it has already reported the failure.
    role.shared.closed.store(true, Ordering::Release);
    role.group.close_port(role.endpoint);
    role.shared.wake.notify_one();
    role.shared.interrupt_isolate();
}

deno_core::extension!(
    vaeljs_worker_threads,
    ops = [
        op_vael_worker_spawn,
        op_vael_worker_post,
        op_vael_worker_recv,
        op_vael_worker_wait,
        op_vael_worker_recv_message,
        op_vael_worker_wait_message,
        op_vael_worker_release,
        op_vael_worker_rollback,
        op_vael_worker_hold,
        op_vael_worker_terminate,
        op_vael_worker_set_ref,
        op_vael_worker_parent_post,
        op_vael_worker_parent_try_recv,
        op_vael_worker_parent_wait,
        op_vael_worker_parent_close,
        op_vael_worker_env_set,
        op_vael_worker_env_delete,
        op_vael_worker_env_get,
        op_vael_worker_mark_uncloneable,
        op_vael_worker_mark_untransferable,
        op_vael_worker_is_untransferable,
        op_vael_worker_uncaught,
        op_vael_broadcast_subscribe,
        op_vael_broadcast_has_remote,
        op_vael_broadcast_post,
        op_vael_broadcast_next,
        op_vael_broadcast_receive,
        op_vael_broadcast_close,
    ],
);

// ---------------------------------------------------------------------------
// JavaScript <-> WorkerValue conversion
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ValueCloneState {
    nodes: usize,
    bytes: usize,
}

#[derive(Debug)]
struct ValueCloneError {
    class: &'static str,
    code: &'static str,
    name: &'static str,
    message: String,
    thrown: Option<v8::Global<v8::Value>>,
}

impl ValueCloneError {
    fn data_clone(message: impl Into<String>) -> Self {
        Self {
            class: "DataCloneError",
            code: "ERR_MISSING_TRANSFERABLE_IN_TRANSFER_LIST",
            name: "DataCloneError",
            message: message.into(),
            thrown: None,
        }
    }

    fn type_error(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            class: "TypeError",
            code,
            name: "TypeError",
            message: message.into(),
            thrown: None,
        }
    }

    fn range_error(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            class: "Error",
            code,
            name: "Error",
            message: message.into(),
            thrown: None,
        }
    }

    fn from_tc(
        scope: &mut v8::PinScope<'_, '_>,
        exception: Option<v8::Local<'_, v8::Value>>,
    ) -> Self {
        Self {
            class: "Error",
            code: "ERR_INVALID_ARG_VALUE",
            name: "Error",
            message: "exception thrown during structured clone".to_owned(),
            thrown: exception.map(|exc| v8::Global::new(scope, exc)),
        }
    }
}

fn bridge_clone_error<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    err: ValueCloneError,
) -> v8::Local<'s, v8::Value> {
    if let Some(exc_global) = err.thrown {
        let exc = v8::Local::new(scope, exc_global);
        scope.throw_exception(exc);
        return v8::undefined(scope).into();
    }
    bridge_error_object(scope, err.class, Some(err.code), err.name, &err.message)
}

fn count_node(state: &mut ValueCloneState, depth: usize) -> Result<(), ValueCloneError> {
    if depth > vaeljs_node_core::worker_threads::MAX_WORKER_VALUE_DEPTH {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum nesting depth",
        ));
    }
    state.nodes = state.nodes.saturating_add(1);
    if state.nodes > vaeljs_node_core::worker_threads::MAX_WORKER_VALUE_NODES {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum node count",
        ));
    }
    Ok(())
}

fn count_bytes(state: &mut ValueCloneState, amount: usize) -> Result<(), ValueCloneError> {
    state.bytes = state.bytes.saturating_add(amount);
    if state.bytes > vaeljs_node_core::worker_threads::MAX_WORKER_VALUE_BYTES {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum payload size",
        ));
    }
    Ok(())
}

fn object_property<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, ValueCloneError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Ok(None);
    };
    v8::tc_scope!(let tc, scope);
    let val = object.get(tc, key.into());
    if tc.has_caught() {
        let exc = tc.exception();
        return Err(ValueCloneError::from_tc(tc, exc));
    }
    Ok(val)
}

/// Read a string property after charging its UTF-8 length against the running
/// clone budget.
fn accounted_string_property<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut GraphEncodeState<'_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<String>, ValueCloneError> {
    let Some(value) = object_property(scope, object, name)? else {
        return Ok(None);
    };
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Ok(None);
    };
    graph_account_bytes(state, string.utf8_length(scope))?;
    Ok(Some(string.to_rust_string_lossy(scope)))
}

/// R3 H2-B: builds a RegExp flags string by invoking the
/// BOOT-CAPTURED intrinsic `RegExp.prototype` flag getters directly
/// on the `RegExp` receiver inside a `TryCatch` — zero prototype
/// walk, zero proxy hazard, zero mutable-prototype spoofing, and no
/// `object.get("flags")` fallback (the composite getter is itself
/// property-based and would consult guest own getters). The
/// individual accessors read the internal [[OriginalFlags]] slot.
fn regexp_flags_intrinsic<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    regexp: v8::Local<'s, v8::RegExp>,
    getters: &[Option<v8::Global<v8::Function>>; 8],
) -> Option<String> {
    let true_value = v8::Boolean::new(scope, true);
    let mut flags = String::new();
    for (index, (_prop, letter)) in REGEXP_FLAG_PROPS.iter().enumerate() {
        let getter_global = getters.get(index).and_then(Option::as_ref)?;
        let getter = v8::Local::new(scope, getter_global);
        let value = {
            v8::tc_scope!(let tc, scope);
            let result = getter.call(tc, regexp.into(), &[]);
            if tc.has_caught() {
                let _ = tc.exception();
                None
            } else {
                result
            }
        }?;
        if value.strict_equals(true_value.into()) {
            flags.push(*letter);
        }
    }
    Some(flags)
}

/// NWT-11: geometry of one view over its backing buffer. The buffer
/// itself is encoded as a (shared, memoized) graph node by the caller.
fn buffer_view_parts<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<(v8::Local<'s, v8::ArrayBuffer>, usize, usize), ValueCloneError> {
    let view = v8::Local::<v8::ArrayBufferView>::try_from(value)
        .map_err(|_| ValueCloneError::data_clone("failed to read ArrayBufferView"))?;
    let Some(buffer) = view.buffer(scope) else {
        return Err(ValueCloneError::data_clone("ArrayBufferView is detached"));
    };
    if buffer.was_detached() {
        return Err(ValueCloneError::data_clone("ArrayBufferView is detached"));
    }
    if buffer.get_backing_store().is_shared() {
        return Err(ValueCloneError::data_clone(
            "SharedArrayBuffer-backed views cannot be cloned",
        ));
    }
    let byte_offset = view.byte_offset();
    let byte_length = view.byte_length();
    // Shrunk resizable-ArrayBuffer views must be rejected cleanly rather
    // than serialized as degenerate 0-length views at offset 0.
    if byte_offset
        .checked_add(byte_length)
        .is_none_or(|end| end > buffer.byte_length())
    {
        return Err(ValueCloneError::data_clone(
            "ArrayBufferView exceeds its backing buffer",
        ));
    }
    Ok((buffer, byte_offset, byte_length))
}

/// Closed set of typed-array kinds that may cross the worker boundary.
///
/// Rehydration uses native V8 constructors, never a mutable global lookup, so a
/// receiving realm cannot intercept message delivery by replacing a global.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TypedArrayKind {
    Int8,
    Uint8,
    Uint8Clamped,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Float16,
    Float32,
    Float64,
    BigInt64,
    BigUint64,
}

impl TypedArrayKind {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Int8Array" => Self::Int8,
            "Uint8Array" => Self::Uint8,
            "Uint8ClampedArray" => Self::Uint8Clamped,
            "Int16Array" => Self::Int16,
            "Uint16Array" => Self::Uint16,
            "Int32Array" => Self::Int32,
            "Uint32Array" => Self::Uint32,
            "Float16Array" => Self::Float16,
            "Float32Array" => Self::Float32,
            "Float64Array" => Self::Float64,
            "BigInt64Array" => Self::BigInt64,
            "BigUint64Array" => Self::BigUint64,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::Int8 => "Int8Array",
            Self::Uint8 => "Uint8Array",
            Self::Uint8Clamped => "Uint8ClampedArray",
            Self::Int16 => "Int16Array",
            Self::Uint16 => "Uint16Array",
            Self::Int32 => "Int32Array",
            Self::Uint32 => "Uint32Array",
            Self::Float16 => "Float16Array",
            Self::Float32 => "Float32Array",
            Self::Float64 => "Float64Array",
            Self::BigInt64 => "BigInt64Array",
            Self::BigUint64 => "BigUint64Array",
        }
    }

    fn element_size(self) -> usize {
        match self {
            Self::Int8 | Self::Uint8 | Self::Uint8Clamped => 1,
            Self::Int16 | Self::Uint16 | Self::Float16 => 2,
            Self::Int32 | Self::Uint32 | Self::Float32 => 4,
            Self::Float64 | Self::BigInt64 | Self::BigUint64 => 8,
        }
    }

    fn from_value(value: v8::Local<'_, v8::Value>) -> Option<Self> {
        // Predicates are ordered from the most specific to the broadest; each
        // V8 predicate is exact, so order does not affect correctness.
        if value.is_int8_array() {
            Some(Self::Int8)
        } else if value.is_uint8_array() {
            Some(Self::Uint8)
        } else if value.is_uint8_clamped_array() {
            Some(Self::Uint8Clamped)
        } else if value.is_int16_array() {
            Some(Self::Int16)
        } else if value.is_uint16_array() {
            Some(Self::Uint16)
        } else if value.is_int32_array() {
            Some(Self::Int32)
        } else if value.is_uint32_array() {
            Some(Self::Uint32)
        } else if value.is_float16_array() {
            Some(Self::Float16)
        } else if value.is_float32_array() {
            Some(Self::Float32)
        } else if value.is_float64_array() {
            Some(Self::Float64)
        } else if value.is_big_int64_array() {
            Some(Self::BigInt64)
        } else if value.is_big_uint64_array() {
            Some(Self::BigUint64)
        } else {
            None
        }
    }

    fn to_v8<'s>(
        self,
        scope: &mut v8::PinScope<'s, '_>,
        buffer: v8::Local<'s, v8::ArrayBuffer>,
        byte_offset: usize,
        byte_length: usize,
    ) -> Result<v8::Local<'s, v8::Value>, ValueCloneError> {
        let element_size = self.element_size();
        if !byte_offset.is_multiple_of(element_size) || !byte_length.is_multiple_of(element_size) {
            return Err(ValueCloneError::data_clone(
                "TypedArray payload is not aligned to its element size",
            ));
        }
        if byte_offset
            .checked_add(byte_length)
            .is_none_or(|end| end > buffer.byte_length())
        {
            return Err(ValueCloneError::data_clone(
                "TypedArray view exceeds its backing buffer",
            ));
        }
        let elements = byte_length / element_size;
        let value = match self {
            Self::Int8 => v8::Int8Array::new(scope, buffer, byte_offset, elements).map(Into::into),
            Self::Uint8 => {
                v8::Uint8Array::new(scope, buffer, byte_offset, elements).map(Into::into)
            }
            Self::Uint8Clamped => {
                v8::Uint8ClampedArray::new(scope, buffer, byte_offset, elements).map(Into::into)
            }
            Self::Int16 => {
                v8::Int16Array::new(scope, buffer, byte_offset, elements).map(Into::into)
            }
            Self::Uint16 => {
                v8::Uint16Array::new(scope, buffer, byte_offset, elements).map(Into::into)
            }
            Self::Int32 => {
                v8::Int32Array::new(scope, buffer, byte_offset, elements).map(Into::into)
            }
            Self::Uint32 => {
                v8::Uint32Array::new(scope, buffer, byte_offset, elements).map(Into::into)
            }
            Self::Float16 => {
                v8::Float16Array::new(scope, buffer, byte_offset, elements).map(|array| {
                    // SAFETY: `Float16Array` is a `Value` subtype; the v8 crate lacks
                    // the convenience `From` impl for this one constructor only.
                    unsafe { v8::Local::<v8::Value>::cast_unchecked(array) }
                })
            }
            Self::Float32 => {
                v8::Float32Array::new(scope, buffer, byte_offset, elements).map(Into::into)
            }
            Self::Float64 => {
                v8::Float64Array::new(scope, buffer, byte_offset, elements).map(Into::into)
            }
            Self::BigInt64 => {
                v8::BigInt64Array::new(scope, buffer, byte_offset, elements).map(Into::into)
            }
            Self::BigUint64 => {
                v8::BigUint64Array::new(scope, buffer, byte_offset, elements).map(Into::into)
            }
        };
        value.ok_or_else(|| ValueCloneError::data_clone("failed to construct a typed array"))
    }
}

// Binary limbs keep V8 <-> wire conversion linear. The ceiling bounds the
// transient Rust allocation before any conversion starts.
const MAX_BIGINT_WORDS: usize = 1024;

fn bigint_to_words(
    bigint: v8::Local<'_, v8::BigInt>,
    state: &mut GraphEncodeState<'_>,
) -> Result<(bool, Vec<u64>), ValueCloneError> {
    let word_count = bigint.word_count();
    if word_count > MAX_BIGINT_WORDS {
        return Err(ValueCloneError::data_clone(
            "BigInt exceeds the worker clone limit",
        ));
    }
    graph_account_bytes(state, word_count.saturating_mul(8))?;
    if word_count == 0 {
        return Ok((false, Vec::new()));
    }
    let mut words = Vec::new();
    words.try_reserve_exact(word_count).map_err(|_| {
        ValueCloneError::data_clone("Structured clone value exceeds the maximum payload size")
    })?;
    words.resize(word_count, 0);
    let (negative, used) = bigint.to_words_array(&mut words);
    let used_len = used.len();
    words.truncate(used_len);
    Ok((negative, words))
}

fn bigint_from_words<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    negative: bool,
    words: &[u64],
) -> Result<v8::Local<'s, v8::BigInt>, ValueCloneError> {
    let used = words
        .iter()
        .rposition(|word| *word != 0)
        .map_or(0, |index| index + 1);
    if used > MAX_BIGINT_WORDS {
        return Err(ValueCloneError::data_clone(
            "BigInt exceeds the worker clone limit",
        ));
    }
    if used == 0 {
        return Ok(v8::BigInt::new_from_u64(scope, 0));
    }
    if used == 1 {
        let magnitude = words[0];
        if !negative {
            return Ok(v8::BigInt::new_from_u64(scope, magnitude));
        }
        // `i64::MIN` is exactly -2^63; every smaller magnitude fits too.
        if magnitude <= (i64::MAX as u64) + 1 {
            return Ok(v8::BigInt::new_from_i64(
                scope,
                (magnitude as i64).wrapping_neg(),
            ));
        }
    }
    v8::BigInt::new_from_words(scope, negative, &words[..used])
        .ok_or_else(|| ValueCloneError::data_clone("failed to allocate BigInt"))
}

fn regexp_flags(flags: &str) -> v8::RegExpCreationFlags {
    let mut result = v8::RegExpCreationFlags::empty();
    for flag in flags.chars() {
        result |= match flag {
            'g' => v8::RegExpCreationFlags::GLOBAL,
            'i' => v8::RegExpCreationFlags::IGNORE_CASE,
            'm' => v8::RegExpCreationFlags::MULTILINE,
            'y' => v8::RegExpCreationFlags::STICKY,
            'u' => v8::RegExpCreationFlags::UNICODE,
            's' => v8::RegExpCreationFlags::DOT_ALL,
            'd' => v8::RegExpCreationFlags::HAS_INDICES,
            'v' => v8::RegExpCreationFlags::UNICODE_SETS,
            _ => v8::RegExpCreationFlags::empty(),
        };
    }
    result
}

fn array_buffer_from_bytes<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: &[u8],
) -> v8::Local<'s, v8::ArrayBuffer> {
    if bytes.is_empty() {
        return v8::ArrayBuffer::new(scope, 0);
    }
    // NWT-06: move the owned Vec into the backing store instead of
    // copying it again into a boxed slice.
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes.to_vec()).make_shared();
    v8::ArrayBuffer::with_backing_store(scope, &store)
}

fn worker_value_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: &WorkerValue,
    depth: usize,
    state: &mut ValueCloneState,
) -> Result<v8::Local<'s, v8::Value>, ValueCloneError> {
    count_node(state, depth)?;
    Ok(match value {
        WorkerValue::Undefined => v8::undefined(scope).into(),
        WorkerValue::Null => v8::null(scope).into(),
        WorkerValue::Bool(flag) => v8::Boolean::new(scope, *flag).into(),
        WorkerValue::Number(number) => v8::Number::new(scope, *number).into(),
        WorkerValue::String(text) => {
            count_bytes(state, text.len())?;
            v8::String::new(scope, text)
                .ok_or_else(|| ValueCloneError::data_clone("failed to allocate a string"))?
                .into()
        }
        WorkerValue::BigInt { negative, words } => {
            count_bytes(state, words.len().saturating_mul(8))?;
            bigint_from_words(scope, *negative, words)?.into()
        }
        WorkerValue::Date(milliseconds) => v8::Date::new(scope, *milliseconds)
            .ok_or_else(|| ValueCloneError::data_clone("failed to allocate a Date"))?
            .into(),
        WorkerValue::RegExp { source, flags } => {
            count_bytes(state, source.len() + flags.len())?;
            let pattern = v8::String::new(scope, source)
                .ok_or_else(|| ValueCloneError::data_clone("failed to allocate RegExp source"))?;
            v8::RegExp::new(scope, pattern, regexp_flags(flags))
                .ok_or_else(|| ValueCloneError::data_clone("failed to allocate a RegExp"))?
                .into()
        }
        WorkerValue::Error {
            name,
            message,
            stack,
        } => {
            count_bytes(
                state,
                name.len() + message.len() + stack.as_ref().map_or(0, String::len),
            )?;
            let text = v8::String::new(scope, message).ok_or_else(|| {
                ValueCloneError::data_clone("failed to allocate an Error message")
            })?;
            let error = v8::Exception::error(scope, text);
            let object = error
                .to_object(scope)
                .ok_or_else(|| ValueCloneError::data_clone("failed to allocate an Error"))?;
            set_string(scope, object, "name", name);
            if let Some(stack) = stack {
                set_string(scope, object, "stack", stack);
            }
            error
        }
        WorkerValue::ArrayBuffer(bytes) => {
            count_bytes(state, bytes.len())?;
            array_buffer_from_bytes(scope, bytes).into()
        }
        WorkerValue::TypedArray {
            kind,
            bytes,
            byte_offset,
            byte_length,
            buffer_node,
        } => {
            if buffer_node.is_some() {
                return Err(ValueCloneError::data_clone(
                    "typed-array buffer reference outside a graph",
                ));
            }
            count_bytes(state, bytes.len())?;
            let kind = TypedArrayKind::from_name(kind).ok_or_else(|| {
                ValueCloneError::data_clone("unknown typed-array kind in worker message")
            })?;
            let buffer = array_buffer_from_bytes(scope, bytes);
            kind.to_v8(scope, buffer, *byte_offset, *byte_length)?
        }
        WorkerValue::DataView {
            bytes,
            byte_offset,
            byte_length,
            buffer_node,
        } => {
            if buffer_node.is_some() {
                return Err(ValueCloneError::data_clone(
                    "DataView buffer reference outside a graph",
                ));
            }
            count_bytes(state, bytes.len())?;
            if byte_offset
                .checked_add(*byte_length)
                .is_none_or(|end| end > bytes.len())
            {
                return Err(ValueCloneError::data_clone(
                    "DataView view exceeds its backing buffer",
                ));
            }
            let buffer = array_buffer_from_bytes(scope, bytes);
            v8::DataView::new(scope, buffer, *byte_offset, *byte_length).into()
        }
        WorkerValue::Array(items) => {
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                values.push(worker_value_to_v8(scope, item, depth + 1, state)?);
            }
            v8::Array::new_with_elements(scope, &values).into()
        }
        WorkerValue::Object(items) => {
            let object = v8::Object::new(scope);
            for (key, item) in items {
                count_bytes(state, key.len())?;
                let value = worker_value_to_v8(scope, item, depth + 1, state)?;
                let key = v8::String::new(scope, key).ok_or_else(|| {
                    ValueCloneError::data_clone("failed to allocate an object key")
                })?;
                if object.create_data_property(scope, key.into(), value) != Some(true) {
                    return Err(ValueCloneError::data_clone(
                        "failed to define an object property",
                    ));
                }
            }
            object.into()
        }
        WorkerValue::Map(items) => {
            let map = v8::Map::new(scope);
            for (key, item) in items {
                let key = worker_value_to_v8(scope, key, depth + 1, state)?;
                let item = worker_value_to_v8(scope, item, depth + 1, state)?;
                map.set(scope, key, item);
            }
            map.into()
        }
        WorkerValue::Set(items) => {
            let set = v8::Set::new(scope);
            for item in items {
                let item = worker_value_to_v8(scope, item, depth + 1, state)?;
                set.add(scope, item);
            }
            set.into()
        }
        WorkerValue::Port(_) | WorkerValue::Node(_) => {
            return Err(ValueCloneError::data_clone(
                "cross-thread MessagePort transfer is not implemented",
            ));
        }
        WorkerValue::Graph(graph) => {
            return worker_graph_to_v8(scope, graph);
        }
    })
}

// ---------------------------------------------------------------------------
// Wire graph codec (Phase 1B cycles and shared identity)
// ---------------------------------------------------------------------------

/// Encode-side memo table for shared references and cycles.
///
/// V8's identity hash is only a hint: distinct objects may share a hash. Each
/// bucket therefore keeps the object handle and is compared by V8 object
/// identity, so a collision never aliases one value onto another.
struct GraphEncodeState<'s> {
    nodes: Vec<WorkerValue>,
    bytes: usize,
    max_bytes: usize,
    edges: usize,
    seen: HashMap<i32, Vec<(v8::Local<'s, v8::Object>, u64)>>,
    shared_undefined: Option<u64>,
    /// R3 H2-B: boot-captured `RegExp.prototype` flag getters cloned
    /// into this scope for direct invocation on RegExp receivers.
    regexp_flag_getters: [Option<v8::Global<v8::Function>>; 8],
}

/// Upper bound on container child edges in one clone.
const MAX_WORKER_EDGES: usize = MAX_WORKER_VALUE_NODES * 4;

fn graph_account_bytes(
    state: &mut GraphEncodeState<'_>,
    amount: usize,
) -> Result<(), ValueCloneError> {
    state.bytes = state.bytes.saturating_add(amount);
    if state.bytes > state.max_bytes {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum payload size",
        ));
    }
    Ok(())
}

/// Charge a container's child edges and slot bytes, then reserve its item
/// vector before any element is read or copied.
fn graph_reserve_children<T>(
    state: &mut GraphEncodeState<'_>,
    slot_len: usize,
    edge_len: usize,
) -> Result<Vec<T>, ValueCloneError> {
    if slot_len > MAX_WORKER_VALUE_NODES || edge_len > MAX_WORKER_VALUE_NODES.saturating_mul(2) {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum node count",
        ));
    }
    state.edges = state.edges.saturating_add(edge_len);
    if state.edges > MAX_WORKER_EDGES {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum edge count",
        ));
    }
    graph_account_bytes(state, slot_len.saturating_mul(32))?;
    let mut items = Vec::new();
    items.try_reserve(slot_len).map_err(|_| {
        ValueCloneError::data_clone("Structured clone value exceeds the maximum payload size")
    })?;
    Ok(items)
}

fn graph_push_node(
    state: &mut GraphEncodeState<'_>,
    node: WorkerValue,
) -> Result<u64, ValueCloneError> {
    if state.nodes.len() >= MAX_WORKER_VALUE_NODES {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum node count",
        ));
    }
    graph_account_bytes(state, 16)?;
    state.nodes.try_reserve(1).map_err(|_| {
        ValueCloneError::data_clone("Structured clone value exceeds the maximum payload size")
    })?;
    state.nodes.push(node);
    Ok((state.nodes.len() - 1) as u64)
}

/// Builds a bounded [`WorkerGraph`] from one JavaScript value, preserving
/// cycles and shared references by object identity.
fn worker_graph_from_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<WorkerGraph, ValueCloneError> {
    worker_graph_from_v8_with_limit(scope, value, MAX_WORKER_VALUE_BYTES)
}

/// Graph encoding with an explicit byte budget enforced during the walk
/// (environmentData uses the 1 MiB cap instead of the 64 MiB clone cap).
fn worker_graph_from_v8_with_limit<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    max_bytes: usize,
) -> Result<WorkerGraph, ValueCloneError> {
    // R3 H2-B: clone the boot-captured flag getters into this scope
    // via OpState; fall back to a realm capture only when no worker
    // host was installed (direct unit-test calls).
    let regexp_flag_getters = {
        let op_state = deno_core::JsRuntime::op_state_from(scope);
        let borrowed = op_state.borrow();
        match borrowed.try_borrow::<WorkerHostState>() {
            Some(host) => std::array::from_fn(|index| {
                host.regexp_flag_getters[index]
                    .as_ref()
                    .map(|getter| v8::Global::new(scope, v8::Local::new(scope, getter)))
            }),
            None => capture_regexp_flag_getters(scope),
        }
    };
    let mut state = GraphEncodeState {
        nodes: Vec::new(),
        bytes: 0,
        max_bytes,
        edges: 0,
        seen: HashMap::new(),
        shared_undefined: None,
        regexp_flag_getters,
    };
    let root = graph_encode_value(scope, value, 0, &mut state)?;
    let graph = WorkerGraph::new(state.nodes, root);
    graph.validate().map_err(clone_limit_error)?;
    Ok(graph)
}

fn clone_limit_error(error: CloneLimitError) -> ValueCloneError {
    let message = match error {
        CloneLimitError::Nodes => "Structured clone value exceeds the maximum node count",
        CloneLimitError::Bytes => "Structured clone value exceeds the maximum payload size",
        CloneLimitError::Depth => "Structured clone value exceeds the maximum nesting depth",
        CloneLimitError::Reference => "Structured clone graph has an invalid reference",
    };
    ValueCloneError::data_clone(message)
}

fn graph_encode_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    depth: usize,
    state: &mut GraphEncodeState<'s>,
) -> Result<u64, ValueCloneError> {
    if depth > MAX_WORKER_VALUE_DEPTH {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum nesting depth",
        ));
    }
    if value.is_undefined() {
        return graph_push_node(state, WorkerValue::Undefined);
    }
    if value.is_null() {
        return graph_push_node(state, WorkerValue::Null);
    }
    if value.is_boolean() {
        return graph_push_node(state, WorkerValue::Bool(value.boolean_value(scope)));
    }
    if value.is_number() {
        let number = value
            .number_value(scope)
            .ok_or_else(|| ValueCloneError::data_clone("failed to read a number"))?;
        return graph_push_node(state, WorkerValue::Number(number));
    }
    if value.is_big_int() {
        let bigint = v8::Local::<v8::BigInt>::try_from(value)
            .map_err(|_| ValueCloneError::data_clone("failed to read BigInt"))?;
        let (negative, words) = bigint_to_words(bigint, state)?;
        return graph_push_node(state, WorkerValue::BigInt { negative, words });
    }
    if value.is_string() {
        let string = v8::Local::<v8::String>::try_from(value)
            .map_err(|_| ValueCloneError::data_clone("failed to read a string"))?;
        graph_account_bytes(state, string.utf8_length(scope))?;
        return graph_push_node(
            state,
            WorkerValue::String(string.to_rust_string_lossy(scope)),
        );
    }
    if value.is_symbol() || value.is_function() || value.is_proxy() {
        return Err(ValueCloneError::data_clone("Value could not be cloned"));
    }
    if value.is_shared_array_buffer() {
        return Err(ValueCloneError::data_clone(
            "SharedArrayBuffer cannot cross a worker boundary",
        ));
    }
    let object = value
        .to_object(scope)
        .ok_or_else(|| ValueCloneError::data_clone("failed to read an object"))?;
    if has_private_mark(scope, object, UNCLONEABLE_PRIVATE_NAME) {
        return Err(ValueCloneError::data_clone(
            "Value is marked as uncloneable",
        ));
    }
    let identity = object.get_identity_hash().get();
    if let Some(bucket) = state.seen.get(&identity)
        && let Some(entry) = bucket.iter().find(|entry| entry.0 == object)
    {
        return Ok(entry.1);
    }
    let index = graph_push_node(state, WorkerValue::Undefined)?;
    state
        .seen
        .entry(identity)
        .or_default()
        .push((object, index));
    let node = graph_encode_object(scope, value, object, depth, state)?;
    state.nodes[index as usize] = node;
    Ok(index)
}

fn graph_encode_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    object: v8::Local<'s, v8::Object>,
    depth: usize,
    state: &mut GraphEncodeState<'s>,
) -> Result<WorkerValue, ValueCloneError> {
    if value.is_array_buffer() {
        let buffer = v8::Local::<v8::ArrayBuffer>::try_from(value)
            .map_err(|_| ValueCloneError::data_clone("failed to read ArrayBuffer"))?;
        if buffer.was_detached() {
            return Err(ValueCloneError::data_clone("ArrayBuffer is detached"));
        }
        if buffer.get_backing_store().is_shared() {
            return Err(ValueCloneError::data_clone(
                "SharedArrayBuffer cannot cross a worker boundary",
            ));
        }
        let len = buffer.byte_length();
        graph_account_bytes(state, len)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| {
            ValueCloneError::data_clone("Structured clone value exceeds the maximum payload size")
        })?;
        bytes.resize(len, 0);
        if len > 0 {
            let view = v8::Uint8Array::new(scope, buffer, 0, len)
                .ok_or_else(|| ValueCloneError::data_clone("failed to view ArrayBuffer"))?;
            if view.copy_contents(&mut bytes) != len {
                return Err(ValueCloneError::data_clone("ArrayBuffer is detached"));
            }
        }
        return Ok(WorkerValue::ArrayBuffer(bytes));
    }
    if value.is_data_view() {
        // NWT-11: encode the backing buffer as a shared graph node and
        // keep the view geometry, so byteOffset/byteLength and sibling
        // buffer identity survive the crossing.
        let (buffer, byte_offset, byte_length) = buffer_view_parts(scope, value)?;
        let buffer_value: v8::Local<v8::Value> = buffer.into();
        let buffer_node = graph_encode_value(scope, buffer_value, depth, state)?;
        return Ok(WorkerValue::DataView {
            bytes: Vec::new(),
            byte_offset,
            byte_length,
            buffer_node: Some(buffer_node),
        });
    }
    if value.is_typed_array() {
        let kind = TypedArrayKind::from_value(value).ok_or_else(|| {
            ValueCloneError::data_clone("unknown typed-array kind in worker message")
        })?;
        let (buffer, byte_offset, byte_length) = buffer_view_parts(scope, value)?;
        let buffer_value: v8::Local<v8::Value> = buffer.into();
        let buffer_node = graph_encode_value(scope, buffer_value, depth, state)?;
        return Ok(WorkerValue::TypedArray {
            kind: kind.name().to_owned(),
            bytes: Vec::new(),
            byte_offset,
            byte_length,
            buffer_node: Some(buffer_node),
        });
    }
    if value.is_date() {
        let date = v8::Local::<v8::Date>::try_from(value)
            .map_err(|_| ValueCloneError::data_clone("failed to read Date"))?;
        return Ok(WorkerValue::Date(date.value_of()));
    }
    if value.is_reg_exp() {
        // Internal-slot reads (NV8-01 analogue for the worker graph):
        // source via the native RegExp getter, flags via the
        // RegExp.prototype accessor invoked on the instance, so own
        // guest getters on the regexp object are never consulted.
        let regexp = v8::Local::<v8::RegExp>::try_from(value)
            .map_err(|_| ValueCloneError::data_clone("failed to read RegExp"))?;
        let source_value = regexp.get_source(scope);
        graph_account_bytes(state, source_value.utf8_length(scope))?;
        let source = source_value.to_rust_string_lossy(scope);
        // R3 H2-B: no `object.get("flags")` fallback — a missing or
        // throwing boot-captured getter is a clone failure, never a
        // guest-property read.
        let flags = regexp_flags_intrinsic(scope, regexp, &state.regexp_flag_getters)
            .ok_or_else(|| ValueCloneError::data_clone("failed to read RegExp flags"))?;
        graph_account_bytes(state, flags.len())?;
        return Ok(WorkerValue::RegExp { source, flags });
    }
    if value.is_native_error() {
        let name = accounted_string_property(scope, state, object, "name")?
            .unwrap_or_else(|| "Error".to_owned());
        let message =
            accounted_string_property(scope, state, object, "message")?.unwrap_or_default();
        let stack = accounted_string_property(scope, state, object, "stack")?;
        return Ok(WorkerValue::Error {
            name,
            message,
            stack,
        });
    }
    if object.get_constructor_name().to_rust_string_lossy(scope) == "MessagePort" {
        return Err(ValueCloneError::data_clone(
            "cross-thread MessagePort transfer is not implemented",
        ));
    }

    if value.is_map() {
        let map = v8::Local::<v8::Map>::try_from(value)
            .map_err(|_| ValueCloneError::data_clone("failed to read Map"))?;
        let count = map.size();
        let mut items = graph_reserve_children(state, count, count.saturating_mul(2))?;
        let entries = map.as_array(scope);
        let length = entries.length();
        let mut index = 0;
        while index + 1 < length {
            let key = entries
                .get_index(scope, index)
                .ok_or_else(|| ValueCloneError::data_clone("failed to read Map key"))?;
            let item = entries
                .get_index(scope, index + 1)
                .ok_or_else(|| ValueCloneError::data_clone("failed to read Map value"))?;
            items.push((
                WorkerValue::Node(graph_encode_value(scope, key, depth + 1, state)?),
                WorkerValue::Node(graph_encode_value(scope, item, depth + 1, state)?),
            ));
            index += 2;
        }
        return Ok(WorkerValue::Map(items));
    }
    if value.is_set() {
        let set = v8::Local::<v8::Set>::try_from(value)
            .map_err(|_| ValueCloneError::data_clone("failed to read Set"))?;
        let count = set.size();
        let mut items = graph_reserve_children(state, count, count)?;
        let entries = set.as_array(scope);
        let length = entries.length();
        for index in 0..length {
            let item = entries
                .get_index(scope, index)
                .ok_or_else(|| ValueCloneError::data_clone("failed to read Set value"))?;
            items.push(WorkerValue::Node(graph_encode_value(
                scope,
                item,
                depth + 1,
                state,
            )?));
        }
        return Ok(WorkerValue::Set(items));
    }
    if value.is_array() {
        let array = v8::Local::<v8::Array>::try_from(value)
            .map_err(|_| ValueCloneError::data_clone("failed to read Array"))?;
        let length = array.length();
        let mut items = graph_reserve_children(state, length as usize, length as usize)?;
        let array_obj: v8::Local<'_, v8::Object> = array.into();
        for index in 0..length {
            let has_own_elem = {
                v8::tc_scope!(let tc, scope);
                let Some(key_str) = v8::Integer::new_from_unsigned(tc, index).to_string(tc) else {
                    if tc.has_caught() {
                        let exc = tc.exception();
                        return Err(ValueCloneError::from_tc(tc, exc));
                    }
                    return Err(ValueCloneError::data_clone("failed to read Array index"));
                };
                let key_name: v8::Local<'_, v8::Name> = key_str.into();
                let has = array_obj.has_own_property(tc, key_name);
                if tc.has_caught() {
                    let exc = tc.exception();
                    return Err(ValueCloneError::from_tc(tc, exc));
                }
                has == Some(true)
            };
            if !has_own_elem {
                let undefined_idx = if let Some(idx) = state.shared_undefined {
                    idx
                } else {
                    let idx = graph_push_node(state, WorkerValue::Undefined)?;
                    state.shared_undefined = Some(idx);
                    idx
                };
                items.push(WorkerValue::Node(undefined_idx));
                continue;
            }
            let item = {
                v8::tc_scope!(let tc, scope);
                let item = array.get_index(tc, index);
                if tc.has_caught() {
                    let exc = tc.exception();
                    return Err(ValueCloneError::from_tc(tc, exc));
                }
                item.unwrap_or_else(|| v8::undefined(tc).into())
            };
            items.push(WorkerValue::Node(graph_encode_value(
                scope,
                item,
                depth + 1,
                state,
            )?));
        }
        return Ok(WorkerValue::Array(items));
    }
    // NWT-10: any remaining object (class instances, null-prototype and
    // cross-realm objects) clones as a plain bag of own enumerable
    // string-keyed properties, matching Node's structured clone and
    // the Lite bridge. Genuinely uncloneable exotics stay rejected.
    if value.is_promise()
        || value.is_weak_map()
        || value.is_weak_set()
        || value.is_number_object()
        || value.is_string_object()
        || value.is_boolean_object()
    {
        return Err(ValueCloneError::data_clone(
            "Value could not be cloned across a worker boundary",
        ));
    }
    {
        let keys = {
            v8::tc_scope!(let tc, scope);
            let keys = object.get_own_property_names(
                tc,
                v8::GetPropertyNamesArgs {
                    mode: v8::KeyCollectionMode::OwnOnly,
                    property_filter: v8::PropertyFilter::ONLY_ENUMERABLE
                        | v8::PropertyFilter::SKIP_SYMBOLS,
                    index_filter: v8::IndexFilter::IncludeIndices,
                    key_conversion: v8::KeyConversionMode::ConvertToString,
                },
            );
            if tc.has_caught() {
                let exc = tc.exception();
                return Err(ValueCloneError::from_tc(tc, exc));
            }
            keys.ok_or_else(|| ValueCloneError::data_clone("failed to enumerate object keys"))?
        };
        let length = keys.length();
        let mut items = graph_reserve_children(state, length as usize, length as usize)?;
        for index in 0..length {
            let key = keys
                .get_index(scope, index)
                .ok_or_else(|| ValueCloneError::data_clone("failed to read object key"))?;
            let key = v8::Local::<v8::String>::try_from(key)
                .map_err(|_| ValueCloneError::data_clone("object key is not a string"))?;
            graph_account_bytes(state, key.utf8_length(scope))?;
            let name = key.to_rust_string_lossy(scope);
            let item = {
                v8::tc_scope!(let tc, scope);
                let item = object.get(tc, key.into());
                if tc.has_caught() {
                    let exc = tc.exception();
                    return Err(ValueCloneError::from_tc(tc, exc));
                }
                let Some(item) = item else {
                    continue;
                };
                item
            };
            items.push((
                name,
                WorkerValue::Node(graph_encode_value(scope, item, depth + 1, state)?),
            ));
        }
        return Ok(WorkerValue::Object(items));
    }
    #[allow(unreachable_code)]
    Err(ValueCloneError::data_clone(
        "Value could not be cloned across a worker boundary",
    ))
}

struct TreeExpandBudget {
    nodes: usize,
    bytes: usize,
}

impl TreeExpandBudget {
    fn charge_node(&mut self) -> Result<(), ValueCloneError> {
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > MAX_WORKER_VALUE_NODES {
            return Err(ValueCloneError::data_clone(
                "Structured clone value exceeds the maximum node count",
            ));
        }
        self.charge_bytes(16)
    }

    fn charge_bytes(&mut self, amount: usize) -> Result<(), ValueCloneError> {
        self.bytes = self.bytes.saturating_add(amount);
        if self.bytes > MAX_WORKER_VALUE_BYTES {
            return Err(ValueCloneError::data_clone(
                "Structured clone value exceeds the maximum payload size",
            ));
        }
        Ok(())
    }
}

fn expand_tree_item(
    nodes: &[WorkerValue],
    item: &WorkerValue,
    depth: usize,
    visiting: &mut [bool],
    budget: &mut TreeExpandBudget,
) -> Result<WorkerValue, ValueCloneError> {
    if depth > MAX_WORKER_VALUE_DEPTH {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum nesting depth",
        ));
    }
    match item {
        WorkerValue::Node(next) => expand_graph_node(nodes, *next, depth, visiting, budget),
        other => {
            budget.charge_node()?;
            expand_node_value(nodes, other, depth, visiting, budget)
        }
    }
}

/// Resolves a view's backing-buffer bytes for tree expansion (NWT-11):
/// graph views reference their buffer node, tree views carry it inline.
fn expand_view_buffer(
    nodes: &[WorkerValue],
    buffer_node: Option<u64>,
    inline_bytes: &[u8],
    depth: usize,
    visiting: &mut [bool],
    budget: &mut TreeExpandBudget,
) -> Result<Vec<u8>, ValueCloneError> {
    match buffer_node {
        None => {
            budget.charge_bytes(inline_bytes.len())?;
            Ok(inline_bytes.to_vec())
        }
        Some(index) => match expand_graph_node(nodes, index, depth + 1, visiting, budget)? {
            WorkerValue::ArrayBuffer(bytes) => Ok(bytes),
            _ => Err(ValueCloneError::data_clone(
                "view buffer node is not an ArrayBuffer",
            )),
        },
    }
}

fn expand_node_value(
    nodes: &[WorkerValue],
    node: &WorkerValue,
    depth: usize,
    visiting: &mut [bool],
    budget: &mut TreeExpandBudget,
) -> Result<WorkerValue, ValueCloneError> {
    Ok(match node {
        WorkerValue::Undefined => WorkerValue::Undefined,
        WorkerValue::Null => WorkerValue::Null,
        WorkerValue::Bool(flag) => WorkerValue::Bool(*flag),
        WorkerValue::Number(num) => WorkerValue::Number(*num),
        WorkerValue::Date(ms) => WorkerValue::Date(*ms),
        WorkerValue::Port(id) => WorkerValue::Port(*id),
        WorkerValue::Node(next) => expand_graph_node(nodes, *next, depth, visiting, budget)?,
        WorkerValue::String(s) => {
            budget.charge_bytes(s.len())?;
            WorkerValue::String(s.clone())
        }
        WorkerValue::BigInt { negative, words } => {
            budget.charge_bytes(words.len().saturating_mul(8))?;
            WorkerValue::BigInt {
                negative: *negative,
                words: words.clone(),
            }
        }
        WorkerValue::RegExp { source, flags } => {
            budget.charge_bytes(source.len().saturating_add(flags.len()))?;
            WorkerValue::RegExp {
                source: source.clone(),
                flags: flags.clone(),
            }
        }
        WorkerValue::Error {
            name,
            message,
            stack,
        } => {
            budget.charge_bytes(
                name.len()
                    .saturating_add(message.len())
                    .saturating_add(stack.as_ref().map_or(0, String::len)),
            )?;
            WorkerValue::Error {
                name: name.clone(),
                message: message.clone(),
                stack: stack.clone(),
            }
        }
        WorkerValue::ArrayBuffer(b) => {
            budget.charge_bytes(b.len())?;
            WorkerValue::ArrayBuffer(b.clone())
        }
        WorkerValue::DataView {
            bytes,
            byte_offset,
            byte_length,
            buffer_node,
        } => {
            // NWT-11: tree form carries the full backing buffer.
            let full_bytes =
                expand_view_buffer(nodes, *buffer_node, bytes, depth, visiting, budget)?;
            WorkerValue::DataView {
                bytes: full_bytes,
                byte_offset: *byte_offset,
                byte_length: *byte_length,
                buffer_node: None,
            }
        }
        WorkerValue::TypedArray {
            kind,
            bytes,
            byte_offset,
            byte_length,
            buffer_node,
        } => {
            budget.charge_bytes(kind.len())?;
            let full_bytes =
                expand_view_buffer(nodes, *buffer_node, bytes, depth, visiting, budget)?;
            WorkerValue::TypedArray {
                kind: kind.clone(),
                bytes: full_bytes,
                byte_offset: *byte_offset,
                byte_length: *byte_length,
                buffer_node: None,
            }
        }
        WorkerValue::Array(items) | WorkerValue::Set(items) => {
            budget.charge_bytes(items.len().saturating_mul(32))?;
            let mut values = Vec::new();
            values.try_reserve(items.len()).map_err(|_| {
                ValueCloneError::data_clone(
                    "Structured clone value exceeds the maximum payload size",
                )
            })?;
            for item in items {
                values.push(expand_tree_item(nodes, item, depth + 1, visiting, budget)?);
            }
            if matches!(node, WorkerValue::Set(_)) {
                WorkerValue::Set(values)
            } else {
                WorkerValue::Array(values)
            }
        }
        WorkerValue::Object(items) => {
            budget.charge_bytes(items.len().saturating_mul(32))?;
            let mut values = Vec::new();
            values.try_reserve(items.len()).map_err(|_| {
                ValueCloneError::data_clone(
                    "Structured clone value exceeds the maximum payload size",
                )
            })?;
            for (key, item) in items {
                budget.charge_bytes(key.len())?;
                let value = expand_tree_item(nodes, item, depth + 1, visiting, budget)?;
                values.push((key.clone(), value));
            }
            WorkerValue::Object(values)
        }
        WorkerValue::Map(items) => {
            budget.charge_bytes(items.len().saturating_mul(32))?;
            let mut values = Vec::new();
            values.try_reserve(items.len()).map_err(|_| {
                ValueCloneError::data_clone(
                    "Structured clone value exceeds the maximum payload size",
                )
            })?;
            for (key, item) in items {
                let key = expand_tree_item(nodes, key, depth + 1, visiting, budget)?;
                let item = expand_tree_item(nodes, item, depth + 1, visiting, budget)?;
                values.push((key, item));
            }
            WorkerValue::Map(values)
        }
        WorkerValue::Graph(inner) => {
            let mut inner_visiting = vec![false; inner.nodes().len()];
            expand_graph_node(
                inner.nodes(),
                inner.root(),
                depth + 1,
                &mut inner_visiting,
                budget,
            )?
        }
    })
}

fn expand_graph_node(
    nodes: &[WorkerValue],
    index: u64,
    depth: usize,
    visiting: &mut [bool],
    budget: &mut TreeExpandBudget,
) -> Result<WorkerValue, ValueCloneError> {
    if depth > MAX_WORKER_VALUE_DEPTH {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum nesting depth",
        ));
    }
    let idx = usize::try_from(index)
        .ok()
        .filter(|i| *i < nodes.len())
        .ok_or_else(|| ValueCloneError::data_clone("invalid worker message node reference"))?;
    budget.charge_node()?;
    if visiting[idx] {
        return Ok(WorkerValue::Node(index));
    }
    let node = &nodes[idx];
    visiting[idx] = true;
    let res = if let WorkerValue::Node(next) = node {
        expand_graph_node(nodes, *next, depth + 1, visiting, budget)
    } else {
        expand_node_value(nodes, node, depth, visiting, budget)
    };
    visiting[idx] = false;
    res
}

fn wire_to_tree(graph: &WorkerGraph) -> Result<WorkerValue, ValueCloneError> {
    let nodes = graph.nodes();
    let mut visiting = vec![false; nodes.len()];
    let mut budget = TreeExpandBudget { nodes: 0, bytes: 0 };
    expand_graph_node(nodes, graph.root(), 0, &mut visiting, &mut budget)
}

fn worker_graph_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    graph: &WorkerGraph,
) -> Result<v8::Local<'s, v8::Value>, ValueCloneError> {
    let nodes = graph.nodes();
    let mut cache: Vec<Option<v8::Local<'s, v8::Value>>> = vec![None; nodes.len()];
    render_graph_node(scope, nodes, graph.root(), &mut cache, 0)
}

fn render_graph_child<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    nodes: &[WorkerValue],
    value: &WorkerValue,
    cache: &mut [Option<v8::Local<'s, v8::Value>>],
    depth: usize,
) -> Result<v8::Local<'s, v8::Value>, ValueCloneError> {
    match value {
        WorkerValue::Node(index) => render_graph_node(scope, nodes, *index, cache, depth),
        other => worker_value_to_v8(scope, other, depth, &mut ValueCloneState::default()),
    }
}

fn render_graph_node<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    nodes: &[WorkerValue],
    index: u64,
    cache: &mut [Option<v8::Local<'s, v8::Value>>],
    depth: usize,
) -> Result<v8::Local<'s, v8::Value>, ValueCloneError> {
    if depth > MAX_WORKER_VALUE_DEPTH {
        return Err(ValueCloneError::data_clone(
            "Structured clone value exceeds the maximum nesting depth",
        ));
    }
    let slot = usize::try_from(index)
        .ok()
        .filter(|slot| *slot < nodes.len())
        .ok_or_else(|| ValueCloneError::data_clone("invalid worker message node reference"))?;
    if let Some(value) = cache[slot] {
        return Ok(value);
    }
    let node = &nodes[slot];
    let value = match node {
        WorkerValue::Node(next) => {
            let value = render_graph_node(scope, nodes, *next, cache, depth + 1)?;
            cache[slot] = Some(value);
            return Ok(value);
        }
        WorkerValue::Array(items) | WorkerValue::Set(items) => {
            let is_set = matches!(node, WorkerValue::Set(_));
            if is_set {
                let set = v8::Set::new(scope);
                cache[slot] = Some(set.into());
                for item in items {
                    let value = render_graph_child(scope, nodes, item, cache, depth + 1)?;
                    set.add(scope, value);
                }
                cache[slot].expect("set is cached")
            } else {
                let array = v8::Array::new(scope, 0);
                cache[slot] = Some(array.into());
                for (position, item) in items.iter().enumerate() {
                    let value = render_graph_child(scope, nodes, item, cache, depth + 1)?;
                    array.set_index(scope, u32::try_from(position).unwrap_or(u32::MAX), value);
                }
                cache[slot].expect("array is cached")
            }
        }
        WorkerValue::Object(items) => {
            let object = v8::Object::new(scope);
            cache[slot] = Some(object.into());
            for (key, item) in items {
                let value = render_graph_child(scope, nodes, item, cache, depth + 1)?;
                let key = v8::String::new(scope, key).ok_or_else(|| {
                    ValueCloneError::data_clone("failed to allocate an object key")
                })?;
                if object.create_data_property(scope, key.into(), value) != Some(true) {
                    return Err(ValueCloneError::data_clone(
                        "failed to define an object property",
                    ));
                }
            }
            cache[slot].expect("object is cached")
        }
        WorkerValue::Map(items) => {
            let map = v8::Map::new(scope);
            cache[slot] = Some(map.into());
            for (key, item) in items {
                let key = render_graph_child(scope, nodes, key, cache, depth + 1)?;
                let item = render_graph_child(scope, nodes, item, cache, depth + 1)?;
                map.set(scope, key, item);
            }
            cache[slot].expect("map is cached")
        }
        WorkerValue::TypedArray {
            kind,
            byte_offset,
            byte_length,
            buffer_node: Some(buffer_node),
            ..
        } => {
            // NWT-11: render the shared buffer node once (cached) and
            // construct the view at its original offset.
            let buffer_value = render_graph_node(scope, nodes, *buffer_node, cache, depth + 1)?;
            let buffer = v8::Local::<v8::ArrayBuffer>::try_from(buffer_value).map_err(|_| {
                ValueCloneError::data_clone("view buffer node is not an ArrayBuffer")
            })?;
            let kind = TypedArrayKind::from_name(kind).ok_or_else(|| {
                ValueCloneError::data_clone("unknown typed-array kind in worker message")
            })?;
            let value = kind.to_v8(scope, buffer, *byte_offset, *byte_length)?;
            cache[slot] = Some(value);
            value
        }
        WorkerValue::DataView {
            byte_offset,
            byte_length,
            buffer_node: Some(buffer_node),
            ..
        } => {
            let buffer_value = render_graph_node(scope, nodes, *buffer_node, cache, depth + 1)?;
            let buffer = v8::Local::<v8::ArrayBuffer>::try_from(buffer_value).map_err(|_| {
                ValueCloneError::data_clone("view buffer node is not an ArrayBuffer")
            })?;
            if byte_offset
                .checked_add(*byte_length)
                .is_none_or(|end| end > buffer.byte_length())
            {
                return Err(ValueCloneError::data_clone(
                    "DataView view exceeds its backing buffer",
                ));
            }
            let value: v8::Local<v8::Value> =
                v8::DataView::new(scope, buffer, *byte_offset, *byte_length).into();
            cache[slot] = Some(value);
            value
        }
        other => {
            let value = worker_value_to_v8(scope, other, depth, &mut ValueCloneState::default())?;
            cache[slot] = Some(value);
            return Ok(value);
        }
    };
    Ok(value)
}

fn wrap_wire_value(graph: WorkerGraph) -> WorkerValue {
    WorkerValue::Graph(Box::new(graph))
}

fn transport_value_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: &WorkerValue,
) -> Result<v8::Local<'s, v8::Value>, ValueCloneError> {
    if let WorkerValue::Graph(graph) = value {
        return worker_graph_to_v8(scope, graph);
    }
    worker_value_to_v8(scope, value, 0, &mut ValueCloneState::default())
}

fn unwrap_wire_event(event: WorkerEvent) -> WorkerEvent {
    match event {
        WorkerEvent::Message {
            thread_id,
            value: WorkerValue::Graph(graph),
        } => match wire_to_tree(&graph) {
            Ok(value) => WorkerEvent::Message { thread_id, value },
            Err(err) => WorkerEvent::Error {
                thread_id,
                name: err.name.to_owned(),
                message: err.message,
                stack: None,
            },
        },
        other => other,
    }
}

#[cfg(test)]
mod worker_host_regression_tests {
    use super::*;

    #[test]
    fn spawn_descriptor_reads_js_memory_limit() {
        let descriptor: SpawnDescriptor =
            serde_json::from_str(r#"{"name":"child","memoryLimitBytes":16777216}"#).unwrap();
        assert_eq!(descriptor.memory_limit_bytes, Some(16_777_216));
        let omitted: SpawnDescriptor = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.memory_limit_bytes, None);
    }

    #[test]
    fn wire_bigint_limbs_preserve_large_negative() {
        let value = WorkerValue::BigInt {
            negative: true,
            words: vec![9_223_372_036_854_775_809],
        };
        let wrapped = wrap_wire_value(WorkerGraph::from_value(value.clone()));
        let event = unwrap_wire_event(WorkerEvent::Message {
            thread_id: 1,
            value: wrapped,
        });
        assert_eq!(
            event,
            WorkerEvent::Message {
                thread_id: 1,
                value,
            }
        );
    }

    #[test]
    fn literal_wire_prefix_string_is_not_misinterpreted() {
        let literal = WorkerValue::String("vaeljs-worker-wire-v1:{\"v\":1}".to_owned());
        let event = unwrap_wire_event(WorkerEvent::Message {
            thread_id: 1,
            value: literal.clone(),
        });
        assert_eq!(
            event,
            WorkerEvent::Message {
                thread_id: 1,
                value: literal,
            }
        );
    }

    #[test]
    fn wire_to_tree_enforces_expanded_byte_cap() {
        let leaf = WorkerValue::ArrayBuffer(vec![0u8; 1024 * 1024]);
        let refs = vec![WorkerValue::Node(0); 80];
        let graph = WorkerGraph::new(vec![leaf, WorkerValue::Array(refs)], 1);
        graph.validate().expect("compact DAG passes graph limit");
        let err = wire_to_tree(&graph).unwrap_err();
        assert_eq!(err.name, "DataCloneError");
    }

    #[test]
    fn worker_round_trips_null_undefined_and_negative_bigint() {
        let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
            .expect("host-enabled runtime");
        runtime
            .run_source(
                "worker-envelope-test.mjs",
                r#"
                import { Worker } from "node:worker_threads";
                const worker = new Worker(`
                    import { parentPort } from "node:worker_threads";
                    parentPort.on("message", value => {
                        parentPort.postMessage(value);
                        if (value === "done") parentPort.close();
                    });
                `, { eval: true });
                const expected = [null, undefined, -18446744073709551615n, "done"];
                const received = [];
                const exited = new Promise((resolve, reject) => {
                    worker.on("message", value => received.push(value));
                    worker.on("error", reject);
                    worker.on("exit", code => code === 0 ? resolve() : reject(new Error("worker failed")));
                });
                for (const value of expected) worker.postMessage(value);
                await exited;
                if (received.length !== expected.length || received.some((v, i) => v !== expected[i])) {
                    throw new Error("worker messages did not round-trip");
                }
                "#,
            )
            .expect("messages should preserve null, undefined and negative BigInt");
    }

    #[test]
    fn pre_exit_release_is_rejected_until_worker_reaches_terminal_state() {
        let budget = WorkerBudget::new();
        let group = WorkerGroupState::new();
        let worker = spawn_worker(
            &budget,
            Arc::clone(&group),
            V8WorkerSpawn {
                entry: WorkerEntry::Eval("while (true) {}".to_owned()),
                worker_data: WorkerValue::Undefined,
                name: "hold-release".into(),
                memory_limit: None,
                node_globals: false,
                host_enabled: false,
                depth: 1,
            },
        )
        .expect("spawn spinning worker");
        let id = worker.thread_id();
        let host = WorkerHostState {
            workers: RefCell::new(HashMap::new()),
            budget,
            group,
            host_enabled: false,
            node_globals: false,
            memory_limit: None,
            web_fetch_tree_budget: crate::node_compat::WebFetchTreeBudget::new(
                crate::node_compat::MAX_WEB_FETCH_NATIVE_BYTES,
            ),
            entry_policy: WorkerEntryPolicy::local(),
            environment: WorkerEnvironmentData::default(),
            blocked_builtins: Vec::new(),
            ffi_allowed: true,
            sea_assets: None,
            broadcast_notifies: RefCell::new(HashMap::new()),
            broadcast_token: next_broadcast_token(),
            regexp_flag_getters: std::array::from_fn(|_| None),
        };
        host.workers.borrow_mut().insert(id, worker);
        let id_u32 = u32::try_from(id).expect("thread id fits u32");

        assert!(
            !release_host_worker(&host, id_u32),
            "pre-exit release of a running worker must be rejected"
        );
        assert!(
            host.workers.borrow().contains_key(&id),
            "worker record must remain registered before exit"
        );

        {
            let workers = host.workers.borrow();
            let entry = workers.get(&id).expect("worker present");
            entry.terminate();
            while !entry.is_finished() {
                std::thread::yield_now();
            }
        }
        assert!(
            release_host_worker(&host, id_u32),
            "terminal worker record must release cleanly"
        );
        assert!(
            !host.workers.borrow().contains_key(&id),
            "released worker record must be removed"
        );
    }

    #[test]
    fn worker_graph_validate_rejects_oversized_and_unreachable_nodes() {
        let unreachable = WorkerGraph::new(vec![WorkerValue::Null, WorkerValue::Null], 0);
        assert!(
            unreachable.validate().is_err(),
            "unreachable trailing node must be rejected"
        );
        let oversized = WorkerGraph::new(vec![WorkerValue::Null; MAX_WORKER_VALUE_NODES + 1], 0);
        assert!(
            oversized.validate().is_err(),
            "oversized node table must be rejected immediately"
        );
    }

    #[test]
    fn zero_frame_v8_stack_with_local_cjs_fails_closed() {
        let _ensure_v8 = Runtime::new().expect("initialize v8 platform");
        // V8 may post delayed tasks while bootstrapping; enter a
        // current-thread runtime before creating the JsRuntime so the
        // embedder can honor them instead of aborting. `rt`/`_guard`
        // are declared before `js`, so `js` drops before the guard.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let _guard = rt.enter();
        let policy = std::rc::Rc::new(
            crate::npm_cjs::NpmCjsPolicy::new(
                #[cfg(feature = "npm")]
                None,
                None,
            )
            .expect("policy"),
        );
        let mut js = deno_core::JsRuntime::new(Default::default());
        {
            let op_state = js.op_state();
            let state = op_state.borrow();
            deno_core::scope!(scope, &mut js);
            assert!(
                !caller_is_confined(scope, &state),
                "unconfined zero-frame trace should remain allowed"
            );
        }
        policy.set_local_cjs_loaded_for_test();
        js.op_state().borrow_mut().put(policy);
        {
            let op_state = js.op_state();
            let state = op_state.borrow();
            deno_core::scope!(scope, &mut js);
            assert!(
                caller_is_confined(scope, &state),
                "zero-frame V8 trace with local_cjs_loaded must fail closed"
            );
        }
    }
}
