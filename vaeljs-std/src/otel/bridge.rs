//! Host-facing OTLP exporter table and lifecycle bridge.
//!
//! The table owns bounded exporter slots, validates IDs, phases and
//! arguments at every entry, and delegates all worker/queue state to
//! [`super::worker`]. Nothing here exposes resolved endpoints, headers,
//! credentials, raw payloads, or JS references.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::config::{LogLevel, Options, ResolveOutcome, Sampler, resolve};
use super::error::{ErrorCode, OtelError, closed_error};
use super::model::{Signal, system_time_nanos};
use super::wire::response::{JsonValue, parse_json_value, stringify_json_value};
use super::worker::{self, ItemAdmission, Owner, PollResult, Shared};

/// Exporter lifecycle state exposed in stats and completion snapshots.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExporterState {
    /// Configuration resolved disabled or inert.
    Disabled,
    /// Exporter is activated and accepting records.
    Running,
    /// Shutdown or cancellation is closing the worker.
    Closing,
    /// Worker has stopped.
    Closed,
}

/// Saturating per-signal counters.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SignalStats {
    /// Waiting queue items on the owner thread's view.
    pub queued: u64,
    /// Items currently being encoded/sent.
    pub in_flight: u64,
    /// Items admitted after argument validation.
    pub accepted: u64,
    /// Items acknowledged by the collector.
    pub sent: u64,
    /// Local admission/abort losses.
    pub dropped: u64,
    /// Terminal transport/encoding failures.
    pub failed: u64,
    /// Items explicitly rejected by a partial collector response.
    pub rejected: u64,
    /// Extra POST attempts (not items).
    pub retries: u64,
    /// Zero-count partial warnings or observable warnings.
    pub warnings: u64,
    /// Spans skipped by sampling.
    pub sampled_out: u64,
    /// Last safe error code observed for this signal.
    pub last_error_code: Option<ErrorCode>,
}

/// Detached snapshot of exporter state and all three signals.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Stats {
    /// Current exporter lifecycle state.
    pub state: ExporterState,
    /// Logs counters.
    pub logs: SignalStats,
    /// Traces counters.
    pub traces: SignalStats,
    /// Metrics counters.
    pub metrics: SignalStats,
}

/// Control operation kind for a lifecycle ticket.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ControlKind {
    /// Periodic or explicit metric collection cut.
    Collect,
    /// Flush cut through the current accepted prefix.
    Flush,
    /// Final shutdown cut and worker stop.
    Shutdown,
}

/// Bounded local drop reason supplied by the host adapter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum DropReason {
    /// Queue/item capacity loss (latches a delivery error).
    Overflow,
    /// Malformed/oversize record encoding loss (latches a delivery error).
    Encoding,
    /// Span skipped by sampling (does not latch an error).
    SampledOut,
    /// Observable collection warning (does not latch an error).
    ObservableWarning,
}

/// Numeric admission outcome for one enqueue call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Admission {
    /// Every item in the call was admitted.
    Accepted,
    /// Part of a metric point chunk was admitted and the rest dropped newest.
    PartiallyAccepted {
        /// Number of admitted items.
        admitted: u32,
        /// Number of dropped items.
        dropped: u32,
    },
    /// Nothing was admitted; all `count` items were dropped newest.
    Dropped {
        /// Number of dropped items.
        count: u32,
    },
}

impl Admission {
    /// Returns `true` when at least one item was admitted.
    #[must_use]
    pub const fn any_accepted(self) -> bool {
        !matches!(self, Self::Dropped { .. })
    }

    /// Returns the admitted item count.
    #[must_use]
    pub const fn admitted(self) -> u32 {
        match self {
            Self::Accepted => 1,
            Self::PartiallyAccepted { admitted, .. } => admitted,
            Self::Dropped { .. } => 0,
        }
    }

    /// Returns the dropped item count.
    #[must_use]
    pub const fn dropped(self) -> u32 {
        match self {
            Self::Accepted => 0,
            Self::PartiallyAccepted { dropped, .. } => dropped,
            Self::Dropped { count } => count,
        }
    }
}

