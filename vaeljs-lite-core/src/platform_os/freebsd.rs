//! QuickJS native bindings for `vael:freebsd/jails` and `vael:freebsd/rc`.
//!
//! Abort-unsubscribe `Persistent` handles live ONLY on the JS
//! thread, in `VaelState::freebsd_unsubscribes` keyed by waiter id.
//! Worker closures capture just the `u64` waiter id plus the shared
//! `Arc<AtomicBool>` abort/cancel flags; the unsubscribe function
//! is restored and called exclusively on the JS thread when the
//! completion/cancellation callback runs (or when `VaelState`
//! drops on the JS thread). No `Persistent` is ever `Send`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Persistent, Result, Value, function::Rest,
    object::Property,
};
use vaeljs_std::freebsd::jails::{self, JailInfo};
use vaeljs_std::freebsd::rc::{self, RcOptions, RcServiceStatus, RcVarEntry};
use vaeljs_std::freebsd::{FreeBsdError, FreeBsdErrorCode};

use super::{
    define_method, define_prop, freeze_obj, new_null_obj, read_int_range,
    read_strict_str_with_invalid_code, set_opt_str, shield_then_obj, str_map_to_frozen_obj,
    strings_to_frozen_array,
};
use crate::native::{
    catch_to_rejected_promise, freeze_native, parse_options_with_keys, throw_coded_error,
};

pub(crate) const JAILS_SPECIFIER: &str = "vael:freebsd/jails";
pub(crate) const JAILS_EXPORTS: &[&str] = &[
    "isAvailable",
    "isJailed",
    "currentJid",
    "list",
    "listSync",
    "get",
    "getSync",
    "parseJlsJson",
];

pub(crate) const RC_SPECIFIER: &str = "vael:freebsd/rc";
pub(crate) const RC_EXPORTS: &[&str] = &[
    "isAvailable",
    "list",
    "listSync",
    "status",
    "statusSync",
    "isActive",
    "isActiveSync",
    "isEnabled",
    "isEnabledSync",
    "start",
    "startSync",
    "stop",
    "stopSync",
    "restart",
    "restartSync",
    "reload",
    "reloadSync",
    "enable",
    "enableSync",
    "disable",
    "disableSync",
    "rcvar",
    "rcvarSync",
    "getSysrc",
    "getSysrcSync",
    "setSysrc",
    "setSysrcSync",
    "parseServiceList",
    "parseServiceStatus",
    "parseRcvar",
];

fn throw_freebsd_err(ctx: &Ctx<'_>, err: &FreeBsdError) -> rquickjs::Error {
    throw_coded_error(ctx, None, err.code().as_str(), &err.to_string())
}

fn read_freebsd_str<'js>(ctx: &Ctx<'js>, val: &Value<'js>, type_msg: &str) -> Result<String> {
    // 4 MiB cap with `VAEL_FREEBSD_*` codes, matching V8 (FREEBSD-03);
    // unpaired surrogates are `VAEL_FREEBSD_INVALID_INPUT`, not a bare
    // `TypeError`.
    read_strict_str_with_invalid_code(
        ctx,
        val,
        type_msg,
        jails::MAX_JLS_JSON_BYTES,
        FreeBsdErrorCode::LimitExceeded.as_str(),
        FreeBsdErrorCode::InvalidInput.as_str(),
    )
}

/// Parses `{ timeoutMs?: number, signal?: AbortSignal }` for rc verbs.
/// Returns `(options, already_aborted, watch)`: `watch` is a LIVE
/// subscription (sealed `signalSubscribe` hook) whose flag flips
/// the moment the signal aborts while the command waits in the
/// admission queue.
///
/// Two-phase, validate-before-subscribe: the field pass validates
/// `timeoutMs` AND brand-checks the signal (`signal_is_aborted`, no
/// subscription) in JS key order, remembering the signal value. The
/// live subscription is created ONLY after every argument has
/// validated, so a later validation failure (bad timeout, unknown
/// key) can never leak a live JS abort listener whose unsubscribe
/// handle is then dropped without being called. Once subscribed,
/// this function returns immediately — the caller-side guard is
/// `run_gated_async`/the sync verbs, which always invoke the
/// unsubscribe handle on every early-return path.
fn parse_rc_verb_opts<'js>(
    ctx: &Ctx<'js>,
    val: Option<&Value<'js>>,
) -> Result<(RcOptions, bool, Option<SignalWatchLite>)> {
    let mut options = RcOptions::default();
    let mut aborted = false;
    let mut signal_to_subscribe: Option<Value<'js>> = None;
    parse_options_with_keys(
        ctx,
        val,
        "options must be a plain object",
        &["timeoutMs", "signal"],
        |ctx, k, v| {
            if v.is_undefined() {
                return Ok(());
            }
            match k {
                "timeoutMs" => {
                    let n = read_int_range(
                        ctx,
                        v,
                        0,
                        9_007_199_254_740_991,
                        "timeoutMs must be a number",
                        "timeoutMs must be a non-negative integer",
                    )?;
                    options.timeout_ms = Some(u64::try_from(n).unwrap_or(0));
                }
                "signal" => {
                    // Brand-check + aborted snapshot ONLY (no live
                    // subscription yet); subscription is deferred
                    // until all arguments have validated below.
                    aborted = signal_is_aborted(ctx, v)?;
                    signal_to_subscribe = if aborted { None } else { Some(v.clone()) };
                }
                _ => {
                    return Err(Exception::throw_type(ctx, "unknown property in RcOptions"));
                }
            }
            Ok(())
        },
    )?;
    // Every argument validated — now subscribe (skipped when the
    // signal was already aborted: the caller rejects immediately).
    let watch = match &signal_to_subscribe {
        Some(signal) => signal_watch(ctx, signal)?.1,
        None => None,
    };
    Ok((options, aborted, watch))
}

/// Validates `val` as a genuine `AbortSignal` and returns its
/// `aborted` state reading DIRECTLY from the sealed `signalBrand`
/// WeakMap state, mirroring the trusted `vael:fs` signal-state
/// helper:
///
/// * Proxies are rejected outright. No mutable global property is
///   ever read during validation (the `AbortSignal` global itself
///   may have been replaced by user code).
/// * The sealed `signalState` hook (installed at bootstrap from the
///   fs signal hooks, capturing the pristine `aborted` getter at
///   `bindAbort` time) brand-checks via the internal WeakMap:
///   unbranded receivers — including `Object.create(AbortSignal.prototype)`,
///   plain fakes, and prototype-chain forgeries — yield `null` and
///   are rejected. The hook is installed whenever `node-compat` is
///   enabled (independently of `vael-fs`/`virtual-fs`, see
///   `node_compat::install_web_globals` storing it on `VaelState`);
///   without any of those features no sealed helper is compiled in
///   and this fails closed.
/// * `aborted` is read from that WeakMap state through the
///   captured-at-bind-time getter, immune even to in-place
///   replacement of `AbortSignal.prototype.aborted` afterwards.
///   No user getter, prototype descriptor lookup, or
///   prototype-chain walk is performed on `val`.
fn signal_is_aborted<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<bool> {
    let type_err = || Exception::throw_type(ctx, "options.signal must be an AbortSignal");
    if !val.is_object() || val.is_proxy() || val.is_array() || val.is_function() {
        return Err(type_err());
    }
    #[cfg(any(feature = "vael-fs", feature = "virtual-fs", feature = "node-compat"))]
    {
        let hooks_opt = {
            let state = ctx.userdata::<crate::vael::VaelState>();
            state.and_then(|s| s.fs_signal_hooks.borrow().clone())
        };
        let hooks_persistent = hooks_opt.ok_or_else(type_err)?;
        let hooks = hooks_persistent.restore(ctx).map_err(|_| type_err())?;
        let signal_state: Function<'js> = hooks.get("signalState").map_err(|_| type_err())?;
        let state_obj: Value<'js> = signal_state
            .call::<_, Value<'js>>((val.clone(),))
            .map_err(|_| type_err())?;
        if state_obj.is_null() || state_obj.is_undefined() || !state_obj.is_object() {
            return Err(type_err());
        }
        let aborted: Value<'js> = state_obj
            .into_object()
            .ok_or_else(type_err)?
            .get("aborted")
            .map_err(|_| type_err())?;
        aborted.as_bool().ok_or_else(type_err)
    }
    #[cfg(not(any(feature = "vael-fs", feature = "virtual-fs", feature = "node-compat")))]
    {
        let _ = (ctx, val);
        Err(type_err())
    }
}

