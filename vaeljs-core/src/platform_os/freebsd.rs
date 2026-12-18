//! V8 ops for `vael:freebsd/jails` and `vael:freebsd/rc`.
//!
//! Not `#![forbid(unsafe_code)]`: unsubscribing a live abort watch
//! reopens its `v8::Global` (the single `#[allow(unsafe_code)]`
//! site in `SignalWatch::unsubscribe`, sound by construction).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use deno_core::{OpState, ToV8, op2, v8};
use deno_error::JsErrorBox;
use vaeljs_std::freebsd::FreeBsdErrorCode;
use vaeljs_std::freebsd::jails::{self, JailInfo};
use vaeljs_std::freebsd::rc::{self, RcOptions, RcServiceStatus, RcVarEntry};

use super::{
    AsyncWaiterGuard, BindingError, JsInput, JsOutcome, MAX_CONCURRENT_COMMANDS, ParseV8Input,
    PermitSlot, PermitSlotDropGuard, PlatformOsState, ToV8Payload, freeze_str_array,
    freeze_str_map, freeze_val, null_obj, parse_options_v8, read_int_range, read_str_with_code,
    resolve_driver_handle, set_bool, set_i64_num, set_opt_str, set_prop, set_str, set_u64_num,
    shield_then,
};

/// FreeBSD string argument with `VAEL_FREEBSD_*` codes and the 4 MiB
/// parser cap matching Lite and `jails.d.ts` (FREEBSD-03).
struct FbsdStrArg(String);
impl ParseV8Input for FbsdStrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        read_str_with_code(
            scope,
            val,
            "argument must be a string",
            jails::MAX_JLS_JSON_BYTES,
            FreeBsdErrorCode::LimitExceeded.as_str(),
            FreeBsdErrorCode::InvalidInput.as_str(),
        )
        .map(Self)
    }
}

/// Per-verb options: `{ timeoutMs?: number, signal?: AbortSignal }`.
/// The signal is checked once before dispatch (a running subprocess
/// cannot be cancelled mid-flight); timeout expiry SIGKILLs the child
/// process group and leaves service state uncertain (FREEBSD-05).
struct RcVerbOptsArg {
    options: RcOptions,
    aborted: bool,
    /// Live abort subscription (async verbs only): set by the
    /// sealed subscribe hook's callback the moment the caller's
    /// signal aborts, so admission waiting can cancel promptly.
    watch: Option<SignalWatch>,
}
impl ParseV8Input for RcVerbOptsArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let mut options = RcOptions::default();
        // Defer brand validation until after `parse_options_v8`
        // returns: the field closure only sees a shared scope, while
        // the TryCatch-guarded getter call needs `&mut` scope.
        let mut signal_value: Option<v8::Local<'s, v8::Value>> = None;
        parse_options_v8(
            scope,
            val,
            true,
            "options must be a plain object",
            &["timeoutMs", "signal"],
            |_scope, k, v| {
                if v.is_undefined() {
                    return Ok(());
                }
                match k {
                    "timeoutMs" => {
                        let n = read_int_range(
                            _scope,
                            v,
                            0,
                            9_007_199_254_740_991,
                            "timeoutMs must be a number",
                            "timeoutMs must be a non-negative integer",
                        )?;
                        options.timeout_ms = Some(u64::try_from(n).unwrap_or(0));
                    }
                    "signal" => {
                        signal_value = Some(v);
                    }
                    _ => return Err(BindingError::Type("unknown property in RcOptions")),
                }
                Ok(())
            },
        )?;
        let aborted = match signal_value {
            Some(signal) => signal_is_aborted(scope, signal)?,
            None => false,
        };
        // Subscribe for live abort notification while waiting in
        // admission (skipped when already aborted: the caller
        // rejects immediately without ever queueing).
        let watch = match (signal_value, aborted) {
            (Some(signal), false) => Some(signal_subscribe(scope, signal)?),
            _ => None,
        };
        Ok(Self {
            options,
            aborted,
            watch,
        })
    }
}

/// Validates `val` as a genuine `AbortSignal` and returns its
/// `aborted` state by calling the sealed `signalState` hook — the
/// exact WeakMap brand check `vael:fs` uses (see `fs_intrinsics.rs`:
/// the WebGlobals installer injects
/// `value => { const state = weakMapGet(signalState, value);
///   return state === undefined ? null : { aborted: state.aborted, .. } }`
/// and the fs host stashes it on the hidden, non-configurable
/// `__vaelFsSignalStateHook` global at bootstrap).
///
/// * Proxies and non-objects are rejected outright.
/// * The hook is MANDATORY: a missing/non-function hook fails
///   closed. Unbranded receivers — including
///   `Object.create(AbortSignal.prototype)`, whose prototype chain
///   contains the genuine prototype but which has NO entry in the
///   sealed WeakMap — yield `null` and are rejected. (The public
///   `aborted` getter alone cannot distinguish them: it tolerantly
///   returns `false` for unbranded receivers.)
/// * `aborted` is read from the WeakMap state object the hook
///   returns, immune even to in-place replacement of
///   `AbortSignal.prototype.aborted`. No user getter, descriptor
///   lookup, or prototype-chain walk is performed on `val`.
fn signal_is_aborted<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    val: v8::Local<'s, v8::Value>,
) -> Result<bool, BindingError> {
    let type_err = BindingError::Type("options.signal must be an AbortSignal");
    if !val.is_object() || val.is_proxy() || val.is_array() || val.is_function() {
        return Err(type_err);
    }
    let global = scope.get_current_context().global(scope);
    let Some(hook_key) = v8::String::new(scope, "__vaelFsSignalStateHook") else {
        return Err(type_err);
    };
    let Some(hook_val) = global.get(scope, hook_key.into()) else {
        return Err(type_err);
    };
    let Ok(hook_fn) = v8::Local::<v8::Function>::try_from(hook_val) else {
        return Err(type_err);
    };
    // Call the sealed hook inside a TryCatch; any throw, a null
    // (unbranded) result, a non-object result, or a non-boolean
    // `aborted` field maps to the type error after the catch scope
    // closes. The returned state object is a fresh null-prototype
    // data object created by the hook itself.
    let outcome = {
        v8::tc_scope!(let tc, scope);
        match hook_fn.call(tc, v8::undefined(tc).into(), &[val]) {
            Some(state) if state.is_object() && !state.is_null() => {
                let Ok(state_obj) = v8::Local::<v8::Object>::try_from(state) else {
                    return Err(type_err);
                };
                let Some(aborted_key) = v8::String::new(tc, "aborted") else {
                    return Err(type_err);
                };
                match state_obj.get(tc, aborted_key.into()) {
                    Some(v) if v.is_boolean() => Some(v.boolean_value(tc)),
                    _ => None,
                }
            }
            _ => None,
        }
    };
    outcome.ok_or(type_err)
}

