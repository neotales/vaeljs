//! Zero-Tokio native timer queue for `vaeljs-lite-core`.
//!
//! Uses only Rust standard library primitives (`BinaryHeap`, `HashMap`,
//! `Instant`, `Duration`) so `vaeljs-lite` stays completely free of Tokio,
//! hyper, V8, and `deno_core` while supporting `vael:concurrency` (`sleep`,
//! `timeout`) and `vael:resilience` delayed policies on native targets.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::time::{Duration, Instant};

use rquickjs::{Ctx, Exception, Function, Persistent, Result, object::Property};

/// Maximum number of concurrently active host timers per QuickJS runtime.
#[cfg_attr(
    not(any(
        feature = "vael-concurrency",
        feature = "vael-test",
        feature = "node-compat",
        feature = "vael-otel"
    )),
    allow(dead_code)
)]
pub(crate) const MAX_ACTIVE_TIMERS: usize = 4096;

/// Maximum timer ID representable exactly as an IEEE-754 JS safe integer.
#[cfg_attr(
    not(any(
        feature = "vael-concurrency",
        feature = "vael-test",
        feature = "node-compat",
        feature = "vael-otel"
    )),
    allow(dead_code)
)]
const MAX_TIMER_ID: u64 = (1u64 << 53) - 1;

/// Maximum supported timer delay in milliseconds (2^31 - 1, matching Node/Deno/Web).
#[cfg_attr(
    not(any(
        feature = "vael-concurrency",
        feature = "vael-test",
        feature = "node-compat",
        feature = "vael-otel"
    )),
    allow(dead_code)
)]
const MAX_DELAY_MS: u64 = 2_147_483_647;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
struct TimerDeadline {
    deadline: Instant,
    id: u64,
}

#[derive(Debug)]
struct TimerEntry {
    callback: Persistent<Function<'static>>,
    unref: bool,
    repeat_ms: Option<u64>,
}

#[derive(Debug)]
struct ImmediateEntry {
    callback: Persistent<Function<'static>>,
    unref: bool,
}

/// Throws the shared active-timer cap error (NTIM-19): a `RangeError`
/// carrying `code: "ERR_OUT_OF_RANGE"` on both engines (V8's op error
/// already uses this code), instead of a bare message-only RangeError.
fn throw_timer_limit<'js>(ctx: &Ctx<'js>, message: &str) -> rquickjs::Error {
    let _ = Exception::throw_range(ctx, message);
    if ctx.has_exception() {
        let exc = ctx.catch();
        if let Some(obj) = exc.as_object() {
            let _ = obj.prop(
                "code",
                Property::from("ERR_OUT_OF_RANGE")
                    .writable()
                    .enumerable()
                    .configurable(),
            );
            let _ = obj.prop(
                "resource",
                Property::from("timers")
                    .writable()
                    .enumerable()
                    .configurable(),
            );
            // R3-L2: define (not set) so a polluted Object.prototype
            // setter cannot intercept the cap value on the error object.
            let _ = obj.prop(
                "limit",
                Property::from(MAX_ACTIVE_TIMERS)
                    .enumerable()
                    .writable()
                    .configurable(),
            );
        }
        return ctx.throw(exc);
    }
    Exception::throw_range(ctx, message)
}

/// Bounded min-heap timer and FIFO immediate table storing rooted QuickJS callbacks.
///
/// Every `Persistent<Function<'static>>` stored here **must** be cleared via
/// [`TimerQueue::clear`] while its QuickJS `Context` is still alive (before
/// `rquickjs::Runtime` drops).
#[derive(Debug)]
pub(crate) struct TimerQueue {
    callbacks: HashMap<u64, TimerEntry>,
    heap: BinaryHeap<Reverse<TimerDeadline>>,
    /// NTIM-06: immediates live in a map (O(1) cancel/set-unref) plus a
    /// FIFO id order queue; cancelled ids are skipped when popped.
    immediate_order: VecDeque<u64>,
    immediate_entries: HashMap<u64, ImmediateEntry>,
    next_id: u64,
    refed_count: usize,
}

impl Default for TimerQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl TimerQueue {
    /// Creates an empty timer queue starting IDs at `1`.
    pub(crate) fn new() -> Self {
        Self {
            callbacks: HashMap::new(),
            heap: BinaryHeap::new(),
            immediate_order: VecDeque::new(),
            immediate_entries: HashMap::new(),
            next_id: 1,
            refed_count: 0,
        }
    }

