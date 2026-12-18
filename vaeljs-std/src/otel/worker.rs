//! Owned OTLP exporter worker, bounded queue accounting, cuts and tickets.
//!
//! One named `vael-otel` thread per active exporter serializes transport.
//! The worker holds only `Arc<Shared>` (never the owner or table), owns its
//! configuration/secrets until exit, and releases a process-wide worker
//! permit on drop. Producers never block on I/O or condvars.

use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

use super::bridge::{
    Admission, Completion, ControlKind, DropReason, ExporterState, SignalStats, Stats, Ticket,
};
use super::config::{Limits, ResolvedConfig};
use super::error::{ErrorCode, OtelError, closed_error};
use super::metrics::{RawMetricPoint, RawMetricValue, normalize_metric_point};
use super::model::{
    Batch, EndedSpan, HistogramPoint, Log, Metric, MetricData, MetricDescriptor, MetricType,
    NumberPoint, Resource, Scope, ScopeLogs, ScopeMetrics, ScopeSpans, Scrubber, Signal, UnixNanos,
    Value, normalize_log_record, normalize_span_record,
};
use super::retry::{HashJitter, JitterSource};
use super::transport::{Backoff, Budget, EncodedBody, SendOutcome, send};
use super::wire::encode_body;
use crate::fetch::FetchCancelToken;

const MAX_WORKERS: usize = 32;
const MAX_QUEUE_BYTES: usize = 8 * 1024 * 1024;
const RECORD_OVERHEAD: usize = 128;
const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;
const MAX_COLLECTION_DESCRIPTORS: usize = 4096;
const MAX_COLLECTION_SERIES: usize = 4096;
const MAX_COLLECTION_STATE_BYTES: usize = 1024 * 1024;

static ACTIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);

struct WorkerPermit;