/// Live `AbortSignal` subscription registry: maps a watcher id to
/// the flag its V8 callback sets. The callback (created per signal
/// at parse time on the isolate thread) looks the id up in its
/// template data; removing the entry (unsubscribe / watch drop)
/// makes any late callback a no-op.
fn abort_registry() -> &'static Mutex<HashMap<u64, std::sync::Arc<AtomicBool>>> {
    static REGISTRY: std::sync::OnceLock<Mutex<HashMap<u64, std::sync::Arc<AtomicBool>>>> =
        std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

static NEXT_ABORT_WATCH_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// V8 callback invoked by the sealed subscribe hook when the
/// signal aborts (on the isolate thread, inside `abort()`).
fn abort_flag_callback(
    _scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Ok(ext) = v8::Local::<v8::External>::try_from(args.data()) else {
        return;
    };
    let id = ext.value() as usize as u64;
    if let Some(flag) = abort_registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&id)
    {
        flag.store(true, Ordering::SeqCst);
    }
}

/// A live abort subscription: `flag` flips on abort; dropping the
/// watch (or unsubscribing at completion) unregisters the callback.
pub(super) struct SignalWatch {
    flag: std::sync::Arc<AtomicBool>,
    registry_id: u64,
    unsubscribe: Option<v8::Global<v8::Function>>,
}

impl SignalWatch {
    fn flag_arc(&self) -> std::sync::Arc<AtomicBool> {
        std::sync::Arc::clone(&self.flag)
    }

    /// Removes the signal listener and the registry entry. Called
    /// from `ToV8` conversion on the isolate thread at completion
    /// (admission-completion); safe to call more than once.
    #[allow(unsafe_code)]
    fn unsubscribe(&mut self, scope: &mut v8::PinScope<'_, '_>) {
        abort_registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.registry_id);
        if let Some(unsub_global) = self.unsubscribe.take() {
            // SAFETY: the Global was created from this isolate in
            // `signal_subscribe` during this same op call and is
            // consumed here on the same isolate's thread.
            let unsub = unsafe { unsub_global.open(scope) };
            v8::tc_scope!(let tc, scope);
            let _ = unsub.call(tc, v8::undefined(tc).into(), &[]);
        }
    }
}

impl Drop for SignalWatch {
    fn drop(&mut self) {
        abort_registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.registry_id);
    }
}

/// Subscribes `flag` to `signal` through the sealed
/// `__vaelFsSignalSubscribeHook` (the same brand-checked hook the
/// fs intrinsics stash at bootstrap; it returns an unsubscribe
/// function). Fails closed with the AbortSignal type error when
/// the hook is missing or unbranded.
fn signal_subscribe<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    signal: v8::Local<'s, v8::Value>,
) -> Result<SignalWatch, BindingError> {
    let type_err = BindingError::Type("options.signal must be an AbortSignal");
    let global = scope.get_current_context().global(scope);
    let Some(hook_key) = v8::String::new(scope, "__vaelFsSignalSubscribeHook") else {
        return Err(type_err);
    };
    let Some(hook_val) = global.get(scope, hook_key.into()) else {
        return Err(type_err);
    };
    let Ok(hook_fn) = v8::Local::<v8::Function>::try_from(hook_val) else {
        return Err(type_err);
    };
    let flag = std::sync::Arc::new(AtomicBool::new(false));
    let registry_id = NEXT_ABORT_WATCH_ID.fetch_add(1, Ordering::SeqCst);
    abort_registry()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(registry_id, std::sync::Arc::clone(&flag));
    let data = v8::External::new(scope, registry_id as *mut std::ffi::c_void);
    let template = v8::FunctionTemplate::builder(abort_flag_callback)
        .data(data.into())
        .build(scope);
    let Some(callback) = template.get_function(scope) else {
        abort_registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&registry_id);
        return Err(type_err);
    };
    let outcome = {
        v8::tc_scope!(let tc, scope);
        hook_fn.call(tc, v8::undefined(tc).into(), &[signal, callback.into()])
    };
    let unsubscribe = match outcome {
        Some(value) => match v8::Local::<v8::Function>::try_from(value) {
            Ok(unsub) => Some(v8::Global::new(scope, unsub)),
            Err(_) => None,
        },
        None => None,
    };
    if unsubscribe.is_none() {
        abort_registry()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&registry_id);
        return Err(type_err);
    }
    Ok(SignalWatch {
        flag,
        registry_id,
        unsubscribe,
    })
}