/// Calls a stored unsubscribe function on the JS thread (errors
/// are ignored: unsubscription is best-effort cleanup).
fn call_unsubscribe(ctx: &Ctx<'_>, unsubscribe: &Persistent<Function<'static>>) {
    if let Ok(func) = unsubscribe.clone().restore(ctx) {
        let _: Result<()> = func.call(());
    }
}

/// Removes and calls the unsubscribe handle registered for
/// `waiter_id`, on the JS thread. Worker/conversion closures call
/// this with only the `u64` waiter id they captured; the
/// `Persistent` itself never leaves `VaelState`.
fn unsubscribe_by_waiter(ctx: &Ctx<'_>, waiter_id: u64) {
    let persistent = ctx
        .userdata::<crate::vael::VaelState>()
        .and_then(|state| state.freebsd_unsubscribes.borrow_mut().remove(&waiter_id));
    if let Some(persistent) = persistent {
        call_unsubscribe(ctx, &persistent);
    }
}

/// Drains and invokes EVERY parked unsubscribe handle in
/// `VaelState::freebsd_unsubscribes`, on the JS thread. Called
/// during reactor reset (`Runtime::clear_timer_roots`, which drives
/// `clear_roots_between_runs`) and runtime drop — NOT only from
/// completion converters — so a reset can never leak rooted JS
/// subscriptions (each parked `Persistent` keeps its abort listener
/// alive) across runs on a reused runtime.
pub(crate) fn drain_freebsd_unsubscribes(ctx: &Ctx<'_>) {
    let drained: Vec<Persistent<Function<'static>>> = ctx
        .userdata::<crate::vael::VaelState>()
        .map(|state| {
            state
                .freebsd_unsubscribes
                .borrow_mut()
                .drain()
                .map(|(_, persistent)| persistent)
                .collect()
        })
        .unwrap_or_default();
    for persistent in &drained {
        call_unsubscribe(ctx, persistent);
    }
}

type PostGrantAbortHookFn = Box<dyn FnOnce() + Send + Sync>;
type PostGrantAbortHookSlot = Arc<std::sync::Mutex<Option<PostGrantAbortHookFn>>>;

/// A live `AbortSignal` subscription for one queued rc command.
/// `flag` flips when the signal aborts; `waiter_slot` receives the
/// FIFO waiter id once enqueued so the callback can remove the
/// waiter immediately (before any worker starts it).
struct SignalWatchLite {
    flag: Arc<AtomicBool>,
    /// JS-thread-only handle: handed to `VaelState`'s waiter-keyed
    /// map by `run_gated_async`, or called directly by the sync
    /// verbs on the JS thread. Never sent to a worker thread.
    unsubscribe: Option<Persistent<Function<'static>>>,
    waiter_slot: Arc<std::sync::Mutex<Option<u64>>>,
    /// Post-grant abort hook installed by `run_gated_async` once the
    /// cancel-while-queued permit slot exists: an abort landing
    /// AFTER the slot grant (waiter no longer in the FIFO queue)
    /// invokes it to cancel the queued `FreebsdPermitSlot`,
    /// immediately releasing the permit and settling as aborted
    /// instead of leaving the parked job holding the slot.
    post_grant_hook: PostGrantAbortHookSlot,
}

impl SignalWatchLite {
    fn unsubscribe_now(&mut self, ctx: &Ctx<'_>) {
        if let Some(unsubscribe) = self.unsubscribe.take() {
            call_unsubscribe(ctx, &unsubscribe);
        }
    }
}

/// Validates `val` as an `AbortSignal` (via [`signal_is_aborted`])
/// and, unless already aborted, subscribes a callback through the
/// sealed `signalSubscribe` hook that flips the shared flag AND
/// removes the queued waiter (once its id is published) so an
/// abort while waiting in admission prevents the child spawn.
fn signal_watch<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<(bool, Option<SignalWatchLite>)> {
    let aborted = signal_is_aborted(ctx, val)?;
    if aborted {
        return Ok((true, None));
    }
    let type_err = || Exception::throw_type(ctx, "options.signal must be an AbortSignal");
    #[cfg(any(feature = "vael-fs", feature = "virtual-fs", feature = "node-compat"))]
    {
        let hooks_opt = {
            let state = ctx.userdata::<crate::vael::VaelState>();
            state.and_then(|s| s.fs_signal_hooks.borrow().clone())
        };
        let hooks_persistent = hooks_opt.ok_or_else(type_err)?;
        let hooks = hooks_persistent.restore(ctx).map_err(|_| type_err())?;
        let subscribe: Function<'js> = hooks.get("signalSubscribe").map_err(|_| type_err())?;
        let flag = Arc::new(AtomicBool::new(false));
        let waiter_slot: Arc<std::sync::Mutex<Option<u64>>> = Arc::new(std::sync::Mutex::new(None));
        let post_grant_hook: PostGrantAbortHookSlot = Arc::new(std::sync::Mutex::new(None));
        let cb_flag = Arc::clone(&flag);
        let cb_slot = Arc::clone(&waiter_slot);
        let cb_hook = Arc::clone(&post_grant_hook);
        let callback = Function::new(ctx.clone(), move |_ctx: Ctx<'js>| {
            cb_flag.store(true, Ordering::SeqCst);
            let waiter_id = *cb_slot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(waiter_id) = waiter_id
                && let Some(mut entry) = take_queued_freebsd_waiter(waiter_id)
                && let Some(job) = entry.job.take()
            {
                job(FreebsdQueueOutcome::Aborted);
                return;
            }
            // Abort AFTER permit grant (no longer in the FIFO queue,
            // or on the fast path where the waiter was never
            // queued): cancel the queued permit slot immediately
            // via the post-grant hook installed by `run_gated_async`.
            let hook = cb_hook
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(hook) = hook {
                hook();
            }
        })?;
        let unsub_value: Value<'js> = subscribe
            .call::<_, Value<'js>>((val.clone(), callback))
            .map_err(|_| type_err())?;
        let unsub_fn = Function::from_value(unsub_value).map_err(|_| type_err())?;
        let unsubscribe = Persistent::save(ctx, unsub_fn);
        Ok((
            false,
            Some(SignalWatchLite {
                flag,
                unsubscribe: Some(unsubscribe),
                waiter_slot,
                post_grant_hook,
            }),
        ))
    }
    #[cfg(not(any(feature = "vael-fs", feature = "virtual-fs", feature = "node-compat")))]
    {
        let _ = (ctx, val);
        Err(type_err())
    }
}

fn throw_aborted(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_coded_error(ctx, None, "AbortError", "The operation was aborted")
}

fn default_command_deadline() -> std::time::Instant {
    std::time::Instant::now() + std::time::Duration::from_millis(rc::DEFAULT_COMMAND_TIMEOUT_MS)
}

fn verb_deadline(options: &RcOptions) -> std::time::Instant {
    let now = std::time::Instant::now();
    match options.timeout_ms {
        None => now + std::time::Duration::from_millis(rc::DEFAULT_COMMAND_TIMEOUT_MS),
        // `Some(0)` and any positive value above the 24h ceiling
        // clamp to exactly 24h, matching std/.d.ts/V8.
        Some(0) => now + std::time::Duration::from_millis(rc::MAX_TIMEOUT_MS),
        Some(ms) => now + std::time::Duration::from_millis(ms.min(rc::MAX_TIMEOUT_MS)),
    }
}

/// Maximum concurrent FreeBSD commands admitted onto the Lite
/// worker pool (mirrors std's `MAX_CONCURRENT_COMMANDS`).
const MAX_FREEBSD_CONCURRENT: usize = 4;

/// Maximum queued FreeBSD waiters in the Lite FIFO admission queue
/// (aligned with std's ticket queue / V8 semaphore waiters).
pub(crate) const MAX_FREEBSD_WAITERS: usize = vaeljs_std::freebsd::MAX_FREEBSD_WAITERS;

static FREEBSD_RUNNING_SLOTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// RAII reservation of one of the [`MAX_FREEBSD_CONCURRENT`] Lite
/// admission slots; released on drop.
struct FreebsdSlotGuard;