impl WorkerPermit {
    fn try_acquire() -> Option<Self> {
        let mut current = ACTIVE_WORKERS.load(Ordering::Acquire);
        loop {
            if current >= MAX_WORKERS {
                return None;
            }
            match ACTIVE_WORKERS.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Drop for WorkerPermit {
    fn drop(&mut self) {
        ACTIVE_WORKERS.fetch_sub(1, Ordering::Release);
    }
}

struct Ingress {
    signal: Signal,
    seq: u64,
    text: String,
    item_count: u32,
    bytes: usize,
    collection: Option<Ticket>,
    observed_time: UnixNanos,
    enqueued_at: Instant,
}

#[derive(Clone)]
struct Latch {
    seq: Option<u64>,
    error: OtelError,
}

struct TicketState {
    kind: ControlKind,
    deadline: Instant,
    sealed: bool,
    cut: [u64; 3],
    result: Option<Completion>,
    consumed: bool,
    signal_errors: [Option<OtelError>; 3],
    covered_drops: [u64; 3],
    drops_restored: bool,
}

pub(crate) struct State {
    pub(crate) phase: ExporterState,
    limits: Limits,
    stats: [SignalStats; 3],
    next_seq: [u64; 3],
    accepted: [u64; 3],
    settled: [u64; 3],
    reserved_items: u64,
    reserved_bytes: usize,
    next_ticket_id: u64,
    tickets: HashMap<u64, TicketState>,
    shutdown_ticket: Option<u64>,
    open_collection: Option<u64>,
    pub(crate) aborting: bool,
    abort_error: Option<OtelError>,
    cancelled_by_host: bool,
    closing_deadline: Option<Instant>,
    pending_drops: [u64; 3],
    latches: [Option<Latch>; 3],
}

impl State {
    fn new(limits: Limits) -> Self {
        Self {
            phase: ExporterState::Running,
            limits,
            stats: std::array::from_fn(|_| SignalStats::default()),
            next_seq: [0; 3],
            accepted: [0; 3],
            settled: [0; 3],
            reserved_items: 0,
            reserved_bytes: 0,
            next_ticket_id: 1,
            tickets: HashMap::new(),
            shutdown_ticket: None,
            open_collection: None,
            aborting: false,
            abort_error: None,
            cancelled_by_host: false,
            closing_deadline: None,
            pending_drops: [0; 3],
            latches: [None, None, None],
        }
    }
}

pub(crate) struct Shared {
    pub(crate) state: Mutex<State>,
    pub(crate) backoff: Arc<Backoff>,
    pub(crate) cancel: FetchCancelToken,
    ingress_tx: SyncSender<Ingress>,
    worker_thread: Mutex<Option<Thread>>,
    finished: AtomicBool,
    slot_id: u64,
    generation: u64,
}

impl Shared {
    fn matches(&self, ticket: &Ticket) -> bool {
        ticket.slot_id == self.slot_id && ticket.generation == self.generation
    }

    fn unpark(&self) {
        if let Some(thread) = self
            .worker_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            thread.unpark();
        }
    }

    fn set_finished(&self) {
        self.finished.store(true, Ordering::Release);
    }
}

pub(crate) struct Owner {
    shared: Arc<Shared>,
    join: Option<JoinHandle<()>>,
}

impl Owner {
    pub(crate) fn is_finished(&self) -> bool {
        self.join.as_ref().is_none_or(|join| join.is_finished())
    }

    pub(crate) fn take_join(&mut self) -> Option<JoinHandle<()>> {
        self.join.take()
    }

    pub(crate) fn shutdown_join(&mut self) {
        request_abort(
            &self.shared,
            OtelError::new(ErrorCode::Closed, "exporter closed"),
        );
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if self.join.is_some() {
            request_abort(
                &self.shared,
                OtelError::new(ErrorCode::Closed, "exporter dropped"),
            );
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }
}

pub(crate) enum PollResult {
    Pending,
    Ready(Box<Completion>),
    Consumed,
    ShutdownJoinPending,
}

pub(crate) enum ItemAdmission {
    Admitted,
    Dropped,
}

fn signal_from_index(index: usize) -> Signal {
    match index {
        0 => Signal::Traces,
        1 => Signal::Logs,
        _ => Signal::Metrics,
    }
}

fn snapshot_state(state: &State) -> Stats {
    Stats {
        state: state.phase,
        logs: state.stats[Signal::Logs.index()].clone(),
        traces: state.stats[Signal::Traces.index()].clone(),
        metrics: state.stats[Signal::Metrics.index()].clone(),
    }
}

pub(crate) fn snapshot_stats(shared: &Arc<Shared>) -> Stats {
    let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    snapshot_state(&state)
}

pub(crate) fn phase(shared: &Arc<Shared>) -> ExporterState {
    let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    state.phase
}

/// Returns whether a closed exporter slot may be reaped without losing an
/// unconsumed shutdown ticket. A host-initiated cancellation does not need a
/// shutdown result, so it may always be reaped once closed.
pub(crate) fn can_reap(shared: &Arc<Shared>) -> bool {
    let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    if state.phase != ExporterState::Closed {
        return false;
    }
    if !state.cancelled_by_host
        && let Some(token) = state.shutdown_ticket
        && state
            .tickets
            .get(&token)
            .is_some_and(|ticket| !ticket.consumed)
    {
        return false;
    }
    true
}

fn record_failure_latched(state: &mut State, signal: Signal, seq: u64, error: OtelError) {
    let idx = signal.index();
    let latch = Latch {
        seq: Some(seq),
        error: error.clone(),
    };
    if state.latches[idx].is_none() {
        state.latches[idx] = Some(latch);
    }
    for ticket in state.tickets.values_mut() {
        if ticket.kind != ControlKind::Collect
            && ticket.sealed
            && ticket.result.is_none()
            && ticket.signal_errors[idx].is_none()
            && seq < ticket.cut[idx]
        {
            ticket.signal_errors[idx] = Some(error.clone());
        }
    }
}

fn latch_covered_by_cut(latch: &Latch, cut: u64) -> bool {
    match latch.seq {
        Some(seq) => seq < cut,
        None => true,
    }
}

fn clear_observed_latches(state: &mut State, completed: &[u64]) {
    for idx in 0..3 {
        let Some(latch) = &state.latches[idx] else {
            continue;
        };
        let covered = completed.iter().any(|token| {
            state
                .tickets
                .get(token)
                .is_some_and(|ticket| ticket.sealed && latch_covered_by_cut(latch, ticket.cut[idx]))
        });
        if !covered {
            continue;
        }
        let other_pending = state.tickets.iter().any(|(token, ticket)| {
            !completed.contains(token)
                && ticket.kind != ControlKind::Collect
                && ticket.result.is_none()
        });
        if !other_pending {
            state.latches[idx] = None;
        }
    }
}

fn compute_completion(state: &State, ticket: &TicketState) -> Completion {
    let mut result = Ok(());
    for signal in Signal::STATS_ORDER {
        if let Some(err) = &ticket.signal_errors[signal.index()] {
            result = Err(err.clone());
            break;
        }
    }
    if result.is_ok() {
        for signal in Signal::STATS_ORDER {
            if ticket.covered_drops[signal.index()] > 0 {
                result = Err(OtelError::new(
                    ErrorCode::Overflow,
                    "local queue loss covered this interval",
                )
                .with_signal(signal));
                break;
            }
        }
    }
    Completion {
        result,
        stats: snapshot_state(state),
    }
}

fn maybe_complete_tickets(state: &mut State) {
    let mut completed: Vec<u64> = Vec::new();
    let mut due: Vec<(u64, Completion)> = Vec::new();
    for (&token, ticket) in state.tickets.iter() {
        if ticket.kind == ControlKind::Collect
            || !ticket.sealed
            || ticket.result.is_some()
            || ticket.consumed
        {
            continue;
        }
        if (0..3).all(|idx| state.settled[idx] >= ticket.cut[idx]) {
            due.push((token, compute_completion(state, ticket)));
        }
    }
    for (token, completion) in due {
        if let Some(ticket) = state.tickets.get_mut(&token) {
            ticket.result = Some(completion);
            completed.push(token);
        }
    }
    if !completed.is_empty() {
        clear_observed_latches(state, &completed);
    }
}

fn settle_all_pending(state: &mut State, error: OtelError, stats: Stats) {
    for ticket in state.tickets.values_mut() {
        if ticket.result.is_none() {
            ticket.result = Some(Completion {
                result: Err(error.clone()),
                stats: stats.clone(),
            });
        }
    }
    state.open_collection = None;
}

fn apply_abort_state(state: &mut State, error: OtelError) {
    state.aborting = true;
    if state.abort_error.is_none() {
        state.abort_error = Some(error.clone());
    }
    if state.phase == ExporterState::Running {
        state.phase = ExporterState::Closing;
    }
    let stats = snapshot_state(state);
    settle_all_pending(state, error, stats);
}

pub(crate) fn request_abort(shared: &Arc<Shared>, error: OtelError) {
    {
        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.aborting {
            apply_abort_state(&mut state, error);
        }
    }
    shared.cancel.cancel();
    shared.backoff.notify_all();
    shared.unpark();
}

pub(crate) fn request_cancel(shared: &Arc<Shared>, error: OtelError) {
    {
        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.cancelled_by_host = true;
        if !state.aborting {
            apply_abort_state(&mut state, error);
        }
    }
    shared.cancel.cancel();
    shared.backoff.notify_all();
    shared.unpark();
}

pub(crate) fn start(
    config: ResolvedConfig,
    slot_id: u64,
    generation: u64,
) -> Result<(Arc<Shared>, Owner), OtelError> {
    let permit = WorkerPermit::try_acquire()
        .ok_or_else(|| OtelError::new(ErrorCode::Unavailable, "OTLP worker limit reached"))?;
    let max_queue = config.limits.max_queue_size;
    let limits = config.limits;
    let (tx, rx) = mpsc::sync_channel(max_queue);
    let shared = Arc::new(Shared {
        state: Mutex::new(State::new(limits)),
        backoff: Arc::new(Backoff::new()),
        cancel: FetchCancelToken::new(),
        ingress_tx: tx,
        worker_thread: Mutex::new(None),
        finished: AtomicBool::new(false),
        slot_id,
        generation,
    });
    let scrubber = Scrubber::from_header_values(
        config.signals[0]
            .headers
            .iter()
            .map(|header| header.value.as_str()),
    );
    let jitter: Arc<Mutex<Box<dyn JitterSource + Send>>> =
        Arc::new(Mutex::new(Box::new(HashJitter::new())));
    let worker = Worker {
        shared: Arc::clone(&shared),
        config,
        rx,
        queues: [VecDeque::new(), VecDeque::new(), VecDeque::new()],
        scrubber,
        jitter,
        metric_descriptors: HashMap::new(),
        metric_series: HashMap::new(),
        metric_series_count: 0,
        metric_state_bytes: 0,
        active_metric_key: None,
        rr: 0,
        _permit: permit,
    };
    let panic_shared = Arc::clone(&shared);
    let join = std::thread::Builder::new()
        .name("vael-otel".to_owned())
        .spawn(move || {
            let mut worker = worker;
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| worker.run()));
            if result.is_err() {
                worker_panicked(&panic_shared);
            }
        })
        .map_err(|_| OtelError::new(ErrorCode::Unavailable, "failed to spawn OTLP worker"))?;
    let thread = join.thread().clone();
    *shared
        .worker_thread
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(thread);
    let owner = Owner {
        shared: Arc::clone(&shared),
        join: Some(join),
    };
    Ok((shared, owner))
}

fn worker_panicked(shared: &Arc<Shared>) {
    {
        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        apply_abort_state(
            &mut state,
            OtelError::new(ErrorCode::Internal, "exporter worker failed"),
        );
        state.phase = ExporterState::Closed;
    }
    shared.cancel.cancel();
    shared.backoff.notify_all();
    shared.set_finished();
}

pub(crate) fn enqueue_item(
    shared: &Arc<Shared>,
    signal: Signal,
    text: String,
    item_count: u32,
    collection: Option<Ticket>,
    observed_time: UnixNanos,
) -> Result<ItemAdmission, OtelError> {
    if item_count == 0 {
        return Ok(ItemAdmission::Admitted);
    }
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    if state.phase != ExporterState::Running || state.aborting {
        return Err(closed_error());
    }
    if let Some(ticket) = collection {
        if !shared.matches(&ticket) {
            return Err(closed_error());
        }
        let Some(ticket_state) = state.tickets.get(&ticket.token) else {
            return Err(closed_error());
        };
        if ticket_state.kind != ticket.kind || ticket_state.sealed {
            return Err(closed_error());
        }
    }
    let bytes = text
        .len()
        .checked_add(RECORD_OVERHEAD.saturating_mul(item_count as usize))
        .ok_or_else(|| OtelError::new(ErrorCode::Overflow, "record size overflow"))?;
    let idx = signal.index();
    if state.reserved_items.saturating_add(u64::from(item_count))
        > state.limits.max_queue_size as u64
        || state.reserved_bytes.saturating_add(bytes) > MAX_QUEUE_BYTES
        || bytes > MAX_QUEUE_BYTES
    {
        state.stats[idx].dropped = state.stats[idx]
            .dropped
            .saturating_add(u64::from(item_count));
        state.pending_drops[idx] = state.pending_drops[idx].saturating_add(u64::from(item_count));
        state.stats[idx].last_error_code = Some(ErrorCode::Overflow);
        return Ok(ItemAdmission::Dropped);
    }
    let seq = state.next_seq[idx];
    let ingress = Ingress {
        signal,
        seq,
        text,
        item_count,
        bytes,
        collection,
        observed_time,
        enqueued_at: Instant::now(),
    };
    match shared.ingress_tx.try_send(ingress) {
        Ok(()) => {
            state.next_seq[idx] = seq.saturating_add(1);
            state.accepted[idx] = state.accepted[idx].saturating_add(u64::from(item_count));
            state.reserved_items = state.reserved_items.saturating_add(u64::from(item_count));
            state.reserved_bytes = state.reserved_bytes.saturating_add(bytes);
            state.stats[idx].queued = state.stats[idx]
                .queued
                .saturating_add(u64::from(item_count));
            state.stats[idx].accepted = state.stats[idx]
                .accepted
                .saturating_add(u64::from(item_count));
            drop(state);
            shared.unpark();
            Ok(ItemAdmission::Admitted)
        }
        Err(_) => {
            state.stats[idx].dropped = state.stats[idx]
                .dropped
                .saturating_add(u64::from(item_count));
            state.pending_drops[idx] =
                state.pending_drops[idx].saturating_add(u64::from(item_count));
            state.stats[idx].last_error_code = Some(ErrorCode::Overflow);
            Ok(ItemAdmission::Dropped)
        }
    }
}

pub(crate) fn drop_newest_oversize(
    shared: &Arc<Shared>,
    signal: Signal,
) -> Result<Admission, OtelError> {
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    if state.phase != ExporterState::Running || state.aborting {
        return Err(closed_error());
    }
    let idx = signal.index();
    state.stats[idx].dropped = state.stats[idx].dropped.saturating_add(1);
    state.pending_drops[idx] = state.pending_drops[idx].saturating_add(1);
    state.stats[idx].last_error_code = Some(ErrorCode::Overflow);
    Ok(Admission::Dropped { count: 1 })
}

pub(crate) fn note_drop_control(
    shared: &Arc<Shared>,
    signal: Signal,
    reason: DropReason,
    count: u64,
) -> Result<(), OtelError> {
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(state.phase, ExporterState::Closed) || state.aborting {
        return Err(closed_error());
    }
    if count == 0 {
        return Ok(());
    }
    let idx = signal.index();
    match reason {
        DropReason::Overflow => {
            state.stats[idx].dropped = state.stats[idx].dropped.saturating_add(count);
            state.stats[idx].last_error_code = Some(ErrorCode::Overflow);
            let err =
                OtelError::new(ErrorCode::Overflow, "local overflow drop").with_signal(signal);
            if state.latches[idx].is_none() {
                state.latches[idx] = Some(Latch {
                    seq: None,
                    error: err.clone(),
                });
            }
            for ticket in state.tickets.values_mut() {
                if ticket.kind != ControlKind::Collect
                    && ticket.sealed
                    && ticket.result.is_none()
                    && ticket.signal_errors[idx].is_none()
                {
                    ticket.signal_errors[idx] = Some(err.clone());
                }
            }
        }
        DropReason::Encoding => {
            state.stats[idx].dropped = state.stats[idx].dropped.saturating_add(count);
            state.stats[idx].last_error_code = Some(ErrorCode::Encoding);
            let err =
                OtelError::new(ErrorCode::Encoding, "local encoding drop").with_signal(signal);
            if state.latches[idx].is_none() {
                state.latches[idx] = Some(Latch {
                    seq: None,
                    error: err.clone(),
                });
            }
            for ticket in state.tickets.values_mut() {
                if ticket.kind != ControlKind::Collect
                    && ticket.sealed
                    && ticket.result.is_none()
                    && ticket.signal_errors[idx].is_none()
                {
                    ticket.signal_errors[idx] = Some(err.clone());
                }
            }
        }
        DropReason::SampledOut => {
            state.stats[idx].sampled_out = state.stats[idx].sampled_out.saturating_add(count);
        }
        DropReason::ObservableWarning => {
            state.stats[idx].warnings = state.stats[idx].warnings.saturating_add(count);
        }
    }
    Ok(())
}

pub(crate) fn begin_control(
    shared: &Arc<Shared>,
    kind: ControlKind,
    timeout_ms: u32,
) -> Result<Ticket, OtelError> {
    if !(1..=600_000).contains(&timeout_ms) {
        return Err(OtelError::new(
            ErrorCode::Config,
            "invalid lifecycle timeout",
        ));
    }
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    if kind == ControlKind::Shutdown
        && let Some(token) = state.shutdown_ticket
        && let Some(ticket_state) = state.tickets.get(&token)
    {
        return Ok(Ticket {
            slot_id: shared.slot_id,
            generation: shared.generation,
            token,
            kind: ControlKind::Shutdown,
            deadline: ticket_state.deadline,
        });
    }
    if state.phase != ExporterState::Running || state.aborting {
        return Err(closed_error());
    }
    if kind == ControlKind::Flush
        && state
            .tickets
            .values()
            .any(|ticket| ticket.kind == ControlKind::Flush && !ticket.consumed)
    {
        return Err(OtelError::new(
            ErrorCode::Busy,
            "a flush operation is already pending",
        ));
    }
    if state.open_collection.is_some() {
        return Err(OtelError::new(
            ErrorCode::Busy,
            "a metric collection is already open",
        ));
    }
    let token = state.next_ticket_id;
    if token == 0 || token == u64::MAX {
        return Err(OtelError::new(
            ErrorCode::Internal,
            "ticket ID space exhausted",
        ));
    }
    state.next_ticket_id = token + 1;
    let deadline = Instant::now()
        .checked_add(Duration::from_millis(u64::from(timeout_ms)))
        .ok_or_else(|| OtelError::new(ErrorCode::Internal, "deadline overflow"))?;
    state.tickets.insert(
        token,
        TicketState {
            kind,
            deadline,
            sealed: false,
            cut: [0; 3],
            result: None,
            consumed: false,
            signal_errors: [None, None, None],
            covered_drops: [0; 3],
            drops_restored: false,
        },
    );
    state.open_collection = Some(token);
    if kind == ControlKind::Shutdown {
        state.shutdown_ticket = Some(token);
    }
    Ok(Ticket {
        slot_id: shared.slot_id,
        generation: shared.generation,
        token,
        kind,
        deadline,
    })
}

pub(crate) fn remaining_control(shared: &Arc<Shared>, ticket: Ticket) -> u32 {
    if !shared.matches(&ticket) {
        return 0;
    }
    let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ticket_state) = state.tickets.get(&ticket.token) else {
        return 0;
    };
    if ticket_state.result.is_some() || ticket_state.consumed {
        return 0;
    }
    let Some(remaining) = ticket_state.deadline.checked_duration_since(Instant::now()) else {
        return 0;
    };
    if remaining.is_zero() {
        return 0;
    }
    let millis = remaining.as_nanos().saturating_add(999_999) / 1_000_000;
    millis.min(u128::from(u32::MAX)).max(1) as u32
}

