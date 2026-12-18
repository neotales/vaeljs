//! Worker-pool helper shared by OS, unix, and facade async bindings.
//!
//! Kept out of `nss_limit` so `vael-os-facades` can dispatch coded jobs without
//! compiling the NSS permit pool.

use rquickjs::{Ctx, Result, Value};

use crate::native::{make_coded_error, throw_coded_error};

/// Error that can be rejected from a worker job with a stable code.
pub(crate) trait IntoCodedError: Send + 'static {
    fn error_code(&self) -> &'static str;
    fn error_message(&self) -> String;
}

/// Runs `work` on the Lite worker pool and resolves `convert` on the JS thread.
// Unused in freebsd-only builds (the FreeBSD Lite gate has its own
// FIFO admission queue instead of submitting straight to the pool).
#[allow(dead_code)]
pub(crate) fn run_async<'js, F, T, E>(
    ctx: &Ctx<'js>,
    system_code: &'static str,
    work: F,
    convert: impl for<'c> FnOnce(&Ctx<'c>, T) -> Result<Value<'c>> + Send + 'static,
) -> Result<Value<'js>>
where
    F: FnOnce() -> std::result::Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: IntoCodedError,
{
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut reactor = state.reactor.borrow_mut();
    let completions = reactor.completions_handle();
    let (op_id, promise) = reactor.create_promise(ctx, false, None)?;
    let job = Box::new(move || {
        let res = work();
        completions.push_resolve(
            op_id,
            Box::new(move |ctx| match res {
                Ok(val) => Ok(crate::reactor::JsOutcome::Resolve(convert(ctx, val)?)),
                Err(err) => Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                    ctx,
                    None,
                    err.error_code(),
                    &err.error_message(),
                )?)),
            }),
        );
    });
    if let Err(err) = reactor.spawn_worker(job) {
        let _ = reactor.cancel_op(op_id);
        let msg = match err {
            crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
            crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
        };
        return Err(throw_coded_error(ctx, None, system_code, msg));
    }
    Ok(promise.into_value())
}

/// Maximum concurrent gated jobs (mirrors the V8 `run_blocking_gated`
/// semaphore and the FreeBSD Lite gate).
#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
const MAX_GATED_CONCURRENT: usize = 4;
/// Maximum gated waiters in the FIFO queue (mirrors V8's 64).
#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
const MAX_GATED_WAITERS: usize = 64;

#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
static GATED_RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
struct GatedSlotGuard;

