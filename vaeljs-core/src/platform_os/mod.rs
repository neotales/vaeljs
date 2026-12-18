//! Shared V8 binding helpers and submodule registry for Wave 4 platform OS
//! extensions (`vael:unix/*`, `vael:linux/*`, `vael:darwin/*`,
//! `vael:freebsd/*`, `vael:os/keyring`, `vael:os/service`).
//!
//! All pure-Rust parsing, validation, and host integrations live in
//! [`vaeljs_std`]. This module strictly validates V8 inputs (rejecting
//! `Proxy`, `Function`, `Array`, non-plain prototypes, accessors, symbol keys,
//! and detached/`SharedArrayBuffer` views), dispatches async operations onto
//! `tokio::task::spawn_blocking`, and converts results cleanly to JS outcomes.

// `deny` (not `forbid`) so the single sound `Global::open` site in
// `freebsd.rs` (abort-watch unsubscribe) can locally `allow`;
// every submodule file keeps its own `#![forbid(unsafe_code)]`.
#![deny(unsafe_code)]

use std::cell::RefCell;
use std::rc::Rc;

use deno_core::{FromV8, OpState, ToV8, v8};
use deno_error::JsErrorBox;

#[cfg(feature = "vael-darwin")]
pub(crate) mod darwin;
#[cfg(feature = "vael-darwin-plist")]
pub(crate) mod darwin_plist;
#[cfg(feature = "vael-freebsd")]
pub(crate) mod freebsd;
#[cfg(feature = "vael-linux")]
pub(crate) mod linux;
#[cfg(feature = "vael-os-facades")]
pub(crate) mod os_facades;
#[cfg(all(feature = "vael-unix", not(target_arch = "wasm32")))]
pub(crate) mod unix;

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-freebsd"
))]
pub(crate) const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
// Exact consumer union: `linux.rs`, `darwin.rs`, `darwin_plist.rs`, and
// `os_facades.rs` read string arguments through this cap directly (the
// FreeBSD and Unix bindings use their own coded/limit variants, and the
// shared `StrArg` below is gated to the same consumers), so freebsd- or
// unix-only builds must not compile the constant at all — it would be
// dead code under `-D warnings`.
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-os-facades"
))]
pub(crate) const MAX_STRING_ARG_BYTES: usize = 2 * 1024 * 1024;
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) const MAX_SECRET_ARG_BYTES: usize = 1024 * 1024;

pub(crate) struct PlatformOsState {
    pub(crate) driver: Option<tokio::runtime::Handle>,
}

impl PlatformOsState {
    pub(crate) fn capture() -> Self {
        Self {
            driver: tokio::runtime::Handle::try_current().ok(),
        }
    }
}