/// RAII guard for an abort-polling task: dropping this guard
/// (including dropping the admission future while `select!` is
/// pending) aborts the polling task, so it can never leak and
/// spin on the flag after the waiter is gone.
struct AbortPollGuard(tokio::task::JoinHandle<()>);

impl AbortPollGuard {
    fn abort(&self) {
        self.0.abort();
    }
}

impl Drop for AbortPollGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Outcome wrapper that unsubscribes the abort watch on the
/// isolate thread during `ToV8` conversion (completion).
struct RcWatchOutcome {
    inner: JsOutcome<()>,
    watch: Option<SignalWatch>,
}

impl RcWatchOutcome {
    fn new(inner: JsOutcome<()>, watch: Option<SignalWatch>) -> Self {
        Self { inner, watch }
    }
}

impl<'a> ToV8<'a> for RcWatchOutcome {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        mut self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let out = self.inner.to_v8(scope)?;
        if let Some(watch) = self.watch.as_mut() {
            watch.unsubscribe(scope);
        }
        Ok(out)
    }
}

fn abort_outcome<T>() -> JsOutcome<T> {
    JsOutcome(Err(BindingError::coded(
        "AbortError",
        "The operation was aborted",
    )))
}

/// Process-wide async gate for FreeBSD subprocess operations: at most
/// four blocking workers run `service`/`sysrc`/`jls` at once.
fn freebsd_semaphore() -> std::sync::Arc<tokio::sync::Semaphore> {
    static SEMAPHORE: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    SEMAPHORE
        .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_COMMANDS)))
        .clone()
}

/// Bounded blocking-pool queue (see `super::POOL_QUEUE_CAP`): the
/// permit is acquired before `spawn_blocking` and held by the stub
/// closure until the pool runs and exits it.
fn freebsd_pool_queue_semaphore() -> std::sync::Arc<tokio::sync::Semaphore> {
    static SEMAPHORE: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    SEMAPHORE
        .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(super::POOL_QUEUE_CAP)))
        .clone()
}

fn default_command_deadline() -> std::time::Instant {
    std::time::Instant::now() + std::time::Duration::from_millis(rc::DEFAULT_COMMAND_TIMEOUT_MS)
}

fn verb_deadline(options: &RcOptions) -> std::time::Instant {
    let now = std::time::Instant::now();
    match options.timeout_ms {
        None => now + std::time::Duration::from_millis(rc::DEFAULT_COMMAND_TIMEOUT_MS),
        // Mirrors `RcOptions::timeout_duration`: `Some(0)` and any
        // positive value above the 24h ceiling (`MAX_TIMEOUT_MS`)
        // clamp to exactly 24h rather than being truly unbounded.
        Some(0) => now + std::time::Duration::from_millis(rc::MAX_TIMEOUT_MS),
        Some(ms) => now + std::time::Duration::from_millis(ms.min(rc::MAX_TIMEOUT_MS)),
    }
}