impl Drop for FreebsdSlotGuard {
    fn drop(&mut self) {
        FREEBSD_RUNNING_SLOTS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn try_reserve_freebsd_slot() -> Option<FreebsdSlotGuard> {
    let mut current = FREEBSD_RUNNING_SLOTS.load(std::sync::atomic::Ordering::SeqCst);
    loop {
        if current >= MAX_FREEBSD_CONCURRENT {
            return None;
        }
        match FREEBSD_RUNNING_SLOTS.compare_exchange_weak(
            current,
            current + 1,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        ) {
            Ok(_) => return Some(FreebsdSlotGuard),
            Err(observed) => current = observed,
        }
    }
}

/// Cancel-while-queued admission slot shared between the caller's
/// deadline/reset hooks and the worker closure, under one mutex:
/// a hook can take and drop the granted slot IMMEDIATELY when the
/// deadline fires or the reactor resets while the job is still
/// queued in the worker pool (so a stale queued job never blocks
/// unrelated runtimes by holding the slot while parked in the pool
/// queue). The worker, when it eventually starts, sees
/// `cancelled`/`None` and runs no work. Once the worker claims the
/// slot (`started`), it owns the slot until work completes.
struct FreebsdPermitSlot {
    permit: Option<FreebsdSlotGuard>,
    started: bool,
    cancelled: bool,
}

impl FreebsdPermitSlot {
    fn empty() -> Self {
        Self {
            permit: None,
            started: false,
            cancelled: false,
        }
    }

    /// Stores a freshly granted slot unless a hook already
    /// cancelled this waiter (then the guard is handed back and
    /// dropped by the caller).
    fn grant(&mut self, slot: FreebsdSlotGuard) -> Option<FreebsdSlotGuard> {
        if self.cancelled {
            return Some(slot);
        }
        self.permit = Some(slot);
        None
    }

    /// Deadline/reset hook: if the worker has not started yet,
    /// mark cancelled and take the slot out (caller drops it right
    /// away). Returns the taken slot, if any.
    fn cancel_queued(&mut self) -> Option<FreebsdSlotGuard> {
        if self.started {
            return None;
        }
        self.cancelled = true;
        self.permit.take()
    }

    /// Worker start: if already cancelled, returns `None` (the
    /// hook took the slot) and the worker runs no work; otherwise
    /// marks `started` and hands the slot to the worker, which
    /// holds it until work completes.
    fn claim_for_worker(&mut self) -> Option<FreebsdSlotGuard> {
        if self.cancelled {
            return None;
        }
        self.started = true;
        self.permit.take()
    }
}

/// Outcome delivered exactly once to a queued waiter: either a
/// reserved admission slot, or its absolute deadline expiring while
/// it waited in the queue.
#[allow(dead_code)] // `Aborted` is constructed only in signal-hook builds (`vael-fs`/`virtual-fs`/`node-compat`); a freebsd-only solo build never constructs it
enum FreebsdQueueOutcome {
    Granted(FreebsdSlotGuard),
    TimedOut,
    /// Caller aborted via its `AbortSignal` while queued.
    Aborted,
    /// Reactor reset/shutdown cancelled the queued waiter.
    Cancelled,
}

struct QueuedFreebsdWaiter {
    id: u64,
    deadline: std::time::Instant,
    job: Option<Box<dyn FnOnce(FreebsdQueueOutcome) + Send>>,
}

static FREEBSD_WAIT_QUEUE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::VecDeque<QueuedFreebsdWaiter>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::VecDeque::new()));
static FREEBSD_WAIT_NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Enqueues a waiter in FIFO order. Returns `Err` (without taking
/// the job) when the waiter cap is already reached.
fn enqueue_freebsd_waiter(
    entry: QueuedFreebsdWaiter,
) -> std::result::Result<(), QueuedFreebsdWaiter> {
    let mut queue = FREEBSD_WAIT_QUEUE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if queue.len() >= MAX_FREEBSD_WAITERS {
        return Err(entry);
    }
    queue.push_back(entry);
    Ok(())
}

#[allow(dead_code)] // used by FIFO queue tests
fn freebsd_wait_queue_len() -> usize {
    FREEBSD_WAIT_QUEUE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .len()
}

/// Removes waiter `id` from the FIFO queue, returning its job for
/// exactly-once delivery outside the lock.
fn take_queued_freebsd_waiter(id: u64) -> Option<QueuedFreebsdWaiter> {
    let mut queue = FREEBSD_WAIT_QUEUE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let position = queue.iter().position(|entry| entry.id == id)?;
    queue.remove(position)
}

/// Atomically reserves a slot for a NEW caller only when the FIFO
/// queue is empty (checked under the queue lock), so a fresh
/// submission can never overtake queued waiters.
fn try_reserve_slot_if_queue_empty() -> Option<FreebsdSlotGuard> {
    let queue = FREEBSD_WAIT_QUEUE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !queue.is_empty() {
        return None;
    }
    try_reserve_freebsd_slot()
}

/// Dispatches queued waiters in FIFO order while admission slots
/// are free. Dequeue + slot reservation happen ATOMICALLY under
/// the queue mutex (deadline-expired waiters are failed in the
/// same pass), so no slot release, enqueue, deadline callback, or
/// abort callback can miss an in-flight waiter or let a new caller
/// overtake the queue. Deliveries run after the lock is dropped.
/// Called from worker completion (right after a slot is released),
/// from the immediate-submit path, and after timeout deliveries.
fn dispatch_next_freebsd_waiters() {
    let actions: Vec<(QueuedFreebsdWaiter, FreebsdQueueOutcome)> = {
        let mut queue = FREEBSD_WAIT_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut actions = Vec::new();
        while let Some(deadline) = queue.front().map(|entry| entry.deadline) {
            if std::time::Instant::now() >= deadline {
                let entry = queue.pop_front().expect("front waiter present");
                actions.push((entry, FreebsdQueueOutcome::TimedOut));
                continue;
            }
            match try_reserve_freebsd_slot() {
                Some(slot) => {
                    let entry = queue.pop_front().expect("front waiter present");
                    actions.push((entry, FreebsdQueueOutcome::Granted(slot)));
                    // Loop: more than one slot may have freed up.
                }
                None => break,
            }
        }
        actions
    };
    for (mut entry, outcome) in actions {
        if let Some(job) = entry.job.take() {
            job(outcome);
        }
    }
}

/// Runs `work` on the Lite worker pool gated by a bounded FIFO
/// admission queue: at most [`MAX_FREEBSD_CONCURRENT`] commands run
/// at once; the next command WAITS in the queue (without occupying
/// a `HostReactor` worker thread) until a running command releases
/// its slot, its absolute `deadline` expires, its `AbortSignal`
/// fires, or the reactor is torn down — whichever comes first. At
/// most [`MAX_FREEBSD_WAITERS`] commands may wait; excess
/// submissions fail immediately with `LimitExceeded`. The absolute
/// `deadline` (computed by the caller up front) is carried into the
/// worker and the subprocess runner unchanged, and stays armed
/// until the worker ACTUALLY starts (a saturated pool can therefore
/// never leave the promise pending past its deadline). A reactor
/// cancel hook removes queued waiters immediately on reset/shutdown.
#[allow(clippy::too_many_arguments)]
fn run_gated_async<'js, F, T, E, C>(
    ctx: &Ctx<'js>,
    deadline: std::time::Instant,
    abort_watch: Option<SignalWatchLite>,
    work: F,
    convert: C,
) -> Result<Value<'js>>
where
    F: FnOnce(std::time::Instant) -> std::result::Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: crate::coded_job::IntoCodedError,
    C: for<'c> FnOnce(&Ctx<'c>, T) -> Result<Value<'c>> + Send + 'static,
{
    let SignalWatchLite {
        flag: abort_flag,
        unsubscribe: abort_unsub,
        waiter_slot: abort_waiter_slot,
        post_grant_hook: abort_post_grant_hook,
    } = match abort_watch {
        Some(watch) => watch,
        None => SignalWatchLite {
            flag: Arc::new(AtomicBool::new(false)),
            unsubscribe: None,
            waiter_slot: Arc::new(std::sync::Mutex::new(None)),
            post_grant_hook: Arc::new(std::sync::Mutex::new(None)),
        },
    };
    if std::time::Instant::now() >= deadline {
        if let Some(unsubscribe) = &abort_unsub {
            call_unsubscribe(ctx, unsubscribe);
        }
        return Err(throw_coded_error(
            ctx,
            None,
            FreeBsdErrorCode::Timeout.as_str(),
            "timed out waiting for a FreeBSD command slot",
        ));
    }
    // Scope guard for the live subscription until it is parked in
    // `VaelState::freebsd_unsubscribes` below: every early return
    // before that point must INVOKE the JS unsubscribe callback —
    // merely dropping the `Persistent` would leak the listener.
    let mut abort_unsub_guard = abort_unsub;
    let state = match ctx.userdata::<crate::vael::VaelState>() {
        Some(state) => state,
        None => {
            if let Some(unsubscribe) = &abort_unsub_guard {
                call_unsubscribe(ctx, unsubscribe);
            }
            return Err(rquickjs::Error::Unknown);
        }
    };
    let mut reactor = state.reactor.borrow_mut();
    let completions = reactor.completions_handle();
    let (op_id, promise) = match reactor.create_promise(ctx, false, None) {
        Ok(pair) => pair,
        Err(err) => {
            if let Some(unsubscribe) = &abort_unsub_guard {
                call_unsubscribe(ctx, unsubscribe);
            }
            return Err(err);
        }
    };
    let Some((pool_shared, max_queued)) = reactor.worker_pool_shared() else {
        let _ = reactor.cancel_op(op_id);
        drop(reactor);
        if let Some(unsubscribe) = &abort_unsub_guard {
            call_unsubscribe(ctx, unsubscribe);
        }
        return Err(throw_coded_error(
            ctx,
            None,
            FreeBsdErrorCode::System.as_str(),
            "worker pool unavailable",
        ));
    };
    drop(reactor);

    // Exactly-once settlement: whichever of {worker start, deadline,
    // abort, reactor cancel} claims `settled` first owns the single
    // promise resolution; everyone else stands down.
    let settled = Arc::new(AtomicBool::new(false));
    let deadline_cb_slot: Arc<std::sync::Mutex<Option<u64>>> =
        Arc::new(std::sync::Mutex::new(None));
    let cancel_hook_slot: Arc<std::sync::Mutex<Option<u64>>> =
        Arc::new(std::sync::Mutex::new(None));
    let waiter_id = FREEBSD_WAIT_NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    // Park the unsubscribe `Persistent` on the JS thread, keyed by
    // waiter id. From here on, worker/queued/deadline closures hold
    // ONLY this `u64` (plus shared atomic flags); the handle itself
    // is restored/called only in JS-thread completion conversions
    // via `unsubscribe_by_waiter`, or dropped with `VaelState`.
    // Parking disarms the scope guard: ownership of the live
    // unsubscribe moves into the waiter-keyed map, whose completion
    // converters (and the reactor-reset drain) invoke it.
    if let Some(unsubscribe) = abort_unsub_guard.take() {
        state
            .freebsd_unsubscribes
            .borrow_mut()
            .insert(waiter_id, unsubscribe);
    }
    // Reactor-reset flag: set by the cancel hook when it fires
    // after the slot grant (waiter no longer queued) but before the
    // worker actually starts, so the worker aborts before spawning
    // and releases its slot.
    let cancelled_flag = Arc::new(AtomicBool::new(false));
    // Cancel-while-queued admission slot (see `FreebsdPermitSlot`):
    // deadline/reset hooks take and drop the granted slot from
    // here IMMEDIATELY, instead of leaving it held by a job still
    // queued in the worker pool.
    let permit_slot: Arc<std::sync::Mutex<FreebsdPermitSlot>> =
        Arc::new(std::sync::Mutex::new(FreebsdPermitSlot::empty()));

    // Abort AFTER permit grant: install the post-grant hook the
    // signal callback invokes when the waiter is no longer in the
    // FIFO queue. It cancels the queued permit slot (releasing the
    // permit immediately, before a saturated worker pool starts
    // the parked job) and settles the promise as aborted, exactly
    // once — mirroring the deadline callback's granted branch.
    {
        let hook_settled = Arc::clone(&settled);
        let hook_completions = Arc::clone(&completions);
        let hook_permit_slot = Arc::clone(&permit_slot);
        let hook: Box<dyn FnOnce() + Send + Sync> = Box::new(move || {
            let taken_slot = {
                let mut state = hook_permit_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.cancel_queued()
            };
            let had_slot = taken_slot.is_some();
            drop(taken_slot);
            if !hook_settled.swap(true, Ordering::AcqRel) {
                hook_completions.push_resolve(
                    op_id,
                    Box::new(move |ctx| {
                        unsubscribe_by_waiter(ctx, waiter_id);
                        Ok(crate::reactor::JsOutcome::Reject(
                            crate::native::make_coded_error(
                                ctx,
                                None,
                                "AbortError",
                                "The operation was aborted",
                            )?,
                        ))
                    }),
                );
            }
            if had_slot {
                dispatch_next_freebsd_waiters();
            }
        });
        *abort_post_grant_hook
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(hook);
        // An abort that landed before the hook existed (flag already
        // set) is delivered now, through the same path.
        if abort_flag.load(Ordering::SeqCst)
            && let Some(hook) = abort_post_grant_hook
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
        {
            hook();
        }
    }

    // Type-erased exactly-once delivery: granted a slot (submit to
    // the pool now), timed out/aborted/cancelled while queued
    // (reject). Owns every handle the worker job needs, so dispatch
    // from a completion thread never has to borrow the JS-thread
    // reactor.
    let job_completions = Arc::clone(&completions);
    let job_pool = std::sync::Arc::clone(&pool_shared);
    let job_deadline_slot = Arc::clone(&deadline_cb_slot);
    let job_cancel_hook_slot = Arc::clone(&cancel_hook_slot);
    let job_settled = Arc::clone(&settled);
    let job_abort_flag = Arc::clone(&abort_flag);
    let job_cancelled_flag = Arc::clone(&cancelled_flag);
    let job_permit_slot = Arc::clone(&permit_slot);
    let queued_job: Box<dyn FnOnce(FreebsdQueueOutcome) + Send> =
        Box::new(move |outcome| match outcome {
            FreebsdQueueOutcome::Granted(slot) => {
                // Park the granted slot in the shared permit slot:
                // the deadline/reset hooks can now release it
                // immediately while this job waits in the worker-pool
                // queue. If a hook already cancelled this waiter,
                // `grant` hands the guard back and it is dropped
                // here (freeing the slot); the submitted worker will
                // see `cancelled` and settle via the claim path.
                let rejected_slot = {
                    let mut state = job_permit_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.grant(slot)
                };
                // Drop the rejected slot (releasing its permit)
                // BEFORE waking the next FIFO waiter, or the next
                // waiter can never reserve the freed slot and is
                // stranded.
                let was_rejected = rejected_slot.is_some();
                drop(rejected_slot);
                if was_rejected {
                    dispatch_next_freebsd_waiters();
                }
                // NOTE: the reactor-cancel hook deliberately stays
                // registered until the worker ACTUALLY starts
                // (below), exactly like the deadline callback: a
                // reset while this job sits in the worker-pool queue
                // sets `cancelled_flag`, and the worker then aborts
                // before spawning (releasing its slot) instead of
                // running a stale command.
                let work_completions = Arc::clone(&job_completions);
                let start_deadline_slot = Arc::clone(&job_deadline_slot);
                let start_cancel_hook_slot = Arc::clone(&job_cancel_hook_slot);
                let start_settled = Arc::clone(&job_settled);
                let start_abort_flag = Arc::clone(&job_abort_flag);
                let start_cancelled_flag = Arc::clone(&job_cancelled_flag);
                let start_permit_slot = Arc::clone(&job_permit_slot);
                let job = Box::new(move || {
                    // Worker actually starting: disarm deadline and
                    // cancel hook (execution has begun; neither may
                    // settle this promise from here on).
                    let cb_id = start_deadline_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .take();
                    if let Some(cb_id) = cb_id {
                        work_completions.cancel_deadline_callback(cb_id);
                    }
                    let hook_id = start_cancel_hook_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .take();
                    if let Some(hook_id) = hook_id {
                        work_completions.unregister_cancel_hook(hook_id);
                    }
                    // Claim the admission slot for worker execution
                    // (see `FreebsdPermitSlot`): if a deadline/reset
                    // hook already cancelled this job while it sat
                    // in the worker-pool queue, the hook took and
                    // dropped the slot there — claim yields `None`,
                    // no work runs, and this branch settles the
                    // promise exactly once (unless the hook already
                    // settled it as a timeout).
                    let claimed = {
                        let mut state = start_permit_slot
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.claim_for_worker()
                    };
                    let Some(slot) = claimed else {
                        if !start_settled.swap(true, Ordering::AcqRel) {
                            let cancelled_now = start_cancelled_flag.load(Ordering::Acquire);
                            let aborted_now = start_abort_flag.load(Ordering::Acquire);
                            let expired_now = std::time::Instant::now() >= deadline;
                            work_completions.push_resolve(
                                op_id,
                                Box::new(move |ctx| {
                                    unsubscribe_by_waiter(ctx, waiter_id);
                                    let (code, msg): (&str, &str) = if cancelled_now {
                                        (
                                            FreeBsdErrorCode::System.as_str(),
                                            "runtime is shutting down",
                                        )
                                    } else if aborted_now {
                                        ("AbortError", "The operation was aborted")
                                    } else {
                                        let _ = expired_now;
                                        (
                                            FreeBsdErrorCode::Timeout.as_str(),
                                            "timed out waiting for a FreeBSD command slot",
                                        )
                                    };
                                    Ok(crate::reactor::JsOutcome::Reject(
                                        crate::native::make_coded_error(ctx, None, code, msg)?,
                                    ))
                                }),
                            );
                        }
                        dispatch_next_freebsd_waiters();
                        return;
                    };
                    if start_settled.swap(true, Ordering::AcqRel) {
                        // Deadline/abort already settled this promise
                        // while the job sat in the pool queue: never
                        // spawn the child.
                        drop(slot);
                        dispatch_next_freebsd_waiters();
                        return;
                    }
                    let aborted_now = start_abort_flag.load(Ordering::Acquire);
                    let cancelled_now = start_cancelled_flag.load(Ordering::Acquire);
                    let expired_now = std::time::Instant::now() >= deadline;
                    let res = if aborted_now || cancelled_now || expired_now {
                        None
                    } else {
                        Some(work(deadline))
                    };
                    // Release the slot BEFORE resolving/dispatching
                    // so the next waiter can reserve it immediately.
                    drop(slot);
                    work_completions.push_resolve(
                        op_id,
                        Box::new(move |ctx| {
                            unsubscribe_by_waiter(ctx, waiter_id);
                            if cancelled_now {
                                Ok(crate::reactor::JsOutcome::Reject(
                                    crate::native::make_coded_error(
                                        ctx,
                                        None,
                                        FreeBsdErrorCode::System.as_str(),
                                        "runtime is shutting down",
                                    )?,
                                ))
                            } else if aborted_now {
                                Ok(crate::reactor::JsOutcome::Reject(
                                    crate::native::make_coded_error(
                                        ctx,
                                        None,
                                        "AbortError",
                                        "The operation was aborted",
                                    )?,
                                ))
                            } else if expired_now {
                                Ok(crate::reactor::JsOutcome::Reject(
                                    crate::native::make_coded_error(
                                        ctx,
                                        None,
                                        FreeBsdErrorCode::Timeout.as_str(),
                                        "timed out waiting for a FreeBSD command slot",
                                    )?,
                                ))
                            } else {
                                match res {
                                    Some(Ok(val)) => {
                                        Ok(crate::reactor::JsOutcome::Resolve(convert(ctx, val)?))
                                    }
                                    Some(Err(err)) => Ok(crate::reactor::JsOutcome::Reject(
                                        crate::native::make_coded_error(
                                            ctx,
                                            None,
                                            err.error_code(),
                                            &err.error_message(),
                                        )?,
                                    )),
                                    None => Ok(crate::reactor::JsOutcome::Reject(
                                        crate::native::make_coded_error(
                                            ctx,
                                            None,
                                            FreeBsdErrorCode::Timeout.as_str(),
                                            "timed out waiting for a FreeBSD command slot",
                                        )?,
                                    )),
                                }
                            }
                        }),
                    );
                    dispatch_next_freebsd_waiters();
                });
                if let Err(err) = crate::reactor::submit_worker_shared(&job_pool, max_queued, job) {
                    // The job closure was dropped by the failed
                    // submission without running; the granted slot
                    // lives in the shared permit slot (not the
                    // closure), so take and drop it NOW. The job
                    // closure (which would have disarmed the deadline
                    // callback and cancel hook when it ran) never
                    // executes, so disarm BOTH here immediately —
                    // repeated rejections must accumulate ZERO stale
                    // reactor state.
                    let taken_slot = {
                        let mut state = job_permit_slot
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        state.cancel_queued()
                    };
                    drop(taken_slot);
                    if let Some(cb_id) = job_deadline_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .take()
                    {
                        job_completions.cancel_deadline_callback(cb_id);
                    }
                    if let Some(hook_id) = job_cancel_hook_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .take()
                    {
                        job_completions.unregister_cancel_hook(hook_id);
                    }
                    let msg = match err {
                        crate::reactor::WorkerDispatchError::QueueFull => {
                            "worker pool queue is full"
                        }
                        crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
                    };
                    if !job_settled.swap(true, Ordering::AcqRel) {
                        job_completions.push_resolve(
                            op_id,
                            Box::new(move |ctx| {
                                unsubscribe_by_waiter(ctx, waiter_id);
                                Ok(crate::reactor::JsOutcome::Reject(
                                    crate::native::make_coded_error(
                                        ctx,
                                        None,
                                        FreeBsdErrorCode::System.as_str(),
                                        msg,
                                    )?,
                                ))
                            }),
                        );
                    }
                    dispatch_next_freebsd_waiters();
                }
            }
            FreebsdQueueOutcome::TimedOut => {
                let cb_id = job_deadline_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(cb_id) = cb_id {
                    job_completions.cancel_deadline_callback(cb_id);
                }
                let hook_id = job_cancel_hook_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(hook_id) = hook_id {
                    job_completions.unregister_cancel_hook(hook_id);
                }
                if !job_settled.swap(true, Ordering::AcqRel) {
                    job_completions.push_resolve(
                        op_id,
                        Box::new(move |ctx| {
                            unsubscribe_by_waiter(ctx, waiter_id);
                            Ok(crate::reactor::JsOutcome::Reject(
                                crate::native::make_coded_error(
                                    ctx,
                                    None,
                                    FreeBsdErrorCode::Timeout.as_str(),
                                    "timed out waiting for a FreeBSD command slot",
                                )?,
                            ))
                        }),
                    );
                }
                dispatch_next_freebsd_waiters();
            }
            FreebsdQueueOutcome::Aborted => {
                let hook_id = job_cancel_hook_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(hook_id) = hook_id {
                    job_completions.unregister_cancel_hook(hook_id);
                }
                let cb_id = job_deadline_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(cb_id) = cb_id {
                    job_completions.cancel_deadline_callback(cb_id);
                }
                if !job_settled.swap(true, Ordering::AcqRel) {
                    job_completions.push_resolve(
                        op_id,
                        Box::new(move |ctx| {
                            unsubscribe_by_waiter(ctx, waiter_id);
                            Ok(crate::reactor::JsOutcome::Reject(
                                crate::native::make_coded_error(
                                    ctx,
                                    None,
                                    "AbortError",
                                    "The operation was aborted",
                                )?,
                            ))
                        }),
                    );
                }
                dispatch_next_freebsd_waiters();
            }
            FreebsdQueueOutcome::Cancelled => {
                let cb_id = job_deadline_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(cb_id) = cb_id {
                    job_completions.cancel_deadline_callback(cb_id);
                }
                let hook_id = job_cancel_hook_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(hook_id) = hook_id {
                    job_completions.unregister_cancel_hook(hook_id);
                }
                if !job_settled.swap(true, Ordering::AcqRel) {
                    job_completions.push_resolve(
                        op_id,
                        Box::new(move |ctx| {
                            unsubscribe_by_waiter(ctx, waiter_id);
                            Ok(crate::reactor::JsOutcome::Reject(
                                crate::native::make_coded_error(
                                    ctx,
                                    None,
                                    FreeBsdErrorCode::System.as_str(),
                                    "runtime is shutting down",
                                )?,
                            ))
                        }),
                    );
                }
                dispatch_next_freebsd_waiters();
            }
        });

    // Deadline-aware wait, armed BEFORE admission so it covers the
    // pool queue too: at the absolute deadline it either fails the
    // queued waiter or (once granted but not yet started) settles
    // the promise directly — exactly once via `settled`.
    {
        let cb_completions = Arc::clone(&completions);
        let cb_settled = Arc::clone(&settled);
        let cb_permit_slot = Arc::clone(&permit_slot);
        let cb_id = completions.register_deadline_callback(
            deadline,
            Box::new(move || {
                if let Some(mut entry) = take_queued_freebsd_waiter(waiter_id)
                    && let Some(job) = entry.job.take()
                {
                    job(FreebsdQueueOutcome::TimedOut);
                    return;
                }
                // Granted but not yet started: release the admission
                // slot IMMEDIATELY (see `FreebsdPermitSlot`) so this
                // queued job does not block unrelated runtimes while
                // parked in the worker pool, then settle as timeout.
                let taken_slot = {
                    let mut state = cb_permit_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.cancel_queued()
                };
                drop(taken_slot);
                if !cb_settled.swap(true, Ordering::AcqRel) {
                    cb_completions.push_resolve(
                        op_id,
                        Box::new(move |ctx| {
                            unsubscribe_by_waiter(ctx, waiter_id);
                            Ok(crate::reactor::JsOutcome::Reject(
                                crate::native::make_coded_error(
                                    ctx,
                                    None,
                                    FreeBsdErrorCode::Timeout.as_str(),
                                    "timed out waiting for a FreeBSD command slot",
                                )?,
                            ))
                        }),
                    );
                }
                dispatch_next_freebsd_waiters();
            }),
        );
        *deadline_cb_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = cb_id;
    }

    // Reactor cancel hook, registered BEFORE admission so it stays
    // armed across BOTH the FIFO queue and the worker-pool queue:
    // reset/shutdown removes a queued waiter immediately, and if
    // the slot was already granted it merely sets `cancelled_flag`
    // for the worker to consume before spawning the child. The
    // worker unregisters the hook when it actually starts.
    {
        let hook_cancelled = Arc::clone(&cancelled_flag);
        let hook_permit_slot = Arc::clone(&permit_slot);
        let hook_id = completions.register_cancel_hook(Arc::new(move || {
            // Granted but not yet started: release the admission
            // slot IMMEDIATELY (see `FreebsdPermitSlot`); the queued
            // worker will claim `None` and settle as shutting down.
            let taken_slot = {
                let mut state = hook_permit_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.cancel_queued()
            };
            let had_slot = taken_slot.is_some();
            drop(taken_slot);
            if let Some(mut entry) = take_queued_freebsd_waiter(waiter_id)
                && let Some(job) = entry.job.take()
            {
                job(FreebsdQueueOutcome::Cancelled);
            } else {
                hook_cancelled.store(true, Ordering::SeqCst);
                if had_slot {
                    dispatch_next_freebsd_waiters();
                }
            }
        }));
        *cancel_hook_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = hook_id;
    }

    // Fast path: a slot is free AND nobody is queued ahead (FIFO),
    // reserved atomically under the queue lock.
    if let Some(slot) = try_reserve_slot_if_queue_empty() {
        queued_job(FreebsdQueueOutcome::Granted(slot));
        return Ok(promise.into_value());
    }

    let entry = QueuedFreebsdWaiter {
        id: waiter_id,
        deadline,
        job: Some(queued_job),
    };
    if let Err(entry) = enqueue_freebsd_waiter(entry) {
        // Waiter cap saturated: fail immediately, never queue.
        drop(entry);
        if let Some(cb_id) = deadline_cb_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            completions.cancel_deadline_callback(cb_id);
        }
        if let Some(hook_id) = cancel_hook_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            completions.unregister_cancel_hook(hook_id);
        }
        unsubscribe_by_waiter(ctx, waiter_id);
        if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
            let _ = state.reactor.borrow_mut().cancel_op(op_id);
        }
        return Err(throw_coded_error(
            ctx,
            None,
            FreeBsdErrorCode::LimitExceeded.as_str(),
            "too many FreeBSD commands waiting for a slot",
        ));
    }
    // Publish the waiter id to the abort callback BEFORE any abort
    // can be observed for this waiter.
    *abort_waiter_slot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(waiter_id);
    // A slot may have freed between the fast-path check and enqueue.
    dispatch_next_freebsd_waiters();
    Ok(promise.into_value())
}