/// Opaque generation-checked control ticket.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Ticket {
    pub(crate) slot_id: u64,
    pub(crate) generation: u64,
    pub(crate) token: u64,
    pub(crate) kind: ControlKind,
    pub(crate) deadline: Instant,
}

/// Poll result for a lifecycle ticket.
#[derive(Clone, Debug)]
pub enum Poll<T = Completion> {
    /// Not terminal yet.
    Pending,
    /// Terminal result available and now consumed once.
    Ready(T),
    /// Ticket was already consumed or is invalid/stale.
    Consumed,
}

/// Terminal lifecycle result and detached stats snapshot.
#[derive(Clone, Debug)]
pub struct Completion {
    /// Terminal success or sanitized error.
    pub result: Result<(), OtelError>,
    /// Final stats snapshot captured with the result.
    pub stats: Stats,
}

/// Safe controls returned by [`ExporterTable::prepare`].
#[derive(Clone, Copy, Debug)]
pub struct Prepared {
    /// Nonzero slot handle, or `0` for an inert disabled preparation.
    pub id: u64,
    /// Whether activation will spawn a worker.
    pub enabled: bool,
    /// Effective log level.
    pub level: LogLevel,
    /// Effective metric collection interval in milliseconds.
    pub metric_interval_ms: u32,
    /// Effective trace sampler.
    pub sampler: Sampler,
    /// Deterministic ratio threshold (`floor(ratio * 2^63)`), when applicable.
    pub sampler_threshold: Option<u64>,
}

struct Slot {
    generation: u64,
    config: Option<super::config::ResolvedConfig>,
    shared: Option<Arc<Shared>>,
    owner: Option<Owner>,
    final_stats: Option<Stats>,
}

struct TableInner {
    slots: Mutex<HashMap<u64, Slot>>,
    next_id: Mutex<u64>,
}

const MAX_SLOTS_PER_REALM: usize = 4;

impl TableInner {
    fn allocate_id(&self) -> Result<u64, OtelError> {
        let mut next = self.next_id.lock().unwrap_or_else(|e| e.into_inner());
        let id = *next;
        if id == 0 || id == u64::MAX {
            return Err(OtelError::new(
                ErrorCode::Internal,
                "exporter ID space exhausted",
            ));
        }
        *next = id + 1;
        Ok(id)
    }

    fn live_count(slots: &HashMap<u64, Slot>) -> usize {
        slots
            .values()
            .filter(|slot| {
                if slot.config.is_some() {
                    return true;
                }
                slot.shared
                    .as_ref()
                    .is_none_or(|shared| !matches!(worker::phase(shared), ExporterState::Closed))
            })
            .count()
    }
}

/// Per-realm bounded table of OTLP exporters.
pub struct ExporterTable {
    inner: Arc<TableInner>,
}