/// Acquires the async command semaphore (bounded by the absolute
/// `deadline`, computed once by the caller before admission) *before*
/// entering `spawn_blocking`, then moves the owned permit into the
/// blocking closure so a worker thread is never occupied while
/// merely waiting for a slot. `work` receives the same absolute
/// `deadline` (never a recomputed remaining duration, so a
/// sub-millisecond remainder can never round down to an accidental
/// long timeout downstream). The deadline stays active across BOTH
/// the admission wait AND the `spawn_blocking` execution, and a
/// live `abort_flag` (from an [`SignalWatch`] subscription) cancels
/// the wait immediately — the child is never spawned after an abort.
async fn run_freebsd_blocking<F, T, E>(
    state: Rc<RefCell<OpState>>,
    deadline: std::time::Instant,
    abort_flag: Option<std::sync::Arc<AtomicBool>>,
    work: F,
) -> JsOutcome<T>
where
    F: FnOnce(std::time::Instant) -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: Into<BindingError> + Send + 'static,
{
    // Resolve the runtime handle FIRST (ambient, else the saved
    // driver) so timer futures are created with a real runtime
    // entered — never on an ambient context without a time driver
    // (which would panic), and fail closed with a coded error when
    // no driver exists at all.
    let handle = match resolve_driver_handle(&state, FreeBsdErrorCode::System.as_str()) {
        Ok(handle) => handle,
        Err(err) => return JsOutcome(Err(err)),
    };
    if std::time::Instant::now() >= deadline {
        return JsOutcome(Err(BindingError::coded(
            FreeBsdErrorCode::Timeout.as_str(),
            "timed out waiting for a FreeBSD command slot",
        )));
    }
    if abort_flag
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::SeqCst))
    {
        return abort_outcome();
    }
    // Bounded waiter admission: the RAII guard is held across the
    // acquire await, so the count drops only when admission
    // completes or this future is dropped/cancelled — an accurate
    // cap on pending waiters (excess fails with LimitExceeded).
    static WAITING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let Some(_waiter_guard) =
        AsyncWaiterGuard::try_acquire(&WAITING, vaeljs_std::freebsd::MAX_FREEBSD_WAITERS)
    else {
        return JsOutcome(Err(BindingError::coded(
            FreeBsdErrorCode::LimitExceeded.as_str(),
            "too many FreeBSD commands waiting for a slot",
        )));
    };
    let semaphore = freebsd_semaphore();
    let acquire = {
        let _entered = handle.enter();
        tokio::time::timeout_at(
            tokio::time::Instant::from_std(deadline),
            semaphore.acquire_owned(),
        )
    };
    enum AcquireWait {
        Permit(tokio::sync::OwnedSemaphorePermit),
        TimedOut,
        Closed,
        Aborted,
    }
    let wait_outcome = if let Some(flag) = &abort_flag {
        // Poll the abort flag on a short timer and race it against
        // admission: aborting while queued cancels IMMEDIATELY.
        let notify = std::sync::Arc::new(tokio::sync::Notify::new());
        let poll_flag = std::sync::Arc::clone(flag);
        let poll_notify = std::sync::Arc::clone(&notify);
        let poll_task = AbortPollGuard(handle.spawn(async move {
            loop {
                if poll_flag.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            poll_notify.notify_one();
        }));
        tokio::select! {
            res = acquire => {
                poll_task.abort();
                match res {
                    Ok(Ok(permit)) => AcquireWait::Permit(permit),
                    Ok(Err(_)) => AcquireWait::Closed,
                    Err(_) => AcquireWait::TimedOut,
                }
            }
            _ = notify.notified() => {
                poll_task.abort();
                AcquireWait::Aborted
            }
        }
    } else {
        match acquire.await {
            Ok(Ok(permit)) => AcquireWait::Permit(permit),
            Ok(Err(_)) => AcquireWait::Closed,
            Err(_) => AcquireWait::TimedOut,
        }
    };
    let permit = match wait_outcome {
        AcquireWait::Permit(permit) => permit,
        AcquireWait::Closed => {
            return JsOutcome(Err(BindingError::coded(
                FreeBsdErrorCode::System.as_str(),
                "FreeBSD command semaphore closed",
            )));
        }
        AcquireWait::TimedOut => {
            return JsOutcome(Err(BindingError::coded(
                FreeBsdErrorCode::Timeout.as_str(),
                "timed out waiting for a FreeBSD command slot",
            )));
        }
        AcquireWait::Aborted => return abort_outcome(),
    };
    // Permit acquired: RUNNING, not waiting — drop the waiter guard
    // now so the counter reflects only queued waiters.
    drop(_waiter_guard);
    if std::time::Instant::now() >= deadline {
        return JsOutcome(Err(BindingError::coded(
            FreeBsdErrorCode::Timeout.as_str(),
            "timed out waiting for a FreeBSD command slot",
        )));
    }
    if abort_flag
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::SeqCst))
    {
        return abort_outcome();
    }
    // Cancel-while-queued permit slot (see `super::PermitSlot`):
    // the work closure (with all captures) lives INSIDE the slot,
    // so the `timeout_at` below / post-grant abort hook, on
    // expiry or abort BEFORE the worker starts, IMMEDIATELY takes
    // and drops BOTH permit and work. The worker, when it
    // eventually wakes, sees `cancelled`/`None` and runs no work.
    let permit_slot = std::sync::Arc::new(Mutex::new(PermitSlot::new(permit, work)));
    let permit_slot_worker = std::sync::Arc::clone(&permit_slot);
    // Drop guard: if THIS future is dropped while the job is queued
    // in the blocking pool, the queued slot is cancelled and its
    // permit + work released immediately (see `PermitSlotDropGuard`).
    let mut drop_guard = PermitSlotDropGuard::new(std::sync::Arc::clone(&permit_slot));
    // Clone for the worker: the outer future still needs `abort_flag`
    // for the post-grant abort race below.
    let abort_flag_worker = abort_flag.clone();
    // Bounded blocking-pool queue: acquire BEFORE submitting; the
    // stub holds the permit until the pool runs and exits it.
    // Excess fails fast, dropping permit + work via the slot.
    let pool_permit = match freebsd_pool_queue_semaphore().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            let (_claimed, permit, work) = {
                let mut slot = permit_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                slot.cancel_queued()
            };
            drop(permit);
            drop(work);
            drop_guard.disarm();
            return JsOutcome(Err(BindingError::coded(
                FreeBsdErrorCode::LimitExceeded.as_str(),
                "too many FreeBSD commands waiting for a blocking worker",
            )));
        }
    };
    let blocking = move || {
        let _pool_permit = pool_permit;
        let claimed = {
            let mut slot = permit_slot_worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            slot.claim_for_worker()
        };
        let Some((_permit, work)) = claimed else {
            return Err(BindingError::coded(
                FreeBsdErrorCode::Timeout.as_str(),
                "timed out waiting for a FreeBSD command slot",
            ));
        };
        // Final pre-spawn abort/deadline checks on the worker: an
        // abort or expiry that landed after admission but before
        // execution still never spawns the child.
        if std::time::Instant::now() >= deadline {
            return Err(BindingError::coded(
                FreeBsdErrorCode::Timeout.as_str(),
                "timed out waiting for a FreeBSD command slot",
            ));
        }
        if abort_flag_worker
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::SeqCst))
        {
            return Err(BindingError::coded(
                "AbortError",
                "The operation was aborted",
            ));
        }
        work(deadline).map_err(Into::into)
    };
    let join = handle.spawn_blocking(blocking);
    // Keep the deadline active across spawn_blocking execution: a
    // saturated blocking pool must never leave the promise pending
    // past the caller's deadline.
    let mut joined = Box::pin({
        let _entered = handle.enter();
        tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), join)
    });
    // Abort AFTER permit grant: race the execution against the
    // abort flag (polled on a short timer, like admission) so an
    // abort while the job sits QUEUED in the blocking pool cancels
    // the queued `PermitSlot` — releasing permit + work
    // immediately and settling as AbortError — instead of leaving
    // the parked job holding the slot. If the worker ALREADY
    // started (cancel claims nothing), never lie with AbortError
    // while a mutating subprocess is still running: signal the
    // child's abort flag and AWAIT the actual worker result.
    let timeout_outcome = || {
        JsOutcome(Err(BindingError::coded(
            FreeBsdErrorCode::Timeout.as_str(),
            "timed out waiting for a FreeBSD command slot",
        )))
    };
    let cancel_queued_permit = |permit_slot: &std::sync::Arc<Mutex<PermitSlot<_, _>>>| {
        let (claimed, permit, work) = {
            let mut slot = permit_slot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            slot.cancel_queued()
        };
        drop(permit);
        drop(work);
        claimed
    };
    let outcome = if let Some(flag) = &abort_flag {
        let notify = std::sync::Arc::new(tokio::sync::Notify::new());
        let poll_flag = std::sync::Arc::clone(flag);
        let poll_notify = std::sync::Arc::clone(&notify);
        let poll_task = AbortPollGuard(handle.spawn(async move {
            loop {
                if poll_flag.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
            poll_notify.notify_one();
        }));
        tokio::select! {
            res = &mut joined => {
                poll_task.abort();
                match res {
                    Err(_) => {
                        let _ = cancel_queued_permit(&permit_slot);
                        timeout_outcome()
                    }
                    Ok(Ok(res)) => JsOutcome(res),
                    Ok(Err(join_err)) => JsOutcome(Err(BindingError::coded(
                        FreeBsdErrorCode::System.as_str(),
                        format!("worker panicked: {join_err}"),
                    ))),
                }
            }
            _ = notify.notified() => {
                poll_task.abort();
                // AbortError immediately ONLY if cancelling claimed
                // the queued slot before the worker started (the
                // subprocess provably never executes).
                if cancel_queued_permit(&permit_slot) {
                    abort_outcome()
                } else {
                    // Worker already started: signal the child's
                    // abort flag/kill channel (the std layer polls
                    // it) and AWAIT the actual worker result —
                    // never AbortError while it is still running.
                    flag.store(true, Ordering::SeqCst);
                    match joined.await {
                        Err(_) => timeout_outcome(),
                        Ok(Ok(res)) => JsOutcome(res),
                        Ok(Err(join_err)) => JsOutcome(Err(BindingError::coded(
                            FreeBsdErrorCode::System.as_str(),
                            format!("worker panicked: {join_err}"),
                        ))),
                    }
                }
            }
        }
    } else {
        match joined.await {
            Err(_) => {
                let _ = cancel_queued_permit(&permit_slot);
                timeout_outcome()
            }
            Ok(Ok(res)) => JsOutcome(res),
            Ok(Err(join_err)) => JsOutcome(Err(BindingError::coded(
                FreeBsdErrorCode::System.as_str(),
                format!("worker panicked: {join_err}"),
            ))),
        }
    };
    drop_guard.disarm();
    outcome
}