#[derive(Debug)]
pub(crate) enum BindingError {
    Type(&'static str),
    Range(&'static str),
    Coded { code: &'static str, message: String },
}

impl BindingError {
    pub(crate) fn coded(code: &'static str, message: impl Into<String>) -> Self {
        Self::Coded {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn error_parts(&self) -> (&'static str, Option<&'static str>, String) {
        match self {
            Self::Type(msg) => ("TypeError", None, (*msg).to_owned()),
            Self::Range(msg) => ("RangeError", None, (*msg).to_owned()),
            Self::Coded { code, message } => ("Error", Some(*code), message.clone()),
        }
    }
}

#[cfg(feature = "vael-unix")]
impl From<vaeljs_std::unix::UnixError> for BindingError {
    fn from(err: vaeljs_std::unix::UnixError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "vael-linux")]
impl From<vaeljs_std::linux::LinuxError> for BindingError {
    fn from(err: vaeljs_std::linux::LinuxError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "vael-darwin")]
impl From<vaeljs_std::darwin::DarwinError> for BindingError {
    fn from(err: vaeljs_std::darwin::DarwinError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "vael-freebsd")]
impl From<vaeljs_std::freebsd::FreeBsdError> for BindingError {
    fn from(err: vaeljs_std::freebsd::FreeBsdError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "vael-os-facades")]
impl From<vaeljs_std::os_facades::keyring::KeyringError> for BindingError {
    fn from(err: vaeljs_std::os_facades::keyring::KeyringError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[cfg(feature = "vael-os-facades")]
impl From<vaeljs_std::os_facades::service::ServiceError> for BindingError {
    fn from(err: vaeljs_std::os_facades::service::ServiceError) -> Self {
        Self::Coded {
            code: err.code().as_str(),
            message: err.to_string(),
        }
    }
}

#[allow(dead_code)] // unused in freebsd-only builds (semaphore-gated runner)
pub(crate) async fn run_blocking<F, T, E>(
    state: Rc<RefCell<OpState>>,
    system_code: &'static str,
    work: F,
) -> JsOutcome<T>
where
    F: FnOnce() -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: Into<BindingError> + Send + 'static,
{
    let handle = if tokio::runtime::Handle::try_current().is_ok() {
        tokio::task::spawn_blocking(work)
    } else {
        let driver = state
            .borrow()
            .try_borrow::<PlatformOsState>()
            .and_then(|s| s.driver.clone());
        match driver {
            Some(driver) => driver.spawn_blocking(work),
            None => {
                return JsOutcome(Err(BindingError::coded(
                    system_code,
                    "async OS operation requires a Tokio runtime",
                )));
            }
        }
    };
    match handle.await {
        Ok(res) => JsOutcome(res.map_err(Into::into)),
        Err(join_err) => JsOutcome(Err(BindingError::coded(
            system_code,
            format!("worker panicked: {join_err}"),
        ))),
    }
}

/// RAII waiter-count guard: incremented on admission to a bounded
/// async queue and decremented when dropped. Held ONLY across the
/// semaphore-acquire `await` (dropped immediately once the permit is
/// acquired, or on error/future-drop while still waiting), so the
/// count accurately reflects QUEUED waiters — in-flight jobs holding
/// permits never shrink the advertised queue capacity.
pub(crate) struct AsyncWaiterGuard {
    counter: &'static std::sync::atomic::AtomicUsize,
}

impl AsyncWaiterGuard {
    pub(crate) fn try_acquire(
        counter: &'static std::sync::atomic::AtomicUsize,
        cap: usize,
    ) -> Option<Self> {
        use std::sync::atomic::Ordering;
        let waiting_now = counter.fetch_add(1, Ordering::SeqCst) + 1;
        if waiting_now > cap {
            counter.fetch_sub(1, Ordering::SeqCst);
            None
        } else {
            Some(Self { counter })
        }
    }
}

impl Drop for AsyncWaiterGuard {
    fn drop(&mut self) {
        self.counter
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Resolves the Tokio handle for async ops WITHOUT ever calling
/// timer APIs on an ambient runtime that may lack a time driver:
/// the driver captured into [`PlatformOsState`] at extension setup
/// (the runtime's known timer-enabled handle) FIRST, else the
/// current handle if present, else a coded error (never a panic
/// from `tokio::time` on a timerless ambient runtime).
pub(crate) fn resolve_driver_handle(
    state: &Rc<RefCell<OpState>>,
    system_code: &'static str,
) -> Result<tokio::runtime::Handle, BindingError> {
    let driver = state
        .borrow()
        .try_borrow::<PlatformOsState>()
        .and_then(|s| s.driver.clone());
    if let Some(driver) = driver {
        return Ok(driver);
    }
    if let Ok(current) = tokio::runtime::Handle::try_current() {
        return Ok(current);
    }
    Err(BindingError::coded(
        system_code,
        "async OS operation requires a Tokio runtime",
    ))
}

/// Cancel-while-queued permit slot shared between the caller's
/// timeout hook and the blocking worker closure, under one mutex:
/// the caller can take and drop the permit IMMEDIATELY when its
/// deadline fires while the job is still queued in the blocking
/// pool (so unrelated runtimes are never blocked by a stale queued
/// job holding the process-wide permit), and the worker — whenever
/// it eventually starts — sees `cancelled`/`None` and returns
/// without running work. Once the worker claims the slot
/// (`started`), it owns the permit until work completes and a
/// late timeout cannot take it away.
///
/// The `FnOnce` work closure (with ALL its captured arguments)
/// lives INSIDE the slot alongside the admission permit:
/// cancelling a queued slot takes BOTH out under the lock and the
/// caller drops them immediately outside the lock, so cancelled
/// submissions never retain their captures while parked in a
/// stalled blocking pool.
pub(crate) struct PermitSlot<P, W> {
    permit: Option<P>,
    work: Option<W>,
    started: bool,
    cancelled: bool,
}

impl<P, W> PermitSlot<P, W> {
    pub(crate) fn new(permit: P, work: W) -> Self {
        Self {
            permit: Some(permit),
            work: Some(work),
            started: false,
            cancelled: false,
        }
    }

    /// Timeout/reset hook: if the worker has not started yet, mark
    /// cancelled and take BOTH the permit and the work closure out
    /// (the caller drops both right away, outside the lock).
    /// Returns `(false, None, None)` once the worker has started —
    /// the caller must then NOT claim the work was cancelled
    /// before execution. Otherwise returns `(true, permit, work)`.
    pub(crate) fn cancel_queued(&mut self) -> (bool, Option<P>, Option<W>) {
        if self.started {
            return (false, None, None);
        }
        self.cancelled = true;
        (true, self.permit.take(), self.work.take())
    }

    /// Worker start: if already cancelled, returns `None` (the hook
    /// took permit + work) and the worker runs no work; otherwise
    /// marks `started` and hands `(permit, work)` to the worker,
    /// which holds the permit until work completes.
    pub(crate) fn claim_for_worker(&mut self) -> Option<(P, W)> {
        if self.cancelled {
            return None;
        }
        self.started = true;
        match (self.permit.take(), self.work.take()) {
            (Some(permit), Some(work)) => Some((permit, work)),
            // Unreachable by construction (both are `Some` until
            // claim/cancel); never hand out a half-claimed slot.
            _ => None,
        }
    }
}

/// RAII drop guard holding a clone of a [`PermitSlot`] arc: if the
/// future owning the operation is dropped while the job is still
/// queued in the blocking pool (promise cancelled, runtime task
/// aborted, ...), `Drop` immediately cancels the queued slot —
/// taking and dropping the permit BEFORE the worker starts, so a
/// dropped future never retains the permit while parked in the
/// pool queue and the late worker runs no work. Disarmed once the
/// operation completes normally (the timeout hook already ran, or
/// the worker claimed the permit: `cancel_queued` is then a no-op
/// via `started`).
pub(crate) struct PermitSlotDropGuard<P, W> {
    slot: std::sync::Arc<std::sync::Mutex<PermitSlot<P, W>>>,
    armed: bool,
}

impl<P, W> PermitSlotDropGuard<P, W> {
    pub(crate) fn new(slot: std::sync::Arc<std::sync::Mutex<PermitSlot<P, W>>>) -> Self {
        Self { slot, armed: true }
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl<P, W> Drop for PermitSlotDropGuard<P, W> {
    fn drop(&mut self) {
        if self.armed {
            let (_claimed, permit, work) = {
                let mut slot = self
                    .slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                slot.cancel_queued()
            };
            // Drop BOTH the admission permit AND the queued work
            // closure (with all its captures) outside the lock.
            drop(permit);
            drop(work);
        }
    }
}

/// Maximum concurrent admitted operations, and the separate cap
/// on submissions parked in (or running from) Tokio's blocking
/// pool: the pool-queue permit is acquired BEFORE `spawn_blocking`
/// and held by the stub closure until the pool actually runs and
/// exits it, so even a completely stalled pool can never
/// accumulate unbounded cancelled submissions — excess callers
/// fail fast and drop their work instead of submitting.
pub(crate) const MAX_CONCURRENT_COMMANDS: usize = 4;
pub(crate) const POOL_QUEUE_CAP: usize = MAX_CONCURRENT_COMMANDS * 2;

fn pool_queue_semaphore() -> std::sync::Arc<tokio::sync::Semaphore> {
    static SEMAPHORE: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    SEMAPHORE
        .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(POOL_QUEUE_CAP)))
        .clone()
}

/// Bounded async admission + execution on the blocking pool:
/// at most 4 operations run at once, at most 64 wait for a slot
/// (excess fails immediately with `limit_code`), and the caller's
/// absolute `deadline` — computed at JS call time BEFORE enqueue —
/// bounds BOTH the slot wait AND the blocking execution (queueing
/// counts against the caller's timeout). `work` receives the same
/// absolute deadline so the std layer can hand the REMAINING time
/// to its own cancellable operations. Timer futures are created
/// with the resolved handle entered, so they never depend on an
/// ambient runtime context.
#[allow(dead_code)] // unused in builds without a gated caller
pub(crate) async fn run_blocking_gated<F, T, E>(
    state: Rc<RefCell<OpState>>,
    system_code: &'static str,
    timeout_code: &'static str,
    limit_code: &'static str,
    deadline: std::time::Instant,
    work: F,
) -> JsOutcome<T>
where
    F: FnOnce(std::time::Instant) -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: Into<BindingError> + Send + 'static,
{
    fn linux_semaphore() -> std::sync::Arc<tokio::sync::Semaphore> {
        static SEMAPHORE: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
            std::sync::OnceLock::new();
        SEMAPHORE
            .get_or_init(|| {
                std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_COMMANDS))
            })
            .clone()
    }
    static WAITING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    let handle = match resolve_driver_handle(&state, system_code) {
        Ok(handle) => handle,
        Err(err) => return JsOutcome(Err(err)),
    };
    if std::time::Instant::now() >= deadline {
        return JsOutcome(Err(BindingError::coded(
            timeout_code,
            "timed out waiting for a command slot",
        )));
    }
    // RAII guard held across the acquire await below.
    let Some(_waiter_guard) = AsyncWaiterGuard::try_acquire(&WAITING, 64) else {
        return JsOutcome(Err(BindingError::coded(
            limit_code,
            "too many commands waiting for a slot",
        )));
    };
    let semaphore = linux_semaphore();
    let acquire = {
        let _entered = handle.enter();
        tokio::time::timeout_at(
            tokio::time::Instant::from_std(deadline),
            semaphore.acquire_owned(),
        )
    };
    let permit = match acquire.await {
        Ok(Ok(permit)) => permit,
        Ok(Err(_)) => {
            return JsOutcome(Err(BindingError::coded(
                system_code,
                "command semaphore closed",
            )));
        }
        Err(_) => {
            return JsOutcome(Err(BindingError::coded(
                timeout_code,
                "timed out waiting for a command slot",
            )));
        }
    };
    // Permit acquired: this operation is RUNNING, not waiting.
    // Drop the waiter guard NOW so the waiter counter reflects only
    // queued waiters and never shrinks the advertised queue
    // capacity by the count of in-flight jobs.
    drop(_waiter_guard);
    if std::time::Instant::now() >= deadline {
        return JsOutcome(Err(BindingError::coded(
            timeout_code,
            "timed out waiting for a command slot",
        )));
    }
    // Cancel-while-queued permit slot (see `PermitSlot`): the work
    // closure lives INSIDE the slot, so the `timeout_at` below, on
    // expiry, IMMEDIATELY takes and drops BOTH the permit and the
    // closure (with all captures) when the worker has not started
    // yet. When the worker eventually wakes it sees
    // `cancelled`/`None` and returns Timeout without executing
    // stale work.
    let permit_slot = std::sync::Arc::new(std::sync::Mutex::new(PermitSlot::new(permit, work)));
    let permit_slot_worker = std::sync::Arc::clone(&permit_slot);
    // Drop guard: if THIS future is dropped while awaiting the
    // blocking pool, the queued slot is cancelled and its permit +
    // work are released immediately (see `PermitSlotDropGuard`).
    let mut drop_guard = PermitSlotDropGuard::new(std::sync::Arc::clone(&permit_slot));
    // Bounded blocking-pool queue: acquire the pool-queue permit
    // BEFORE submitting; the tiny stub below holds it until the
    // pool actually runs and exits the stub. Excess submissions
    // fail fast (dropping permit + work via the slot) instead of
    // accumulating unboundedly in a stalled pool queue.
    let pool_permit = match pool_queue_semaphore().try_acquire_owned() {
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
                limit_code,
                "too many commands waiting for a blocking worker",
            )));
        }
    };
    let blocking = move || -> Result<T, BindingError> {
        // Held until this stub exits: bounds queued+running pool
        // submissions process-wide even if the pool stalls.
        let _pool_permit = pool_permit;
        let claimed = {
            let mut slot = permit_slot_worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            slot.claim_for_worker()
        };
        let Some((_permit, work)) = claimed else {
            return Err(BindingError::coded(
                timeout_code,
                "timed out waiting for a command slot",
            ));
        };
        // Recheck the deadline INSIDE the worker, right before the
        // job starts: a saturated blocking pool may have queued
        // this closure past its deadline, and an expired budget
        // must fail with Timeout here instead of executing (or
        // being rewritten to a `0` "unbounded" downstream).
        if std::time::Instant::now() >= deadline {
            return Err(BindingError::coded(
                timeout_code,
                "timed out waiting for a command slot",
            ));
        }
        work(deadline).map_err(Into::into)
    };
    let join = handle.spawn_blocking(blocking);
    // Keep the deadline active across spawn_blocking execution
    // too: a saturated blocking pool must never leave the promise
    // pending past the caller's deadline.
    let joined = {
        let _entered = handle.enter();
        tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), join)
    };
    let outcome = match joined.await {
        Err(_) => {
            // Release permit + work NOW (only if the worker has not
            // started): never hold them while parked in the pool queue.
            let (_claimed, permit, work) = {
                let mut slot = permit_slot
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                slot.cancel_queued()
            };
            drop(permit);
            drop(work);
            JsOutcome(Err(BindingError::coded(
                timeout_code,
                "timed out waiting for a command slot",
            )))
        }
        Ok(Ok(res)) => JsOutcome(res),
        Ok(Err(join_err)) => JsOutcome(Err(BindingError::coded(
            system_code,
            format!("worker panicked: {join_err}"),
        ))),
    };
    // Operation completed: the drop guard must not cancel a slot
    // whose worker already claimed (or finished with) the permit.
    drop_guard.disarm();
    outcome
}

pub(crate) trait ToV8Payload {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError>;
}

pub(crate) struct JsOutcome<T>(pub(crate) Result<T, BindingError>);

impl<T> JsOutcome<T> {
    #[cfg(any(
        feature = "vael-linux",
        feature = "vael-darwin",
        feature = "vael-freebsd",
        feature = "vael-unix",
        feature = "vael-os-facades"
    ))]
    pub(crate) fn from_res<E: Into<BindingError>>(res: Result<T, E>) -> Self {
        Self(res.map_err(Into::into))
    }
}