fn read_jail_id<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<String> {
    if val.is_number() {
        let n = read_int_range(
            ctx,
            val,
            0,
            i64::from(i32::MAX),
            "jidOrName must be a number or string",
            "numeric JID must be a non-negative 32-bit integer",
        )?;
        Ok(n.to_string())
    } else if val.is_string() {
        read_freebsd_str(ctx, val, "jidOrName must be a number or string")
    } else {
        Err(Exception::throw_type(
            ctx,
            "jidOrName must be a number or string",
        ))
    }
}

fn jail_to_js<'js>(ctx: &Ctx<'js>, jail: &JailInfo) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    define_prop(&obj, "jid", f64::from(jail.jid))?;
    define_prop(&obj, "name", jail.name.as_str())?;
    set_opt_str(ctx, &obj, "hostHostname", jail.host_hostname.as_deref())?;
    set_opt_str(ctx, &obj, "path", jail.path.as_deref())?;
    let ipv4 = strings_to_frozen_array(ctx, &jail.ipv4)?;
    define_prop(&obj, "ipv4", ipv4)?;
    let ipv6 = strings_to_frozen_array(ctx, &jail.ipv6)?;
    define_prop(&obj, "ipv6", ipv6)?;
    set_opt_str(ctx, &obj, "state", jail.state.as_deref())?;
    let raw = str_map_to_frozen_obj(ctx, &jail.raw)?;
    define_prop(&obj, "raw", raw)?;
    freeze_obj(ctx, obj)
}