pub(crate) fn seal_control(shared: &Arc<Shared>, ticket: Ticket) -> Result<(), OtelError> {
    if !shared.matches(&ticket) {
        return Err(closed_error());
    }
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    if state.phase != ExporterState::Running
        && ticket.kind != ControlKind::Shutdown
        && !state.aborting
    {
        return Err(closed_error());
    }
    let Some(ticket_state) = state.tickets.get(&ticket.token) else {
        if ticket.kind == ControlKind::Collect {
            return Ok(());
        }
        return Err(closed_error());
    };
    if ticket_state.sealed {
        return Ok(());
    }
    if ticket.kind == ControlKind::Collect {
        if state.open_collection == Some(ticket.token) {
            state.open_collection = None;
        }
        state.tickets.remove(&ticket.token);
        drop(state);
        shared.unpark();
        return Ok(());
    }
    if state.open_collection == Some(ticket.token) {
        state.open_collection = None;
    } else if state.open_collection.is_some() && ticket.kind != ControlKind::Shutdown {
        return Err(OtelError::new(
            ErrorCode::Busy,
            "another metric collection is open",
        ));
    }
    let cut = state.accepted;
    let latches_snapshot = state.latches.clone();
    let drops_snapshot = state.pending_drops;
    state.pending_drops = [0; 3];
    let ticket_deadline = {
        let Some(ticket_state) = state.tickets.get_mut(&ticket.token) else {
            return Err(closed_error());
        };
        ticket_state.sealed = true;
        ticket_state.cut = cut;
        for idx in 0..3 {
            if let Some(latch) = &latches_snapshot[idx]
                && latch_covered_by_cut(latch, cut[idx])
                && ticket_state.signal_errors[idx].is_none()
            {
                ticket_state.signal_errors[idx] = Some(latch.error.clone());
            }
            ticket_state.covered_drops[idx] = drops_snapshot[idx];
        }
        ticket_state.deadline
    };
    if ticket.kind == ControlKind::Shutdown {
        if state.phase == ExporterState::Running {
            state.phase = ExporterState::Closing;
        }
        state.closing_deadline = Some(match state.closing_deadline {
            Some(existing) => existing.min(ticket_deadline),
            None => ticket_deadline,
        });
    }
    maybe_complete_tickets(&mut state);
    drop(state);
    shared.backoff.notify_all();
    shared.unpark();
    Ok(())
}