impl<'a, T: ToV8Payload> ToV8<'a> for JsOutcome<T> {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let out = null_obj(scope);
        match self.0 {
            Ok(payload) => match payload.to_v8_payload(scope) {
                Ok(val) => {
                    set_bool(scope, out, "ok", true);
                    set_prop(scope, out, "value", val);
                    Ok(out.into())
                }
                Err(err) => {
                    let (name, code, msg) = err.error_parts();
                    set_bool(scope, out, "ok", false);
                    set_str(scope, out, "name", name);
                    if let Some(code) = code {
                        set_str(scope, out, "code", code);
                    }
                    set_str(scope, out, "message", &msg);
                    Ok(out.into())
                }
            },
            Err(err) => {
                let (name, code, msg) = err.error_parts();
                set_bool(scope, out, "ok", false);
                set_str(scope, out, "name", name);
                if let Some(code) = code {
                    set_str(scope, out, "code", code);
                }
                set_str(scope, out, "message", &msg);
                Ok(out.into())
            }
        }
    }
}

impl ToV8Payload for () {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(v8::undefined(scope).into())
    }
}

impl ToV8Payload for bool {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(v8::Boolean::new(scope, self).into())
    }
}

#[cfg(any(feature = "vael-unix", feature = "vael-freebsd"))]
impl ToV8Payload for i32 {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(v8::Number::new(scope, f64::from(self)).into())
    }
}