fn jails_to_js<'js>(ctx: &Ctx<'js>, list: Vec<JailInfo>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, j) in list.iter().enumerate() {
        let val = jail_to_js(ctx, j)?;
        arr.as_object().prop(
            idx as u32,
            Property::from(val).writable().enumerable().configurable(),
        )?;
    }
    shield_then_obj(ctx, arr.as_object())?;
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

fn rc_status_to_js<'js>(ctx: &Ctx<'js>, st: RcServiceStatus) -> Result<Value<'js>> {
    let obj = new_null_obj(ctx)?;
    define_prop(&obj, "service", st.service.as_str())?;
    define_prop(&obj, "running", st.running)?;
    match st.exit_code {
        Some(code) => define_prop(&obj, "exitCode", f64::from(code))?,
        None => define_prop(&obj, "exitCode", Value::new_null(ctx.clone()))?,
    }
    match st.pid {
        Some(p) => define_prop(&obj, "pid", f64::from(p))?,
        None => define_prop(&obj, "pid", Value::new_null(ctx.clone()))?,
    }
    define_prop(&obj, "output", st.output.as_str())?;
    freeze_obj(ctx, obj)
}

fn rcvars_to_js<'js>(ctx: &Ctx<'js>, list: Vec<RcVarEntry>) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, e) in list.into_iter().enumerate() {
        let obj = new_null_obj(ctx)?;
        define_prop(&obj, "name", e.name.as_str())?;
        define_prop(&obj, "value", e.value.as_str())?;
        set_opt_str(ctx, &obj, "defaultValue", e.default_value.as_deref())?;
        let frozen = freeze_obj(ctx, obj)?;
        arr.as_object().prop(
            idx as u32,
            Property::from(frozen)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    shield_then_obj(ctx, arr.as_object())?;
    freeze_native(ctx, arr.as_object())?;
    Ok(arr.into_value())
}

pub(crate) fn jails_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = new_null_obj(ctx)?;

    let is_avail = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "isAvailable takes no arguments",
                ));
            }
            Ok(jails::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    let is_jailed = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "isJailed takes no arguments"));
            }
            jails::is_jailed().map_err(|e| throw_freebsd_err(&ctx, &e))
        },
    )?;
    define_method(&obj, "isJailed", is_jailed, 0)?;

    let current_jid = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<f64> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "currentJid takes no arguments"));
            }
            let jid = jails::current_jid().map_err(|e| throw_freebsd_err(&ctx, &e))?;
            Ok(f64::from(jid))
        },
    )?;
    define_method(&obj, "currentJid", current_jid, 0)?;

    let list = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if !args.0.is_empty() {
                    return Err(Exception::throw_type(ctx, "list takes no arguments"));
                }
                run_gated_async(
                    ctx,
                    default_command_deadline(),
                    None,
                    jails::list_with_deadline,
                    jails_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "list", list, 0)?;

    let list_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "listSync takes no arguments"));
            }
            let items = jails::list().map_err(|e| throw_freebsd_err(&ctx, &e))?;
            jails_to_js(&ctx, items)
        },
    )?;
    define_method(&obj, "listSync", list_sync, 0)?;

    let get = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "get takes 1 argument"));
                }
                let id = read_jail_id(ctx, &args.0[0])?;
                run_gated_async(
                    ctx,
                    default_command_deadline(),
                    None,
                    move |deadline| jails::get_with_deadline(&id, deadline),
                    |ctx, opt| match opt {
                        Some(j) => jail_to_js(ctx, &j),
                        None => Ok(Value::new_null(ctx.clone())),
                    },
                )
            })
        },
    )?;
    define_method(&obj, "get", get, 1)?;

    let get_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "getSync takes 1 argument"));
            }
            let id = read_jail_id(&ctx, &args.0[0])?;
            let opt = jails::get(&id).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            match opt {
                Some(j) => jail_to_js(&ctx, &j),
                None => Ok(Value::new_null(ctx)),
            }
        },
    )?;
    define_method(&obj, "getSync", get_sync, 1)?;

    let parse = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "parseJlsJson takes 1 argument"));
            }
            let text = read_strict_str_with_invalid_code(
                &ctx,
                &args.0[0],
                "text must be a string",
                jails::MAX_JLS_JSON_BYTES,
                FreeBsdErrorCode::LimitExceeded.as_str(),
                FreeBsdErrorCode::InvalidInput.as_str(),
            )?;
            let items = jails::parse_jls_json(&text).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            jails_to_js(&ctx, items)
        },
    )?;
    define_method(&obj, "parseJlsJson", parse, 1)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