struct JailIdArg(String);
impl ParseV8Input for JailIdArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_number() {
            let n = read_int_range(
                scope,
                val,
                0,
                i64::from(i32::MAX),
                "jidOrName must be a number or string",
                "numeric JID must be a non-negative 32-bit integer",
            )?;
            Ok(Self(n.to_string()))
        } else if val.is_string() {
            read_str_with_code(
                scope,
                val,
                "jidOrName must be a number or string",
                jails::MAX_JLS_JSON_BYTES,
                FreeBsdErrorCode::LimitExceeded.as_str(),
                FreeBsdErrorCode::InvalidInput.as_str(),
            )
            .map(Self)
        } else {
            Err(BindingError::Type("jidOrName must be a number or string"))
        }
    }
}

struct I32Arg(i32);
impl ParseV8Input for I32Arg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        let n = read_int_range(
            scope,
            val,
            i64::from(i32::MIN),
            i64::from(i32::MAX),
            "exitCode must be a number",
            "exitCode must be a 32-bit signed integer",
        )?;
        Ok(Self(n as i32))
    }
}

fn jail_info_to_v8<'a>(
    scope: &mut v8::PinScope<'a, '_>,
    jail: &JailInfo,
) -> v8::Local<'a, v8::Value> {
    let obj = null_obj(scope);
    set_i64_num(scope, obj, "jid", i64::from(jail.jid));
    set_str(scope, obj, "name", &jail.name);
    set_opt_str(scope, obj, "hostHostname", jail.host_hostname.as_deref());
    set_opt_str(scope, obj, "path", jail.path.as_deref());
    let ipv4 = freeze_str_array(scope, &jail.ipv4);
    set_prop(scope, obj, "ipv4", ipv4);
    let ipv6 = freeze_str_array(scope, &jail.ipv6);
    set_prop(scope, obj, "ipv6", ipv6);
    set_opt_str(scope, obj, "state", jail.state.as_deref());
    let raw = freeze_str_map(scope, &jail.raw);
    set_prop(scope, obj, "raw", raw);
    freeze_val(scope, obj)
}

impl ToV8Payload for Vec<JailInfo> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<_> = self.iter().map(|j| jail_info_to_v8(scope, j)).collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