#[cfg(feature = "vael-unix")]
impl ToV8Payload for u32 {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(v8::Number::new(scope, f64::from(self)).into())
    }
}

#[cfg(feature = "vael-unix")]
impl ToV8Payload for Vec<u32> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        let elems: Vec<v8::Local<'a, v8::Value>> = self
            .into_iter()
            .map(|n| v8::Number::new(scope, f64::from(n)).into())
            .collect();
        let arr = v8::Array::new_with_elements(scope, &elems);
        shield_then(scope, arr.into());
        let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
        Ok(arr.into())
    }
}

#[cfg(feature = "vael-linux")]
impl ToV8Payload for Option<u64> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            Some(v) => v8::Number::new(scope, v as f64).into(),
            None => v8::null(scope).into(),
        })
    }
}

#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
impl ToV8Payload for String {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        // Allocation failure is an explicit error, never a silently
        // substituted empty string.
        v8::String::new(scope, &self)
            .map(Into::into)
            .ok_or_else(|| {
                BindingError::coded(
                    vaeljs_std::darwin::DarwinErrorCode::System.as_str(),
                    "failed to allocate string",
                )
            })
    }
}

#[cfg(any(feature = "vael-freebsd", feature = "vael-unix"))]
impl ToV8Payload for Option<String> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            Some(s) => v8::String::new(scope, &s)
                .map(Into::into)
                .unwrap_or_else(|| v8::String::empty(scope).into()),
            None => v8::null(scope).into(),
        })
    }
}

impl ToV8Payload for Vec<String> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(freeze_str_array(scope, &self))
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
impl ToV8Payload for Option<zeroize::Zeroizing<Vec<u8>>> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        match self {
            None => Ok(v8::null(scope).into()),
            // `Zeroizing` ownership stays intact until the bytes are
            // copied into the backing store; the source buffer is then
            // scrubbed on drop (no unscrubbed intermediate allocation).
            Some(bytes) => zeroizing_bytes_to_v8(scope, bytes),
        }
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
impl ToV8Payload for Option<zeroize::Zeroizing<String>> {
    fn to_v8_payload<'a>(
        self,
        scope: &mut v8::PinScope<'a, '_>,
    ) -> Result<v8::Local<'a, v8::Value>, BindingError> {
        Ok(match self {
            None => v8::null(scope).into(),
            Some(s) => v8::String::new(scope, &s)
                .map(Into::into)
                .unwrap_or_else(|| v8::String::empty(scope).into()),
        })
    }
}

pub(crate) trait ParseV8Input: Sized {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError>;
}

pub(crate) struct JsInput<T>(pub(crate) Result<T, BindingError>);

impl<T> JsInput<T> {
    pub(crate) fn into_result(self) -> Result<T, BindingError> {
        self.0
    }
}

impl<'a, T: ParseV8Input> FromV8<'a> for JsInput<T> {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(T::parse_v8(scope, value)))
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
#[allow(dead_code)] // unused in linux-only builds (linux.rs has coded variants)
pub(crate) struct StrArg(pub(crate) String);
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
impl ParseV8Input for StrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        read_str(
            scope,
            val,
            "argument must be a string",
            MAX_STRING_ARG_BYTES,
        )
        .map(Self)
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
#[allow(dead_code)]
pub(crate) struct OptStrArg(pub(crate) Option<String>);
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
impl ParseV8Input for OptStrArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        read_opt_str(
            scope,
            val,
            "argument must be a string",
            MAX_STRING_ARG_BYTES,
        )
        .map(Self)
    }
}

#[cfg(any(feature = "vael-linux", feature = "vael-os-facades"))]
#[allow(dead_code)]
pub(crate) struct SecretBytesArg(pub(crate) zeroize::Zeroizing<Vec<u8>>);
#[cfg(any(feature = "vael-linux", feature = "vael-os-facades"))]
impl ParseV8Input for SecretBytesArg {
    fn parse_v8<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        val: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        if val.is_string() {
            let s = read_str(
                scope,
                val,
                "secret must be a string or Uint8Array",
                MAX_SECRET_ARG_BYTES,
            )?;
            return Ok(Self(zeroize::Zeroizing::new(s.into_bytes())));
        }
        read_uint8_array(
            scope,
            val,
            "secret must be a string or Uint8Array",
            MAX_SECRET_ARG_BYTES,
        )
        .map(|b| Self(zeroize::Zeroizing::new(b)))
    }
}