pub(crate) fn rc_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = new_null_obj(ctx)?;

    let is_avail = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(
                    &ctx,
                    "isAvailable takes no arguments",
                ));
            }
            Ok(rc::is_available())
        },
    )?;
    define_method(&obj, "isAvailable", is_avail, 0)?;

    let list = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if !args.0.is_empty() {
                    return Err(Exception::throw_type(ctx, "list takes no arguments"));
                }
                run_gated_async(
                    ctx,
                    default_command_deadline(),
                    None,
                    rc::list_with_deadline,
                    |ctx, items| strings_to_frozen_array(ctx, &items),
                )
            })
        },
    )?;
    define_method(&obj, "list", list, 0)?;

    let list_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if !args.0.is_empty() {
                return Err(Exception::throw_type(&ctx, "listSync takes no arguments"));
            }
            let items = rc::list().map_err(|e| throw_freebsd_err(&ctx, &e))?;
            strings_to_frozen_array(&ctx, &items)
        },
    )?;
    define_method(&obj, "listSync", list_sync, 0)?;

    let status = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "status takes 1 argument"));
                }
                let svc = read_freebsd_str(ctx, &args.0[0], "service must be a string")?;
                run_gated_async(
                    ctx,
                    default_command_deadline(),
                    None,
                    move |deadline| rc::status_with_deadline(&svc, deadline),
                    rc_status_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "status", status, 1)?;

    let status_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "statusSync takes 1 argument"));
            }
            let svc = read_freebsd_str(&ctx, &args.0[0], "service must be a string")?;
            let st = rc::status(&svc).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            rc_status_to_js(&ctx, st)
        },
    )?;
    define_method(&obj, "statusSync", status_sync, 1)?;

    macro_rules! rc_bool1 {
        ($async_name:literal, $sync_name:literal, $rust_fn:path, $rust_fn_deadline:path) => {{
            let fa = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if args.0.len() != 1 {
                            return Err(Exception::throw_type(
                                ctx,
                                concat!($async_name, " takes 1 argument"),
                            ));
                        }
                        let svc = read_freebsd_str(ctx, &args.0[0], "service must be a string")?;
                        run_gated_async(
                            ctx,
                            default_command_deadline(),
                            None,
                            move |deadline| $rust_fn_deadline(&svc, deadline),
                            |ctx, b| Ok(Value::new_bool(ctx.clone(), b)),
                        )
                    })
                },
            )?;
            define_method(&obj, $async_name, fa, 1)?;

            let fs = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<bool> {
                    if args.0.len() != 1 {
                        return Err(Exception::throw_type(
                            &ctx,
                            concat!($sync_name, " takes 1 argument"),
                        ));
                    }
                    let svc = read_freebsd_str(&ctx, &args.0[0], "service must be a string")?;
                    $rust_fn(&svc).map_err(|e| throw_freebsd_err(&ctx, &e))
                },
            )?;
            define_method(&obj, $sync_name, fs, 1)?;
        }};
    }

    rc_bool1!(
        "isActive",
        "isActiveSync",
        rc::is_active,
        rc::is_active_with_deadline
    );
    rc_bool1!(
        "isEnabled",
        "isEnabledSync",
        rc::is_enabled,
        rc::is_enabled_with_deadline
    );

    macro_rules! rc_void1 {
        ($async_name:literal, $sync_name:literal, $rust_fn:path, $rust_fn_deadline:path, $rust_fn_deadline_abort:path) => {{
            let fa = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    catch_to_rejected_promise(&ctx, |ctx| {
                        if args.0.is_empty() || args.0.len() > 2 {
                            return Err(Exception::throw_type(
                                ctx,
                                concat!($async_name, " takes 1 or 2 arguments"),
                            ));
                        }
                        let svc = read_freebsd_str(ctx, &args.0[0], "service must be a string")?;
                        let (opts, aborted, watch) = parse_rc_verb_opts(ctx, args.0.get(1))?;
                        if aborted {
                            return Err(throw_aborted(ctx));
                        }
                        let work_abort_flag = watch.as_ref().map(|w| Arc::clone(&w.flag));
                        run_gated_async(
                            ctx,
                            verb_deadline(&opts),
                            watch,
                            move |deadline| {
                                $rust_fn_deadline_abort(&svc, deadline, work_abort_flag.as_deref())
                            },
                            |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                        )
                    })
                },
            )?;
            define_method(&obj, $async_name, fa, 1)?;

            let fs = Function::new(
                ctx.clone(),
                |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
                    if args.0.is_empty() || args.0.len() > 2 {
                        return Err(Exception::throw_type(
                            &ctx,
                            concat!($sync_name, " takes 1 or 2 arguments"),
                        ));
                    }
                    let svc = read_freebsd_str(&ctx, &args.0[0], "service must be a string")?;
                    let (opts, aborted, mut watch) = parse_rc_verb_opts(&ctx, args.0.get(1))?;
                    if aborted {
                        return Err(throw_aborted(&ctx));
                    }
                    if let Some(watch) = watch.as_mut() {
                        watch.unsubscribe_now(&ctx);
                    }
                    $rust_fn(&svc, opts).map_err(|e| throw_freebsd_err(&ctx, &e))?;
                    Ok(Value::new_undefined(ctx))
                },
            )?;
            define_method(&obj, $sync_name, fs, 1)?;
        }};
    }

    rc_void1!(
        "start",
        "startSync",
        rc::start_with_options,
        rc::start_with_deadline,
        rc::start_with_deadline_abort
    );
    rc_void1!(
        "stop",
        "stopSync",
        rc::stop_with_options,
        rc::stop_with_deadline,
        rc::stop_with_deadline_abort
    );
    rc_void1!(
        "restart",
        "restartSync",
        rc::restart_with_options,
        rc::restart_with_deadline,
        rc::restart_with_deadline_abort
    );
    rc_void1!(
        "reload",
        "reloadSync",
        rc::reload_with_options,
        rc::reload_with_deadline,
        rc::reload_with_deadline_abort
    );
    rc_void1!(
        "enable",
        "enableSync",
        rc::enable_with_options,
        rc::enable_with_deadline,
        rc::enable_with_deadline_abort
    );
    rc_void1!(
        "disable",
        "disableSync",
        rc::disable_with_options,
        rc::disable_with_deadline,
        rc::disable_with_deadline_abort
    );

    let rcvar = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "rcvar takes 1 argument"));
                }
                let svc = read_freebsd_str(ctx, &args.0[0], "service must be a string")?;
                run_gated_async(
                    ctx,
                    default_command_deadline(),
                    None,
                    move |deadline| rc::rcvar_with_deadline(&svc, deadline),
                    rcvars_to_js,
                )
            })
        },
    )?;
    define_method(&obj, "rcvar", rcvar, 1)?;

    let rcvar_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "rcvarSync takes 1 argument"));
            }
            let svc = read_freebsd_str(&ctx, &args.0[0], "service must be a string")?;
            let vars = rc::rcvar(&svc).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            rcvars_to_js(&ctx, vars)
        },
    )?;
    define_method(&obj, "rcvarSync", rcvar_sync, 1)?;

    let get_sysrc = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 1 {
                    return Err(Exception::throw_type(ctx, "getSysrc takes 1 argument"));
                }
                let key = read_freebsd_str(ctx, &args.0[0], "key must be a string")?;
                run_gated_async(
                    ctx,
                    default_command_deadline(),
                    None,
                    move |deadline| rc::get_sysrc_with_deadline(&key, deadline),
                    |ctx, opt| match opt {
                        Some(s) => Ok(rquickjs::String::from_str(ctx.clone(), &s)?.into_value()),
                        None => Ok(Value::new_null(ctx.clone())),
                    },
                )
            })
        },
    )?;
    define_method(&obj, "getSysrc", get_sysrc, 1)?;

    let get_sysrc_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "getSysrcSync takes 1 argument"));
            }
            let key = read_freebsd_str(&ctx, &args.0[0], "key must be a string")?;
            let opt = rc::get_sysrc(&key).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            match opt {
                Some(s) => Ok(rquickjs::String::from_str(ctx.clone(), &s)?.into_value()),
                None => Ok(Value::new_null(ctx)),
            }
        },
    )?;
    define_method(&obj, "getSysrcSync", get_sysrc_sync, 1)?;

    let set_sysrc = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            catch_to_rejected_promise(&ctx, |ctx| {
                if args.0.len() != 2 {
                    return Err(Exception::throw_type(ctx, "setSysrc takes 2 arguments"));
                }
                let key = read_freebsd_str(ctx, &args.0[0], "key must be a string")?;
                let val = read_freebsd_str(ctx, &args.0[1], "value must be a string")?;
                run_gated_async(
                    ctx,
                    default_command_deadline(),
                    None,
                    move |deadline| rc::set_sysrc_with_deadline(&key, &val, deadline),
                    |ctx, ()| Ok(Value::new_undefined(ctx.clone())),
                )
            })
        },
    )?;
    define_method(&obj, "setSysrc", set_sysrc, 2)?;

    let set_sysrc_sync = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 2 {
                return Err(Exception::throw_type(
                    &ctx,
                    "setSysrcSync takes 2 arguments",
                ));
            }
            let key = read_freebsd_str(&ctx, &args.0[0], "key must be a string")?;
            let val = read_freebsd_str(&ctx, &args.0[1], "value must be a string")?;
            rc::set_sysrc(&key, &val).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            Ok(Value::new_undefined(ctx))
        },
    )?;
    define_method(&obj, "setSysrcSync", set_sysrc_sync, 2)?;

    let parse_list = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(
                    &ctx,
                    "parseServiceList takes 1 argument",
                ));
            }
            let text = read_freebsd_str(&ctx, &args.0[0], "text must be a string")?;
            strings_to_frozen_array(&ctx, &rc::parse_service_list(&text))
        },
    )?;
    define_method(&obj, "parseServiceList", parse_list, 1)?;

    let parse_status = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 4 {
                return Err(Exception::throw_type(
                    &ctx,
                    "parseServiceStatus takes 4 arguments",
                ));
            }
            let svc = read_freebsd_str(&ctx, &args.0[0], "service must be a string")?;
            let ec = read_int_range(
                &ctx,
                &args.0[1],
                i64::from(i32::MIN),
                i64::from(i32::MAX),
                "exitCode must be a number",
                "exitCode must be a 32-bit signed integer",
            )? as i32;
            let out = read_freebsd_str(&ctx, &args.0[2], "stdout must be a string")?;
            let err = read_freebsd_str(&ctx, &args.0[3], "stderr must be a string")?;
            rc_status_to_js(&ctx, rc::parse_service_status(&svc, ec, &out, &err))
        },
    )?;
    define_method(&obj, "parseServiceStatus", parse_status, 4)?;

    let parse_rcvar = Function::new(
        ctx.clone(),
        |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> Result<Value<'js>> {
            if args.0.len() != 1 {
                return Err(Exception::throw_type(&ctx, "parseRcvar takes 1 argument"));
            }
            let text = read_freebsd_str(&ctx, &args.0[0], "text must be a string")?;
            let vars = rc::parse_rcvar(&text).map_err(|e| throw_freebsd_err(&ctx, &e))?;
            rcvars_to_js(&ctx, vars)
        },
    )?;
    define_method(&obj, "parseRcvar", parse_rcvar, 1)?;

    let frozen = freeze_obj(ctx, obj)?;
    frozen.into_object().ok_or(rquickjs::Error::Unknown)
}