impl ToV8Payload for Option<JailInfo> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            Some(j) => jail_info_to_v8(scope, &j),
            None => v8::null(scope).into(),
        })
    }
}

impl ToV8Payload for RcServiceStatus {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let obj = null_obj(scope);
        set_str(scope, obj, "service", &self.service);
        set_bool(scope, obj, "running", self.running);
        match self.exit_code {
            Some(code) => set_i64_num(scope, obj, "exitCode", i64::from(code)),
            None => set_prop(scope, obj, "exitCode", v8::null(scope).into()),
        }
        match self.pid {
            Some(p) => set_u64_num(scope, obj, "pid", u64::from(p)),
            None => set_prop(scope, obj, "pid", v8::null(scope).into()),
        }
        set_str(scope, obj, "output", &self.output);
        Ok(freeze_val(scope, obj))
    }
}

impl ToV8Payload for Vec<RcVarEntry> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<v8::Local<'a, v8::Value>> = self
            .into_iter()
            .map(|e| {
                let obj = null_obj(scope);
                set_str(scope, obj, "name", &e.name);
                set_str(scope, obj, "value", &e.value);
                set_opt_str(scope, obj, "defaultValue", e.default_value.as_deref());
                freeze_val(scope, obj)
            })
            .collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

// ---------- vael:freebsd/jails ----------

#[op2(fast)]
fn op_vael_freebsd_jails_is_available() -> bool {
    jails::is_available()
}

#[op2]
fn op_vael_freebsd_jails_is_jailed() -> JsOutcome<bool> {
    JsOutcome::from_res(jails::is_jailed())
}

#[op2]
fn op_vael_freebsd_jails_current_jid() -> JsOutcome<i32> {
    JsOutcome::from_res(jails::current_jid())
}

#[op2]
fn op_vael_freebsd_jails_list_sync() -> JsOutcome<Vec<JailInfo>> {
    JsOutcome::from_res(jails::list())
}

#[op2]
async fn op_vael_freebsd_jails_list(state: Rc<RefCell<OpState>>) -> JsOutcome<Vec<JailInfo>> {
    run_freebsd_blocking(state, default_command_deadline(), None, |deadline| {
        jails::list_with_deadline(deadline)
    })
    .await
}

#[op2]
fn op_vael_freebsd_jails_get_sync(#[scoped] id: JsInput<JailIdArg>) -> JsOutcome<Option<JailInfo>> {
    match id.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(JailIdArg(s)) => JsOutcome::from_res(jails::get(&s)),
    }
}

#[op2]
async fn op_vael_freebsd_jails_get(
    state: Rc<RefCell<OpState>>,
    #[scoped] id: JsInput<JailIdArg>,
) -> JsOutcome<Option<JailInfo>> {
    match id.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(JailIdArg(s)) => {
            run_freebsd_blocking(state, default_command_deadline(), None, move |deadline| {
                jails::get_with_deadline(&s, deadline)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_freebsd_jails_parse(#[scoped] text: JsInput<FbsdStrArg>) -> JsOutcome<Vec<JailInfo>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(t)) => JsOutcome::from_res(jails::parse_jls_json(&t)),
    }
}

// ---------- vael:freebsd/rc ----------

#[op2(fast)]
fn op_vael_freebsd_rc_is_available() -> bool {
    rc::is_available()
}

#[op2]
fn op_vael_freebsd_rc_list_sync() -> JsOutcome<Vec<String>> {
    JsOutcome::from_res(rc::list())
}

#[op2]
async fn op_vael_freebsd_rc_list(state: Rc<RefCell<OpState>>) -> JsOutcome<Vec<String>> {
    run_freebsd_blocking(state, default_command_deadline(), None, |deadline| {
        rc::list_with_deadline(deadline)
    })
    .await
}

#[op2]
fn op_vael_freebsd_rc_status_sync(
    #[scoped] service: JsInput<FbsdStrArg>,
) -> JsOutcome<RcServiceStatus> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => JsOutcome::from_res(rc::status(&s)),
    }
}

#[op2]
async fn op_vael_freebsd_rc_status(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<FbsdStrArg>,
) -> JsOutcome<RcServiceStatus> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => {
            run_freebsd_blocking(state, default_command_deadline(), None, move |deadline| {
                rc::status_with_deadline(&s, deadline)
            })
            .await
        }
    }
}