pub(crate) fn null_obj<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let proto = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, proto.into(), &[], &[])
}

pub(crate) fn set_prop<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: v8::Local<'s, v8::Value>,
) {
    if let Some(k) = v8::String::new(scope, key) {
        obj.create_data_property(scope, k.into(), val);
    }
}

/// Fallible property insertion for the Darwin bindings: both key
/// allocation (`v8::String::new`) and insertion
/// (`create_data_property`) failures are explicit errors, never
/// silently discarded.
#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
pub(crate) fn set_prop_checked<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: v8::Local<'s, v8::Value>,
) -> Result<(), BindingError> {
    let k = v8::String::new(scope, key).ok_or_else(|| {
        BindingError::coded(
            vaeljs_std::darwin::DarwinErrorCode::System.as_str(),
            "failed to allocate property key",
        )
    })?;
    if !obj
        .create_data_property(scope, k.into(), val)
        .unwrap_or(false)
    {
        return Err(BindingError::coded(
            vaeljs_std::darwin::DarwinErrorCode::System.as_str(),
            "failed to create data property",
        ));
    }
    Ok(())
}

#[cfg(feature = "vael-darwin")]
pub(crate) fn set_str_checked<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: &str,
) -> Result<(), BindingError> {
    let v = v8::String::new(scope, val).ok_or_else(|| {
        BindingError::coded(
            vaeljs_std::darwin::DarwinErrorCode::System.as_str(),
            "failed to allocate string",
        )
    })?;
    set_prop_checked(scope, obj, key, v.into())
}

#[cfg(feature = "vael-darwin")]
pub(crate) fn set_opt_str_checked<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<&str>,
) -> Result<(), BindingError> {
    match val {
        Some(s) => set_str_checked(scope, obj, key, s),
        None => set_prop_checked(scope, obj, key, v8::null(scope).into()),
    }
}

#[cfg(feature = "vael-darwin")]
pub(crate) fn set_u64_num_checked<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: u64,
) -> Result<(), BindingError> {
    let v = v8::Number::new(scope, val as f64).into();
    set_prop_checked(scope, obj, key, v)
}

#[cfg(feature = "vael-darwin")]
pub(crate) fn set_i64_num_checked<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: i64,
) -> Result<(), BindingError> {
    let v = v8::Number::new(scope, val as f64).into();
    set_prop_checked(scope, obj, key, v)
}

#[cfg(feature = "vael-darwin")]
pub(crate) fn set_opt_i64_num_checked<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<i64>,
) -> Result<(), BindingError> {
    match val {
        Some(n) => set_i64_num_checked(scope, obj, key, n),
        None => set_prop_checked(scope, obj, key, v8::null(scope).into()),
    }
}

/// Fallible frozen string-map builder for the Darwin bindings.
#[cfg(feature = "vael-darwin")]
pub(crate) fn freeze_str_map_checked<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    map: &std::collections::BTreeMap<String, String>,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let obj = null_obj(scope);
    for (k, v) in map {
        set_str_checked(scope, obj, k, v)?;
    }
    Ok(freeze_val(scope, obj))
}

pub(crate) fn set_str<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: &str,
) {
    if let Some(v) = v8::String::new(scope, val) {
        set_prop(scope, obj, key, v.into());
    }
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
#[allow(dead_code)]
pub(crate) fn set_opt_str<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<&str>,
) {
    match val {
        Some(s) => set_str(scope, obj, key, s),
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, key, null);
        }
    }
}

pub(crate) fn set_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: bool,
) {
    let v = v8::Boolean::new(scope, val).into();
    set_prop(scope, obj, key, v);
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
#[allow(dead_code)]
pub(crate) fn set_u64_num<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: u64,
) {
    let v = v8::Number::new(scope, val as f64).into();
    set_prop(scope, obj, key, v);
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-os-facades"
))]
pub(crate) fn set_opt_u64_num<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<u64>,
) {
    match val {
        Some(n) => set_u64_num(scope, obj, key, n),
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, key, null);
        }
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd"
))]
#[allow(dead_code)]
pub(crate) fn set_i64_num<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: i64,
) {
    let v = v8::Number::new(scope, val as f64).into();
    set_prop(scope, obj, key, v);
}

#[cfg(feature = "vael-os-facades")]
pub(crate) fn set_opt_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
    key: &str,
    val: Option<bool>,
) {
    match val {
        Some(b) => set_bool(scope, obj, key, b),
        None => {
            let null = v8::null(scope).into();
            set_prop(scope, obj, key, null);
        }
    }
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd",
    feature = "vael-unix",
    feature = "vael-os-facades"
))]
pub(crate) fn freeze_val<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    obj: v8::Local<'s, v8::Object>,
) -> v8::Local<'s, v8::Value> {
    let _ = obj.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    obj.into()
}

/// Shields a resolved value from inherited `then` assimilation:
/// defines an own NON-ENUMERABLE `then: undefined` data property so
/// Promise resolution reads the own property (never an
/// attacker-installed `Object.prototype.then` /
/// `Uint8Array.prototype.then` / `Array.prototype.then`) and never
/// invokes its getter with secret bytes or metadata. Non-enumerable
/// keeps it invisible to `Object.keys`, JSON, and deep-equality.
/// Must be called BEFORE freezing the value.
pub(crate) fn shield_then<'s>(scope: &v8::PinScope<'s, '_>, val: v8::Local<'s, v8::Value>) {
    let Ok(obj) = v8::Local::<v8::Object>::try_from(val) else {
        return;
    };
    if let Some(key) = v8::String::new(scope, "then") {
        // Never overwrite a REAL own `then` property (e.g. a data
        // key named "then" in a jail `raw` / systemd `properties`
        // map): null-prototype maps cannot inherit
        // `Object.prototype.then` anyway, and shielding is only
        // for objects without their own `then`.
        if obj.has_own_property(scope, key.into()).unwrap_or(false) {
            return;
        }
        obj.define_own_property(
            scope,
            key.into(),
            v8::undefined(scope).into(),
            v8::PropertyAttribute::DONT_ENUM,
        );
    }
}