super::platform_module_def!(
    FreeBsdJailsModule,
    JAILS_SPECIFIER,
    JAILS_EXPORTS,
    freebsd_jails
);
super::platform_module_def!(FreeBsdRcModule, RC_SPECIFIER, RC_EXPORTS, freebsd_rc);

#[cfg(test)]
mod fifo_queue_tests {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::{
        FreebsdQueueOutcome, MAX_FREEBSD_WAITERS, QueuedFreebsdWaiter,
        dispatch_next_freebsd_waiters, enqueue_freebsd_waiter, freebsd_wait_queue_len,
        try_reserve_freebsd_slot,
    };

    fn recording_job(
        records: Arc<Mutex<Vec<&'static str>>>,
        label: &'static str,
    ) -> Box<dyn FnOnce(FreebsdQueueOutcome) + Send> {
        Box::new(move |outcome| match outcome {
            FreebsdQueueOutcome::Granted(_slot) => records.lock().unwrap().push(label),
            FreebsdQueueOutcome::TimedOut => {
                records.lock().unwrap().push("timedout");
            }
            FreebsdQueueOutcome::Aborted => records.lock().unwrap().push("aborted"),
            FreebsdQueueOutcome::Cancelled => records.lock().unwrap().push("cancelled"),
        })
    }