pub(crate) fn poll_control(shared: &Arc<Shared>, ticket: Ticket) -> PollResult {
    if !shared.matches(&ticket) {
        return PollResult::Consumed;
    }
    let mut abort_trigger = false;
    let outcome = {
        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let (consumed, kind, result_ready_ok, deadline) = {
            let Some(ticket_state) = state.tickets.get(&ticket.token) else {
                return PollResult::Consumed;
            };
            (
                ticket_state.consumed,
                ticket_state.kind,
                ticket_state
                    .result
                    .as_ref()
                    .is_some_and(|completion| completion.result.is_ok()),
                ticket_state.deadline,
            )
        };
        if consumed {
            return PollResult::Consumed;
        }
        let has_result = state
            .tickets
            .get(&ticket.token)
            .is_some_and(|ticket_state| ticket_state.result.is_some());
        if has_result {
            if kind == ControlKind::Shutdown && result_ready_ok {
                return PollResult::ShutdownJoinPending;
            }
            let completion = {
                let Some(ticket_state) = state.tickets.get_mut(&ticket.token) else {
                    return PollResult::Consumed;
                };
                let completion = ticket_state.result.take().expect("checked result");
                ticket_state.consumed = true;
                completion
            };
            if kind == ControlKind::Flush {
                state.tickets.remove(&ticket.token);
            }
            PollResult::Ready(Box::new(completion))
        } else if Instant::now() >= deadline {
            match kind {
                ControlKind::Collect => {
                    let stats = snapshot_state(&state);
                    if state.open_collection == Some(ticket.token) {
                        state.open_collection = None;
                    }
                    state.tickets.remove(&ticket.token);
                    PollResult::Ready(Box::new(Completion {
                        result: Err(OtelError::new(
                            ErrorCode::Timeout,
                            "metric collection timed out",
                        )),
                        stats,
                    }))
                }
                ControlKind::Flush => {
                    let restore = state
                        .tickets
                        .get(&ticket.token)
                        .filter(|ticket_state| !ticket_state.drops_restored)
                        .map(|ticket_state| ticket_state.covered_drops);
                    if let Some(drops) = restore {
                        for idx in 0..3 {
                            state.pending_drops[idx] =
                                state.pending_drops[idx].saturating_add(drops[idx]);
                        }
                        if let Some(ticket_state) = state.tickets.get_mut(&ticket.token) {
                            ticket_state.drops_restored = true;
                            ticket_state.covered_drops = [0; 3];
                        }
                    }
                    if state.open_collection == Some(ticket.token) {
                        state.open_collection = None;
                    }
                    let stats = snapshot_state(&state);
                    state.tickets.remove(&ticket.token);
                    PollResult::Ready(Box::new(Completion {
                        result: Err(OtelError::new(ErrorCode::Timeout, "flush timed out")),
                        stats,
                    }))
                }
                ControlKind::Shutdown => {
                    abort_trigger = true;
                    let stats = snapshot_state(&state);
                    let error = OtelError::new(ErrorCode::Timeout, "shutdown timed out");
                    for other in state.tickets.values_mut() {
                        if other.result.is_none() {
                            other.result = Some(Completion {
                                result: Err(error.clone()),
                                stats: stats.clone(),
                            });
                        }
                    }
                    state.aborting = true;
                    if state.abort_error.is_none() {
                        state.abort_error = Some(error.clone());
                    }
                    if state.phase == ExporterState::Running {
                        state.phase = ExporterState::Closing;
                    }
                    state.open_collection = None;
                    let completion = Completion {
                        result: Err(error),
                        stats,
                    };
                    if let Some(shutdown_state) = state.tickets.get_mut(&ticket.token) {
                        shutdown_state.result = Some(completion.clone());
                        shutdown_state.consumed = true;
                    }
                    PollResult::Ready(Box::new(completion))
                }
            }
        } else {
            PollResult::Pending
        }
    };
    if abort_trigger {
        shared.cancel.cancel();
        shared.backoff.notify_all();
        shared.unpark();
    }
    outcome
}

pub(crate) fn release_control(shared: &Arc<Shared>, ticket: Ticket) -> Result<(), OtelError> {
    if !shared.matches(&ticket) {
        return Err(closed_error());
    }
    {
        let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ticket_state) = state.tickets.remove(&ticket.token) else {
            return Ok(());
        };
        if state.open_collection == Some(ticket.token) {
            state.open_collection = None;
        }
        if ticket_state.kind == ControlKind::Flush && !ticket_state.drops_restored {
            for idx in 0..3 {
                state.pending_drops[idx] =
                    state.pending_drops[idx].saturating_add(ticket_state.covered_drops[idx]);
            }
        }
        if state.shutdown_ticket == Some(ticket.token) {
            state.shutdown_ticket = None;
        }
    }
    shared.unpark();
    Ok(())
}

pub(crate) fn consume_shutdown_ticket(shared: &Arc<Shared>, ticket: Ticket) -> Option<Completion> {
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    let ticket_state = state.tickets.get_mut(&ticket.token)?;
    if ticket_state.consumed {
        return None;
    }
    let mut completion = ticket_state.result.take()?;
    ticket_state.consumed = true;
    completion.stats.state = ExporterState::Closed;
    Some(completion)
}

#[derive(Clone)]
enum Normalized {
    Span(EndedSpan),
    Log(String, Log),
    Metric(RawMetricPoint),
}

struct WorkItem {
    ingress: Ingress,
    normalized: Normalized,
}

struct Worker {
    shared: Arc<Shared>,
    config: ResolvedConfig,
    rx: Receiver<Ingress>,
    queues: [VecDeque<Ingress>; 3],
    scrubber: Scrubber,
    jitter: Arc<Mutex<Box<dyn JitterSource + Send>>>,
    metric_descriptors: HashMap<(u64, String, String), MetricDescriptor>,
    metric_series: HashMap<u64, HashSet<String>>,
    metric_series_count: usize,
    metric_state_bytes: usize,
    active_metric_key: Option<u64>,
    rr: usize,
    _permit: WorkerPermit,
}

impl Worker {
    fn run(&mut self) {
        struct FinishGuard(Arc<Shared>);
        impl Drop for FinishGuard {
            fn drop(&mut self) {
                self.0.set_finished();
            }
        }
        let _guard = FinishGuard(Arc::clone(&self.shared));
        loop {
            self.drain_ingress();
            self.expire_deadlines();
            if self.handle_abort() {
                break;
            }
            if self.should_exit_after_shutdown() {
                break;
            }
            if self.process_one_batch() {
                continue;
            }
            let timeout = self.next_wake_timeout();
            match timeout {
                Some(duration) => std::thread::park_timeout(duration),
                None => std::thread::park(),
            }
        }
        self.finish_normal();
    }

    fn finish_normal(&mut self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.phase != ExporterState::Closed {
            // Any remaining pending controls settle as internal timeout only
            // if the worker stopped unexpectedly.
            let stats = snapshot_state(&state);
            for ticket in state.tickets.values_mut() {
                if ticket.result.is_none() {
                    ticket.result = Some(Completion {
                        result: Err(OtelError::new(
                            ErrorCode::Internal,
                            "exporter worker stopped",
                        )),
                        stats: stats.clone(),
                    });
                }
            }
            state.phase = ExporterState::Closed;
        }
        state.open_collection = None;
    }