pub(crate) fn freeze_str_array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    items: &[String],
) -> v8::Local<'s, v8::Value> {
    let mut elems = Vec::with_capacity(items.len());
    for item in items {
        let s = v8::String::new(scope, item)
            .map(Into::into)
            .unwrap_or_else(|| v8::String::empty(scope).into());
        elems.push(s);
    }
    let arr = v8::Array::new_with_elements(scope, &elems);
    shield_then(scope, arr.into());
    let _ = arr.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    arr.into()
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-freebsd"
))]
#[allow(dead_code)]
pub(crate) fn freeze_str_map<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    map: &std::collections::BTreeMap<String, String>,
) -> v8::Local<'s, v8::Value> {
    let obj = null_obj(scope);
    for (k, v) in map {
        set_str(scope, obj, k, v);
    }
    freeze_val(scope, obj)
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-os-facades"
))]
#[allow(dead_code)] // secret paths use `zeroizing_bytes_to_v8`
pub(crate) fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let len = bytes.len();
    let arr = if len == 0 {
        let buf = v8::ArrayBuffer::new(scope, 0);
        v8::Uint8Array::new(scope, buf, 0, 0)
    } else {
        // Exact-allocation transfer: no boxed-slice reallocation.
        let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes);
        let shared = store.make_shared();
        let buf = v8::ArrayBuffer::with_backing_store(scope, &shared);
        v8::Uint8Array::new(scope, buf, 0, len)
    };
    arr.map(|arr| {
        let val: v8::Local<'s, v8::Value> = arr.into();
        shield_then(scope, val);
        val
    })
    .ok_or_else(|| BindingError::coded("VAEL_SYSTEM", "failed to allocate Uint8Array"))
}

/// Transfers secret bytes into a V8 `Uint8Array` without any
/// intermediate unscrubbed allocation: the exact-size backing store is
/// allocated once, filled directly from the `Zeroizing` buffer, and the
/// buffer is scrubbed on drop.
#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
pub(crate) fn zeroizing_bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: zeroize::Zeroizing<Vec<u8>>,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let len = bytes.len();
    if len == 0 {
        let buf = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buf, 0, 0)
            .map(|arr| {
                let val: v8::Local<'s, v8::Value> = arr.into();
                shield_then(scope, val);
                val
            })
            .ok_or_else(|| BindingError::coded("VAEL_SYSTEM", "failed to allocate Uint8Array"));
    }
    let store = v8::ArrayBuffer::new_backing_store(scope, len);
    for (dst, src) in store.iter().zip(bytes.iter()) {
        dst.set(*src);
    }
    // `store` borrows nothing: all bytes are copied above, and dropping
    // `bytes` here scrubs the Rust-side secret copy.
    drop(bytes);
    let shared = store.make_shared();
    let buf = v8::ArrayBuffer::with_backing_store(scope, &shared);
    v8::Uint8Array::new(scope, buf, 0, len)
        .map(|arr| {
            let val: v8::Local<'s, v8::Value> = arr.into();
            shield_then(scope, val);
            val
        })
        .ok_or_else(|| BindingError::coded("VAEL_SYSTEM", "failed to allocate Uint8Array"))
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
pub(crate) fn own_descriptor_bool(
    scope: &v8::PinScope<'_, '_>,
    desc: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, BindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(BindingError::Type("options must be a plain object"));
    };
    if !desc.has_own_property(scope, key.into()).unwrap_or(false) {
        return Ok(false);
    }
    let Some(val) = desc.get(scope, key.into()) else {
        return Err(BindingError::Type("options must be a plain object"));
    };
    Ok(val.boolean_value(scope))
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
pub(crate) fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    desc: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, BindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(BindingError::Type("options must be a plain object"));
    };
    if !desc.has_own_property(scope, key.into()).unwrap_or(false) {
        return Ok(None);
    }
    desc.get(scope, key.into())
        .map(Some)
        .ok_or(BindingError::Type("options must be a plain object"))
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
#[allow(dead_code)] // unused in `vael-darwin-plist`-only builds (plist uses the key-limit variant)
pub(crate) fn parse_options_v8<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    allow_undefined: bool,
    type_msg: &'static str,
    allowed_keys: &[&str],
    on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingError>,
) -> Result<(), BindingError> {
    parse_options_v8_inner(
        scope,
        value,
        allow_undefined,
        type_msg,
        // Mirrors `MAX_STRING_ARG_BYTES` (2 MiB); spelled out because
        // that const is not compiled under every feature combination
        // that enables this helper (e.g. `vael-freebsd` alone).
        || 2 * 1024 * 1024,
        None,
        MAX_OPTIONS_PROPERTIES,
        Some(allowed_keys),
        on_field,
    )
}

/// Maximum own properties accepted in a fixed-shape options object
/// (checked from the own-name count BEFORE any key is converted).
#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-freebsd",
    feature = "vael-os-facades"
))]
pub(crate) const MAX_OPTIONS_PROPERTIES: usize = 256;

/// Like [`parse_options_v8`], but each key's UTF-8 length
/// (`v8::String::utf8_length`, no copy) is checked against the LIVE
/// remaining budget from `remaining_key_bytes`, evaluated on EVERY
/// iteration — callers close over their cumulative budget cell, so
/// a key converted after earlier keys consumed the budget is
/// checked against what is actually left, never a snapshot taken
/// at object entry. The check runs BEFORE the key is converted to
/// a Rust `String`. Over-budget keys fail with `limit_code`
/// without allocating.
#[cfg(any(feature = "vael-darwin", feature = "vael-darwin-plist"))]
pub(crate) fn parse_options_v8_with_key_limit<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    allow_undefined: bool,
    type_msg: &'static str,
    remaining_key_bytes: impl FnMut() -> usize,
    limit_code: &'static str,
    on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingError>,
) -> Result<(), BindingError> {
    parse_options_v8_inner(
        scope,
        value,
        allow_undefined,
        type_msg,
        remaining_key_bytes,
        Some(limit_code),
        // Arbitrary-key dictionaries (plist dicts, environment maps)
        // are bounded by the caller's live byte budget plus this
        // generous count cap, charged before any key conversion.
        vaeljs_std::darwin::plist::MAX_PLIST_OBJECTS,
        None,
        on_field,
    )
}