#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
impl Drop for GatedSlotGuard {
    fn drop(&mut self) {
        GATED_RUNNING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Cancel-while-queued permit slot shared between the caller's
/// deadline/reset hooks and the worker closure, under one mutex:
/// a hook can take and drop the admission slot IMMEDIATELY when
/// the deadline fires or the reactor resets while the job is still
/// queued in the worker pool (so a stale queued job never blocks
/// unrelated runtimes by holding the slot while parked in the pool
/// queue). The worker, when it eventually starts, sees
/// `cancelled`/`None` and runs no work. Once the worker claims the
/// slot (`started`), it owns the slot until work completes.
#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
struct GatedPermitSlot {
    permit: Option<GatedSlotGuard>,
    started: bool,
    cancelled: bool,
}

#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
impl GatedPermitSlot {
    fn empty() -> Self {
        Self {
            permit: None,
            started: false,
            cancelled: false,
        }
    }

    /// Stores a freshly granted slot unless a hook already
    /// cancelled this waiter (then the guard is dropped by the
    /// caller). Returns `false` when already cancelled.
    fn grant(&mut self, slot: GatedSlotGuard) -> Option<GatedSlotGuard> {
        if self.cancelled {
            return Some(slot);
        }
        self.permit = Some(slot);
        None
    }

    /// Deadline/reset hook: if the worker has not started yet,
    /// mark cancelled and take the slot out (caller drops it right
    /// away). Returns the taken slot, if any.
    fn cancel_queued(&mut self) -> Option<GatedSlotGuard> {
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
    fn claim_for_worker(&mut self) -> Option<GatedSlotGuard> {
        if self.cancelled {
            return None;
        }
        self.started = true;
        self.permit.take()
    }
}

#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
fn try_reserve_gated_slot() -> Option<GatedSlotGuard> {
    let mut current = GATED_RUNNING.load(std::sync::atomic::Ordering::SeqCst);
    loop {
        if current >= MAX_GATED_CONCURRENT {
            return None;
        }
        match GATED_RUNNING.compare_exchange_weak(
            current,
            current + 1,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::SeqCst,
        ) {
            Ok(_) => return Some(GatedSlotGuard),
            Err(observed) => current = observed,
        }
    }
}

#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
enum GatedOutcome {
    Granted(GatedSlotGuard),
    TimedOut,
    /// Reactor reset/shutdown cancelled the queued waiter.
    Cancelled,
}

#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
struct QueuedGatedWaiter {
    id: u64,
    deadline: std::time::Instant,
    job: Option<Box<dyn FnOnce(GatedOutcome) + Send>>,
}

#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
static GATED_QUEUE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::VecDeque<QueuedGatedWaiter>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::VecDeque::new()));
#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
static GATED_NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
fn take_queued_gated_waiter(id: u64) -> Option<QueuedGatedWaiter> {
    let mut queue = GATED_QUEUE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let position = queue.iter().position(|entry| entry.id == id)?;
    queue.remove(position)
}

/// Dispatches queued waiters in FIFO order while slots are free;
/// deadline-expired front waiters fail in the same pass. Deliveries
/// run after the queue lock is dropped.
#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
fn dispatch_next_gated_waiters() {
    let actions: Vec<(QueuedGatedWaiter, GatedOutcome)> = {
        let mut queue = GATED_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut actions = Vec::new();
        while let Some(deadline) = queue.front().map(|entry| entry.deadline) {
            if std::time::Instant::now() >= deadline {
                let entry = queue.pop_front().expect("front waiter present");
                actions.push((entry, GatedOutcome::TimedOut));
                continue;
            }
            match try_reserve_gated_slot() {
                Some(slot) => {
                    let entry = queue.pop_front().expect("front waiter present");
                    actions.push((entry, GatedOutcome::Granted(slot)));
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

/// Like [`run_async`], but with a bounded FIFO admission gate (4
/// running / 64 waiting, mirroring V8 `run_blocking_gated`) and an
/// enqueue-time absolute `deadline` computed by the caller at JS
/// invocation time: queueing counts against the caller's timeout,
/// the deadline stays armed until the worker ACTUALLY starts, and
/// an expired-before-start job rejects with `timeout_code` without
/// ever executing `work`. `work` receives the same absolute
/// deadline so callers can rewrite timeouts to the REMAINING
/// budget at execution start.
#[allow(clippy::too_many_arguments)]
#[cfg(all(
    any(
        feature = "vael-linux",
        feature = "vael-win32",
        feature = "vael-freebsd"
    ),
    not(target_arch = "wasm32")
))]
#[allow(dead_code)] // unused without vael-linux
pub(crate) fn run_async_gated<'js, F, T, E>(
    ctx: &Ctx<'js>,
    system_code: &'static str,
    timeout_code: &'static str,
    limit_code: &'static str,
    deadline: std::time::Instant,
    work: F,
    convert: impl for<'c> FnOnce(&Ctx<'c>, T) -> Result<Value<'c>> + Send + 'static,
) -> Result<Value<'js>>
where
    F: FnOnce(std::time::Instant) -> std::result::Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: IntoCodedError,
{
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    if std::time::Instant::now() >= deadline {
        return Err(throw_coded_error(
            ctx,
            None,
            timeout_code,
            "timed out waiting for a command slot",
        ));
    }
    let state = ctx
        .userdata::<crate::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut reactor = state.reactor.borrow_mut();
    let completions = reactor.completions_handle();
    let (op_id, promise) = reactor.create_promise(ctx, false, None)?;
    let Some((pool_shared, max_queued)) = reactor.worker_pool_shared() else {
        let _ = reactor.cancel_op(op_id);
        drop(reactor);
        return Err(throw_coded_error(
            ctx,
            None,
            system_code,
            "worker pool unavailable",
        ));
    };
    drop(reactor);

    let settled = Arc::new(AtomicBool::new(false));
    let deadline_cb_slot: Arc<std::sync::Mutex<Option<u64>>> =
        Arc::new(std::sync::Mutex::new(None));
    // Reactor-reset flag, set by the cancel hook registered below and
    // checked by the worker BEFORE `work` runs: a reset between
    // admission and worker start must never let a stale queued job
    // execute on a reused worker pool.
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel_hook_slot: Arc<std::sync::Mutex<Option<u64>>> =
        Arc::new(std::sync::Mutex::new(None));
    // Cancel-while-queued admission slot (see `GatedPermitSlot`):
    // deadline/reset hooks take and drop the granted slot from
    // here IMMEDIATELY, instead of leaving it held by a job still
    // queued in the worker pool.
    let permit_slot: Arc<std::sync::Mutex<GatedPermitSlot>> =
        Arc::new(std::sync::Mutex::new(GatedPermitSlot::empty()));
    let waiter_id = GATED_NEXT_ID.fetch_add(1, Ordering::SeqCst);

    let job_completions = Arc::clone(&completions);
    let job_pool = std::sync::Arc::clone(&pool_shared);
    let job_deadline_slot = Arc::clone(&deadline_cb_slot);
    let job_cancel_hook_slot = Arc::clone(&cancel_hook_slot);
    let job_cancelled = Arc::clone(&cancelled);
    let job_settled = Arc::clone(&settled);
    let job_permit_slot = Arc::clone(&permit_slot);
    let queued_job: Box<dyn FnOnce(GatedOutcome) + Send> = Box::new(move |outcome| match outcome {
        GatedOutcome::Granted(slot) => {
            // Park the granted slot in the shared permit slot: the
            // deadline/reset hooks can now release it immediately
            // while this job waits in the worker-pool queue. If a
            // hook already cancelled this waiter, `grant` hands the
            // guard back and it is dropped here (freeing the slot);
            // the submitted worker will see `cancelled` and settle
            // via the claim path below.
            let rejected_slot = {
                let mut state = job_permit_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.grant(slot)
            };
            // Drop the rejected slot (releasing its permit) BEFORE
            // waking the next FIFO waiter, or the next waiter can
            // never reserve the freed slot and is stranded.
            let was_rejected = rejected_slot.is_some();
            drop(rejected_slot);
            if was_rejected {
                dispatch_next_gated_waiters();
            }
            let work_completions = Arc::clone(&job_completions);
            let start_deadline_slot = Arc::clone(&job_deadline_slot);
            let start_cancel_hook_slot = Arc::clone(&job_cancel_hook_slot);
            let start_cancelled = Arc::clone(&job_cancelled);
            let start_settled = Arc::clone(&job_settled);
            let start_permit_slot = Arc::clone(&job_permit_slot);
            let job = Box::new(move || {
                let cb_id = start_deadline_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(cb_id) = cb_id {
                    work_completions.cancel_deadline_callback(cb_id);
                }
                // Worker actually starting: the cancel hook has done
                // its job (it stays armed across the pool queue so a
                // reset in between sets `cancelled`); unregister now.
                let hook_id = start_cancel_hook_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take();
                if let Some(hook_id) = hook_id {
                    work_completions.unregister_cancel_hook(hook_id);
                }
                // Claim the admission slot for worker execution
                // (see `GatedPermitSlot`): if a deadline/reset hook
                // already cancelled this job while it sat in the
                // worker-pool queue, the hook took and dropped the
                // slot there — claim yields `None`, no work runs,
                // and this branch settles the promise exactly once
                // (unless the hook already settled it as a timeout).
                let claimed = {
                    let mut state = start_permit_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    state.claim_for_worker()
                };
                let Some(slot) = claimed else {
                    if !start_settled.swap(true, Ordering::AcqRel) {
                        let cancelled_now = start_cancelled.load(Ordering::Acquire);
                        let (code, msg) = if cancelled_now {
                            (system_code, "runtime is shutting down")
                        } else {
                            (timeout_code, "timed out waiting for a command slot")
                        };
                        work_completions.push_resolve(
                            op_id,
                            Box::new(move |ctx| {
                                Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                                    ctx, None, code, msg,
                                )?))
                            }),
                        );
                    }
                    dispatch_next_gated_waiters();
                    return;
                };
                if start_settled.swap(true, Ordering::AcqRel) {
                    drop(slot);
                    dispatch_next_gated_waiters();
                    return;
                }
                let cancelled_now = start_cancelled.load(Ordering::Acquire);
                let expired_now = std::time::Instant::now() >= deadline;
                let res = if cancelled_now || expired_now {
                    None
                } else {
                    Some(work(deadline))
                };
                drop(slot);
                work_completions.push_resolve(
                    op_id,
                    Box::new(move |ctx| {
                        if cancelled_now {
                            Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                                ctx,
                                None,
                                system_code,
                                "runtime is shutting down",
                            )?))
                        } else if expired_now {
                            Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                                ctx,
                                None,
                                timeout_code,
                                "timed out waiting for a command slot",
                            )?))
                        } else {
                            match res {
                                Some(Ok(val)) => {
                                    Ok(crate::reactor::JsOutcome::Resolve(convert(ctx, val)?))
                                }
                                Some(Err(err)) => {
                                    Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                                        ctx,
                                        None,
                                        err.error_code(),
                                        &err.error_message(),
                                    )?))
                                }
                                None => Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                                    ctx,
                                    None,
                                    timeout_code,
                                    "timed out waiting for a command slot",
                                )?)),
                            }
                        }
                    }),
                );
                dispatch_next_gated_waiters();
            });
            if let Err(err) = crate::reactor::submit_worker_shared(&job_pool, max_queued, job) {
                // The job closure (which would have unregistered the
                // hook/cancelled the deadline when it ran) was dropped
                // without running: unregister/cancel BOTH here so a
                // rejected submission leaves ZERO stale reactor state.
                // The granted slot lives in the shared permit slot
                // (not the dropped closure): take and drop it NOW.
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
                    crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
                    crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
                };
                if !job_settled.swap(true, Ordering::AcqRel) {
                    job_completions.push_resolve(
                        op_id,
                        Box::new(move |ctx| {
                            Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                                ctx,
                                None,
                                system_code,
                                msg,
                            )?))
                        }),
                    );
                }
                dispatch_next_gated_waiters();
            }
        }
        GatedOutcome::TimedOut => {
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
            if !job_settled.swap(true, Ordering::AcqRel) {
                job_completions.push_resolve(
                    op_id,
                    Box::new(move |ctx| {
                        Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                            ctx,
                            None,
                            timeout_code,
                            "timed out waiting for a command slot",
                        )?))
                    }),
                );
            }
            dispatch_next_gated_waiters();
        }
        GatedOutcome::Cancelled => {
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
            if !job_settled.swap(true, Ordering::AcqRel) {
                job_completions.push_resolve(
                    op_id,
                    Box::new(move |ctx| {
                        Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                            ctx,
                            None,
                            system_code,
                            "runtime is shutting down",
                        )?))
                    }),
                );
            }
            dispatch_next_gated_waiters();
        }
    });

    // Deadline callback armed BEFORE admission: it fails the queued
    // waiter, or (once granted but not yet started) settles the
    // promise directly — exactly once via `settled`.
    {
        let cb_completions = Arc::clone(&completions);
        let cb_settled = Arc::clone(&settled);
        let cb_permit_slot = Arc::clone(&permit_slot);
        let cb_id = completions.register_deadline_callback(
            deadline,
            Box::new(move || {
                if let Some(mut entry) = take_queued_gated_waiter(waiter_id)
                    && let Some(job) = entry.job.take()
                {
                    job(GatedOutcome::TimedOut);
                    return;
                }
                // Granted but not yet started: release the admission
                // slot IMMEDIATELY (see `GatedPermitSlot`) so this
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
                            Ok(crate::reactor::JsOutcome::Reject(make_coded_error(
                                ctx,
                                None,
                                timeout_code,
                                "timed out waiting for a command slot",
                            )?))
                        }),
                    );
                }
                dispatch_next_gated_waiters();
            }),
        );
        *deadline_cb_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = cb_id;
    }

    // Reactor cancellation hook, registered BEFORE admission so it
    // stays armed across BOTH the FIFO queue and the worker-pool
    // queue: a reset removes a still-queued waiter immediately, and
    // for an already-granted job merely sets `cancelled` for the
    // worker to consume before `work` runs (see the worker start
    // above). The worker (or the rejection/timeout/cancel paths)
    // unregisters it exactly once via `cancel_hook_slot`.
    {
        let hook_cancelled = Arc::clone(&cancelled);
        let hook_permit_slot = Arc::clone(&permit_slot);
        let hook_id = completions.register_cancel_hook(Arc::new(move || {
            hook_cancelled.store(true, Ordering::Release);
            // Granted but not yet started: release the admission
            // slot IMMEDIATELY (see `GatedPermitSlot`); the queued
            // worker will claim `None` and settle as shutting down.
            let taken_slot = {
                let mut state = hook_permit_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.cancel_queued()
            };
            let had_slot = taken_slot.is_some();
            drop(taken_slot);
            if let Some(mut entry) = take_queued_gated_waiter(waiter_id)
                && let Some(job) = entry.job.take()
            {
                job(GatedOutcome::Cancelled);
            } else if had_slot {
                dispatch_next_gated_waiters();
            }
        }));
        *cancel_hook_slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = hook_id;
    }

    // Fast path: slot free and queue empty (FIFO), atomically.
    {
        let queue = GATED_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if queue.is_empty()
            && let Some(slot) = try_reserve_gated_slot()
        {
            drop(queue);
            queued_job(GatedOutcome::Granted(slot));
            return Ok(promise.into_value());
        }
    }

    let entry = QueuedGatedWaiter {
        id: waiter_id,
        deadline,
        job: Some(queued_job),
    };
    {
        let mut queue = GATED_QUEUE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if queue.len() >= MAX_GATED_WAITERS {
            drop(queue);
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
            if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
                let _ = state.reactor.borrow_mut().cancel_op(op_id);
            }
            return Err(throw_coded_error(
                ctx,
                None,
                limit_code,
                "too many commands waiting for a slot",
            ));
        }
        queue.push_back(entry);
    }
    dispatch_next_gated_waiters();
    Ok(promise.into_value())
}