    fn drain_ingress(&mut self) {
        let mut disconnected = false;
        loop {
            match self.rx.try_recv() {
                Ok(item) => {
                    let idx = item.signal.index();
                    self.queues[idx].push_back(item);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.aborting {
                apply_abort_state(
                    &mut state,
                    OtelError::new(ErrorCode::Internal, "exporter ingress disconnected"),
                );
            }
        }
    }

    fn expire_deadlines(&mut self) {
        let mut trigger_abort = false;
        {
            let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let tokens: Vec<u64> = state.tickets.keys().copied().collect();
            for token in tokens {
                let Some(ticket) = state.tickets.get(&token) else {
                    continue;
                };
                if ticket.result.is_some()
                    || ticket.consumed
                    || ticket.kind == ControlKind::Collect
                    || now < ticket.deadline
                {
                    continue;
                }
                match ticket.kind {
                    ControlKind::Flush => {
                        if !ticket.drops_restored {
                            let drops = ticket.covered_drops;
                            for idx in 0..3 {
                                state.pending_drops[idx] =
                                    state.pending_drops[idx].saturating_add(drops[idx]);
                            }
                            if let Some(ticket) = state.tickets.get_mut(&token) {
                                ticket.drops_restored = true;
                                ticket.covered_drops = [0; 3];
                            }
                        }
                        if state.open_collection == Some(token) {
                            state.open_collection = None;
                        }
                        let stats = snapshot_state(&state);
                        if let Some(ticket) = state.tickets.get_mut(&token) {
                            ticket.result = Some(Completion {
                                result: Err(OtelError::new(ErrorCode::Timeout, "flush timed out")),
                                stats,
                            });
                        }
                    }
                    ControlKind::Shutdown => {
                        let stats = snapshot_state(&state);
                        let error = OtelError::new(ErrorCode::Timeout, "shutdown timed out");
                        for other in state.tickets.values_mut() {
                            if other.result.is_none() {
                                other.result = Some(Completion {
                                    result: Err(error.clone()),
                                    stats: stats.clone(),
                                });
                            }
                        }
                        state.aborting = true;
                        if state.abort_error.is_none() {
                            state.abort_error = Some(error);
                        }
                        if state.phase == ExporterState::Running {
                            state.phase = ExporterState::Closing;
                        }
                        state.open_collection = None;
                        trigger_abort = true;
                    }
                    ControlKind::Collect => {}
                }
            }
        }
        if trigger_abort {
            self.shared.cancel.cancel();
            self.shared.backoff.notify_all();
        }
    }

    fn handle_abort(&mut self) -> bool {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.aborting {
            return false;
        }
        let mut queued: Vec<Ingress> = Vec::new();
        for queue in &mut self.queues {
            while let Some(item) = queue.pop_front() {
                queued.push(item);
            }
        }
        while let Ok(item) = self.rx.try_recv() {
            queued.push(item);
        }
        for item in queued {
            let idx = item.signal.index();
            let count = u64::from(item.item_count);
            state.stats[idx].queued = state.stats[idx].queued.saturating_sub(count);
            state.stats[idx].dropped = state.stats[idx].dropped.saturating_add(count);
            state.reserved_items = state.reserved_items.saturating_sub(count);
            state.reserved_bytes = state.reserved_bytes.saturating_sub(item.bytes);
            state.settled[idx] = state.settled[idx].saturating_add(count);
        }
        let error = state.abort_error.clone().unwrap_or_else(closed_error);
        let stats = snapshot_state(&state);
        for ticket in state.tickets.values_mut() {
            let replace = ticket.result.is_none()
                || (!ticket.consumed
                    && ticket
                        .result
                        .as_ref()
                        .is_some_and(|completion| completion.result.is_err()));
            if replace {
                ticket.result = Some(Completion {
                    result: Err(error.clone()),
                    stats: stats.clone(),
                });
            }
        }
        state.phase = ExporterState::Closed;
        state.open_collection = None;
        self.metric_descriptors.clear();
        self.metric_series.clear();
        self.metric_series_count = 0;
        self.metric_state_bytes = 0;
        true
    }

    fn should_exit_after_shutdown(&self) -> bool {
        let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.aborting || state.phase != ExporterState::Closing {
            return false;
        }
        let Some(token) = state.shutdown_ticket else {
            return false;
        };
        let Some(ticket) = state.tickets.get(&token) else {
            return false;
        };
        ticket.sealed
            && ticket.result.is_some()
            && (0..3).all(|idx| state.settled[idx] >= ticket.cut[idx])
    }

    fn next_wake_timeout(&self) -> Option<Duration> {
        let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let mut earliest: Option<Instant> = None;
        let mut consider = |at: Instant| {
            earliest = Some(match earliest {
                Some(current) => current.min(at),
                None => at,
            });
        };
        for (idx, queue) in self.queues.iter().enumerate() {
            if let Some(front) = queue.front() {
                let signal = signal_from_index(idx);
                let collection_open = signal == Signal::Metrics
                    && front
                        .collection
                        .is_some_and(|ticket| state.open_collection == Some(ticket.token));
                if !collection_open {
                    let delay = Duration::from_millis(u64::from(state.limits.schedule_delay_ms));
                    consider(front.enqueued_at + delay);
                }
            }
        }
        for ticket in state.tickets.values() {
            if ticket.result.is_none() && !ticket.consumed {
                consider(ticket.deadline);
            }
        }
        if let Some(deadline) = state.closing_deadline {
            consider(deadline);
        }
        earliest.map(|at| at.saturating_duration_since(now))
    }

    fn consume_item_failure(&mut self, item: Ingress, error: OtelError) {
        let idx = item.signal.index();
        let count = u64::from(item.item_count);
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stats[idx].queued = state.stats[idx].queued.saturating_sub(count);
        state.stats[idx].failed = state.stats[idx].failed.saturating_add(count);
        state.stats[idx].last_error_code = Some(error.code());
        state.reserved_items = state.reserved_items.saturating_sub(count);
        state.reserved_bytes = state.reserved_bytes.saturating_sub(item.bytes);
        state.settled[idx] = state.settled[idx].saturating_add(count);
        record_failure_latched(&mut state, item.signal, item.seq, error);
        maybe_complete_tickets(&mut state);
    }

    fn consume_item_silent_or_collision(&mut self, item: Ingress, count_as_drop: bool) {
        let idx = item.signal.index();
        let count = u64::from(item.item_count);
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stats[idx].queued = state.stats[idx].queued.saturating_sub(count);
        if count_as_drop {
            state.stats[idx].dropped = state.stats[idx].dropped.saturating_add(count);
            state.stats[idx].last_error_code = Some(ErrorCode::Overflow);
            let err = OtelError::new(ErrorCode::Overflow, "local metric collision drop")
                .with_signal(item.signal);
            record_failure_latched(&mut state, item.signal, item.seq, err);
        }
        state.reserved_items = state.reserved_items.saturating_sub(count);
        state.reserved_bytes = state.reserved_bytes.saturating_sub(item.bytes);
        state.settled[idx] = state.settled[idx].saturating_add(count);
        maybe_complete_tickets(&mut state);
    }

    fn select_cut_limit(state: &State, signal_idx: usize) -> Option<u64> {
        let mut limit: Option<u64> = None;
        for ticket in state.tickets.values() {
            if (ticket.kind == ControlKind::Flush || ticket.kind == ControlKind::Shutdown)
                && ticket.sealed
                && ticket.result.is_none()
                && ticket.cut[signal_idx] > state.settled[signal_idx]
            {
                limit = Some(match limit {
                    Some(current) => current.min(ticket.cut[signal_idx]),
                    None => ticket.cut[signal_idx],
                });
            }
        }
        limit
    }

    fn process_one_batch(&mut self) -> bool {
        let num_signals = 3usize;
        for offset in 0..num_signals {
            let idx = (self.rr + offset) % num_signals;
            if !self.signal_has_work(idx) {
                continue;
            }
            if self.process_signal(idx) {
                self.rr = (idx + 1) % num_signals;
                return true;
            }
        }
        false
    }

    fn signal_has_work(&self, idx: usize) -> bool {
        let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(front) = self.queues[idx].front() else {
            return false;
        };
        if state.aborting || state.phase == ExporterState::Closed {
            return false;
        }
        let signal = signal_from_index(idx);
        if signal == Signal::Metrics
            && front
                .collection
                .is_some_and(|ticket| state.open_collection == Some(ticket.token))
        {
            return false;
        }
        let forced = Self::select_cut_limit(&state, idx).is_some_and(|cut| front.seq < cut);
        let batch_full = self.queues[idx].len() >= state.limits.max_batch_size;
        let due_age = Instant::now().saturating_duration_since(front.enqueued_at)
            >= Duration::from_millis(u64::from(state.limits.schedule_delay_ms));
        let metric_sealed = signal == Signal::Metrics
            && front.collection.is_some()
            && !front
                .collection
                .is_some_and(|ticket| state.open_collection == Some(ticket.token));
        forced || batch_full || due_age || metric_sealed
    }

    fn process_signal(&mut self, idx: usize) -> bool {
        let signal = signal_from_index(idx);
        let (max_batch, cut_limit) = {
            let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.aborting || state.phase == ExporterState::Closed {
                return false;
            }
            let cut_limit = Self::select_cut_limit(&state, idx);
            (state.limits.max_batch_size, cut_limit)
        };
        // Every enqueue_item() pushes into ingress_tx before releasing
        // shared.state, and seal() acquires shared.state after all enqueues in
        // that collection or cut. Draining ingress after reading the snapshot
        // above therefore guarantees every admitted item belonging to the
        // sealed collection or cut is present in self.queues[idx] before we
        // select the batch.
        self.drain_ingress();
        if self.queues[idx].is_empty() {
            return false;
        }
        let aborting = {
            let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            state.aborting || state.phase == ExporterState::Closed
        };
        if aborting {
            return false;
        }
        let first_token = self.queues[idx]
            .front()
            .and_then(|item| item.collection.map(|t| t.token));
        let mut selected: Vec<Ingress> = Vec::new();
        while selected.len() < max_batch {
            let Some(next) = self.queues[idx].front() else {
                break;
            };
            if let Some(limit) = cut_limit
                && next.seq >= limit
            {
                break;
            }
            if signal == Signal::Metrics && next.collection.map(|t| t.token) != first_token {
                break;
            }
            selected.push(self.queues[idx].pop_front().expect("checked front"));
        }
        if selected.is_empty() {
            return false;
        }
        let mut work: Vec<WorkItem> = Vec::new();
        let mut first_metric_timestamp: Option<UnixNanos> = None;
        let mut did_terminal = false;
        let mut iter = selected.into_iter().peekable();
        while let Some(item) = iter.next() {
            match signal {
                Signal::Traces => match normalize_span_record(&item.text, &self.scrubber) {
                    Ok(span) => work.push(WorkItem {
                        ingress: item,
                        normalized: Normalized::Span(span),
                    }),
                    Err(err) => {
                        self.consume_item_failure(item, err);
                        did_terminal = true;
                    }
                },
                Signal::Logs => {
                    match normalize_log_record(&item.text, &self.scrubber, item.observed_time) {
                        Ok(Some((scope, log))) => work.push(WorkItem {
                            ingress: item,
                            normalized: Normalized::Log(scope, log),
                        }),
                        Ok(None) => {
                            self.consume_item_silent_or_collision(item, false);
                            did_terminal = true;
                        }
                        Err(err) => {
                            self.consume_item_failure(item, err);
                            did_terminal = true;
                        }
                    }
                }
                Signal::Metrics => {
                    let collection_key = item.collection.map(|t| t.token).unwrap_or(0);
                    if self.active_metric_key != Some(collection_key) {
                        self.metric_descriptors.clear();
                        self.metric_series.clear();
                        self.metric_series_count = 0;
                        self.metric_state_bytes = 0;
                        self.active_metric_key = Some(collection_key);
                    }
                    match normalize_metric_point(&item.text, &self.scrubber) {
                        Ok(point) => {
                            if let Some(first_ts) = first_metric_timestamp {
                                if point.timestamp != first_ts {
                                    // Do not combine snapshots; return this
                                    // item and the remainder to the front.
                                    let mut rest: Vec<Ingress> = vec![item];
                                    rest.extend(iter);
                                    for pending in rest.into_iter().rev() {
                                        self.queues[idx].push_front(pending);
                                    }
                                    break;
                                }
                            } else {
                                first_metric_timestamp = Some(point.timestamp);
                            }
                            let descriptor_key = (
                                collection_key,
                                point.meter.clone(),
                                point.descriptor.name.clone(),
                            );
                            let series_key = make_series_key(&point);
                            let mut conflict = false;
                            let mut duplicate = false;
                            if let Some(existing) = self.metric_descriptors.get(&descriptor_key)
                                && *existing != point.descriptor
                            {
                                conflict = true;
                            }
                            if self
                                .metric_series
                                .get(&collection_key)
                                .is_some_and(|set| set.contains(&series_key))
                            {
                                duplicate = true;
                            }
                            if conflict {
                                self.consume_item_failure(
                                    item,
                                    OtelError::new(
                                        ErrorCode::Encoding,
                                        "conflicting metric descriptor in collection",
                                    )
                                    .with_signal(Signal::Metrics),
                                );
                                did_terminal = true;
                                continue;
                            }
                            if duplicate {
                                self.consume_item_silent_or_collision(item, true);
                                did_terminal = true;
                                continue;
                            }
                            let new_descriptor =
                                !self.metric_descriptors.contains_key(&descriptor_key);
                            let descriptor_bytes = point
                                .meter
                                .len()
                                .saturating_add(point.descriptor.name.len())
                                .saturating_add(point.descriptor.description.len())
                                .saturating_add(point.descriptor.unit.len())
                                .saturating_add(32);
                            let next_bytes = self
                                .metric_state_bytes
                                .saturating_add(if new_descriptor { descriptor_bytes } else { 0 })
                                .saturating_add(series_key.len());
                            if next_bytes > MAX_COLLECTION_STATE_BYTES
                                || (new_descriptor
                                    && self.metric_descriptors.len() >= MAX_COLLECTION_DESCRIPTORS)
                                || self.metric_series_count >= MAX_COLLECTION_SERIES
                            {
                                self.consume_item_silent_or_collision(item, true);
                                did_terminal = true;
                                continue;
                            }
                            if new_descriptor {
                                self.metric_descriptors
                                    .insert(descriptor_key, point.descriptor.clone());
                            }
                            self.metric_series
                                .entry(collection_key)
                                .or_default()
                                .insert(series_key);
                            self.metric_series_count = self.metric_series_count.saturating_add(1);
                            self.metric_state_bytes = next_bytes;
                            work.push(WorkItem {
                                ingress: item,
                                normalized: Normalized::Metric(point),
                            });
                        }
                        Err(err) => {
                            self.consume_item_failure(item, err);
                            did_terminal = true;
                        }
                    }
                }
            }
        }
        if work.is_empty() {
            return did_terminal;
        }
        // Determine the request budget before encoding is charged.
        let now = Instant::now();
        let signal_config = &self.config.signals[signal.index()];
        let timeout_ms = if signal == Signal::Metrics {
            self.config.limits.metric_timeout_ms
        } else {
            signal_config.timeout_ms
        };
        let mut base_deadline = now
            .checked_add(Duration::from_millis(u64::from(timeout_ms)))
            .unwrap_or(now);
        if signal == Signal::Metrics
            && let Some(ticket) = work[0].ingress.collection
        {
            base_deadline = base_deadline.min(ticket.deadline);
        }
        let shared_shorten = Arc::clone(&self.shared);
        let shorten: Arc<dyn Fn() -> Option<Instant> + Send + Sync> = Arc::new(move || {
            let state = shared_shorten
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if state.aborting {
                Some(Instant::now())
            } else {
                state.closing_deadline
            }
        });
        let budget = Budget::new(base_deadline)
            .with_shorten(shorten)
            .with_backoff(Arc::clone(&self.shared.backoff))
            .with_jitter(Arc::clone(&self.jitter));
        if budget.remaining().is_none() {
            // Budget already exhausted before encoding; fail one item per
            // turn to preserve ordering and continue.
            let item = work.remove(0);
            let rest: Vec<Ingress> = work.into_iter().map(|w| w.ingress).collect();
            for pending in rest.into_iter().rev() {
                self.queues[idx].push_front(pending);
            }
            self.consume_item_failure(
                item.ingress,
                OtelError::new(ErrorCode::Timeout, "request budget expired").with_signal(signal),
            );
            return true;
        }
        // Deterministic monotonic size fit over the normalized prefix.
        let mut best_count: usize = 0;
        let mut best_bytes: Option<Vec<u8>> = None;
        let mut low = 1usize;
        let mut high = work.len();
        let mut terminal_encoding_error: Option<OtelError> = None;
        while low <= high {
            let mid = low + (high - low) / 2;
            let refs: Vec<&Normalized> = work[..mid].iter().map(|w| &w.normalized).collect();
            let batch = match self.build_batch(signal, &refs) {
                Ok(batch) => batch,
                Err(err) => {
                    terminal_encoding_error = Some(err);
                    break;
                }
            };
            match encode_body(
                &batch,
                signal_config.protocol,
                signal_config.compression,
                MAX_BATCH_BYTES,
            ) {
                Ok(bytes) => {
                    best_count = mid;
                    best_bytes = Some(bytes);
                    low = mid + 1;
                }
                Err(err) if err.code() == ErrorCode::Overflow => {
                    high = mid.saturating_sub(1);
                    if mid == 0 {
                        break;
                    }
                }
                Err(err) => {
                    terminal_encoding_error = Some(err);
                    break;
                }
            }
        }
        if let Some(err) = terminal_encoding_error {
            let item = work.remove(0);
            let rest: Vec<Ingress> = work.into_iter().map(|w| w.ingress).collect();
            for pending in rest.into_iter().rev() {
                self.queues[idx].push_front(pending);
            }
            self.consume_item_failure(item.ingress, err.with_signal(signal));
            return true;
        }
        if best_count == 0 {
            // A single record could not fit; count it as a failure and keep
            // the rest in FIFO order.
            let item = work.remove(0);
            let rest: Vec<Ingress> = work.into_iter().map(|w| w.ingress).collect();
            for pending in rest.into_iter().rev() {
                self.queues[idx].push_front(pending);
            }
            self.consume_item_failure(
                item.ingress,
                OtelError::new(ErrorCode::Overflow, "record exceeds 4 MiB wire limit")
                    .with_signal(signal),
            );
            return true;
        }
        let selected_work: Vec<WorkItem> = work.drain(..best_count).collect();
        let rest: Vec<Ingress> = work.into_iter().map(|w| w.ingress).collect();
        for pending in rest.into_iter().rev() {
            self.queues[idx].push_front(pending);
        }
        let compressed = best_bytes.expect("best_count > 0 implies encoded bytes");
        let item_total: u64 = selected_work
            .iter()
            .map(|w| u64::from(w.ingress.item_count))
            .sum();
        let reserved_bytes: usize = selected_work.iter().map(|w| w.ingress.bytes).sum();
        let first_seq = selected_work[0].ingress.seq;
        {
            let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            for item in &selected_work {
                let count = u64::from(item.ingress.item_count);
                state.stats[idx].queued = state.stats[idx].queued.saturating_sub(count);
                state.stats[idx].in_flight = state.stats[idx].in_flight.saturating_add(count);
            }
            if state.aborting {
                for item in &selected_work {
                    let count = u64::from(item.ingress.item_count);
                    state.stats[idx].in_flight = state.stats[idx].in_flight.saturating_sub(count);
                    state.stats[idx].dropped = state.stats[idx].dropped.saturating_add(count);
                    state.reserved_items = state.reserved_items.saturating_sub(count);
                    state.settled[idx] = state.settled[idx].saturating_add(count);
                }
                state.reserved_bytes = state.reserved_bytes.saturating_sub(reserved_bytes);
                maybe_complete_tickets(&mut state);
                return true;
            }
        }
        let body = EncodedBody {
            bytes: compressed,
            signal,
            protocol: signal_config.protocol,
            item_count: item_total,
        };
        let report = send(signal_config, &body, &budget, &self.shared.cancel);
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.stats[idx].in_flight = state.stats[idx].in_flight.saturating_sub(item_total);
        state.stats[idx].retries = state.stats[idx]
            .retries
            .saturating_add(u64::from(report.retries));
        state.reserved_items = state.reserved_items.saturating_sub(item_total);
        state.reserved_bytes = state.reserved_bytes.saturating_sub(reserved_bytes);
        state.settled[idx] = state.settled[idx].saturating_add(item_total);
        let shutdown_expired = state.phase == ExporterState::Closing
            && state
                .closing_deadline
                .is_some_and(|deadline| Instant::now() >= deadline);
        let mut trigger_abort = false;
        if shutdown_expired && !state.aborting {
            let err = OtelError::new(ErrorCode::Timeout, "shutdown timed out");
            let stats = snapshot_state(&state);
            for ticket in state.tickets.values_mut() {
                if ticket.result.is_none() {
                    ticket.result = Some(Completion {
                        result: Err(err.clone()),
                        stats: stats.clone(),
                    });
                }
            }
            state.aborting = true;
            if state.abort_error.is_none() {
                state.abort_error = Some(err);
            }
            state.open_collection = None;
            trigger_abort = true;
        }
        let aborting = state.aborting;
        match report.result {
            Ok(SendOutcome::Accepted { warnings }) => {
                if aborting {
                    state.stats[idx].dropped = state.stats[idx].dropped.saturating_add(item_total);
                } else {
                    state.stats[idx].sent = state.stats[idx].sent.saturating_add(item_total);
                    if warnings {
                        state.stats[idx].warnings = state.stats[idx].warnings.saturating_add(1);
                    }
                }
            }
            Err(err) if !aborting && err.code() == ErrorCode::Partial => {
                let rejected = err.rejected().unwrap_or(0).min(item_total);
                let accepted = item_total - rejected;
                state.stats[idx].sent = state.stats[idx].sent.saturating_add(accepted);
                state.stats[idx].rejected = state.stats[idx].rejected.saturating_add(rejected);
                state.stats[idx].last_error_code = Some(ErrorCode::Partial);
                record_failure_latched(&mut state, signal, first_seq, err.with_signal(signal));
            }
            Err(_err) if aborting => {
                state.stats[idx].dropped = state.stats[idx].dropped.saturating_add(item_total);
            }
            Err(err) => {
                state.stats[idx].failed = state.stats[idx].failed.saturating_add(item_total);
                state.stats[idx].last_error_code = Some(err.code());
                record_failure_latched(&mut state, signal, first_seq, err);
            }
        }
        if aborting {
            // Abort takes precedence over later signal processing.
        }
        maybe_complete_tickets(&mut state);
        drop(state);
        if trigger_abort {
            self.shared.cancel.cancel();
            self.shared.backoff.notify_all();
        }
        true
    }

    fn build_batch(&self, signal: Signal, refs: &[&Normalized]) -> Result<Batch, OtelError> {
        let resource = Resource {
            attributes: self.config.resource.clone(),
            dropped_attributes_count: 0,
        };
        match signal {
            Signal::Traces => {
                let mut spans = Vec::with_capacity(refs.len());
                for entry in refs {
                    match *entry {
                        Normalized::Span(span) => spans.push(span.clone()),
                        _ => {
                            return Err(OtelError::new(
                                ErrorCode::Encoding,
                                "mixed signal in trace batch",
                            ));
                        }
                    }
                }
                Ok(Batch::Traces {
                    resource,
                    scopes: group_spans_by_scope(spans),
                })
            }
            Signal::Logs => {
                let mut scopes: Vec<ScopeLogs> = Vec::new();
                for entry in refs {
                    let Normalized::Log(scope_name, log) = *entry else {
                        return Err(OtelError::new(
                            ErrorCode::Encoding,
                            "mixed signal in log batch",
                        ));
                    };
                    if let Some(scope_logs) = scopes
                        .iter_mut()
                        .find(|scope_logs| scope_logs.scope.name == *scope_name)
                    {
                        scope_logs.logs.push(log.clone());
                    } else {
                        scopes.push(ScopeLogs {
                            scope: Scope {
                                name: scope_name.clone(),
                                version: None,
                                attributes: Vec::new(),
                                dropped_attributes_count: 0,
                            },
                            logs: vec![log.clone()],
                        });
                    }
                }
                Ok(Batch::Logs { resource, scopes })
            }
            Signal::Metrics => {
                let mut scopes: Vec<ScopeMetrics> = Vec::new();
                for entry in refs {
                    let Normalized::Metric(point) = *entry else {
                        return Err(OtelError::new(
                            ErrorCode::Encoding,
                            "mixed signal in metric batch",
                        ));
                    };
                    let scope_index = match scopes
                        .iter()
                        .position(|scope| scope.scope.name == point.meter)
                    {
                        Some(index) => index,
                        None => {
                            scopes.push(ScopeMetrics {
                                scope: Scope {
                                    name: point.meter.clone(),
                                    version: None,
                                    attributes: Vec::new(),
                                    dropped_attributes_count: 0,
                                },
                                metrics: Vec::new(),
                            });
                            scopes.len() - 1
                        }
                    };
                    let scope = &mut scopes[scope_index];
                    let metric_index = scope
                        .metrics
                        .iter()
                        .position(|metric| metric.descriptor == point.descriptor);
                    let point_data = match &point.value {
                        RawMetricValue::Number(value) => {
                            let number_point = NumberPoint {
                                start_time: point.start_time,
                                time: point.timestamp,
                                value: *value,
                                attributes: point.labels.clone(),
                                flags: 0,
                            };
                            match point.descriptor.kind {
                                MetricType::Counter => MetricData::Sum {
                                    points: vec![number_point],
                                    temporality: 2,
                                    monotonic: true,
                                },
                                MetricType::UpDownCounter => MetricData::Sum {
                                    points: vec![number_point],
                                    temporality: 2,
                                    monotonic: false,
                                },
                                MetricType::Gauge | MetricType::ObservableGauge => {
                                    MetricData::Gauge(vec![number_point])
                                }
                                MetricType::Histogram => {
                                    return Err(OtelError::new(
                                        ErrorCode::Encoding,
                                        "numeric metric for histogram descriptor",
                                    ));
                                }
                            }
                        }
                        RawMetricValue::Histogram {
                            count,
                            sum,
                            min,
                            max,
                            bucket_counts,
                            explicit_bounds,
                        } => {
                            if point.descriptor.kind != MetricType::Histogram {
                                return Err(OtelError::new(
                                    ErrorCode::Encoding,
                                    "histogram metric for numeric descriptor",
                                ));
                            }
                            MetricData::Histogram {
                                points: vec![HistogramPoint {
                                    start_time: point.start_time,
                                    time: point.timestamp,
                                    count: *count,
                                    sum: *sum,
                                    bucket_counts: bucket_counts.clone(),
                                    explicit_bounds: explicit_bounds.clone(),
                                    attributes: point.labels.clone(),
                                    flags: 0,
                                    min: *min,
                                    max: *max,
                                }],
                                temporality: 2,
                            }
                        }
                    };
                    if let Some(index) = metric_index {
                        merge_metric_data(&mut scope.metrics[index].data, point_data)?;
                    } else {
                        scope.metrics.push(Metric {
                            descriptor: point.descriptor.clone(),
                            data: point_data,
                        });
                    }
                }
                Ok(Batch::Metrics { resource, scopes })
            }
        }
    }
}

/// Maximum distinct instrumentation scopes kept per batch. Further
/// scopes fold into the default `vael:trace` overflow bucket so batch
/// scope cardinality stays bounded regardless of ingress.
pub(crate) const MAX_SCOPES_PER_BATCH: usize = 64;

/// Groups ended spans into `ScopeSpans` by `(scope.name, scope.version)`,
/// preserving first-seen scope order, in O(spans) via a hash index.
/// Spans without an explicit scope carry the default `vael:trace`
/// scope from normalization. Distinct scopes beyond
/// [`MAX_SCOPES_PER_BATCH`] fold into that default bucket.
pub(crate) fn group_spans_by_scope(spans: Vec<EndedSpan>) -> Vec<ScopeSpans> {
    let mut scopes: Vec<ScopeSpans> = Vec::new();
    let mut index: HashMap<(String, Option<String>), usize> = HashMap::new();
    let default_key = || ("vael:trace".to_owned(), None);
    for span in spans {
        let key = (span.scope.name.clone(), span.scope.version.clone());
        if let Some(&idx) = index.get(&key) {
            scopes[idx].spans.push(span);
            continue;
        }
        if scopes.len() >= MAX_SCOPES_PER_BATCH {
            // Overflow: fold into the default scope bucket (created
            // once, as the single bounded extra entry).
            let overflow_key = default_key();
            let idx = match index.get(&overflow_key) {
                Some(&idx) => idx,
                None => {
                    let idx = scopes.len();
                    index.insert(overflow_key, idx);
                    scopes.push(ScopeSpans {
                        scope: Scope {
                            name: "vael:trace".to_owned(),
                            version: None,
                            attributes: Vec::new(),
                            dropped_attributes_count: 0,
                        },
                        spans: Vec::new(),
                    });
                    idx
                }
            };
            scopes[idx].spans.push(span);
            continue;
        }
        let idx = scopes.len();
        index.insert(key, idx);
        scopes.push(ScopeSpans {
            scope: span.scope.clone(),
            spans: vec![span],
        });
    }
    scopes
}

fn merge_metric_data(existing: &mut MetricData, incoming: MetricData) -> Result<(), OtelError> {
    match (existing, incoming) {
        (MetricData::Gauge(dst), MetricData::Gauge(mut src)) => {
            dst.append(&mut src);
            Ok(())
        }
        (
            MetricData::Sum {
                points: dst,
                temporality: t1,
                monotonic: m1,
            },
            MetricData::Sum {
                points: mut src,
                temporality: t2,
                monotonic: m2,
            },
        ) if *t1 == t2 && *m1 == m2 => {
            dst.append(&mut src);
            Ok(())
        }
        (
            MetricData::Histogram {
                points: dst,
                temporality: t1,
            },
            MetricData::Histogram {
                points: mut src,
                temporality: t2,
            },
        ) if *t1 == t2 => {
            dst.append(&mut src);
            Ok(())
        }
        _ => Err(OtelError::new(
            ErrorCode::Encoding,
            "inconsistent metric data arms",
        )),
    }
}

fn make_series_key(point: &RawMetricPoint) -> String {
    let mut key = String::new();
    push_key_part(&mut key, &point.meter);
    push_key_part(&mut key, &point.descriptor.name);
    push_key_part(&mut key, &point.descriptor.unit);
    push_key_part(&mut key, &point.descriptor.description);
    push_key_part(&mut key, &format!("{:?}", point.descriptor.kind));
    for label in &point.labels {
        push_key_part(&mut key, &label.key);
        match &label.value {
            Value::String(s) => push_key_part(&mut key, s),
            other => push_key_part(&mut key, &format!("{other:?}")),
        }
    }
    key
}

fn push_key_part(out: &mut String, part: &str) {
    out.push_str(&part.len().to_string());
    out.push(':');
    out.push_str(part);
    out.push(';');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::otel::model::SpanKind;

    fn span(name: &str, scope_name: &str, scope_version: Option<&str>) -> EndedSpan {
        EndedSpan {
            trace_id: [1; 16],
            span_id: [2; 8],
            trace_state: None,
            parent_span_id: None,
            name: name.to_owned(),
            kind: SpanKind::Internal,
            start_time: UnixNanos(0),
            end_time: UnixNanos(1_000),
            attributes: Vec::new(),
            dropped_attributes_count: 0,
            events: Vec::new(),
            dropped_events_count: 0,
            links: Vec::new(),
            dropped_links_count: 0,
            status: None,
            flags: 1,
            scope: Scope {
                name: scope_name.to_owned(),
                version: scope_version.map(str::to_owned),
                attributes: Vec::new(),
                dropped_attributes_count: 0,
            },
        }
    }

    #[test]
    fn custom_tracer_scopes_land_in_matching_scope_spans() {
        let spans = vec![
            span("ops1", "checkout.tracer", Some("2.4.1")),
            span("plain", "vael:trace", None),
            span("ops2", "checkout.tracer", Some("2.4.1")),
            span("ops-old", "checkout.tracer", Some("1.0.0")),
        ];
        let scopes = group_spans_by_scope(spans);
        assert_eq!(scopes.len(), 3);
        assert_eq!(scopes[0].scope.name, "checkout.tracer");
        assert_eq!(scopes[0].scope.version.as_deref(), Some("2.4.1"));
        assert_eq!(
            scopes[0]
                .spans
                .iter()
                .map(|span| span.name.as_str())
                .collect::<Vec<_>>(),
            vec!["ops1", "ops2"]
        );
        assert_eq!(scopes[1].scope.name, "vael:trace");
        assert_eq!(scopes[1].scope.version, None);
        assert_eq!(scopes[1].spans.len(), 1);
        assert_eq!(scopes[2].scope.version.as_deref(), Some("1.0.0"));
        assert_eq!(scopes[2].spans.len(), 1);
    }

    #[test]
    fn scope_overflow_folds_into_default_bucket() {
        let mut spans = Vec::new();
        for i in 0..(MAX_SCOPES_PER_BATCH + 10) {
            spans.push(span(&format!("op{i}"), &format!("scope-{i}"), None));
        }
        let scopes = group_spans_by_scope(spans);
        assert!(scopes.len() <= MAX_SCOPES_PER_BATCH + 1);
        let total: usize = scopes.iter().map(|s| s.spans.len()).sum();
        assert_eq!(total, MAX_SCOPES_PER_BATCH + 10);
        let overflow = scopes
            .iter()
            .find(|s| s.scope.name == "vael:trace")
            .expect("default overflow bucket exists");
        assert_eq!(overflow.spans.len(), 10);
    }
}