#[allow(clippy::too_many_arguments)]
fn parse_options_v8_inner<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    allow_undefined: bool,
    type_msg: &'static str,
    mut remaining_key_bytes: impl FnMut() -> usize,
    limit_code: Option<&'static str>,
    max_properties: usize,
    allowed_keys: Option<&[&str]>,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingError>,
) -> Result<(), BindingError> {
    if value.is_undefined() {
        return if allow_undefined {
            Ok(())
        } else {
            Err(BindingError::Type(type_msg))
        };
    }
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(BindingError::Type(type_msg));
    }
    // Reject exotic objects outright via the ONE shared plain-object
    // brand check (see `plain_object::is_plain_object_v8`): iterators
    // and other exotic brands stay rejected even with prototype swapped
    // to `null`/`Object.prototype`.
    if !crate::plain_object::is_plain_object_v8(scope, value) {
        return Err(BindingError::Type(type_msg));
    }
    let Ok(obj) = v8::Local::<v8::Object>::try_from(value) else {
        return Err(BindingError::Type(type_msg));
    };
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = obj.get_own_property_names(scope, args) else {
        return Err(BindingError::Type(type_msg));
    };
    // Own-property COUNT cap, checked from the name array length
    // before any key is scanned/converted.
    let limit_err = |msg: &'static str| match limit_code {
        Some(code) => BindingError::coded(code, msg),
        None => BindingError::Range(msg),
    };
    if names.length() as usize > max_properties {
        return Err(limit_err("options exceed maximum property count"));
    }
    let key_budget_at_entry = remaining_key_bytes();
    let mut cumulative_key_bytes: usize = 0;
    for i in 0..names.length() {
        let Some(name_val) = names.get_index(scope, i) else {
            return Err(BindingError::Type(type_msg));
        };
        if name_val.is_symbol() {
            return Err(BindingError::Type(
                "options must not contain symbol properties",
            ));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_val) else {
            return Err(BindingError::Type(type_msg));
        };
        let Some(desc_val) = obj.get_own_property_descriptor(scope, name) else {
            return Err(BindingError::Type(type_msg));
        };
        let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
            return Err(BindingError::Type(type_msg));
        };
        if !own_descriptor_bool(scope, desc, "enumerable")? {
            return Err(BindingError::Type(
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, desc, "get")?.is_some()
            || own_descriptor_field(scope, desc, "set")?.is_some()
        {
            return Err(BindingError::Type(
                "options must not contain accessor properties",
            ));
        }
        let field_val = own_descriptor_field(scope, desc, "value")?
            .unwrap_or_else(|| v8::undefined(scope).into());
        // Pre-check the key's byte length BEFORE converting it to a
        // Rust `String`: `utf8_length` reads V8's cached length with
        // no allocation, so an over-budget key is rejected without
        // ever copying it. The CUMULATIVE key bytes are charged
        // against the entry-time budget snapshot as well.
        let mut strict_key: Option<String> = None;
        if name_val.is_string()
            && let Ok(key_str) = v8::Local::<v8::String>::try_from(name_val)
        {
            let key_utf8_len = key_str.utf8_length(scope);
            cumulative_key_bytes = cumulative_key_bytes.saturating_add(key_utf8_len);
            if key_utf8_len > remaining_key_bytes() || cumulative_key_bytes > key_budget_at_entry {
                return Err(limit_err("options key exceeds maximum length"));
            }
            // Strict conversion (matching Lite): unpaired UTF-16
            // surrogates are rejected instead of being lossily
            // replaced with U+FFFD, which would collapse distinct
            // keys onto one another.
            let cap = key_utf8_len
                .checked_add(4)
                .ok_or(BindingError::Range("options key length overflow"))?;
            let mut buf = vec![0u8; cap];
            let written = key_str.write_utf8_v2(scope, &mut buf, v8::WriteFlags::default(), None);
            buf.truncate(written);
            strict_key = Some(
                std::str::from_utf8(&buf)
                    .map_err(|_| {
                        BindingError::Type("options key contains an unpaired UTF-16 surrogate")
                    })?
                    .to_owned(),
            );
        }
        let key = match strict_key {
            Some(key) => key,
            None => name.to_rust_string_lossy(scope),
        };
        // Unknown keys are rejected EVEN IF their value is
        // `undefined` (field closures traditionally skip undefined
        // values for known keys).
        if let Some(allowed) = allowed_keys
            && !allowed.contains(&key.as_str())
        {
            return Err(BindingError::Type("unknown property in options"));
        }
        on_field(scope, &key, field_val)?;
    }
    // Post-validation serializer brand probe: only NOW (prototype,
    // fast brand checks, own-key allowlist and accessor rejection
    // all passed with zero getters run on `obj`) may the
    // structured-clone probe run; it distinguishes a plain top-level
    // object holding a valid non-cloneable field (accepted) from an
    // exotic instance laundered to a plain prototype (rejected).
    if !crate::plain_object::is_plain_object_post_validate_v8(scope, obj) {
        return Err(BindingError::Type(type_msg));
    }
    Ok(())
}