    fn active_immediates_len(&self) -> usize {
        self.immediate_entries.len()
    }

    fn parse_timer_id(id: f64) -> Option<u64> {
        if !id.is_finite() || id < 1.0 || id > MAX_TIMER_ID as f64 || id.fract() != 0.0 {
            return None;
        }
        Some(id as u64)
    }

    /// Schedules `callback` to fire after `delay_ms` milliseconds, returning its
    /// monotonic timer ID as a JS safe integer.
    #[cfg_attr(
        not(any(
            feature = "vael-concurrency",
            feature = "vael-test",
            feature = "vael-otel"
        )),
        allow(dead_code)
    )]
    pub(crate) fn schedule<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        delay_ms: f64,
        callback: Function<'js>,
        unref: bool,
    ) -> Result<f64> {
        self.schedule_with_repeat(ctx, delay_ms, None, callback, unref)
    }

    /// Schedules `callback` to fire after `delay_ms` milliseconds, optionally
    /// repeating every `repeat_ms` milliseconds (`[1, MAX_DELAY_MS]`).
    #[cfg_attr(
        not(any(
            feature = "vael-concurrency",
            feature = "vael-test",
            feature = "node-compat",
            feature = "vael-otel"
        )),
        allow(dead_code)
    )]
    pub(crate) fn schedule_with_repeat<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        delay_ms: f64,
        repeat_ms: Option<u64>,
        callback: Function<'js>,
        unref: bool,
    ) -> Result<f64> {
        if !delay_ms.is_finite() || delay_ms < 0.0 || delay_ms > MAX_DELAY_MS as f64 {
            return Err(Exception::throw_range(
                ctx,
                "timer delay must be a finite number between 0 and 2147483647 ms",
            ));
        }
        let repeat_ms = repeat_ms.map(|ms| ms.clamp(1, MAX_DELAY_MS));
        if self.callbacks.len() + self.active_immediates_len() >= MAX_ACTIVE_TIMERS {
            return Err(throw_timer_limit(
                ctx,
                "too many active timers (limit 4096)",
            ));
        }
        if self.next_id > MAX_TIMER_ID {
            return Err(Exception::throw_range(ctx, "timer ID space exhausted"));
        }

        let duration = if delay_ms == 0.0 {
            Duration::ZERO
        } else {
            Duration::try_from_secs_f64(delay_ms / 1000.0).unwrap_or(Duration::ZERO)
        };
        let deadline = Instant::now()
            .checked_add(duration)
            .unwrap_or_else(Instant::now);

        let id = self.next_id;
        self.next_id += 1;

        self.callbacks.insert(
            id,
            TimerEntry {
                callback: Persistent::save(ctx, callback),
                unref,
                repeat_ms,
            },
        );
        if !unref {
            self.refed_count += 1;
        }
        self.heap.push(Reverse(TimerDeadline { deadline, id }));

        // Bound tombstone buildup under create/cancel churn strictly to
        // O(MAX_ACTIVE_TIMERS).
        if self.heap.len() > self.callbacks.len().saturating_mul(2).max(64) {
            let active = &self.callbacks;
            let retained: Vec<_> = self
                .heap
                .drain()
                .filter(|entry| active.contains_key(&entry.0.id))
                .collect();
            self.heap = BinaryHeap::from(retained);
        }

        Ok(id as f64)
    }

    /// Schedules a `setImmediate`-style macrotask callback in FIFO order.
    #[allow(dead_code)]
    pub(crate) fn schedule_immediate<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        callback: Function<'js>,
        unref: bool,
    ) -> Result<f64> {
        if self.callbacks.len() + self.active_immediates_len() >= MAX_ACTIVE_TIMERS {
            return Err(throw_timer_limit(
                ctx,
                "too many active timers (limit 4096)",
            ));
        }
        if self.next_id > MAX_TIMER_ID {
            return Err(Exception::throw_range(ctx, "timer ID space exhausted"));
        }

        let id = self.next_id;
        self.next_id += 1;

        self.immediate_entries.insert(
            id,
            ImmediateEntry {
                callback: Persistent::save(ctx, callback),
                unref,
            },
        );
        self.immediate_order.push_back(id);
        if !unref {
            self.refed_count += 1;
        }
        // Bound cancelled-id tombstones in the order queue (mirrors the
        // heap compaction in `schedule_with_repeat`).
        if self.immediate_order.len() > self.immediate_entries.len().saturating_mul(2).max(64) {
            let live = &self.immediate_entries;
            self.immediate_order
                .retain(|queued| live.contains_key(queued));
        }

        Ok(id as f64)
    }

    /// Cancels an active timer or immediate by ID, immediately dropping its
    /// `Persistent` callback root. Idempotent for unknown or already-fired IDs.
    #[cfg_attr(
        not(any(
            feature = "vael-concurrency",
            feature = "vael-test",
            feature = "node-compat"
        )),
        allow(dead_code)
    )]
    pub(crate) fn cancel(&mut self, id: f64) -> bool {
        let Some(id) = Self::parse_timer_id(id) else {
            return false;
        };
        if let Some(entry) = self.callbacks.remove(&id) {
            if !entry.unref {
                self.refed_count = self.refed_count.saturating_sub(1);
            }
            return true;
        }
        // NTIM-06: O(1) map removal; the stale id in the order queue is
        // skipped (and its slot freed) when popped.
        if let Some(entry) = self.immediate_entries.remove(&id) {
            if !entry.unref {
                self.refed_count = self.refed_count.saturating_sub(1);
            }
            return true;
        }
        false
    }

    /// Updates whether the active timer or immediate identified by `id` is
    /// unrefed (`unref == true`) or refed (`unref == false`), adjusting
    /// `refed_count` dynamically. Returns `false` if `id` is not active.
    #[allow(dead_code)]
    pub(crate) fn set_unref(&mut self, id: f64, unref: bool) -> bool {
        let Some(id) = Self::parse_timer_id(id) else {
            return false;
        };
        if let Some(entry) = self.callbacks.get_mut(&id) {
            if entry.unref != unref {
                entry.unref = unref;
                if unref {
                    self.refed_count = self.refed_count.saturating_sub(1);
                } else {
                    self.refed_count += 1;
                }
            }
            return true;
        }
        if let Some(entry) = self.immediate_entries.get_mut(&id) {
            if entry.unref != unref {
                entry.unref = unref;
                if unref {
                    self.refed_count = self.refed_count.saturating_sub(1);
                } else {
                    self.refed_count += 1;
                }
            }
            return true;
        }
        false
    }

    /// Returns `true` if at least one active refed (non-unrefed) timer or
    /// immediate has not yet fired or been cancelled.
    pub(crate) fn has_active_refed(&self) -> bool {
        self.refed_count > 0
    }

    /// Unique ids of active ref'd timers and immediates.
    ///
    /// Ids come from the same monotonic counter, so a timer and an immediate
    /// never share an id. Callers prefix the kind when mixing them with reactor
    /// operation ids.
    #[cfg(feature = "vael-test")]
    pub(crate) fn refed_ids(&self) -> Vec<u64> {
        let mut ids = Vec::new();
        for (id, entry) in &self.callbacks {
            if !entry.unref {
                ids.push(*id);
            }
        }
        for (id, entry) in &self.immediate_entries {
            if !entry.unref {
                ids.push(*id);
            }
        }
        ids.sort_unstable();
        ids
    }

    /// Returns `true` if at least one active timer or immediate has not yet
    /// fired or been cancelled.
    pub(crate) fn has_active(&self) -> bool {
        !self.callbacks.is_empty() || !self.immediate_entries.is_empty()
    }

    /// Returns `true` if at least one immediate callback is queued.
    #[allow(dead_code)]
    pub(crate) fn has_immediates(&self) -> bool {
        !self.immediate_entries.is_empty()
    }

    /// Returns the newest queued immediate ID, marking the boundary of the
    /// current check-phase turn.
    ///
    /// Immediate IDs increase monotonically, so callbacks scheduled after this
    /// snapshot carry larger IDs and run on the next turn. Callbacks already
    /// within the boundary stay in the live queue and remain cancellable via
    /// [`TimerQueue::cancel`] until popped.
    pub(crate) fn immediate_turn_boundary(&self) -> Option<u64> {
        self.immediate_order.back().copied()
    }

    /// Pops the next queued immediate callback in FIFO order, skipping ids
    /// cancelled since they were queued (NTIM-06 tombstones).
    pub(crate) fn pop_next_immediate(&mut self) -> Option<Persistent<Function<'static>>> {
        while let Some(id) = self.immediate_order.pop_front() {
            if let Some(entry) = self.immediate_entries.remove(&id) {
                if !entry.unref {
                    self.refed_count = self.refed_count.saturating_sub(1);
                }
                return Some(entry.callback);
            }
        }
        None
    }

    /// Pops the next queued immediate callback if its ID is at or before
    /// `boundary`.
    ///
    /// Returns `None` once only callbacks scheduled after the boundary remain,
    /// leaving them queued for the next turn.
    pub(crate) fn pop_next_immediate_up_to(
        &mut self,
        boundary: u64,
    ) -> Option<Persistent<Function<'static>>> {
        // Skip cancelled tombstones at/below the boundary first.
        while let Some(front) = self.immediate_order.front().copied()
            && front <= boundary
            && !self.immediate_entries.contains_key(&front)
        {
            self.immediate_order.pop_front();
        }
        match self.immediate_order.front().copied() {
            Some(front) if front <= boundary => self.pop_next_immediate(),
            _ => None,
        }
    }

    /// Pops any cancelled/stale tombstones from the top of the heap and returns
    /// the earliest active deadline, if any.
    pub(crate) fn next_deadline(&mut self) -> Option<Instant> {
        while self
            .heap
            .peek()
            .is_some_and(|top| !self.callbacks.contains_key(&top.0.id))
        {
            self.heap.pop();
        }
        self.heap.peek().map(|top| top.0.deadline)
    }

    /// Pops stale tombstones and returns the single earliest active timer due
    /// at or before `now` in deterministic `(deadline, id)` FIFO order.
    ///
    /// Repeating timers (`repeat_ms: Some(...)`) remain registered and are
    /// re-queued for `now + repeat_ms` so their callback may cancel them via
    /// [`TimerQueue::cancel`].
    pub(crate) fn pop_next_due(&mut self, now: Instant) -> Option<Persistent<Function<'static>>> {
        while let Some(top) = self.heap.peek().copied() {
            if !self.callbacks.contains_key(&top.0.id) {
                self.heap.pop();
                continue;
            }
            if top.0.deadline > now {
                return None;
            }
            self.heap.pop();
            if let Some(repeat_ms) = self.callbacks.get(&top.0.id).and_then(|e| e.repeat_ms) {
                let callback = self.callbacks.get(&top.0.id).map(|e| e.callback.clone())?;
                let next_deadline = now
                    .checked_add(Duration::from_millis(repeat_ms))
                    .unwrap_or(now);
                self.heap.push(Reverse(TimerDeadline {
                    deadline: next_deadline,
                    id: top.0.id,
                }));
                return Some(callback);
            }
            if let Some(entry) = self.callbacks.remove(&top.0.id) {
                if !entry.unref {
                    self.refed_count = self.refed_count.saturating_sub(1);
                }
                return Some(entry.callback);
            }
        }
        None
    }

    /// Drops all rooted callbacks and clears the deadline heap and immediate queue.
    ///
    /// Must be called while the QuickJS `Context` is still alive.
    pub(crate) fn clear(&mut self) {
        self.callbacks.clear();
        self.heap.clear();
        self.immediate_order.clear();
        self.immediate_entries.clear();
        self.refed_count = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rquickjs::{Context, Runtime};

    #[test]
    fn equal_deadlines_pop_in_fifo_id_order() {
        let rt = Runtime::new().expect("runtime");
        let ctx = Context::full(&rt).expect("context");
        ctx.with(|ctx| {
            let mut queue = TimerQueue::new();
            let f1: Function<'_> = ctx.eval("() => 1").expect("fn 1");
            let f2: Function<'_> = ctx.eval("() => 2").expect("fn 2");
            let f3: Function<'_> = ctx.eval("() => 3").expect("fn 3");

            let id1 = queue.schedule(&ctx, 0.0, f1, false).expect("schedule 1");
            let id2 = queue.schedule(&ctx, 0.0, f2, false).expect("schedule 2");
            let id3 = queue.schedule(&ctx, 0.0, f3, false).expect("schedule 3");
            assert_eq!((id1, id2, id3), (1.0, 2.0, 3.0));
            assert!(queue.has_active());
            assert!(queue.has_active_refed());

            let cutoff = Instant::now() + Duration::from_secs(1);
            let mut values = Vec::new();
            while let Some(cb) = queue.pop_next_due(cutoff) {
                values.push(
                    cb.restore(&ctx)
                        .expect("restore")
                        .call::<_, i32>(())
                        .expect("call"),
                );
            }
            assert_eq!(values, vec![1, 2, 3]);
            assert!(queue.pop_next_due(cutoff).is_none());
            assert!(!queue.has_active());
            assert!(!queue.has_active_refed());
            queue.clear();
        });
    }

    #[test]
    fn cancellation_is_idempotent_and_clears_next_deadline() {
        let rt = Runtime::new().expect("runtime");
        let ctx = Context::full(&rt).expect("context");
        ctx.with(|ctx| {
            let mut queue = TimerQueue::new();
            let f1: Function<'_> = ctx.eval("() => 1").expect("fn 1");
            let f2: Function<'_> = ctx.eval("() => 2").expect("fn 2");
            let f3: Function<'_> = ctx.eval("() => 3").expect("fn 3");

            let id1 = queue
                .schedule(&ctx, 5_000.0, f1, false)
                .expect("schedule 1");
            let id2 = queue
                .schedule(&ctx, 10_000.0, f2, false)
                .expect("schedule 2");
            let id3 = queue
                .schedule(&ctx, 20_000.0, f3, true)
                .expect("schedule 3 unref");
            assert!(queue.next_deadline().is_some());
            assert!(queue.has_active_refed());

            assert!(queue.cancel(id1));
            assert!(!queue.cancel(id1));
            assert!(!queue.cancel(f64::NAN));
            assert!(!queue.cancel(-1.0));
            assert!(!queue.cancel(0.5));
            assert!(queue.has_active());
            assert!(queue.has_active_refed());
            assert!(queue.next_deadline().is_some());

            assert!(queue.cancel(id2));
            assert!(queue.has_active());
            assert!(!queue.has_active_refed());
            assert!(queue.cancel(id3));
            assert!(!queue.has_active());
            assert!(queue.next_deadline().is_none());
            queue.clear();
        });
    }

    #[test]
    fn tombstone_compaction_bounds_heap_size_under_churn() {
        let rt = Runtime::new().expect("runtime");
        let ctx = Context::full(&rt).expect("context");
        ctx.with(|ctx| {
            let mut queue = TimerQueue::new();
            let cb: Function<'_> = ctx.eval("() => {}").expect("fn");
            for _ in 0..500 {
                let id = queue
                    .schedule(&ctx, 1_000.0, cb.clone(), false)
                    .expect("schedule");
                assert!(queue.cancel(id));
            }
            // With 0 active callbacks, heap length is bounded at <= 64.
            assert!(!queue.has_active());
            assert!(!queue.has_active_refed());
            assert!(queue.heap.len() <= 64, "heap len was {}", queue.heap.len());
            queue.clear();
        });
    }

    #[test]
    fn max_active_timers_limit_enforced_and_invalid_delays_rejected() {
        let rt = Runtime::new().expect("runtime");
        let ctx = Context::full(&rt).expect("context");
        ctx.with(|ctx| {
            let mut queue = TimerQueue::new();
            let cb: Function<'_> = ctx.eval("() => {}").expect("fn");

            for bad in [-1.0, f64::NAN, f64::INFINITY, (MAX_DELAY_MS as f64) + 1.0] {
                assert!(
                    queue.schedule(&ctx, bad, cb.clone(), false).is_err(),
                    "expected error for delay {bad}"
                );
            }

            let mut ids = Vec::with_capacity(MAX_ACTIVE_TIMERS);
            for _ in 0..MAX_ACTIVE_TIMERS {
                ids.push(
                    queue
                        .schedule(&ctx, 1_000.0, cb.clone(), false)
                        .expect("schedule"),
                );
            }
            assert_eq!(queue.callbacks.len(), MAX_ACTIVE_TIMERS);
            assert!(queue.schedule(&ctx, 1_000.0, cb.clone(), false).is_err());

            // Cancelling one frees a slot immediately.
            assert!(queue.cancel(ids[0]));
            assert!(queue.schedule(&ctx, 1_000.0, cb, false).is_ok());
            queue.clear();
        });
    }

    #[test]
    fn repeating_timer_reschedules_until_cancelled_and_unref_tracks_count() {
        let rt = Runtime::new().expect("runtime");
        let ctx = Context::full(&rt).expect("context");
        ctx.with(|ctx| {
            let mut queue = TimerQueue::new();
            let cb: Function<'_> = ctx.eval("() => 7").expect("fn");
            let id = queue
                .schedule_with_repeat(&ctx, 1.0, Some(10), cb, false)
                .expect("schedule repeat");
            assert!(queue.has_active_refed());
            assert!(queue.set_unref(id, true));
            assert!(queue.has_active());
            assert!(!queue.has_active_refed());
            assert!(queue.set_unref(id, false));
            assert!(queue.has_active_refed());

            let far = Instant::now() + Duration::from_secs(1);
            let fired1 = queue.pop_next_due(far).expect("first fire");
            assert_eq!(fired1.restore(&ctx).unwrap().call::<_, i32>(()).unwrap(), 7);
            assert!(queue.has_active_refed());
            assert!(queue.next_deadline().is_some());

            assert!(queue.cancel(id));
            assert!(!queue.has_active());
            assert!(!queue.has_active_refed());
            assert!(!queue.set_unref(id, true));
            queue.clear();
        });
    }

    #[test]
    fn immediates_pop_fifo_and_support_cancel_and_unref() {
        let rt = Runtime::new().expect("runtime");
        let ctx = Context::full(&rt).expect("context");
        ctx.with(|ctx| {
            let mut queue = TimerQueue::new();
            let f1: Function<'_> = ctx.eval("() => 1").expect("fn1");
            let f2: Function<'_> = ctx.eval("() => 2").expect("fn2");
            let f3: Function<'_> = ctx.eval("() => 3").expect("fn3");

            let id1 = queue.schedule_immediate(&ctx, f1, false).expect("imm1");
            let id2 = queue.schedule_immediate(&ctx, f2, false).expect("imm2");
            let id3 = queue.schedule_immediate(&ctx, f3, true).expect("imm3");

            assert!(queue.has_immediates());
            assert!(queue.has_active_refed());
            assert!(queue.set_unref(id1, true));
            assert!(queue.has_active_refed());
            assert!(queue.cancel(id2));
            assert!(!queue.has_active_refed());
            assert!(queue.set_unref(id3, false));
            assert!(queue.has_active_refed());

            let p1 = queue.pop_next_immediate().expect("pop 1");
            assert_eq!(p1.restore(&ctx).unwrap().call::<_, i32>(()).unwrap(), 1);
            let p3 = queue.pop_next_immediate().expect("pop 3");
            assert_eq!(p3.restore(&ctx).unwrap().call::<_, i32>(()).unwrap(), 3);
            assert!(queue.pop_next_immediate().is_none());
            assert!(!queue.has_immediates());
            assert!(!queue.has_active_refed());
            queue.clear();
        });
    }

    #[test]
    fn immediate_turn_boundary_excludes_later_callbacks_and_honors_cancel() {
        let rt = Runtime::new().expect("runtime");
        let ctx = Context::full(&rt).expect("context");
        ctx.with(|ctx| {
            let mut queue = TimerQueue::new();
            let f1: Function<'_> = ctx.eval("() => 1").expect("fn1");
            let f2: Function<'_> = ctx.eval("() => 2").expect("fn2");
            let f3: Function<'_> = ctx.eval("() => 3").expect("fn3");
            let f4: Function<'_> = ctx.eval("() => 4").expect("fn4");

            let id1 = queue.schedule_immediate(&ctx, f1, false).expect("imm1");
            let id2 = queue.schedule_immediate(&ctx, f2, false).expect("imm2");
            let id3 = queue.schedule_immediate(&ctx, f3, false).expect("imm3");
            let boundary = queue.immediate_turn_boundary().expect("boundary");
            assert_eq!(boundary, id3 as u64);
            assert!(queue.cancel(id2));

            let p1 = queue
                .pop_next_immediate_up_to(boundary)
                .expect("pop boundary 1");
            assert_eq!(p1.restore(&ctx).unwrap().call::<_, i32>(()).unwrap(), 1);
            let p3 = queue
                .pop_next_immediate_up_to(boundary)
                .expect("pop boundary 3");
            assert_eq!(p3.restore(&ctx).unwrap().call::<_, i32>(()).unwrap(), 3);
            assert!(queue.pop_next_immediate_up_to(boundary).is_none());

            let id4 = queue.schedule_immediate(&ctx, f4, false).expect("imm4");
            assert!(queue.pop_next_immediate_up_to(boundary).is_none());
            let p4 = queue
                .pop_next_immediate_up_to(id4 as u64)
                .expect("pop next turn 4");
            assert_eq!(p4.restore(&ctx).unwrap().call::<_, i32>(()).unwrap(), 4);
            assert!(!queue.has_immediates());
            assert_eq!(id1, 1.0);
            queue.clear();
        });
    }
}