macro_rules! rc_void_op {
    ($sync_name:ident, $async_name:ident, $func:path, $func_with_deadline:path, $func_with_deadline_abort:path) => {
        #[op2]
        fn $sync_name(
            scope: &mut v8::PinScope<'_, '_>,
            #[scoped] service: JsInput<FbsdStrArg>,
            #[scoped] options: JsInput<RcVerbOptsArg>,
        ) -> JsOutcome<()> {
            // Scope guard: `options` was already PARSED (and its live
            // abort subscription created) by op2 before this body
            // runs, so extract the watch FIRST and always unsubscribe
            // it on the service-error path too — never drop it
            // without invoking the JS unsubscribe callback.
            let options_result = options.into_result();
            let s = match service.into_result() {
                Err(e) => {
                    if let Ok(RcVerbOptsArg { mut watch, .. }) = options_result {
                        if let Some(w) = watch.as_mut() {
                            w.unsubscribe(scope);
                        }
                    }
                    return JsOutcome(Err(e));
                }
                Ok(FbsdStrArg(v)) => v,
            };
            match options_result {
                Err(e) => JsOutcome(Err(e)),
                Ok(RcVerbOptsArg {
                    options,
                    aborted,
                    watch,
                }) => {
                    // Sync verbs block the JS thread, so no abort
                    // can fire mid-syscall: snapshot the flag once
                    // and ALWAYS unsubscribe the persistent JS
                    // callback before returning (never leak the
                    // subscription past this call).
                    let mut watch = watch;
                    if let Some(w) = watch.as_mut() {
                        w.unsubscribe(scope);
                    }
                    if aborted {
                        abort_outcome()
                    } else {
                        JsOutcome::from_res($func(&s, options))
                    }
                }
            }
        }

        #[op2]
        async fn $async_name(
            state: Rc<RefCell<OpState>>,
            #[scoped] service: JsInput<FbsdStrArg>,
            #[scoped] options: JsInput<RcVerbOptsArg>,
        ) -> RcWatchOutcome {
            // Scope guard: the live abort watch (created during
            // options parsing, after service validation in argument
            // order) must travel with EVERY outcome — including the
            // service-error return — so `RcWatchOutcome::to_v8`
            // always invokes the JS unsubscribe on the isolate.
            let options_result = options.into_result();
            let s = match service.into_result() {
                Err(e) => {
                    let watch = match options_result {
                        Ok(RcVerbOptsArg { watch, .. }) => watch,
                        Err(_) => None,
                    };
                    return RcWatchOutcome::new(JsOutcome(Err(e)), watch);
                }
                Ok(FbsdStrArg(v)) => v,
            };
            match options_result {
                Err(e) => RcWatchOutcome::new(JsOutcome(Err(e)), None),
                Ok(RcVerbOptsArg {
                    options,
                    aborted,
                    watch,
                }) => {
                    if aborted {
                        RcWatchOutcome::new(abort_outcome(), watch)
                    } else {
                        // The absolute deadline is computed once, up
                        // front (before the semaphore wait), and carried
                        // unchanged into the blocking worker and the
                        // subprocess runner. The live abort flag races
                        // the admission wait: aborting while queued
                        // cancels immediately and never spawns.
                        let blocking_flag = watch.as_ref().map(|w| w.flag_arc());
                        let work_flag = blocking_flag.clone();
                        let outcome = run_freebsd_blocking(
                            state,
                            verb_deadline(&options),
                            blocking_flag,
                            move |deadline| {
                                $func_with_deadline_abort(&s, deadline, work_flag.as_deref())
                            },
                        )
                        .await;
                        RcWatchOutcome::new(outcome, watch)
                    }
                }
            }
        }
    };
}

rc_void_op!(
    op_vael_freebsd_rc_start_sync,
    op_vael_freebsd_rc_start,
    rc::start_with_options,
    rc::start_with_deadline,
    rc::start_with_deadline_abort
);
rc_void_op!(
    op_vael_freebsd_rc_stop_sync,
    op_vael_freebsd_rc_stop,
    rc::stop_with_options,
    rc::stop_with_deadline,
    rc::stop_with_deadline_abort
);
rc_void_op!(
    op_vael_freebsd_rc_restart_sync,
    op_vael_freebsd_rc_restart,
    rc::restart_with_options,
    rc::restart_with_deadline,
    rc::restart_with_deadline_abort
);
rc_void_op!(
    op_vael_freebsd_rc_reload_sync,
    op_vael_freebsd_rc_reload,
    rc::reload_with_options,
    rc::reload_with_deadline,
    rc::reload_with_deadline_abort
);
rc_void_op!(
    op_vael_freebsd_rc_enable_sync,
    op_vael_freebsd_rc_enable,
    rc::enable_with_options,
    rc::enable_with_deadline,
    rc::enable_with_deadline_abort
);
rc_void_op!(
    op_vael_freebsd_rc_disable_sync,
    op_vael_freebsd_rc_disable,
    rc::disable_with_options,
    rc::disable_with_deadline,
    rc::disable_with_deadline_abort
);

#[op2]
fn op_vael_freebsd_rc_is_active_sync(#[scoped] service: JsInput<FbsdStrArg>) -> JsOutcome<bool> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => JsOutcome::from_res(rc::is_active(&s)),
    }
}