pub(crate) fn read_str_with_code(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
    limit_code: &'static str,
    invalid_code: &'static str,
) -> Result<String, BindingError> {
    if !val.is_string() {
        return Err(BindingError::Type(type_msg));
    }
    let s = v8::Local::<v8::String>::try_from(val).map_err(|_| BindingError::Type(type_msg))?;
    let len = s.utf8_length(scope);
    if len > max_bytes {
        return Err(BindingError::coded(
            limit_code,
            "string argument exceeds maximum byte limit",
        ));
    }
    let cap = len
        .checked_add(4)
        .ok_or(BindingError::Range("string length overflow"))?;
    // The conversion buffer is `Zeroizing` from the start, so a
    // rejected (unpaired-surrogate) input is scrubbed on the error
    // drop instead of leaking secret bytes in a plain `Vec`.
    let mut buf = zeroize::Zeroizing::new(Vec::new());
    buf.try_reserve_exact(cap)
        .map_err(|_| BindingError::Range("string buffer allocation failed"))?;
    buf.resize(cap, 0);
    let written = s.write_utf8_v2(scope, &mut buf, v8::WriteFlags::default(), None);
    buf.truncate(written);
    std::str::from_utf8(&buf)
        .map(|text| text.to_owned())
        .map_err(|_| {
            BindingError::coded(invalid_code, "string contains an unpaired UTF-16 surrogate")
        })
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-unix",
    feature = "vael-os-facades"
))]
#[allow(dead_code)]
pub(crate) fn read_str(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<String, BindingError> {
    read_str_with_code(
        scope,
        val,
        type_msg,
        max_bytes,
        "VAEL_LIMIT_EXCEEDED",
        "VAEL_INVALID_ARGUMENT",
    )
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-os-facades"
))]
#[allow(dead_code)]
pub(crate) fn read_opt_str(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<Option<String>, BindingError> {
    if val.is_undefined() || val.is_null() {
        Ok(None)
    } else {
        read_str(scope, val, type_msg, max_bytes).map(Some)
    }
}

#[cfg(any(feature = "vael-unix", feature = "vael-darwin"))]
pub(crate) fn read_bool(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<bool, BindingError> {
    if !val.is_boolean() {
        return Err(BindingError::Type(type_msg));
    }
    Ok(val.boolean_value(scope))
}

#[cfg(any(
    feature = "vael-unix",
    feature = "vael-linux",
    feature = "vael-freebsd"
))]
pub(crate) fn read_int_range(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    min: i64,
    max: i64,
    type_msg: &'static str,
    range_msg: &'static str,
) -> Result<i64, BindingError> {
    if !val.is_number() {
        return Err(BindingError::Type(type_msg));
    }
    let Some(num) = val.number_value(scope) else {
        return Err(BindingError::Type(type_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || num.abs() > MAX_SAFE_INTEGER_F64 {
        return Err(BindingError::Range(range_msg));
    }
    let int_val = num as i64;
    if int_val < min || int_val > max {
        return Err(BindingError::Range(range_msg));
    }
    Ok(int_val)
}

#[cfg(any(
    feature = "vael-linux",
    feature = "vael-darwin",
    feature = "vael-darwin-plist",
    feature = "vael-os-facades"
))]
pub(crate) fn read_uint8_array_with_code(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
    limit_code: &'static str,
) -> Result<Vec<u8>, BindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(val) else {
        return Err(BindingError::Type(type_msg));
    };
    let Some(buf) = view.buffer(scope) else {
        return Err(BindingError::Type("Uint8Array buffer is detached"));
    };
    if buf.was_detached() {
        return Err(BindingError::Type("Uint8Array buffer is detached"));
    }
    let store = buf.get_backing_store();
    if store.is_shared() {
        return Err(BindingError::Type(
            "SharedArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    if store.is_resizable_by_user_javascript() {
        return Err(BindingError::Type(
            "ResizableArrayBuffer-backed Uint8Array is not supported",
        ));
    }
    let len = view.byte_length();
    if len > max_bytes {
        return Err(BindingError::coded(
            limit_code,
            "byte buffer exceeds maximum allowed size",
        ));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| BindingError::Range("failed to allocate byte buffer"))?;
    bytes.resize(len, 0);
    if len > 0 && view.copy_contents(&mut bytes) != len {
        return Err(BindingError::Type(
            "Uint8Array buffer is detached or out of bounds",
        ));
    }
    Ok(bytes)
}

#[cfg(any(feature = "vael-linux", feature = "vael-os-facades"))]
#[allow(dead_code)]
pub(crate) fn read_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    max_bytes: usize,
) -> Result<Vec<u8>, BindingError> {
    read_uint8_array_with_code(scope, val, type_msg, max_bytes, "VAEL_LIMIT_EXCEEDED")
}

#[cfg(test)]
mod tests {
    use super::{PermitSlot, PermitSlotDropGuard};

    #[test]
    fn permit_slot_drop_guard_releases_queued_permit_and_blocks_late_worker() {
        // Future dropped while queued: permit released immediately,
        // late worker claim yields None and runs no work.
        let slot = std::sync::Arc::new(std::sync::Mutex::new(PermitSlot::new(7u32, || 1)));
        let worker_slot = std::sync::Arc::clone(&slot);
        {
            let _guard = PermitSlotDropGuard::new(std::sync::Arc::clone(&slot));
        }
        let claimed = worker_slot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .claim_for_worker();
        assert!(claimed.is_none());
    }

    #[test]
    fn permit_slot_cancel_drops_work_captures_and_reports_claimed() {
        // The work closure lives inside the slot: cancelling a
        // queued slot drops its captures immediately (outside the
        // lock, via the returned work), and reports `true`.
        let captures = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = std::sync::Arc::clone(&captures);
        struct CaptureGuard(std::sync::Arc<std::sync::atomic::AtomicUsize>);
        impl Drop for CaptureGuard {
            fn drop(&mut self) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let guard_capture = CaptureGuard(counter);
        let slot = std::sync::Arc::new(std::sync::Mutex::new(PermitSlot::new(
            11u32,
            move |_: std::time::Instant| {
                let _held = &guard_capture;
                42u32
            },
        )));
        let (claimed, permit, work) = {
            let mut slot = slot.lock().unwrap_or_else(|p| p.into_inner());
            slot.cancel_queued()
        };
        assert!(claimed);
        assert_eq!(permit, Some(11));
        assert!(work.is_some());
        drop(work);
        assert_eq!(captures.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn permit_slot_drop_guard_disarmed_after_claim_leaves_permit_with_worker() {
        let slot = std::sync::Arc::new(std::sync::Mutex::new(PermitSlot::new(
            9u32,
            |_: std::time::Instant| 5u32,
        )));
        let mut guard = PermitSlotDropGuard::new(std::sync::Arc::clone(&slot));
        let claimed = slot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .claim_for_worker();
        assert_eq!(claimed.map(|(permit, _work)| permit), Some(9));
        guard.disarm();
        drop(guard);
        // Worker-start already claimed: a later cancel reports
        // `false` (not cancelled before start) and takes nothing.
        let mut slot = slot.lock().unwrap_or_else(|p| p.into_inner());
        let (claimed, permit, work) = slot.cancel_queued();
        assert!(!claimed);
        assert_eq!(permit, None);
        assert!(work.is_none());
    }
}