    #[test]
    fn fifth_command_queues_until_slot_frees_or_deadline_expires() {
        // Saturate all 4 admission slots.
        let mut guards: Vec<_> = (0..4)
            .map(|_| try_reserve_freebsd_slot().expect("slot must reserve"))
            .collect();
        assert!(try_reserve_freebsd_slot().is_none());

        let records = Arc::new(Mutex::new(Vec::new()));
        let waiter_id = 9_999_001u64;
        enqueue_freebsd_waiter(QueuedFreebsdWaiter {
            id: waiter_id,
            deadline: Instant::now() + Duration::from_secs(60),
            job: Some(recording_job(Arc::clone(&records), "granted")),
        })
        .ok()
        .expect("5th concurrent command must queue, not be rejected");
        enqueue_freebsd_waiter(QueuedFreebsdWaiter {
            id: waiter_id + 1,
            deadline: Instant::now() - Duration::from_secs(1),
            job: Some(recording_job(Arc::clone(&records), "granted-late")),
        })
        .ok()
        .expect("expired waiter queues behind the FIFO head");
        assert_eq!(freebsd_wait_queue_len(), 2);
        assert!(
            records.lock().unwrap().is_empty(),
            "waiters must not be delivered while every slot is busy"
        );

        // Release one slot: the head waiter is granted FIFO-first,
        // then the expired waiter fails with TimedOut in the same
        // dispatch pass.
        drop(guards.pop());
        dispatch_next_freebsd_waiters();
        assert_eq!(
            *records.lock().unwrap(),
            vec!["granted", "timedout"],
            "FIFO grant then deadline expiry, in order"
        );
        assert_eq!(freebsd_wait_queue_len(), 0);

        // Waiter cap: fill the queue; the next enqueue is rejected.
        for i in 0..MAX_FREEBSD_WAITERS as u64 {
            enqueue_freebsd_waiter(QueuedFreebsdWaiter {
                id: 9_000_000 + i,
                deadline: Instant::now() + Duration::from_secs(60),
                job: Some(recording_job(Arc::clone(&records), "capped")),
            })
            .ok()
            .expect("waiter within cap must queue");
        }
        let overflow = enqueue_freebsd_waiter(QueuedFreebsdWaiter {
            id: 9_999_999,
            deadline: Instant::now() + Duration::from_secs(60),
            job: Some(recording_job(Arc::clone(&records), "overflow")),
        });
        assert!(overflow.is_err(), "waiter beyond the cap must be rejected");
        // Cleanup: drain the dummy waiters without delivering.
        FREEBSD_WAIT_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        drop(guards);
    }

    use super::FREEBSD_WAIT_QUEUE;
}