#[op2]
async fn op_vael_freebsd_rc_is_active(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<FbsdStrArg>,
) -> JsOutcome<bool> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => {
            run_freebsd_blocking(state, default_command_deadline(), None, move |deadline| {
                rc::is_active_with_deadline(&s, deadline)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_freebsd_rc_is_enabled_sync(#[scoped] service: JsInput<FbsdStrArg>) -> JsOutcome<bool> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => JsOutcome::from_res(rc::is_enabled(&s)),
    }
}

#[op2]
async fn op_vael_freebsd_rc_is_enabled(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<FbsdStrArg>,
) -> JsOutcome<bool> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => {
            run_freebsd_blocking(state, default_command_deadline(), None, move |deadline| {
                rc::is_enabled_with_deadline(&s, deadline)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_freebsd_rc_rcvar_sync(
    #[scoped] service: JsInput<FbsdStrArg>,
) -> JsOutcome<Vec<RcVarEntry>> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => JsOutcome::from_res(rc::rcvar(&s)),
    }
}

#[op2]
async fn op_vael_freebsd_rc_rcvar(
    state: Rc<RefCell<OpState>>,
    #[scoped] service: JsInput<FbsdStrArg>,
) -> JsOutcome<Vec<RcVarEntry>> {
    match service.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => {
            run_freebsd_blocking(state, default_command_deadline(), None, move |deadline| {
                rc::rcvar_with_deadline(&s, deadline)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_freebsd_rc_get_sysrc_sync(
    #[scoped] key: JsInput<FbsdStrArg>,
) -> JsOutcome<Option<String>> {
    match key.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(k)) => JsOutcome::from_res(rc::get_sysrc(&k)),
    }
}

#[op2]
async fn op_vael_freebsd_rc_get_sysrc(
    state: Rc<RefCell<OpState>>,
    #[scoped] key: JsInput<FbsdStrArg>,
) -> JsOutcome<Option<String>> {
    match key.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(k)) => {
            run_freebsd_blocking(state, default_command_deadline(), None, move |deadline| {
                rc::get_sysrc_with_deadline(&k, deadline)
            })
            .await
        }
    }
}

#[op2]
fn op_vael_freebsd_rc_set_sysrc_sync(
    #[scoped] key: JsInput<FbsdStrArg>,
    #[scoped] value: JsInput<FbsdStrArg>,
) -> JsOutcome<()> {
    let k = match key.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => s,
    };
    let v = match value.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => s,
    };
    JsOutcome::from_res(rc::set_sysrc(&k, &v))
}

#[op2]
async fn op_vael_freebsd_rc_set_sysrc(
    state: Rc<RefCell<OpState>>,
    #[scoped] key: JsInput<FbsdStrArg>,
    #[scoped] value: JsInput<FbsdStrArg>,
) -> JsOutcome<()> {
    let k = match key.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => s,
    };
    let v = match value.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(FbsdStrArg(s)) => s,
    };
    run_freebsd_blocking(state, default_command_deadline(), None, move |deadline| {
        rc::set_sysrc_with_deadline(&k, &v, deadline)
    })
    .await
}

#[op2]
fn op_vael_freebsd_rc_parse_list(#[scoped] text: JsInput<FbsdStrArg>) -> JsOutcome<Vec<String>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(t)) => JsOutcome(Ok(rc::parse_service_list(&t))),
    }
}

#[op2]
fn op_vael_freebsd_rc_parse_status(
    #[scoped] service: JsInput<FbsdStrArg>,
    #[scoped] exit_code: JsInput<I32Arg>,
    #[scoped] stdout: JsInput<FbsdStrArg>,
    #[scoped] stderr: JsInput<FbsdStrArg>,
) -> JsOutcome<RcServiceStatus> {
    let s = match service.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(FbsdStrArg(v)) => v,
    };
    let ec = match exit_code.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(I32Arg(v)) => v,
    };
    let out = match stdout.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(FbsdStrArg(v)) => v,
    };
    let err = match stderr.into_result() {
        Err(e) => return JsOutcome(Err(e)),
        Ok(FbsdStrArg(v)) => v,
    };
    JsOutcome(Ok(rc::parse_service_status(&s, ec, &out, &err)))
}

#[op2]
fn op_vael_freebsd_rc_parse_rcvar(
    #[scoped] text: JsInput<FbsdStrArg>,
) -> JsOutcome<Vec<RcVarEntry>> {
    match text.into_result() {
        Err(e) => JsOutcome(Err(e)),
        Ok(FbsdStrArg(t)) => JsOutcome::from_res(rc::parse_rcvar(&t)),
    }
}

deno_core::extension!(
    vaeljs_freebsd,
    ops = [
        op_vael_freebsd_jails_is_available,
        op_vael_freebsd_jails_is_jailed,
        op_vael_freebsd_jails_current_jid,
        op_vael_freebsd_jails_list_sync,
        op_vael_freebsd_jails_list,
        op_vael_freebsd_jails_get_sync,
        op_vael_freebsd_jails_get,
        op_vael_freebsd_jails_parse,
        op_vael_freebsd_rc_is_available,
        op_vael_freebsd_rc_list_sync,
        op_vael_freebsd_rc_list,
        op_vael_freebsd_rc_status_sync,
        op_vael_freebsd_rc_status,
        op_vael_freebsd_rc_start_sync,
        op_vael_freebsd_rc_start,
        op_vael_freebsd_rc_stop_sync,
        op_vael_freebsd_rc_stop,
        op_vael_freebsd_rc_restart_sync,
        op_vael_freebsd_rc_restart,
        op_vael_freebsd_rc_reload_sync,
        op_vael_freebsd_rc_reload,
        op_vael_freebsd_rc_enable_sync,
        op_vael_freebsd_rc_enable,
        op_vael_freebsd_rc_disable_sync,
        op_vael_freebsd_rc_disable,
        op_vael_freebsd_rc_is_active_sync,
        op_vael_freebsd_rc_is_active,
        op_vael_freebsd_rc_is_enabled_sync,
        op_vael_freebsd_rc_is_enabled,
        op_vael_freebsd_rc_rcvar_sync,
        op_vael_freebsd_rc_rcvar,
        op_vael_freebsd_rc_get_sysrc_sync,
        op_vael_freebsd_rc_get_sysrc,
        op_vael_freebsd_rc_set_sysrc_sync,
        op_vael_freebsd_rc_set_sysrc,
        op_vael_freebsd_rc_parse_list,
        op_vael_freebsd_rc_parse_status,
        op_vael_freebsd_rc_parse_rcvar,
    ],
    state = |state| {
        state.put(PlatformOsState::capture());
    },
    docs = "FreeBSD host & parser ops behind `vael:freebsd/jails` and `vael:freebsd/rc`."
);