impl Default for ExporterTable {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ExporterTable {
    fn drop(&mut self) {
        let _ = self.close_all();
    }
}

impl ExporterTable {
    /// Creates an empty exporter table.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(TableInner {
                slots: Mutex::new(HashMap::new()),
                next_id: Mutex::new(1),
            }),
        }
    }

    /// Parses programmatic options and the allowlisted environment lookup,
    /// reserving a prepared slot without spawning a worker.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_OTEL_CONFIG`, `VAEL_OTEL_POLICY` or
    /// `VAEL_OTEL_UNAVAILABLE` on validation, policy or slot-limit failure.
    pub fn prepare<F>(&self, options_json: &str, mut lookup: F) -> Result<Prepared, OtelError>
    where
        F: FnMut(&str) -> Option<String>,
    {
        let options = Options::parse_json(options_json)?;
        let outcome = resolve(options, &mut lookup)?;
        match outcome {
            ResolveOutcome::Disabled(controls) => Ok(Prepared {
                id: 0,
                enabled: false,
                level: controls.log_level,
                metric_interval_ms: controls.limits.metric_interval_ms,
                sampler: controls.sampler,
                sampler_threshold: controls.sampler_threshold,
            }),
            ResolveOutcome::Enabled(config) => {
                let config = *config;
                let level = config.log_level;
                let metric_interval_ms = config.limits.metric_interval_ms;
                let sampler = config.sampler;
                let sampler_threshold = config.sampler_threshold;
                // Reap finished closed slots, check capacity, allocate an ID
                // and insert the reservation under one table lock so
                // concurrent reserve calls cannot overshoot the limit.
                // Finished owners are dropped outside the lock.
                let mut finished = Vec::new();
                let outcome = {
                    let mut slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
                    let ids: Vec<u64> = slots
                        .iter()
                        .filter(|(_, slot)| {
                            slot.owner.as_ref().is_some_and(|owner| owner.is_finished())
                                && slot.shared.as_ref().is_some_and(|shared| {
                                    matches!(worker::phase(shared), ExporterState::Closed)
                                })
                        })
                        .map(|(id, _)| *id)
                        .collect();
                    for id in ids {
                        if let Some(slot) = slots.remove(&id) {
                            finished.push(slot);
                        }
                    }
                    if TableInner::live_count(&slots) >= MAX_SLOTS_PER_REALM {
                        Err(OtelError::new(
                            ErrorCode::Unavailable,
                            "exporter slot limit reached",
                        ))
                    } else {
                        match self.inner.allocate_id() {
                            Ok(id) => {
                                slots.insert(
                                    id,
                                    Slot {
                                        generation: id,
                                        config: Some(config),
                                        shared: None,
                                        owner: None,
                                        final_stats: None,
                                    },
                                );
                                Ok(id)
                            }
                            Err(err) => Err(err),
                        }
                    }
                };
                drop(finished);
                let id = outcome?;
                Ok(Prepared {
                    id,
                    enabled: true,
                    level,
                    metric_interval_ms,
                    sampler,
                    sampler_threshold,
                })
            }
        }
    }

    /// Activates a prepared slot, spawning its owned worker thread.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_OTEL_CLOSED`, `VAEL_OTEL_ALREADY_CONFIGURED` or
    /// `VAEL_OTEL_UNAVAILABLE` on phase, spawn, permit or slot failure.
    pub fn activate(&self, id: u64) -> Result<(), OtelError> {
        if id == 0 {
            return Ok(());
        }
        let mut slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
        let Some(slot) = slots.get_mut(&id) else {
            return Err(closed_error());
        };
        if slot.shared.is_some() {
            return Err(OtelError::new(
                ErrorCode::AlreadyConfigured,
                "exporter is already activated",
            ));
        }
        let Some(config) = slot.config.take() else {
            return Err(closed_error());
        };
        let generation = slot.generation;
        match worker::start(config, id, generation) {
            Ok((shared, owner)) => {
                slot.shared = Some(shared);
                slot.owner = Some(owner);
                Ok(())
            }
            Err(err) => {
                // Spawn failure removes the reservation entirely.
                slots.remove(&id);
                Err(err)
            }
        }
    }

    /// Enqueues one log/span text record or one metric chunk.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_OTEL_CLOSED`, `VAEL_OTEL_CONFIG` or `VAEL_OTEL_ENCODING`
    /// for invalid handles, signals, collection tickets or malformed metric
    /// chunk structure. Record-level malformed text is admitted for worker
    /// normalization so it counts as a bounded encoding loss instead of
    /// throwing into application code.
    pub fn enqueue(
        &self,
        id: u64,
        signal: Signal,
        text: &str,
        collection: Option<Ticket>,
    ) -> Result<Admission, OtelError> {
        if id == 0 {
            return Err(closed_error());
        }
        if signal != Signal::Metrics && collection.is_some() {
            return Err(OtelError::new(
                ErrorCode::Config,
                "collection ticket is only valid for metrics",
            ));
        }
        if signal == Signal::Metrics && collection.is_none() {
            return Err(OtelError::new(
                ErrorCode::Config,
                "metric ingress requires a collection ticket",
            ));
        }
        let shared = self.shared_for(id)?;
        if signal == Signal::Metrics {
            self.enqueue_metrics(&shared, text, collection)
        } else {
            if text.len() > 256 * 1024 {
                return worker::drop_newest_oversize(&shared, signal);
            }
            let observed = system_time_nanos()?;
            match worker::enqueue_item(&shared, signal, text.to_owned(), 1, None, observed)? {
                ItemAdmission::Admitted => Ok(Admission::Accepted),
                ItemAdmission::Dropped => Ok(Admission::Dropped { count: 1 }),
            }
        }
    }

    fn enqueue_metrics(
        &self,
        shared: &Arc<Shared>,
        text: &str,
        collection: Option<Ticket>,
    ) -> Result<Admission, OtelError> {
        if text.len() > 256 * 1024 {
            return worker::drop_newest_oversize(shared, Signal::Metrics);
        }
        let root = parse_json_value(text.as_bytes(), 16)
            .map_err(|()| OtelError::new(ErrorCode::Encoding, "malformed metric chunk JSON"))?;
        let pairs = root
            .as_object()
            .ok_or_else(|| OtelError::new(ErrorCode::Encoding, "metric chunk must be an object"))?;
        let mut timestamp_raw: Option<&str> = None;
        let mut points: Option<&[JsonValue]> = None;
        let mut seen_timestamp = false;
        let mut seen_points = false;
        for (key, value) in pairs {
            match key.as_str() {
                "timestampMs" => {
                    if seen_timestamp {
                        return Err(OtelError::new(
                            ErrorCode::Encoding,
                            "duplicate timestampMs key",
                        ));
                    }
                    seen_timestamp = true;
                    timestamp_raw = Some(value.number_raw().ok_or_else(|| {
                        OtelError::new(ErrorCode::Encoding, "invalid timestampMs")
                    })?);
                }
                "points" => {
                    if seen_points {
                        return Err(OtelError::new(ErrorCode::Encoding, "duplicate points key"));
                    }
                    seen_points = true;
                    points = Some(value.as_array().ok_or_else(|| {
                        OtelError::new(ErrorCode::Encoding, "points must be an array")
                    })?);
                }
                _ => {
                    return Err(OtelError::new(
                        ErrorCode::Encoding,
                        "unknown metric chunk key",
                    ));
                }
            }
        }
        let timestamp_raw = timestamp_raw
            .ok_or_else(|| OtelError::new(ErrorCode::Encoding, "missing metric timestampMs"))?;
        let points =
            points.ok_or_else(|| OtelError::new(ErrorCode::Encoding, "missing metric points"))?;
        if points.is_empty() || points.len() > 64 {
            return Err(OtelError::new(
                ErrorCode::Encoding,
                "metric chunk point count out of bounds",
            ));
        }
        let observed = system_time_nanos()?;
        let mut admitted = 0u32;
        let mut dropped = 0u32;
        let mut all_admitted = true;
        for point in points {
            let point_text = format!(
                "{{\"timestampMs\":{},\"points\":[{}]}}",
                timestamp_raw,
                stringify_json_value(point)
            );
            if point_text.len() > 256 * 1024 {
                let _ = worker::drop_newest_oversize(shared, Signal::Metrics)?;
                dropped = dropped.saturating_add(1);
                all_admitted = false;
                continue;
            }
            match worker::enqueue_item(
                shared,
                Signal::Metrics,
                point_text,
                1,
                collection,
                observed,
            )? {
                worker::ItemAdmission::Admitted => admitted = admitted.saturating_add(1),
                worker::ItemAdmission::Dropped => {
                    dropped = dropped.saturating_add(1);
                    all_admitted = false;
                }
            }
        }
        if all_admitted {
            Ok(Admission::Accepted)
        } else if admitted > 0 {
            Ok(Admission::PartiallyAccepted { admitted, dropped })
        } else {
            Ok(Admission::Dropped { count: dropped })
        }
    }

    fn shared_for(&self, id: u64) -> Result<Arc<Shared>, OtelError> {
        let slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
        let slot = slots.get(&id).ok_or_else(closed_error)?;
        slot.shared.clone().ok_or_else(closed_error)
    }

    /// Records a bounded host-side drop or warning count.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_OTEL_CLOSED` for stale or inactive handles.
    pub fn note_drop(
        &self,
        id: u64,
        signal: Signal,
        reason: DropReason,
        count: u64,
    ) -> Result<(), OtelError> {
        if id == 0 {
            return Ok(());
        }
        let shared = self.shared_for(id)?;
        worker::note_drop_control(&shared, signal, reason, count)
    }

    /// Begins a collect, flush or shutdown control budget/ticket.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_OTEL_CONFIG`, `VAEL_OTEL_BUSY`, `VAEL_OTEL_CLOSED` or
    /// `VAEL_OTEL_INTERNAL`.
    pub fn begin(&self, id: u64, kind: ControlKind, timeout_ms: u32) -> Result<Ticket, OtelError> {
        if !(1..=600_000).contains(&timeout_ms) {
            return Err(OtelError::new(
                ErrorCode::Config,
                "invalid lifecycle timeout",
            ));
        }
        if id == 0 {
            let deadline = Instant::now()
                .checked_add(std::time::Duration::from_millis(u64::from(timeout_ms)))
                .unwrap_or_else(Instant::now);
            return Ok(Ticket {
                slot_id: 0,
                generation: 0,
                token: 0,
                kind,
                deadline,
            });
        }
        let slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
        let slot = slots.get(&id).ok_or_else(closed_error)?;
        let shared = slot.shared.clone().ok_or_else(closed_error)?;
        drop(slots);
        worker::begin_control(&shared, kind, timeout_ms)
    }

    /// Returns remaining whole/ceil milliseconds for a ticket (`0` = expired
    /// or stale).
    #[must_use]
    pub fn remaining(&self, ticket: Ticket) -> u32 {
        if ticket.slot_id == 0 {
            return 0;
        }
        if !self.ticket_matches_slot(&ticket) {
            return 0;
        }
        let Ok(shared) = self.shared_for(ticket.slot_id) else {
            return 0;
        };
        worker::remaining_control(&shared, ticket)
    }

    fn ticket_matches_slot(&self, ticket: &Ticket) -> bool {
        let slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots
            .get(&ticket.slot_id)
            .is_some_and(|slot| slot.generation == ticket.generation)
    }

    /// Seals a control ticket, recording its prefix cut or closing the
    /// collection window.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_OTEL_CLOSED` for stale/inactive handles.
    pub fn seal(&self, ticket: Ticket) -> Result<(), OtelError> {
        if ticket.slot_id == 0 {
            return Ok(());
        }
        if !self.ticket_matches_slot(&ticket) {
            return Err(closed_error());
        }
        let shared = self.shared_for(ticket.slot_id)?;
        worker::seal_control(&shared, ticket)
    }

    /// Explicitly abandons a lifecycle ticket without waiting for its
    /// terminal result, releasing the host-side ticket and worker control
    /// record. Used when a JavaScript control poll cannot schedule a timer.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_OTEL_CLOSED` for stale/inactive handles.
    pub fn release(&self, ticket: Ticket) -> Result<(), OtelError> {
        if ticket.slot_id == 0 {
            return Ok(());
        }
        let Ok(shared) = self.shared_for(ticket.slot_id) else {
            return Ok(());
        };
        worker::release_control(&shared, ticket)
    }

    /// Polls a ticket. Terminal results are consumed once.
    #[must_use]
    pub fn poll(&self, ticket: Ticket) -> Poll<Completion> {
        if ticket.slot_id == 0 {
            if ticket.token != 0 {
                return Poll::Consumed;
            }
            let stats = Stats {
                state: ExporterState::Disabled,
                logs: Default::default(),
                traces: Default::default(),
                metrics: Default::default(),
            };
            return Poll::Ready(Completion {
                result: Ok(()),
                stats,
            });
        }
        let Ok(shared) = self.shared_for(ticket.slot_id) else {
            return Poll::Consumed;
        };
        match worker::poll_control(&shared, ticket) {
            PollResult::Pending => Poll::Pending,
            PollResult::Consumed => Poll::Consumed,
            PollResult::Ready(completion) => Poll::Ready(*completion),
            PollResult::ShutdownJoinPending => {
                // Successful shutdown resolves only after join and table
                // removal. Never block in a poll: require `is_finished`.
                let mut join = {
                    let mut slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(slot) = slots.get_mut(&ticket.slot_id) else {
                        return Poll::Consumed;
                    };
                    let Some(owner) = slot.owner.as_mut() else {
                        return Poll::Consumed;
                    };
                    if !owner.is_finished() {
                        return Poll::Pending;
                    }
                    owner.take_join()
                };
                if let Some(handle) = join.take() {
                    let _ = handle.join();
                }
                let completion = worker::consume_shutdown_ticket(&shared, ticket);
                {
                    let mut slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
                    slots.remove(&ticket.slot_id);
                }
                match completion {
                    Some(completion) => Poll::Ready(completion),
                    None => Poll::Consumed,
                }
            }
        }
    }

    /// Aborts an exporter without flushing. Prepared reservations are removed;
    /// active workers are cancelled, their queues discarded with counts, and
    /// pending waits settle with `VAEL_OTEL_CLOSED`.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_OTEL_CLOSED` for an unknown handle.
    pub fn cancel(&self, id: u64) -> Result<(), OtelError> {
        if id == 0 {
            return Ok(());
        }
        let shared = {
            let mut slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
            let Some(slot) = slots.get(&id) else {
                return Err(closed_error());
            };
            if slot.shared.is_none() {
                slots.remove(&id);
                return Ok(());
            }
            slot.shared.clone().expect("checked shared")
        };
        worker::request_abort(
            &shared,
            OtelError::new(ErrorCode::Closed, "exporter cancelled"),
        );
        Ok(())
    }

    /// Returns a detached stats snapshot for an exporter handle.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_OTEL_CLOSED` for an unknown handle.
    pub fn stats(&self, id: u64) -> Result<Stats, OtelError> {
        if id == 0 {
            return Ok(Stats {
                state: ExporterState::Disabled,
                logs: Default::default(),
                traces: Default::default(),
                metrics: Default::default(),
            });
        }
        let slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
        let slot = slots.get(&id).ok_or_else(closed_error)?;
        if let Some(shared) = &slot.shared {
            return Ok(worker::snapshot_stats(shared));
        }
        if let Some(final_stats) = &slot.final_stats {
            return Ok(final_stats.clone());
        }
        Ok(Stats {
            state: ExporterState::Running,
            logs: Default::default(),
            traces: Default::default(),
            metrics: Default::default(),
        })
    }

    /// Non-blocking reaper for finished closed exporter workers.
    ///
    /// Joins only owners whose worker has already finished and removes those
    /// slots. Never blocks while a worker is still running.
    pub fn reap_finished(&self) {
        let mut finished = Vec::new();
        {
            let mut slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
            let ids: Vec<u64> = slots
                .iter()
                .filter(|(_, slot)| {
                    slot.shared.as_ref().is_some_and(|shared| {
                        matches!(worker::phase(shared), ExporterState::Closed)
                    }) && slot.owner.as_ref().is_some_and(|owner| owner.is_finished())
                })
                .map(|(id, _)| *id)
                .collect();
            for id in ids {
                if let Some(slot) = slots.remove(&id) {
                    finished.push(slot);
                }
            }
        }
        drop(finished); // Owner::drop joins a finished worker outside the lock.
    }

    /// Cancels every slot before joining any worker and removes all slots.
    ///
    /// # Errors
    ///
    /// Never fails for a valid table; returns `Ok(())`.
    pub fn close_all(&self) -> Result<(), OtelError> {
        // Pass 1: cancel/remove reservations and signal abort to all workers
        // without joining under the table lock.
        let mut to_join: Vec<Owner> = Vec::new();
        {
            let mut slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
            for slot in slots.values_mut() {
                slot.config = None;
            }
            let active: Vec<Arc<Shared>> = slots
                .values()
                .filter_map(|slot| slot.shared.clone())
                .collect();
            for shared in active {
                worker::request_abort(
                    &shared,
                    OtelError::new(ErrorCode::Closed, "exporter table closed"),
                );
            }
            for slot in slots.values_mut() {
                if let Some(owner) = slot.owner.take() {
                    to_join.push(owner);
                }
            }
        }
        for mut owner in to_join {
            owner.shutdown_join();
        }
        {
            let mut slots = self.inner.slots.lock().unwrap_or_else(|e| e.into_inner());
            slots.clear();
        }
        Ok(())
    }
}
