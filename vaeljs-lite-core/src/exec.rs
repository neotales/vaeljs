//! Native `vael:exec` synchronous bindings for QuickJS.
//!
//! All argv-only process spawning, concurrent bounded stdio draining, timeout
//! escalation, PATH lookup, advisory file locking, and `VAEL_EXEC_*` error
//! codes live in [`vaeljs_std::exec`]. This module wires synchronous QuickJS
//! host operations into `exec.js` (which captures ECMAScript primordials at
//! realm initialization), tracks active [`FileLock`] handles in per-context
//! [`ExecLockTable`] state so locks release on `unlock()`, `[Symbol.dispose]()`,
//! GC, or [`crate::Runtime`] drop, and exports the identical frozen registry
//! object across `Vael.getBuiltInModule("vael:exec")` and
//! `import ... from "vael:exec"`.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::io::{self, Write as _};
#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, ChildStdin, ChildStdout};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rquickjs::{
    Array, Class, Constructor, Ctx, Exception, Function, JsLifetime, Object, Result,
    String as JsString, TypedArray, Value,
    class::{JsClass, Readable, Trace, Tracer},
    function::Rest,
    module::ModuleDef,
    object::Property,
    qjs,
};
use vaeljs_std::exec::{
    CommandOutput, CommandSpec, CommandStatus, ExecError, ExecErrorCode, FileLock, LockMode,
    LockOptions, MAX_OUTPUT_BYTES, Signal, SpawnedChild, StdioMode, env_var, exec_sync,
    expand_env_path, is_executable_file, run_sync, spawn, split_command_line, which, which_all,
    which_all_with_path, which_with_path,
};
#[cfg(not(target_arch = "wasm32"))]
use vaeljs_std::exec::{
    PreparedRunnerCommand, RunnerInputKind, ScriptExecution, ScriptOptions, ScriptRunner,
    exec_prepared_sync, exec_script, exec_script_file, parse_script,
    prepare_runner_command_with_spec, preview_runner_command, run_prepared_sync, spawn_prepared,
};

use crate::native::{
    catch_to_rejected_promise, define_own_method, define_own_prop, freeze_native,
    new_null_proto_object, own_array_element, own_data_property, parse_options, resolved_promise,
    with_uint8_array_bytes,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::reactor::{CancelHandle, JsOutcome, WorkerDispatchError};

/// Canonical module specifier for `vael:exec`.
pub(super) const SPECIFIER: &str = vaeljs_std::exec::SPECIFIER;

/// Exact sorted named exports of `vael:exec`.
pub(super) const EXPORTS: &[&str] = &[
    "ChildProcess",
    "Command",
    "CommandError",
    "FileLock",
    "NotFoundOnPathError",
    "Output",
    "PathFinder",
    "addLogger",
    "clearLoggers",
    "cmd",
    "exec",
    "execSync",
    "lockFile",
    "lockFileSync",
    "pathFinder",
    "run",
    "runSync",
    "spawn",
    "splitArgs",
    "which",
    "whichAll",
    "whichAllSync",
    "whichSync",
];

/// Canonical `vael:exec/script` specifier (native only).
#[cfg(not(target_arch = "wasm32"))]
pub(super) const SCRIPT_SPECIFIER: &str = vaeljs_std::exec::SCRIPT_SPECIFIER;

/// Exact named exports of `vael:exec/script` (native only).
#[cfg(not(target_arch = "wasm32"))]
pub(super) const SCRIPT_EXPORTS: &[&str] = vaeljs_std::exec::SCRIPT_EXPORTS;

/// Exact named exports of every `vael:exec/<runner>` module (native only).
#[cfg(not(target_arch = "wasm32"))]
pub(super) const RUNNER_EXPORTS: &[&str] = vaeljs_std::exec::RUNNER_EXPORTS;

/// All 13 runner specifiers (native only).
#[cfg(not(target_arch = "wasm32"))]
pub(super) const RUNNER_SPECIFIERS: &[&str] = &[
    "vael:exec/sh",
    "vael:exec/bash",
    "vael:exec/pwsh",
    "vael:exec/powershell",
    "vael:exec/cmd",
    "vael:exec/python",
    "vael:exec/uv",
    "vael:exec/node",
    "vael:exec/deno",
    "vael:exec/bun",
    "vael:exec/go",
    "vael:exec/dotnet",
    "vael:exec/ruby",
];

const FACTORY_SOURCE: &str = concat!("(\n", include_str!("exec.js"), "\n)");
const MAX_ARRAY_LEN: usize = 16_384;
const MAX_OPEN_LOCKS: usize = 1_024;
const MAX_OPEN_CHILDREN: usize = 256;
const MAX_ENV_ENTRIES: usize = 4_096;
const MAX_SCRIPT_IN_FLIGHT: usize = 16;

/// Process-wide in-flight async `vael:exec/script` executions. The slot is
/// released by the worker thread itself when the bounded runner finishes,
/// so prompt JS-side abort rejection never leaks unbounded workers.
#[cfg(not(target_arch = "wasm32"))]
static SCRIPT_IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// Cooperative cancellation flags for in-flight script executions, keyed by
/// the id handed to JS from `host_script_begin_cancel`.
#[cfg(not(target_arch = "wasm32"))]
static SCRIPT_CANCELS: std::sync::LazyLock<Mutex<HashMap<u32, Arc<AtomicBool>>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(not(target_arch = "wasm32"))]
static NEXT_SCRIPT_CANCEL: AtomicU32 = AtomicU32::new(1);

/// Releases one in-flight script slot when the worker closure finishes or
/// is dropped unrun (queue-full dispatch failure).
#[cfg(not(target_arch = "wasm32"))]
struct ScriptInFlightGuard;

#[cfg(not(target_arch = "wasm32"))]
impl Drop for ScriptInFlightGuard {
    fn drop(&mut self) {
        SCRIPT_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}
const DEFAULT_READ_CHUNK_BYTES: usize = 64 * 1024;

fn set_null_proto<'js>(ctx: &Ctx<'js>, obj: &Object<'js>) -> Result<()> {
    let rc = unsafe { qjs::JS_SetPrototype(ctx.as_raw().as_ptr(), obj.as_raw(), qjs::JS_NULL) };
    if rc < 0 {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    Ok(())
}

/// Per-context table owning active OS advisory file locks so dropping the
/// QuickJS context releases any locks that were not explicitly unlocked.
#[derive(Default)]
pub(super) struct ExecLockTable {
    locks: BTreeMap<u64, FileLock>,
    next_id: u64,
}

impl ExecLockTable {
    pub(super) fn new() -> Self {
        Self::default()
    }

    fn is_full(&self) -> bool {
        self.locks.len() >= MAX_OPEN_LOCKS
    }

    fn insert(&mut self, lock: FileLock) -> Option<u64> {
        if self.is_full() {
            return None;
        }
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        self.locks.insert(id, lock);
        Some(id)
    }

    fn take(&mut self, id: u64) -> Option<FileLock> {
        self.locks.remove(&id)
    }

    fn contains(&self, id: u64) -> bool {
        self.locks.contains_key(&id)
    }
}

struct FileLockBrand {
    id: u64,
    table: Weak<RefCell<ExecLockTable>>,
}

impl Drop for FileLockBrand {
    fn drop(&mut self) {
        if let Some(table) = self.table.upgrade() {
            let _ = table.borrow_mut().take(self.id);
        }
    }
}

impl<'js> Trace<'js> for FileLockBrand {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

unsafe impl<'js> JsLifetime<'js> for FileLockBrand {
    type Changed<'to> = FileLockBrand;
}

impl<'js> JsClass<'js> for FileLockBrand {
    const NAME: &'static str = "FileLockHandle";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

/// Per-runtime table owning every live budgeted output buffer.
///
/// Entries are removed immediately when QuickJS frees the `ArrayBuffer`.
/// `Runtime::drop` clears any leftovers after `JSRuntime` is dropped so a
/// QuickJS `transfer()` OOM path that loses the backing store still releases
/// the bytes and `PROCESS_OUTPUT_BUDGET` hold deterministically.
pub(super) type ExecBudgetMap = Arc<Mutex<HashMap<u64, BudgetedBuffer>>>;

/// Bytes plus the output-budget charges that must live until QuickJS collects
/// the `ArrayBuffer`. There is no JavaScript property to delete.
///
/// The backing store uses 64-bit words so its address is always 8-byte aligned
/// for aligned `Float64Array`/`BigInt64Array` loads built over the same buffer.
pub(super) struct BudgetedBuffer {
    words: Box<[u64]>,
    holds: Vec<Arc<vaeljs_std::exec::OutputBudgetHold>>,
}

impl Drop for BudgetedBuffer {
    fn drop(&mut self) {
        self.words.fill(0);
        self.holds.clear();
    }
}

/// Frees a [`BudgetedBuffer`] when QuickJS collects its `ArrayBuffer`.
///
/// `size == 0` is the free call. `opaque` is the runtime budget table and
/// `ptr` is the backing-store pointer used as the map key. Dropping the entry
/// releases both the aligned words and the budget holds.
#[allow(unsafe_code)]
unsafe extern "C" fn free_budgeted_buf(
    _rt: *mut qjs::JSRuntime,
    opaque: *mut std::ffi::c_void,
    ptr: *mut std::ffi::c_void,
    size: qjs::size_t,
) -> *mut std::ffi::c_void {
    if size == 0 && !opaque.is_null() {
        let table = unsafe { &*opaque.cast::<Mutex<HashMap<u64, BudgetedBuffer>>>() };
        let id = ptr as usize as u64;
        let mut guard = table
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(buffer) = guard.remove(&id) {
            drop(buffer);
        }
    }
    std::ptr::null_mut()
}

/// Builds a `Uint8Array` whose `ArrayBuffer` owns `bytes` and `holds`.
///
/// The hold is released when QuickJS collects the `ArrayBuffer`, including
/// after `output.stdout.buffer` is extracted and `output` itself is dropped.
/// The `Uint8Array` view is created through QuickJS's intrinsic typed-array
/// constructor so a mutable global `Uint8Array` cannot intercept it.
#[allow(unsafe_code)]
fn uint8_array_retaining_budget<'js>(
    ctx: &Ctx<'js>,
    bytes: Vec<u8>,
    holds: Vec<Arc<vaeljs_std::exec::OutputBudgetHold>>,
) -> Result<Value<'js>> {
    if bytes.is_empty() {
        drop(holds);
        return Ok(TypedArray::<u8>::new(ctx.clone(), bytes)?.into_value());
    }
    let table = {
        let state = ctx
            .userdata::<crate::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        Arc::clone(&state.exec_buffers)
    };
    let length = bytes.len();
    let mut words = vec![0u64; length.div_ceil(8)].into_boxed_slice();
    // SAFETY: `words` holds at least `length` contiguous bytes and is 8-byte
    // aligned; `bytes` is a distinct live allocation of that length.
    let data = words.as_mut_ptr().cast::<u8>();
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, length) };
    let id = data as usize as u64;
    let opaque = Arc::as_ptr(&table).cast_mut().cast::<std::ffi::c_void>();
    {
        let mut guard = table
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.insert(id, BudgetedBuffer { words, holds });
    }
    // SAFETY: `data` points into the `BudgetedBuffer` stored in `table`, which
    // stays alive for the lifetime of the QuickJS runtime. The free callback
    // removes the entry by `data` and releases the aligned words and holds.
    // `max_len == 0` marks the buffer non-resizable so QuickJS will not realloc.
    let raw = unsafe {
        qjs::JS_NewArrayBuffer(
            ctx.as_raw().as_ptr(),
            data,
            length as qjs::size_t,
            0,
            Some(free_budgeted_buf),
            opaque,
            false,
        )
    };
    if unsafe { qjs::JS_IsException(raw) } {
        // Constructor failure before ownership transfer does not call the free
        // callback. Remove the entry here so the hold is not leaked.
        {
            let mut guard = table
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.remove(&id);
        }
        let exception = ctx.catch();
        return Err(ctx.throw(exception));
    }
    // SAFETY: `raw` is a newly created ArrayBuffer owned by this context.
    let buffer = unsafe { Value::from_raw(ctx.clone(), raw) };
    let mut argv = [buffer.as_raw()];
    // SAFETY: `argv` is rooted below; `JS_NewTypedArray` consumes no argument
    // and uses the intrinsic constructor rather than a mutable global lookup.
    let raw_ta = unsafe {
        qjs::JS_NewTypedArray(
            ctx.as_raw().as_ptr(),
            1,
            argv.as_mut_ptr(),
            qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_UINT8,
        )
    };
    if unsafe { qjs::JS_IsException(raw_ta) } {
        if ctx.has_exception() {
            let exception = ctx.catch();
            return Err(ctx.throw(exception));
        }
        return Err(rquickjs::Error::Unknown);
    }
    Ok(unsafe { Value::from_raw(ctx.clone(), raw_ta) })
}

fn host_clone_budgeted_bytes<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let Some(data_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "bytes must be a Uint8Array"));
    };
    let bytes = with_uint8_array_bytes(&ctx, data_val, "bytes must be a Uint8Array", |slice| {
        Ok(slice.to_vec())
    })?;
    let hold = match vaeljs_std::exec::OutputBudgetHold::charge(bytes.len()) {
        Ok(hold) => hold,
        Err(err) => return Err(Exception::throw_message(&ctx, &err.to_string())),
    };
    uint8_array_retaining_budget(&ctx, bytes, vec![Arc::new(hold)])
}

struct ChildInner {
    max_output_bytes: usize,
    timeout: Option<Duration>,
    kill_signal: Signal,
    kill_grace: Duration,
    child: Mutex<Option<SpawnedChild>>,
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    stdout: Arc<Mutex<Option<ChildStdout>>>,
    stderr: Arc<Mutex<Option<ChildStderr>>>,
    stdin_closed: AtomicBool,
    disposed: AtomicBool,
    aborted: AtomicBool,
    /// Active per-operation cancel tokens. Removed when the op's guard drops.
    io_slots: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    next_io: AtomicU64,
    /// Stdin write tokens. `closeStdin` cancels these and does not signal waiters.
    stdin_tokens: Mutex<Vec<Arc<AtomicBool>>>,
    /// Prepared runner temp-file guard held across the child lifetime.
    #[cfg(not(target_arch = "wasm32"))]
    runner_guard: Mutex<Option<PreparedRunnerCommand>>,
}

fn escalate_dispose(child: &mut SpawnedChild, signal: Signal, grace: Duration) {
    let mut guard = child.begin_termination();
    let child = guard.child();
    if signal != Signal::SigKill && !grace.is_zero() {
        let _ = child.kill(signal);
        // Polling `try_wait` would reap the leader before the final group SIGKILL.
        std::thread::sleep(grace);
    }
    let _ = child.kill(Signal::SigKill);
    let _ = child.wait();
    child.end_termination();
}

/// Drops the runner temp-file guard once the child has been reaped.
#[cfg(not(target_arch = "wasm32"))]
fn release_runner_guard(inner: &ChildInner) {
    if let Ok(mut guard) = inner.runner_guard.lock()
        && let Some(prepared) = guard.take()
    {
        drop(prepared);
    }
}

fn cancel_registered(tokens: &Mutex<Vec<Arc<AtomicBool>>>) {
    if let Ok(guard) = tokens.lock() {
        for token in guard.iter() {
            token.store(true, Ordering::Release);
        }
    }
}

struct IoTokenGuard {
    inner: Arc<ChildInner>,
    id: u64,
    token: Arc<AtomicBool>,
}

impl Drop for IoTokenGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.inner.io_slots.lock()
            && guard
                .get(&self.id)
                .is_some_and(|existing| Arc::ptr_eq(existing, &self.token))
        {
            guard.remove(&self.id);
        }
        if let Ok(mut guard) = self.inner.stdin_tokens.lock() {
            guard.retain(|existing| !Arc::ptr_eq(existing, &self.token));
        }
    }
}

fn cancel_all_slots(inner: &ChildInner) {
    if let Ok(guard) = inner.io_slots.lock() {
        for token in guard.values() {
            token.store(true, Ordering::Release);
        }
    }
    cancel_registered(&inner.stdin_tokens);
}

/// Registers a per-operation token. The guard removes it on drop so a completed
/// op never cancels a later sibling that reused the same slot.
fn begin_io_token(
    inner: &Arc<ChildInner>,
    stdin: bool,
    op_id: u64,
) -> (Arc<AtomicBool>, IoTokenGuard) {
    let token = if op_id == 0 {
        Arc::new(AtomicBool::new(inner.disposed.load(Ordering::Acquire)))
    } else if let Ok(guard) = inner.io_slots.lock()
        && let Some(existing) = guard.get(&op_id)
    {
        Arc::clone(existing)
    } else {
        Arc::new(AtomicBool::new(inner.disposed.load(Ordering::Acquire)))
    };
    let id = if op_id == 0 {
        inner.next_io.fetch_add(1, Ordering::Relaxed)
    } else {
        op_id
    };
    if let Ok(mut guard) = inner.io_slots.lock() {
        guard.insert(id, Arc::clone(&token));
    }
    if stdin && let Ok(mut guard) = inner.stdin_tokens.lock() {
        guard.push(Arc::clone(&token));
    }
    let kept = Arc::clone(&token);
    (
        token,
        IoTokenGuard {
            inner: Arc::clone(inner),
            id,
            token: kept,
        },
    )
}

fn register_cancel_slot(inner: &ChildInner) -> u64 {
    let id = inner.next_io.fetch_add(1, Ordering::Relaxed);
    let token = Arc::new(AtomicBool::new(inner.disposed.load(Ordering::Acquire)));
    if let Ok(mut guard) = inner.io_slots.lock() {
        guard.insert(id, token);
    }
    id
}

fn cancel_slot(inner: &ChildInner, id: u64) {
    if let Ok(guard) = inner.io_slots.lock()
        && let Some(token) = guard.get(&id)
    {
        token.store(true, Ordering::Release);
    }
}

/// Drops a pre-registered cancel slot that the operation never adopted.
fn release_cancel_slot(inner: &ChildInner, id: u64) {
    if id == 0 {
        return;
    }
    if let Ok(mut guard) = inner.io_slots.lock() {
        guard.remove(&id);
    }
}

fn timeout_from_ms(timeout_ms: u32) -> Option<Instant> {
    if timeout_ms == 0 {
        return None;
    }
    Instant::now().checked_add(Duration::from_millis(u64::from(timeout_ms)))
}

fn spawn_deadline_of(inner: &ChildInner) -> Option<Instant> {
    let guard = inner
        .child
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.as_ref().and_then(|child| {
        child
            .configured_timeout()
            .and_then(|dur| child.spawned_at().checked_add(dur))
    })
}

fn combined_deadline(inner: &ChildInner, op_deadline: Option<Instant>) -> Option<Instant> {
    match (spawn_deadline_of(inner), op_deadline) {
        (Some(spawn), Some(op)) => Some(spawn.min(op)),
        (Some(spawn), None) => Some(spawn),
        (None, op) => op,
    }
}

/// Acquires `mutex` without waiting out an earlier in-flight read or write.
fn lock_stream_cancellable<'a, T>(
    mutex: &'a Mutex<T>,
    cancel: &AtomicBool,
    deadline: Option<Instant>,
) -> std::result::Result<std::sync::MutexGuard<'a, T>, ExecError> {
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(ExecError::Aborted);
        }
        if let Some(dl) = deadline
            && Instant::now() >= dl
        {
            return Err(ExecError::Timeout {
                elapsed: Duration::from_millis(10),
            });
        }
        match mutex.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => return Ok(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

impl ChildInner {
    fn dispose_blocking(&self) {
        self.disposed.store(true, Ordering::Release);
        self.stdin_closed.store(true, Ordering::Release);
        self.aborted.store(true, Ordering::Release);
        cancel_all_slots(self);
        if let Ok(mut g) = self.stdin.try_lock() {
            drop(g.take());
        }
        if let Ok(mut g) = self.stdout.try_lock() {
            drop(g.take());
        }
        if let Ok(mut g) = self.stderr.try_lock() {
            drop(g.take());
        }
        let mut guard = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(mut child) = guard.take() {
            escalate_dispose(&mut child, self.kill_signal, self.kill_grace);
        }
        drop(guard);
        #[cfg(not(target_arch = "wasm32"))]
        release_runner_guard(self);
    }
}

/// Per-context table owning active spawned child processes so dropping the
/// QuickJS context kills and reaps any processes not explicitly disposed.
#[derive(Default)]
pub(super) struct ExecChildTable {
    children: BTreeMap<u64, Arc<ChildInner>>,
    next_id: u64,
}

impl ExecChildTable {
    pub(super) fn new() -> Self {
        Self::default()
    }

    fn is_full(&self) -> bool {
        self.children.len() >= MAX_OPEN_CHILDREN
    }

    fn insert(&mut self, inner: Arc<ChildInner>) -> Option<u64> {
        if self.is_full() {
            return None;
        }
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        self.children.insert(id, inner);
        Some(id)
    }

    fn get(&self, id: u64) -> Option<Arc<ChildInner>> {
        self.children
            .get(&id)
            .filter(|inner| !inner.disposed.load(Ordering::Acquire))
            .cloned()
    }

    fn take(&mut self, id: u64) -> Option<Arc<ChildInner>> {
        self.children.remove(&id)
    }
}

impl Drop for ExecChildTable {
    fn drop(&mut self) {
        let remaining: Vec<Arc<ChildInner>> = self.children.values().cloned().collect();
        self.children.clear();
        for inner in remaining {
            inner.dispose_blocking();
        }
    }
}

struct ChildProcessBrand {
    id: u64,
    table: Weak<RefCell<ExecChildTable>>,
}

impl Drop for ChildProcessBrand {
    fn drop(&mut self) {
        if let Some(table) = self.table.upgrade()
            && let Some(inner) = table.borrow_mut().take(self.id)
        {
            inner.dispose_blocking();
        }
    }
}

impl<'js> Trace<'js> for ChildProcessBrand {
    fn trace<'a>(&self, _tracer: Tracer<'a, 'js>) {}
}

unsafe impl<'js> JsLifetime<'js> for ChildProcessBrand {
    type Changed<'to> = ChildProcessBrand;
}

impl<'js> JsClass<'js> for ChildProcessBrand {
    const NAME: &'static str = "ChildProcessHandle";
    type Mutable = Readable;

    fn constructor(_ctx: &Ctx<'js>) -> Result<Option<Constructor<'js>>> {
        Ok(None)
    }
}

/// Creates the frozen public registry object for `vael:exec`.
pub(super) fn object<'js>(
    ctx: &Ctx<'js>,
    _locks: &Rc<RefCell<ExecLockTable>>,
) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(FACTORY_SOURCE)?;
    let host = new_null_proto_object(ctx)?;
    define_own_prop(ctx, &host, "maxOutputBytes", MAX_OUTPUT_BYTES as f64)?;
    define_own_method(
        ctx,
        &host,
        "validateSignal",
        Function::new(ctx.clone(), host_validate_signal)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "validateTimeoutMs",
        Function::new(ctx.clone(), host_validate_timeout_ms)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "parseStringArray",
        Function::new(ctx.clone(), host_parse_string_array)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "parseEnvObject",
        Function::new(ctx.clone(), host_parse_env_object)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "parseCommandOptions",
        Function::new(ctx.clone(), host_parse_command_options)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "execSync",
        Function::new(ctx.clone(), host_exec_sync)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "execAsync",
        Function::new(ctx.clone(), host_exec_async)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "runSync",
        Function::new(ctx.clone(), host_run_sync)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "runAsync",
        Function::new(ctx.clone(), host_run_async)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "spawn",
        Function::new(ctx.clone(), host_spawn)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "childWriteStdin",
        Function::new(ctx.clone(), host_child_write_stdin)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "childCloseStdin",
        Function::new(ctx.clone(), host_child_close_stdin)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "childCancel",
        Function::new(ctx.clone(), host_child_cancel)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "childBeginCancel",
        Function::new(ctx.clone(), host_child_begin_cancel)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "childCancelOp",
        Function::new(ctx.clone(), host_child_cancel_op)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "childEndCancel",
        Function::new(ctx.clone(), host_child_end_cancel)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "childReadStdout",
        Function::new(ctx.clone(), host_child_read_stdout)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "childReadStderr",
        Function::new(ctx.clone(), host_child_read_stderr)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "childKill",
        Function::new(ctx.clone(), host_child_kill)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "childTryWait",
        Function::new(ctx.clone(), host_child_try_wait)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "childWait",
        Function::new(ctx.clone(), host_child_wait)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "childOutput",
        Function::new(ctx.clone(), host_child_output)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "childDispose",
        Function::new(ctx.clone(), host_child_dispose)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "cloneBudgetedBytes",
        Function::new(ctx.clone(), host_clone_budgeted_bytes)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "whichSync",
        Function::new(ctx.clone(), host_which_sync)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "whichAsync",
        Function::new(ctx.clone(), host_which_async)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "whichAllSync",
        Function::new(ctx.clone(), host_which_all_sync)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "whichAllAsync",
        Function::new(ctx.clone(), host_which_all_async)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "lockFileSync",
        Function::new(ctx.clone(), host_lock_file_sync)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "lockFileAsync",
        Function::new(ctx.clone(), host_lock_file_async)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "lockUnlock",
        Function::new(ctx.clone(), host_lock_unlock)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "lockIsLocked",
        Function::new(ctx.clone(), host_lock_is_locked)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "splitCommandLine",
        Function::new(ctx.clone(), host_split_command_line)?,
        1,
    )?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        define_own_method(
            ctx,
            &host,
            "scriptValidate",
            Function::new(ctx.clone(), host_script_validate)?,
            1,
        )?;
        define_own_method(
            ctx,
            &host,
            "scriptOutputSync",
            Function::new(ctx.clone(), host_script_output_sync)?,
            1,
        )?;
        define_own_method(
            ctx,
            &host,
            "scriptOutputAsync",
            Function::new(ctx.clone(), host_script_output_async)?,
            1,
        )?;
        define_own_method(
            ctx,
            &host,
            "scriptBeginCancel",
            Function::new(ctx.clone(), host_script_begin_cancel)?,
            0,
        )?;
        define_own_method(
            ctx,
            &host,
            "scriptCancel",
            Function::new(ctx.clone(), host_script_cancel)?,
            1,
        )?;
        define_own_method(
            ctx,
            &host,
            "scriptEndCancel",
            Function::new(ctx.clone(), host_script_end_cancel)?,
            1,
        )?;
        define_own_method(
            ctx,
            &host,
            "runnerPreview",
            Function::new(ctx.clone(), host_runner_preview)?,
            1,
        )?;
        define_own_method(
            ctx,
            &host,
            "runnerOutputSync",
            Function::new(ctx.clone(), host_runner_output_sync)?,
            2,
        )?;
        define_own_method(
            ctx,
            &host,
            "runnerOutputAsync",
            Function::new(ctx.clone(), host_runner_output_async)?,
            2,
        )?;
        define_own_method(
            ctx,
            &host,
            "runnerStatusSync",
            Function::new(ctx.clone(), host_runner_status_sync)?,
            2,
        )?;
        define_own_method(
            ctx,
            &host,
            "runnerStatusAsync",
            Function::new(ctx.clone(), host_runner_status_async)?,
            2,
        )?;
        define_own_method(
            ctx,
            &host,
            "runnerSpawn",
            Function::new(ctx.clone(), host_runner_spawn)?,
            2,
        )?;
    }
    define_own_method(
        ctx,
        &host,
        "decodeUtf8Lossy",
        Function::new(ctx.clone(), host_decode_utf8_lossy)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "linesLossy",
        Function::new(ctx.clone(), host_lines_lossy)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "parsePathFinderOptions",
        Function::new(ctx.clone(), host_parse_path_finder_options)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "isExecutableFile",
        Function::new(ctx.clone(), host_is_executable_file)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "envVar",
        Function::new(ctx.clone(), host_env_var)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "expandEnvPath",
        Function::new(ctx.clone(), host_expand_env_path)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "platform",
        Function::new(ctx.clone(), host_platform)?,
        0,
    )?;
    let boot = super::vael::captured_boot_intrinsics(ctx)?;
    let math_floor: Value<'_> = boot.get("mathFloor")?;
    define_own_prop(ctx, &host, "mathFloor", math_floor)?;
    define_own_prop(ctx, &host, "boot", boot)?;
    // Wire the private bootstrap AbortSignal hooks (same slot `vael:fetch`
    // uses) so `exec.js` can brand-check signals and read pristine state
    // instead of guest-shadowable instance properties.
    #[cfg(any(
        feature = "vael-fs",
        feature = "virtual-fs",
        feature = "node-compat",
        feature = "vael-fetch"
    ))]
    {
        let saved_hooks = ctx
            .userdata::<super::vael::VaelState>()
            .and_then(|state| state.fs_signal_hooks.borrow().clone());
        if let Some(saved_hooks) = saved_hooks {
            let hooks: Object<'js> = saved_hooks.restore(ctx)?;
            for name in ["signalState", "signalSubscribe"] {
                let hook_value: Value<'js> = hooks.get(name)?;
                if hook_value.is_function() {
                    define_own_prop(ctx, &host, name, hook_value)?;
                }
            }
        }
    }
    freeze_native(ctx, &host)?;
    let module: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &module)?;
    Ok(module)
}

fn error_object<'js>(ctx: &Ctx<'js>, err: &ExecError) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    obj.prop(
        "ok",
        Property::from(false).writable().enumerable().configurable(),
    )?;
    obj.prop(
        "code",
        Property::from(err.code().as_str())
            .writable()
            .enumerable()
            .configurable(),
    )?;
    obj.prop(
        "message",
        Property::from(err.to_string())
            .writable()
            .enumerable()
            .configurable(),
    )?;
    if matches!(err, ExecError::NotFound { .. }) {
        obj.prop(
            "notFound",
            Property::from(true).writable().enumerable().configurable(),
        )?;
    }
    Ok(obj)
}

fn ok_object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    obj.prop(
        "ok",
        Property::from(true).writable().enumerable().configurable(),
    )?;
    Ok(obj)
}

fn read_strict_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &str,
    surrogate_reason: &'static str,
) -> Result<std::result::Result<String, ExecError>> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, type_msg));
    }
    let js_str =
        JsString::from_value(value.clone()).map_err(|_| Exception::throw_type(ctx, type_msg))?;
    match js_str.to_string() {
        Ok(text) => Ok(Ok(text)),
        Err(rquickjs::Error::FromJs { .. } | rquickjs::Error::Utf8(_)) => {
            Ok(Err(ExecError::InvalidArgument {
                reason: surrogate_reason,
            }))
        }
        Err(other) => Err(other),
    }
}

fn check_no_nul(text: &str, reason: &'static str) -> std::result::Result<(), ExecError> {
    if text.contains('\0') {
        Err(ExecError::InvalidArgument { reason })
    } else {
        Ok(())
    }
}

fn parse_duration_ms(
    ctx: &Ctx<'_>,
    value: &Value<'_>,
    allow_zero: bool,
    label: &str,
) -> Result<std::result::Result<Duration, ExecError>> {
    if !value.is_number() {
        return Err(Exception::throw_type(
            ctx,
            &format!("{label} must be a number"),
        ));
    }
    let Some(ms) = value.as_number() else {
        return Err(Exception::throw_type(
            ctx,
            &format!("{label} must be a number"),
        ));
    };
    if !ms.is_finite() || (allow_zero && ms < 0.0) || (!allow_zero && ms <= 0.0) {
        return Ok(Err(ExecError::InvalidArgument {
            reason: if allow_zero {
                "duration must be a finite non-negative number"
            } else {
                "timeout must be greater than zero"
            },
        }));
    }
    let secs = ms / 1000.0;
    let Some(dur) = Duration::try_from_secs_f64(secs).ok() else {
        return Ok(Err(ExecError::InvalidArgument {
            reason: "duration overflows monotonic clock",
        }));
    };
    if !allow_zero && dur.is_zero() {
        return Ok(Err(ExecError::InvalidArgument {
            reason: "timeout must be greater than zero",
        }));
    }
    if Instant::now().checked_add(dur).is_none() {
        return Ok(Err(ExecError::InvalidArgument {
            reason: "duration overflows monotonic clock",
        }));
    }
    Ok(Ok(dur))
}

fn parse_string_array_inner<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    label: &str,
    reject_empty: bool,
) -> Result<std::result::Result<Vec<String>, ExecError>> {
    if !value.is_object() || value.is_proxy() || !unsafe { qjs::JS_IsArray(value.as_raw()) } {
        return Err(Exception::throw_type(
            ctx,
            &format!("{label} must be an array of strings"),
        ));
    }
    let Some(arr) = value.as_array() else {
        return Err(Exception::throw_type(
            ctx,
            &format!("{label} must be an array of strings"),
        ));
    };
    let len = arr.len();
    if len > MAX_ARRAY_LEN {
        return Ok(Err(ExecError::InvalidArgument {
            reason: "argument list exceeds maximum length",
        }));
    }
    let mut out = Vec::with_capacity(len);
    for idx in 0..len as u32 {
        let Some(elem) = own_array_element(
            ctx,
            arr,
            idx,
            "array elements must not use accessor properties",
        )?
        else {
            return Err(Exception::throw_type(
                ctx,
                &format!("{label} must not contain sparse holes"),
            ));
        };
        let text = match read_strict_string(
            ctx,
            &elem,
            &format!("{label} elements must be strings"),
            "argument contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        if reject_empty && text.is_empty() {
            return Ok(Err(ExecError::InvalidArgument {
                reason: "entry must not be empty",
            }));
        }
        if let Err(e) = check_no_nul(&text, "process argument must not contain a NUL byte") {
            return Ok(Err(e));
        }
        out.push(text);
    }
    Ok(Ok(out))
}

type EnvPairs = Vec<(String, Option<String>)>;

fn parse_env_object_inner<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<std::result::Result<EnvPairs, ExecError>> {
    if value.is_undefined() {
        return Ok(Ok(Vec::new()));
    }
    let mut pairs = Vec::new();
    let mut err_out: Option<ExecError> = None;
    parse_options(
        ctx,
        Some(value),
        "env must be a plain object",
        |ctx, key, val| {
            if err_out.is_some() {
                return Ok(());
            }
            if val.is_undefined() {
                pairs.push((key.to_owned(), None));
                return Ok(());
            }
            if key.is_empty() || key.contains('=') || key.contains('\0') {
                err_out = Some(ExecError::InvalidArgument {
                    reason: "environment variable key must be non-empty and contain neither '=' nor NUL",
                });
                return Ok(());
            }
            match read_strict_string(
                ctx,
                val,
                "environment variable value must be a string",
                "environment variable value contains an unpaired UTF-16 surrogate",
            )? {
                Ok(v) => {
                    if v.contains('\0') {
                        err_out = Some(ExecError::InvalidArgument {
                            reason: "environment variable value must not contain a NUL byte",
                        });
                    } else {
                        pairs.push((key.to_owned(), Some(v)));
                    }
                }
                Err(e) => err_out = Some(e),
            }
            Ok(())
        },
    )?;
    if let Some(e) = err_out {
        return Ok(Err(e));
    }
    Ok(Ok(pairs))
}

fn host_validate_signal<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "signal must be a string"));
    };
    let text = match read_strict_string(
        &ctx,
        val,
        "signal must be a string",
        "signal name contains an unpaired UTF-16 surrogate",
    )? {
        Ok(s) => s,
        Err(e) => return error_object(&ctx, &e),
    };
    match Signal::parse(&text) {
        Ok(sig) => {
            let out = ok_object(&ctx)?;
            out.prop(
                "signal",
                Property::from(sig.as_str())
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
            Ok(out)
        }
        Err(e) => error_object(&ctx, &e),
    }
}

fn host_validate_timeout_ms<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "timeout must be a number"));
    };
    match parse_duration_ms(&ctx, val, false, "timeout")? {
        Ok(_) => ok_object(&ctx),
        Err(e) => error_object(&ctx, &e),
    }
}

fn host_parse_string_array<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "parseStringArray requires 2 arguments",
        ));
    }
    let label = JsString::from_value(args.0[1].clone())
        .and_then(|s| s.to_string())
        .unwrap_or_else(|_| "args".to_owned());
    let items = match parse_string_array_inner(&ctx, &args.0[0], &label, false)? {
        Ok(items) => items,
        Err(e) => return error_object(&ctx, &e),
    };
    let arr = Array::new(ctx.clone())?;
    for (idx, item) in items.into_iter().enumerate() {
        arr.as_object().prop(
            idx as u32,
            Property::from(item).writable().enumerable().configurable(),
        )?;
    }
    let out = ok_object(&ctx)?;
    out.prop(
        "items",
        Property::from(arr).writable().enumerable().configurable(),
    )?;
    Ok(out)
}

fn host_parse_env_object<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "env must be a plain object"));
    };
    if val.is_undefined() {
        return Err(Exception::throw_type(&ctx, "env must be a plain object"));
    }
    let pairs = match parse_env_object_inner(&ctx, val)? {
        Ok(pairs) => pairs,
        Err(e) => return error_object(&ctx, &e),
    };
    let arr = pairs_to_js_array(&ctx, pairs)?;
    let out = ok_object(&ctx)?;
    out.prop(
        "pairs",
        Property::from(arr).writable().enumerable().configurable(),
    )?;
    Ok(out)
}

fn pairs_to_js_array<'js>(
    ctx: &Ctx<'js>,
    pairs: Vec<(String, Option<String>)>,
) -> Result<Array<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, (k, v)) in pairs.into_iter().enumerate() {
        let pair = Array::new(ctx.clone())?;
        pair.as_object().prop(
            0u32,
            Property::from(k).writable().enumerable().configurable(),
        )?;
        let value = match v {
            Some(v) => Value::from_string(JsString::from_str(ctx.clone(), &v)?),
            None => Value::new_null(ctx.clone()),
        };
        pair.as_object().prop(
            1u32,
            Property::from(value).writable().enumerable().configurable(),
        )?;
        arr.as_object().prop(
            idx as u32,
            Property::from(pair).writable().enumerable().configurable(),
        )?;
    }
    Ok(arr)
}

#[derive(Default)]
struct RawCommandOptions<'js> {
    args: Option<Value<'js>>,
    cwd: Option<Value<'js>>,
    env: Option<Value<'js>>,
    clear_env: Option<Value<'js>>,
    env_remove: Option<Value<'js>>,
    stdin: Option<Value<'js>>,
    stdout: Option<Value<'js>>,
    stderr: Option<Value<'js>>,
    timeout_ms: Option<Value<'js>>,
    timeout: Option<Value<'js>>,
    max_output_bytes: Option<Value<'js>>,
    kill_signal: Option<Value<'js>>,
    kill_grace_ms: Option<Value<'js>>,
    kill_grace: Option<Value<'js>>,
    log: Option<Value<'js>>,
    shell_args: Option<Value<'js>>,
    inherit_stdio: Option<Value<'js>>,
}

fn host_parse_command_options<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let mut fields = RawCommandOptions::default();
    let mut unknown = false;
    parse_options(
        &ctx,
        args.0.first(),
        "command options must be a plain object",
        |_ctx, key, val| {
            if unknown {
                return Ok(());
            }
            match key {
                "args" => fields.args = Some(val.clone()),
                "cwd" => fields.cwd = Some(val.clone()),
                "env" => fields.env = Some(val.clone()),
                "clearEnv" => fields.clear_env = Some(val.clone()),
                "envRemove" => fields.env_remove = Some(val.clone()),
                "stdin" => fields.stdin = Some(val.clone()),
                "stdout" => fields.stdout = Some(val.clone()),
                "stderr" => fields.stderr = Some(val.clone()),
                "timeoutMs" => fields.timeout_ms = Some(val.clone()),
                "timeout" => fields.timeout = Some(val.clone()),
                "maxOutputBytes" => fields.max_output_bytes = Some(val.clone()),
                "killSignal" => fields.kill_signal = Some(val.clone()),
                "killGraceMs" => fields.kill_grace_ms = Some(val.clone()),
                "killGrace" => fields.kill_grace = Some(val.clone()),
                "log" => fields.log = Some(val.clone()),
                "shellArgs" => fields.shell_args = Some(val.clone()),
                "inheritStdio" => fields.inherit_stdio = Some(val.clone()),
                "signal" => {}
                _ => unknown = true,
            }
            Ok(())
        },
    )?;
    if unknown {
        return Err(Exception::throw_type(&ctx, "unknown command option"));
    }

    let out = ok_object(&ctx)?;

    if let Some(ref val) = fields.args
        && !val.is_undefined()
    {
        let items = match parse_string_array_inner(&ctx, val, "options.args", false)? {
            Ok(items) => items,
            Err(e) => return error_object(&ctx, &e),
        };
        let arr = Array::new(ctx.clone())?;
        for (idx, item) in items.into_iter().enumerate() {
            arr.as_object().prop(
                idx as u32,
                Property::from(item).writable().enumerable().configurable(),
            )?;
        }
        out.prop(
            "args",
            Property::from(arr).writable().enumerable().configurable(),
        )?;
    }

    if let Some(ref val) = fields.cwd
        && !val.is_undefined()
    {
        let cwd = match read_strict_string(
            &ctx,
            val,
            "options.cwd must be a string",
            "working directory contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => s,
            Err(e) => return error_object(&ctx, &e),
        };
        if cwd.is_empty() || cwd.contains('\0') {
            return error_object(
                &ctx,
                &ExecError::InvalidArgument {
                    reason: "working directory must not be empty or contain NUL",
                },
            );
        }
        out.prop(
            "cwd",
            Property::from(cwd).writable().enumerable().configurable(),
        )?;
    }

    if let Some(ref flag_val) = fields.clear_env
        && !flag_val.is_undefined()
    {
        let Some(b) = flag_val.as_bool() else {
            return Err(Exception::throw_type(
                &ctx,
                "options.clearEnv must be a boolean",
            ));
        };
        if b {
            out.prop(
                "clearEnv",
                Property::from(true).writable().enumerable().configurable(),
            )?;
        }
    }

    if let Some(ref val) = fields.env
        && !val.is_undefined()
    {
        let pairs = match parse_env_object_inner(&ctx, val)? {
            Ok(pairs) => pairs,
            Err(e) => return error_object(&ctx, &e),
        };
        let arr = pairs_to_js_array(&ctx, pairs)?;
        out.prop(
            "env",
            Property::from(arr).writable().enumerable().configurable(),
        )?;
    }

    if let Some(ref val) = fields.env_remove
        && !val.is_undefined()
    {
        let keys = match parse_string_array_inner(&ctx, val, "options.envRemove", true)? {
            Ok(keys) => keys,
            Err(e) => return error_object(&ctx, &e),
        };
        let arr = Array::new(ctx.clone())?;
        for (idx, k) in keys.into_iter().enumerate() {
            if k.contains('=') {
                return error_object(
                    &ctx,
                    &ExecError::InvalidArgument {
                        reason: "environment variable key must not contain '='",
                    },
                );
            }
            arr.as_object().prop(
                idx as u32,
                Property::from(k).writable().enumerable().configurable(),
            )?;
        }
        out.prop(
            "envRemove",
            Property::from(arr).writable().enumerable().configurable(),
        )?;
    }

    if let Some(ref val) = fields.stdin
        && !val.is_undefined()
    {
        let stdin_obj = Object::new(ctx.clone())?;
        if val.is_string() {
            let s = match read_strict_string(
                &ctx,
                val,
                "options.stdin must be a mode, Uint8Array, or { data }",
                "stdin string contains an unpaired UTF-16 surrogate",
            )? {
                Ok(s) => s,
                Err(e) => return error_object(&ctx, &e),
            };
            if s == "inherit" || s == "piped" || s == "null" {
                stdin_obj.prop(
                    "kind",
                    Property::from(s).writable().enumerable().configurable(),
                )?;
            } else {
                return error_object(
                    &ctx,
                    &ExecError::InvalidArgument {
                        reason: "stdin must be 'inherit', 'piped', 'null', a Uint8Array, or { data }",
                    },
                );
            }
        } else if TypedArray::<u8>::from_value(val.clone()).is_ok() {
            let bytes = with_uint8_array_bytes(
                &ctx,
                val,
                "options.stdin must be a string or Uint8Array",
                |slice| Ok(slice.to_vec()),
            )?;
            let ta = TypedArray::<u8>::new(ctx.clone(), bytes)?;
            stdin_obj.prop(
                "kind",
                Property::from("bytes")
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
            stdin_obj.prop(
                "data",
                Property::from(ta).writable().enumerable().configurable(),
            )?;
        } else if val.is_object() && !val.is_array() {
            let obj = val.as_object().ok_or(rquickjs::Error::Unknown)?;
            let Some(data) = own_data_property(
                &ctx,
                obj.as_raw(),
                c"data",
                "stdin data must be an own data property",
            )?
            .filter(|v| !v.is_undefined()) else {
                return error_object(
                    &ctx,
                    &ExecError::InvalidArgument {
                        reason: "stdin data must be an own data property",
                    },
                );
            };
            if data.is_string() {
                let s = match read_strict_string(
                    &ctx,
                    &data,
                    "stdin data must be a string or Uint8Array",
                    "stdin string contains an unpaired UTF-16 surrogate",
                )? {
                    Ok(s) => s,
                    Err(e) => return error_object(&ctx, &e),
                };
                stdin_obj.prop(
                    "kind",
                    Property::from("text")
                        .writable()
                        .enumerable()
                        .configurable(),
                )?;
                stdin_obj.prop(
                    "data",
                    Property::from(s).writable().enumerable().configurable(),
                )?;
            } else {
                let bytes = with_uint8_array_bytes(
                    &ctx,
                    &data,
                    "stdin data must be a string or Uint8Array",
                    |slice| Ok(slice.to_vec()),
                )?;
                let ta = TypedArray::<u8>::new(ctx.clone(), bytes)?;
                stdin_obj.prop(
                    "kind",
                    Property::from("bytes")
                        .writable()
                        .enumerable()
                        .configurable(),
                )?;
                stdin_obj.prop(
                    "data",
                    Property::from(ta).writable().enumerable().configurable(),
                )?;
            }
        } else {
            let bytes = with_uint8_array_bytes(
                &ctx,
                val,
                "options.stdin must be a string or Uint8Array",
                |slice| Ok(slice.to_vec()),
            )?;
            let ta = TypedArray::<u8>::new(ctx.clone(), bytes)?;
            stdin_obj.prop(
                "kind",
                Property::from("bytes")
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
            stdin_obj.prop(
                "data",
                Property::from(ta).writable().enumerable().configurable(),
            )?;
        }
        out.prop(
            "stdin",
            Property::from(stdin_obj)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }

    for (key, field_val) in [("stdout", fields.stdout), ("stderr", fields.stderr)] {
        if let Some(ref val) = field_val
            && !val.is_undefined()
        {
            let mode = match read_strict_string(
                &ctx,
                val,
                &format!("options.{key} must be a string"),
                "stdio mode contains an unpaired UTF-16 surrogate",
            )? {
                Ok(s) => s,
                Err(e) => return error_object(&ctx, &e),
            };
            if mode != "inherit" && mode != "piped" && mode != "null" {
                return error_object(
                    &ctx,
                    &ExecError::InvalidArgument {
                        reason: "stdio mode must be 'inherit', 'piped', or 'null'",
                    },
                );
            }
            out.prop(
                key,
                Property::from(mode).writable().enumerable().configurable(),
            )?;
        }
    }

    let timeout_val = match (fields.timeout_ms, fields.timeout) {
        (Some(a), Some(b)) if !a.is_undefined() && !b.is_undefined() => {
            return error_object(
                &ctx,
                &ExecError::InvalidArgument {
                    reason: "cannot specify both timeout and timeoutMs",
                },
            );
        }
        (Some(a), _) if !a.is_undefined() => Some(a),
        (_, Some(b)) if !b.is_undefined() => Some(b),
        _ => None,
    };
    if let Some(val) = timeout_val {
        if let Err(e) = parse_duration_ms(&ctx, &val, false, "timeout")? {
            return error_object(&ctx, &e);
        }
        out.prop(
            "timeoutMs",
            Property::from(val).writable().enumerable().configurable(),
        )?;
    }

    if let Some(ref val) = fields.max_output_bytes
        && !val.is_undefined()
    {
        if !val.is_number() {
            return Err(Exception::throw_type(
                &ctx,
                "options.maxOutputBytes must be a number",
            ));
        }
        let Some(num) = val.as_number() else {
            return Err(Exception::throw_type(
                &ctx,
                "options.maxOutputBytes must be a number",
            ));
        };
        if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > MAX_OUTPUT_BYTES as f64 {
            return error_object(
                &ctx,
                &ExecError::InvalidArgument {
                    reason: "maxOutputBytes exceeds hard limit of 64 MiB",
                },
            );
        }
        out.prop(
            "maxOutputBytes",
            Property::from(num).writable().enumerable().configurable(),
        )?;
    }

    if let Some(ref val) = fields.kill_signal
        && !val.is_undefined()
    {
        let sig_str = match read_strict_string(
            &ctx,
            val,
            "options.killSignal must be a string",
            "signal contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => s,
            Err(e) => return error_object(&ctx, &e),
        };
        let sig = match Signal::parse(&sig_str) {
            Ok(s) => s,
            Err(e) => return error_object(&ctx, &e),
        };
        out.prop(
            "killSignal",
            Property::from(sig.as_str())
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }

    let kill_grace_val = match (fields.kill_grace_ms, fields.kill_grace) {
        (Some(a), Some(b)) if !a.is_undefined() && !b.is_undefined() => {
            return error_object(
                &ctx,
                &ExecError::InvalidArgument {
                    reason: "cannot specify both killGrace and killGraceMs",
                },
            );
        }
        (Some(a), _) if !a.is_undefined() => Some(a),
        (_, Some(b)) if !b.is_undefined() => Some(b),
        _ => None,
    };
    if let Some(val) = kill_grace_val {
        if let Err(e) = parse_duration_ms(&ctx, &val, true, "killGrace")? {
            return error_object(&ctx, &e);
        }
        out.prop(
            "killGraceMs",
            Property::from(val).writable().enumerable().configurable(),
        )?;
    }

    if let Some(ref val) = fields.shell_args
        && !val.is_undefined()
    {
        let items = match parse_string_array_inner(&ctx, val, "options.shellArgs", false)? {
            Ok(items) => items,
            Err(e) => return error_object(&ctx, &e),
        };
        let arr = Array::new(ctx.clone())?;
        for (idx, item) in items.into_iter().enumerate() {
            arr.as_object().prop(
                idx as u32,
                Property::from(item).writable().enumerable().configurable(),
            )?;
        }
        out.prop(
            "shellArgs",
            Property::from(arr).writable().enumerable().configurable(),
        )?;
    }

    if let Some(ref val) = fields.inherit_stdio
        && !val.is_undefined()
    {
        let Some(b) = val.as_bool() else {
            return Err(Exception::throw_type(
                &ctx,
                "options.inheritStdio must be a boolean",
            ));
        };
        out.prop(
            "inheritStdio",
            Property::from(b).writable().enumerable().configurable(),
        )?;
    }

    if let Some(val) = fields.log
        && !val.is_undefined()
    {
        if !unsafe { qjs::JS_IsFunction(ctx.as_raw().as_ptr(), val.as_raw()) } {
            return Err(Exception::throw_type(
                &ctx,
                "options.log must be a function",
            ));
        }
        out.prop(
            "log",
            Property::from(val).writable().enumerable().configurable(),
        )?;
    }

    Ok(out)
}

#[derive(Default)]
struct RawPathFinderOptions<'js> {
    name: Option<Value<'js>>,
    executable: Option<Value<'js>>,
    env_variable: Option<Value<'js>>,
    cached: Option<Value<'js>>,
    no_cache: Option<Value<'js>>,
    windows: Option<Value<'js>>,
    linux: Option<Value<'js>>,
    darwin: Option<Value<'js>>,
}

fn host_parse_path_finder_options<'js>(
    ctx: Ctx<'js>,
    args: Rest<Value<'js>>,
) -> Result<Object<'js>> {
    let Some(opts_val) = args.0.first() else {
        return Err(Exception::throw_type(
            &ctx,
            "PathFinder options must be a plain object",
        ));
    };
    if opts_val.is_undefined() {
        return Err(Exception::throw_type(
            &ctx,
            "PathFinder options must be a plain object",
        ));
    }

    let mut fields = RawPathFinderOptions::default();
    let mut unknown = false;
    parse_options(
        &ctx,
        Some(opts_val),
        "PathFinder options must be a plain object",
        |_ctx, key, val| {
            if unknown {
                return Ok(());
            }
            match key {
                "name" => fields.name = Some(val.clone()),
                "executable" => fields.executable = Some(val.clone()),
                "envVariable" => fields.env_variable = Some(val.clone()),
                "cached" => fields.cached = Some(val.clone()),
                "noCache" => fields.no_cache = Some(val.clone()),
                "windows" => fields.windows = Some(val.clone()),
                "linux" => fields.linux = Some(val.clone()),
                "darwin" => fields.darwin = Some(val.clone()),
                _ => unknown = true,
            }
            Ok(())
        },
    )?;
    if unknown {
        return Err(Exception::throw_type(&ctx, "unknown PathFinder option"));
    }

    let out = ok_object(&ctx)?;
    let Some(ref name_val) = fields.name else {
        return Err(Exception::throw_type(
            &ctx,
            "options.name must be a non-empty string",
        ));
    };
    let name_str = match read_strict_string(
        &ctx,
        name_val,
        "options.name must be a string",
        "options.name contains an unpaired UTF-16 surrogate",
    )? {
        Ok(s) if !s.is_empty() && !s.contains('\0') => s,
        _ => {
            return Err(Exception::throw_type(
                &ctx,
                "options.name must be a non-empty string without NUL bytes",
            ));
        }
    };
    out.prop(
        "name",
        Property::from(name_str)
            .writable()
            .enumerable()
            .configurable(),
    )?;

    for (key, field) in [
        ("executable", fields.executable),
        ("envVariable", fields.env_variable),
        ("cached", fields.cached),
    ] {
        if let Some(ref val) = field
            && !val.is_undefined()
        {
            let s = match read_strict_string(
                &ctx,
                val,
                &format!("options.{key} must be a string"),
                "option string contains an unpaired UTF-16 surrogate",
            )? {
                Ok(s) => s,
                Err(_) => {
                    return Err(Exception::throw_type(
                        &ctx,
                        &format!("options.{key} contains an unpaired UTF-16 surrogate"),
                    ));
                }
            };
            if s.contains('\0') || (key == "envVariable" && s.contains('=')) {
                return Err(Exception::throw_type(
                    &ctx,
                    &format!("options.{key} contains invalid characters"),
                ));
            }
            out.prop(
                key,
                Property::from(s).writable().enumerable().configurable(),
            )?;
        }
    }

    if let Some(ref val) = fields.no_cache
        && !val.is_undefined()
    {
        let Some(b) = val.as_bool() else {
            return Err(Exception::throw_type(
                &ctx,
                "options.noCache must be a boolean",
            ));
        };
        out.prop(
            "noCache",
            Property::from(b).writable().enumerable().configurable(),
        )?;
    }

    for (key, field) in [
        ("windows", fields.windows),
        ("linux", fields.linux),
        ("darwin", fields.darwin),
    ] {
        if let Some(ref val) = field
            && !val.is_undefined()
        {
            let items = match parse_string_array_inner(&ctx, val, key, false)? {
                Ok(items) => items,
                Err(_) => {
                    return Err(Exception::throw_type(
                        &ctx,
                        "platform path list must be an array of strings without NUL bytes",
                    ));
                }
            };
            let arr = Array::new(ctx.clone())?;
            for (idx, item) in items.into_iter().enumerate() {
                arr.as_object().prop(
                    idx as u32,
                    Property::from(item).writable().enumerable().configurable(),
                )?;
            }
            out.prop(
                key,
                Property::from(arr).writable().enumerable().configurable(),
            )?;
        }
    }

    Ok(out)
}

fn host_is_executable_file<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<bool> {
    let Some(val) = args.0.first() else {
        return Ok(false);
    };
    let Ok(Ok(s)) = read_strict_string(&ctx, val, "path must be a string", "invalid path") else {
        return Ok(false);
    };
    Ok(is_executable_file(Path::new(&s)))
}

fn host_env_var<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let Some(val) = args.0.first() else {
        return Ok(Value::new_null(ctx));
    };
    let Ok(Ok(s)) = read_strict_string(&ctx, val, "name must be a string", "invalid name") else {
        return Ok(Value::new_null(ctx));
    };
    match env_var(&s) {
        Some(v) => Ok(JsString::from_str(ctx, &v)?.into_value()),
        None => Ok(Value::new_null(ctx)),
    }
}

fn host_expand_env_path<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let Some(val) = args.0.first() else {
        return Ok(Value::new_null(ctx));
    };
    let Ok(Ok(s)) = read_strict_string(&ctx, val, "template must be a string", "invalid template")
    else {
        return Ok(Value::new_null(ctx));
    };
    match expand_env_path(&s) {
        Some(v) => Ok(JsString::from_str(ctx, &v)?.into_value()),
        None => Ok(Value::new_null(ctx)),
    }
}

fn host_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "darwin",
        _ => "linux",
    }
}

fn build_spec_from_js<'js>(
    ctx: &Ctx<'js>,
    spec_val: &Value<'js>,
) -> Result<std::result::Result<CommandSpec, ExecError>> {
    let raw_obj = spec_val.as_raw();
    let Some(program_val) = own_data_property(ctx, raw_obj, c"program", "invalid command spec")?
    else {
        return Err(Exception::throw_type(ctx, "invalid command spec"));
    };
    let program = match read_strict_string(
        ctx,
        &program_val,
        "program must be a string",
        "program name contains an unpaired UTF-16 surrogate",
    )? {
        Ok(s) => s,
        Err(e) => return Ok(Err(e)),
    };
    let mut spec = match CommandSpec::new(program) {
        Ok(s) => s,
        Err(e) => return Ok(Err(e)),
    };

    if let Some(args_val) = own_data_property(ctx, raw_obj, c"args", "invalid command spec")? {
        let args = match parse_string_array_inner(ctx, &args_val, "args", false)? {
            Ok(a) => a,
            Err(e) => return Ok(Err(e)),
        };
        spec = match spec.args(args) {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
    }

    if let Some(cwd_val) = own_data_property(ctx, raw_obj, c"cwd", "invalid command spec")?
        && !cwd_val.is_undefined()
    {
        let cwd = match read_strict_string(
            ctx,
            &cwd_val,
            "cwd must be a string",
            "working directory contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        spec = match spec.cwd(cwd) {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
    }

    if let Some(clear_val) = own_data_property(ctx, raw_obj, c"clearEnv", "invalid command spec")?
        && clear_val.as_bool() == Some(true)
    {
        spec = spec.env_clear();
    }

    if let Some(ops_val) = own_data_property(ctx, raw_obj, c"envOps", "invalid command spec")?
        && !ops_val.is_undefined()
        && let Some(ops_arr) = ops_val.as_array()
    {
        for idx in 0..ops_arr.len() as u32 {
            let Some(op_val) = own_array_element(ctx, ops_arr, idx, "invalid env op")? else {
                continue;
            };
            let Some(op_arr) = op_val.as_array() else {
                continue;
            };
            let Some(kind_val) = own_array_element(ctx, op_arr, 0, "invalid env op")? else {
                continue;
            };
            let kind = JsString::from_value(kind_val)
                .and_then(|s| s.to_string())
                .unwrap_or_default();
            let Some(key_val) = own_array_element(ctx, op_arr, 1, "invalid env op")? else {
                continue;
            };
            let key = match read_strict_string(
                ctx,
                &key_val,
                "env key must be a string",
                "env key contains an unpaired UTF-16 surrogate",
            )? {
                Ok(k) => k,
                Err(e) => return Ok(Err(e)),
            };
            if kind == "remove" {
                spec = match spec.env_remove(key) {
                    Ok(s) => s,
                    Err(e) => return Ok(Err(e)),
                };
            } else if kind == "set" {
                let Some(val_val) = own_array_element(ctx, op_arr, 2, "invalid env op")? else {
                    continue;
                };
                let val = match read_strict_string(
                    ctx,
                    &val_val,
                    "env value must be a string",
                    "env value contains an unpaired UTF-16 surrogate",
                )? {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                spec = match spec.env(key, val) {
                    Ok(s) => s,
                    Err(e) => return Ok(Err(e)),
                };
            }
        }
    }

    if let Some(stdin_val) = own_data_property(ctx, raw_obj, c"stdin", "invalid command spec")?
        && !stdin_val.is_undefined()
    {
        let stdin_raw = stdin_val.as_raw();
        let Some(kind_val) = own_data_property(ctx, stdin_raw, c"kind", "invalid stdin spec")?
        else {
            return Err(Exception::throw_type(ctx, "invalid stdin spec"));
        };
        let kind = JsString::from_value(kind_val)?.to_string()?;
        spec = match kind.as_str() {
            "inherit" => spec.stdin(StdioMode::Inherit),
            "piped" => spec.stdin(StdioMode::Piped),
            "null" => spec.stdin(StdioMode::Null),
            "text" => {
                let Some(data_val) =
                    own_data_property(ctx, stdin_raw, c"data", "invalid stdin spec")?
                else {
                    return Err(Exception::throw_type(ctx, "invalid stdin data"));
                };
                let text = match read_strict_string(
                    ctx,
                    &data_val,
                    "stdin data must be a string",
                    "stdin text contains an unpaired UTF-16 surrogate",
                )? {
                    Ok(t) => t,
                    Err(e) => return Ok(Err(e)),
                };
                spec.stdin_bytes(text.into_bytes())
            }
            "bytes" => {
                let Some(data_val) =
                    own_data_property(ctx, stdin_raw, c"data", "invalid stdin spec")?
                else {
                    return Err(Exception::throw_type(ctx, "invalid stdin data"));
                };
                let bytes = with_uint8_array_bytes(
                    ctx,
                    &data_val,
                    "stdin data must be a Uint8Array",
                    |slice| Ok(slice.to_vec()),
                )?;
                spec.stdin_bytes(bytes)
            }
            _ => {
                return Ok(Err(ExecError::InvalidArgument {
                    reason: "invalid stdin mode",
                }));
            }
        };
    }

    if let Some(stdout_val) = own_data_property(ctx, raw_obj, c"stdout", "invalid command spec")?
        && !stdout_val.is_undefined()
    {
        let mode = JsString::from_value(stdout_val)?.to_string()?;
        let stdio = match mode.as_str() {
            "inherit" => StdioMode::Inherit,
            "piped" => StdioMode::Piped,
            "null" => StdioMode::Null,
            _ => {
                return Ok(Err(ExecError::InvalidArgument {
                    reason: "stdout mode must be 'inherit', 'piped', or 'null'",
                }));
            }
        };
        spec = match spec.stdout(stdio) {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
    }

    if let Some(stderr_val) = own_data_property(ctx, raw_obj, c"stderr", "invalid command spec")?
        && !stderr_val.is_undefined()
    {
        let mode = JsString::from_value(stderr_val)?.to_string()?;
        let stdio = match mode.as_str() {
            "inherit" => StdioMode::Inherit,
            "piped" => StdioMode::Piped,
            "null" => StdioMode::Null,
            _ => {
                return Ok(Err(ExecError::InvalidArgument {
                    reason: "stderr mode must be 'inherit', 'piped', or 'null'",
                }));
            }
        };
        spec = match spec.stderr(stdio) {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
    }

    if let Some(timeout_val) =
        own_data_property(ctx, raw_obj, c"timeoutMs", "invalid command spec")?
        && !timeout_val.is_undefined()
    {
        let dur = match parse_duration_ms(ctx, &timeout_val, false, "timeout")? {
            Ok(d) => d,
            Err(e) => return Ok(Err(e)),
        };
        spec = match spec.timeout(dur) {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
    }

    if let Some(max_val) =
        own_data_property(ctx, raw_obj, c"maxOutputBytes", "invalid command spec")?
        && !max_val.is_undefined()
    {
        let Some(num) = max_val.as_number().filter(|_| max_val.is_number()) else {
            return Err(Exception::throw_type(
                ctx,
                "maxOutputBytes must be a number",
            ));
        };
        if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > MAX_OUTPUT_BYTES as f64 {
            return Ok(Err(ExecError::InvalidArgument {
                reason: "maxOutputBytes exceeds hard limit of 64 MiB",
            }));
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            spec = match spec.max_output_bytes(num as usize) {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            };
        }
    }

    if let Some(sig_val) = own_data_property(ctx, raw_obj, c"killSignal", "invalid command spec")?
        && !sig_val.is_undefined()
    {
        let sig_str = match read_strict_string(
            ctx,
            &sig_val,
            "killSignal must be a string",
            "signal contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        let sig = match Signal::parse(&sig_str) {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        spec = spec.kill_signal(sig);
    }

    if let Some(grace_val) =
        own_data_property(ctx, raw_obj, c"killGraceMs", "invalid command spec")?
        && !grace_val.is_undefined()
    {
        let dur = match parse_duration_ms(ctx, &grace_val, true, "killGraceMs")? {
            Ok(d) => d,
            Err(e) => return Ok(Err(e)),
        };
        spec = match spec.kill_grace(dur) {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
    }

    Ok(Ok(spec))
}

fn command_output_to_js<'js>(ctx: &Ctx<'js>, output: CommandOutput) -> Result<Object<'js>> {
    let holds = output.budget;
    let stdout_ta = uint8_array_retaining_budget(ctx, output.stdout, holds.clone())?;
    let stderr_ta = uint8_array_retaining_budget(ctx, output.stderr, holds)?;
    let out = ok_object(ctx)?;
    out.prop(
        "stdoutBytes",
        Property::from(stdout_ta)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "stderrBytes",
        Property::from(stderr_ta)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "code",
        Property::from(f64::from(output.code))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    let sig_val = match output.signal {
        Some(s) => JsString::from_str(ctx.clone(), &s)?.into_value(),
        None => Value::new_null(ctx.clone()),
    };
    out.prop(
        "signal",
        Property::from(sig_val)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "success",
        Property::from(output.success)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "timedOut",
        Property::from(output.timed_out)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "truncated",
        Property::from(output.truncated)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(out)
}

fn command_status_to_js<'js>(ctx: &Ctx<'js>, status: CommandStatus) -> Result<Object<'js>> {
    let out = ok_object(ctx)?;
    out.prop(
        "code",
        Property::from(f64::from(status.code))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    let sig_val = match status.signal {
        Some(s) => JsString::from_str(ctx.clone(), &s)?.into_value(),
        None => Value::new_null(ctx.clone()),
    };
    out.prop(
        "signal",
        Property::from(sig_val)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "success",
        Property::from(status.success)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "timedOut",
        Property::from(status.timed_out)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn dispatch_exec_worker<'js, R, F, M>(
    ctx: &Ctx<'js>,
    cancel: Option<CancelHandle>,
    work: F,
    to_js: M,
) -> Result<Value<'js>>
where
    R: Send + 'static,
    F: FnOnce() -> R + Send + 'static,
    M: for<'a> FnOnce(&Ctx<'a>, R) -> Result<Object<'a>> + Send + 'static,
{
    let state = ctx
        .userdata::<super::vael::VaelState>()
        .ok_or(rquickjs::Error::Unknown)?;
    let mut reactor = state.reactor.borrow_mut();
    let completions = reactor.completions_handle();
    let (op_id, promise) = reactor.create_promise(ctx, false, cancel)?;
    let dispatch = reactor.spawn_worker(Box::new(move || {
        let res = work();
        completions.push_resolve(
            op_id,
            Box::new(move |ctx| match to_js(ctx, res) {
                Ok(obj) => Ok(JsOutcome::Resolve(obj.into_value())),
                Err(rquickjs::Error::Exception) if ctx.has_exception() => {
                    Ok(JsOutcome::Reject(ctx.catch()))
                }
                Err(err) => Err(err),
            }),
        );
    }));
    if let Err(err) = dispatch {
        let _ = reactor.cancel_op(op_id);
        drop(reactor);
        let msg = match err {
            WorkerDispatchError::QueueFull => "exec worker queue is full",
            WorkerDispatchError::Closed => "exec worker pool is closed",
        };
        let obj = error_object(
            ctx,
            &ExecError::Io {
                context: "async exec worker",
                source: io::Error::other(msg),
            },
        )?;
        return resolved_promise(ctx, obj.into_value());
    }
    Ok(promise.into_value())
}

#[cfg(target_arch = "wasm32")]
fn dispatch_exec_worker<'js, R, F, M>(
    ctx: &Ctx<'js>,
    _cancel: Option<()>,
    _work: F,
    _to_js: M,
) -> Result<Value<'js>>
where
    R: Send + 'static,
    F: FnOnce() -> R + Send + 'static,
    M: for<'a> FnOnce(&Ctx<'a>, R) -> Result<Object<'a>> + Send + 'static,
{
    let obj = error_object(
        ctx,
        &ExecError::Io {
            context: "async exec worker",
            source: io::Error::other("async exec is unavailable on this target"),
        },
    )?;
    resolved_promise(ctx, obj.into_value())
}

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn apply_runtime_env<'js>(
    ctx: &Ctx<'js>,
    mut spec: CommandSpec,
) -> std::result::Result<CommandSpec, ExecError> {
    if spec.is_env_cleared() {
        return Ok(spec);
    }
    if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
        let entries = state.env_store.borrow().entries_snapshot();
        spec = spec.env_base(entries)?;
    }
    Ok(spec)
}

#[cfg(not(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
)))]
fn apply_runtime_env<'js>(
    _ctx: &Ctx<'js>,
    spec: CommandSpec,
) -> std::result::Result<CommandSpec, ExecError> {
    Ok(spec)
}

/// Worker-env snapshot for `vael:exec/script`, mirroring
/// [`apply_runtime_env`] on `Command`: the runner is seeded from this block
/// alone and never reads the ambient host process environment.
#[cfg(not(target_arch = "wasm32"))]
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn script_env_base<'js>(ctx: &Ctx<'js>) -> Option<BTreeMap<String, String>> {
    ctx.userdata::<crate::vael::VaelState>().map(|state| {
        state
            .env_store
            .borrow()
            .entries_snapshot()
            .into_iter()
            .collect()
    })
}

#[cfg(not(target_arch = "wasm32"))]
#[cfg(not(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
)))]
fn script_env_base<'js>(_ctx: &Ctx<'js>) -> Option<BTreeMap<String, String>> {
    None
}

fn host_exec_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(spec_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "execSync requires a spec"));
    };
    let spec = match build_spec_from_js(&ctx, spec_val)?.and_then(|s| apply_runtime_env(&ctx, s)) {
        Ok(s) => s,
        Err(e) => return error_object(&ctx, &e),
    };
    let output = match exec_sync(&spec) {
        Ok(o) => o,
        Err(e) => return error_object(&ctx, &e),
    };
    command_output_to_js(&ctx, output)
}

fn host_exec_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let Some(spec_val) = args.0.first() else {
            return Err(Exception::throw_type(ctx, "execAsync requires a spec"));
        };
        let spec = match build_spec_from_js(ctx, spec_val)?.and_then(|s| apply_runtime_env(ctx, s))
        {
            Ok(s) => s,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        dispatch_exec_worker(
            ctx,
            None,
            move || exec_sync(&spec),
            |ctx, res| match res {
                Ok(out) => command_output_to_js(ctx, out),
                Err(e) => error_object(ctx, &e),
            },
        )
    })
}

fn host_run_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(spec_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "runSync requires a spec"));
    };
    let spec = match build_spec_from_js(&ctx, spec_val)?.and_then(|s| apply_runtime_env(&ctx, s)) {
        Ok(s) => s,
        Err(e) => return error_object(&ctx, &e),
    };
    let status = match run_sync(&spec) {
        Ok(s) => s,
        Err(e) => return error_object(&ctx, &e),
    };
    command_status_to_js(&ctx, status)
}

fn host_run_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let Some(spec_val) = args.0.first() else {
            return Err(Exception::throw_type(ctx, "runAsync requires a spec"));
        };
        let spec = match build_spec_from_js(ctx, spec_val)?.and_then(|s| apply_runtime_env(ctx, s))
        {
            Ok(s) => s,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        dispatch_exec_worker(
            ctx,
            None,
            move || run_sync(&spec),
            |ctx, res| match res {
                Ok(status) => command_status_to_js(ctx, status),
                Err(e) => error_object(ctx, &e),
            },
        )
    })
}

fn disposed_child_error() -> ExecError {
    ExecError::InvalidArgument {
        reason: "child process handle is disposed",
    }
}

fn get_child_inner(
    ctx: &Ctx<'_>,
    handle_val: &Value<'_>,
) -> Result<std::result::Result<(u64, Arc<ChildInner>), ExecError>> {
    let cls = handle_val
        .as_object()
        .and_then(Class::<ChildProcessBrand>::from_object)
        .ok_or_else(|| Exception::throw_type(ctx, "invalid ChildProcess receiver"))?;
    let (id, table_opt) = {
        let brand = cls.borrow();
        (brand.id, brand.table.upgrade())
    };
    let Some(table) = table_opt else {
        return Ok(Err(disposed_child_error()));
    };
    match table.borrow().get(id) {
        Some(inner) => Ok(Ok((id, inner))),
        None => Ok(Err(disposed_child_error())),
    }
}

fn host_spawn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(spec_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "spawn requires a spec"));
    };
    let spec = match build_spec_from_js(&ctx, spec_val)?.and_then(|s| apply_runtime_env(&ctx, s)) {
        Ok(s) => s,
        Err(e) => return error_object(&ctx, &e),
    };
    {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if state.exec_children.borrow().is_full() {
            return error_object(
                &ctx,
                &ExecError::InvalidArgument {
                    reason: "maximum number of open ChildProcess handles exceeded",
                },
            );
        }
    }

    let max_output_bytes = spec.get_max_output_bytes();
    let timeout = spec.get_timeout();
    let kill_signal = spec.get_kill_signal();
    let kill_grace = spec.get_kill_grace();

    let mut spawned = match spawn(&spec) {
        Ok(child) => child,
        Err(e) => return error_object(&ctx, &e),
    };

    let pid = spawned.pid();
    let stdin = spawned.take_stdin();
    let stdout = spawned.take_stdout();
    let stderr = spawned.take_stderr();

    let inner = Arc::new(ChildInner {
        max_output_bytes,
        timeout,
        kill_signal,
        kill_grace,
        child: Mutex::new(Some(spawned)),
        stdin: Arc::new(Mutex::new(stdin)),
        stdout: Arc::new(Mutex::new(stdout)),
        stderr: Arc::new(Mutex::new(stderr)),
        stdin_closed: AtomicBool::new(false),
        disposed: AtomicBool::new(false),
        aborted: AtomicBool::new(false),
        io_slots: Mutex::new(HashMap::new()),
        next_io: AtomicU64::new(1),
        stdin_tokens: Mutex::new(Vec::new()),
        #[cfg(not(target_arch = "wasm32"))]
        runner_guard: Mutex::new(None),
    });

    let (id, weak_table) = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(id) = state.exec_children.borrow_mut().insert(Arc::clone(&inner)) else {
            inner.dispose_blocking();
            return error_object(
                &ctx,
                &ExecError::InvalidArgument {
                    reason: "maximum number of open ChildProcess handles exceeded",
                },
            );
        };
        (id, Rc::downgrade(&state.exec_children))
    };

    let handle = Class::instance(
        ctx.clone(),
        ChildProcessBrand {
            id,
            table: weak_table,
        },
    )?;

    let out = ok_object(&ctx)?;
    out.prop(
        "handle",
        Property::from(handle)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "pid",
        Property::from(f64::from(pid))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(out)
}

fn host_child_write_stdin<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let Some(handle_val) = args.0.first() else {
            return Err(Exception::throw_type(ctx, "invalid ChildProcess handle"));
        };
        let Some(data_val) = args.0.get(1) else {
            return Err(Exception::throw_type(ctx, "writeStdin requires data"));
        };
        let timeout_ms = match parse_optional_timeout_ms(ctx, args.0.get(2))? {
            Ok(n) => n,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        let bytes = if data_val.is_string() {
            match read_strict_string(
                ctx,
                data_val,
                "stdin data must be a Uint8Array or string",
                "stdin string contains an unpaired UTF-16 surrogate",
            )? {
                Ok(s) => s.into_bytes(),
                Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
            }
        } else {
            with_uint8_array_bytes(
                ctx,
                data_val,
                "stdin data must be a Uint8Array or string",
                |slice| Ok(slice.to_vec()),
            )?
        };
        let (_, inner) = match get_child_inner(ctx, handle_val)? {
            Ok(pair) => pair,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        if inner.stdin_closed.load(Ordering::Acquire) || inner.disposed.load(Ordering::Acquire) {
            return resolved_promise(
                ctx,
                error_object(
                    ctx,
                    &ExecError::InvalidArgument {
                        reason: "child stdin is not piped or already closed",
                    },
                )?
                .into_value(),
            );
        }
        let op_id = parse_op_id(args.0.get(3));
        let (cancel, guard_token) = begin_io_token(&inner, true, op_id);
        let deadline = combined_deadline(&inner, timeout_from_ms(timeout_ms));
        dispatch_exec_worker(
            ctx,
            None,
            move || {
                let _hold = guard_token;
                let mut guard = lock_stream_cancellable(&inner.stdin, &cancel, deadline)?;
                if inner.stdin_closed.load(Ordering::Acquire)
                    || inner.disposed.load(Ordering::Acquire)
                {
                    *guard = None;
                    return Err(ExecError::InvalidArgument {
                        reason: "child stdin is not piped or already closed",
                    });
                }
                let Some(ref mut pipe) = *guard else {
                    return Err(ExecError::InvalidArgument {
                        reason: "child stdin is not piped or already closed",
                    });
                };
                let res = vaeljs_std::exec::interruptible_io(&cancel, deadline, || {
                    vaeljs_std::exec::write_cancellable(pipe, &bytes, &cancel, deadline)?;
                    pipe.flush().map_err(|err| ExecError::Io {
                        context: "flush child stdin",
                        source: err,
                    })
                });
                if inner.stdin_closed.load(Ordering::Acquire)
                    || inner.disposed.load(Ordering::Acquire)
                    || cancel.load(Ordering::Acquire)
                {
                    *guard = None;
                }
                res
            },
            |ctx, res| match res {
                Ok(()) => ok_object(ctx),
                Err(e) => error_object(ctx, &e),
            },
        )
    })
}

fn host_child_close_stdin<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(handle_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "invalid ChildProcess handle"));
    };
    if let Ok((_, inner)) = get_child_inner(&ctx, handle_val)? {
        inner.stdin_closed.store(true, Ordering::Release);
        cancel_registered(&inner.stdin_tokens);
        if let Ok(mut guard) = inner.stdin.try_lock() {
            drop(guard.take());
        }
    }
    ok_object(&ctx)
}

fn host_child_cancel<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(handle_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "invalid ChildProcess handle"));
    };
    if let Ok((_, inner)) = get_child_inner(&ctx, handle_val)? {
        cancel_all_slots(&inner);
    }
    ok_object(&ctx)
}

fn host_child_begin_cancel<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(handle_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "invalid ChildProcess handle"));
    };
    let (_, inner) = match get_child_inner(&ctx, handle_val)? {
        Ok(pair) => pair,
        Err(e) => return error_object(&ctx, &e),
    };
    let id = register_cancel_slot(&inner);
    let out = ok_object(&ctx)?;
    #[allow(clippy::cast_precision_loss)]
    out.prop(
        "id",
        Property::from(id as f64)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(out)
}

fn host_child_cancel_op<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(handle_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "invalid ChildProcess handle"));
    };
    if let Ok((_, inner)) = get_child_inner(&ctx, handle_val)? {
        cancel_slot(&inner, parse_op_id(args.0.get(1)));
    }
    ok_object(&ctx)
}

fn host_child_end_cancel<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(handle_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "invalid ChildProcess handle"));
    };
    if let Ok((_, inner)) = get_child_inner(&ctx, handle_val)? {
        release_cancel_slot(&inner, parse_op_id(args.0.get(1)));
    }
    ok_object(&ctx)
}

fn parse_read_max_bytes(
    ctx: &Ctx<'_>,
    val: Option<&Value<'_>>,
) -> Result<std::result::Result<usize, ExecError>> {
    let Some(val) = val else {
        return Ok(Ok(DEFAULT_READ_CHUNK_BYTES));
    };
    if val.is_undefined() {
        return Ok(Ok(DEFAULT_READ_CHUNK_BYTES));
    }
    let Some(num) = val.as_number().filter(|_| val.is_number()) else {
        return Err(Exception::throw_type(ctx, "maxBytes must be a number"));
    };
    if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > MAX_OUTPUT_BYTES as f64 {
        return Ok(Err(ExecError::InvalidArgument {
            reason: "maxBytes exceeds hard limit of 64 MiB",
        }));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(Ok(num as usize))
}

fn parse_op_id(val: Option<&Value<'_>>) -> u64 {
    let Some(val) = val else {
        return 0;
    };
    if !val.is_number() {
        return 0;
    }
    let Some(num) = val.as_number() else {
        return 0;
    };
    if !num.is_finite() || num < 1.0 || num.fract() != 0.0 || num > 9_007_199_254_740_991.0 {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        num as u64
    }
}

fn parse_optional_timeout_ms(
    ctx: &Ctx<'_>,
    val: Option<&Value<'_>>,
) -> Result<std::result::Result<u32, ExecError>> {
    let Some(val) = val else {
        return Ok(Ok(0));
    };
    if val.is_undefined() || val.is_null() {
        return Ok(Ok(0));
    }
    let Some(num) = val.as_number().filter(|_| val.is_number()) else {
        return Err(Exception::throw_type(ctx, "timeoutMs must be a number"));
    };
    if !num.is_finite() || num < 0.0 {
        return Ok(Err(ExecError::InvalidArgument {
            reason: "timeoutMs must be a non-negative finite number",
        }));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(Ok(num.min(f64::from(u32::MAX)) as u32))
}

fn read_pipe_chunk_cancellable(
    pipe: &mut impl CancellablePipe,
    max_bytes: usize,
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
    context: &'static str,
) -> std::result::Result<Vec<u8>, ExecError> {
    if max_bytes == 0 {
        return Ok(Vec::new());
    }
    let mut buf = vec![0u8; max_bytes.min(DEFAULT_READ_CHUNK_BYTES)];
    let n = pipe
        .read_cancel(buf.as_mut_slice(), cancel, deadline)
        .map_err(|err| match err {
            ExecError::Aborted | ExecError::Timeout { .. } | ExecError::InvalidArgument { .. } => {
                err
            }
            other => ExecError::Io {
                context,
                source: io::Error::other(other.to_string()),
            },
        })?;
    buf.truncate(n);
    Ok(buf)
}

trait CancellablePipe: io::Read {
    fn read_cancel(
        &mut self,
        buf: &mut [u8],
        cancel: &Arc<AtomicBool>,
        deadline: Option<Instant>,
    ) -> std::result::Result<usize, ExecError>;
}

#[cfg(unix)]
impl<T: io::Read + std::os::fd::AsRawFd> CancellablePipe for T {
    fn read_cancel(
        &mut self,
        buf: &mut [u8],
        cancel: &Arc<AtomicBool>,
        deadline: Option<Instant>,
    ) -> std::result::Result<usize, ExecError> {
        vaeljs_std::exec::interruptible_io(cancel, deadline, || {
            vaeljs_std::exec::read_cancellable(self, buf, cancel, deadline)
        })
    }
}

#[cfg(not(unix))]
impl<T: io::Read> CancellablePipe for T {
    fn read_cancel(
        &mut self,
        buf: &mut [u8],
        cancel: &Arc<AtomicBool>,
        deadline: Option<Instant>,
    ) -> std::result::Result<usize, ExecError> {
        vaeljs_std::exec::interruptible_io(cancel, deadline, || {
            vaeljs_std::exec::read_cancellable(self, buf, cancel, deadline)
        })
    }
}

fn read_child_pipe_async<'js, P>(
    ctx: &Ctx<'js>,
    args: &Rest<Value<'js>>,
    select: fn(&ChildInner) -> &Arc<Mutex<Option<P>>>,
    missing_reason: &'static str,
    context: &'static str,
) -> Result<Value<'js>>
where
    P: CancellablePipe + Send + 'static,
{
    let Some(handle_val) = args.0.first() else {
        return Err(Exception::throw_type(ctx, "invalid ChildProcess handle"));
    };
    let max_bytes = match parse_read_max_bytes(ctx, args.0.get(1))? {
        Ok(n) => n,
        Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
    };
    let timeout_ms = match parse_optional_timeout_ms(ctx, args.0.get(2))? {
        Ok(n) => n,
        Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
    };
    let (_, inner) = match get_child_inner(ctx, handle_val)? {
        Ok(pair) => pair,
        Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
    };
    let pipe_arc = Arc::clone(select(&inner));
    let op_id = parse_op_id(args.0.get(3));
    let (cancel, guard) = begin_io_token(&inner, false, op_id);
    let deadline = combined_deadline(&inner, timeout_from_ms(timeout_ms));
    dispatch_exec_worker(
        ctx,
        None,
        move || {
            let _guard = guard;
            let mut guard = lock_stream_cancellable(&pipe_arc, &cancel, deadline)?;
            if inner.disposed.load(Ordering::Acquire) {
                *guard = None;
                return Err(disposed_child_error());
            }
            let Some(ref mut pipe) = *guard else {
                return Err(ExecError::InvalidArgument {
                    reason: missing_reason,
                });
            };
            let res = read_pipe_chunk_cancellable(pipe, max_bytes, &cancel, deadline, context);
            if inner.disposed.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) {
                *guard = None;
            }
            res
        },
        |ctx, res| match res {
            Ok(bytes) => {
                let ta = TypedArray::<u8>::new(ctx.clone(), bytes)?;
                let out = ok_object(ctx)?;
                out.prop(
                    "bytes",
                    Property::from(ta).writable().enumerable().configurable(),
                )?;
                Ok(out)
            }
            Err(e) => error_object(ctx, &e),
        },
    )
}

fn host_child_read_stdout<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        read_child_pipe_async(
            ctx,
            &args,
            |inner| &inner.stdout,
            "child stdout is not piped or already taken",
            "read child stdout",
        )
    })
}

fn host_child_read_stderr<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        read_child_pipe_async(
            ctx,
            &args,
            |inner| &inner.stderr,
            "child stderr is not piped or already taken",
            "read child stderr",
        )
    })
}

fn host_child_kill<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(handle_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "invalid ChildProcess handle"));
    };
    let signal = match args.0.get(1) {
        Some(sig_val) if !sig_val.is_undefined() => {
            let sig_str = match read_strict_string(
                &ctx,
                sig_val,
                "signal must be a string",
                "signal contains an unpaired UTF-16 surrogate",
            )? {
                Ok(s) => s,
                Err(e) => return error_object(&ctx, &e),
            };
            match Signal::parse(&sig_str) {
                Ok(s) => s,
                Err(e) => return error_object(&ctx, &e),
            }
        }
        _ => Signal::SigTerm,
    };
    let (_, inner) = match get_child_inner(&ctx, handle_val)? {
        Ok(pair) => pair,
        Err(e) => return error_object(&ctx, &e),
    };
    cancel_all_slots(&inner);
    let mut guard = inner
        .child
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(ref mut child) = *guard else {
        return ok_object(&ctx);
    };
    match child.kill(signal) {
        Ok(()) => ok_object(&ctx),
        Err(e) => error_object(&ctx, &e),
    }
}

fn host_child_try_wait<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(handle_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "invalid ChildProcess handle"));
    };
    let (_, inner) = match get_child_inner(&ctx, handle_val)? {
        Ok(pair) => pair,
        Err(e) => return error_object(&ctx, &e),
    };
    let mut guard = inner
        .child
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(ref mut child) = *guard else {
        return error_object(&ctx, &disposed_child_error());
    };
    if child.is_terminating() {
        let out = ok_object(&ctx)?;
        out.prop(
            "status",
            Property::from(Value::new_null(ctx.clone()))
                .writable()
                .enumerable()
                .configurable(),
        )?;
        return Ok(out);
    }
    match child.try_wait() {
        // `try_wait` refuses to reap while the termination latch is set.
        Ok(Some(status)) => {
            #[cfg(not(target_arch = "wasm32"))]
            release_runner_guard(&inner);
            let status_obj = command_status_to_js(&ctx, status)?;
            let out = ok_object(&ctx)?;
            out.prop(
                "status",
                Property::from(status_obj)
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
            Ok(out)
        }
        Ok(None) => {
            let out = ok_object(&ctx)?;
            out.prop(
                "status",
                Property::from(Value::new_null(ctx.clone()))
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
            Ok(out)
        }
        Err(e) => error_object(&ctx, &e),
    }
}

/// Clears the child's termination latch whenever the wait loop exits.
struct TerminationLatchGuard<'a> {
    child: &'a Mutex<Option<SpawnedChild>>,
}

impl Drop for TerminationLatchGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(child) = guard.as_mut() {
            child.end_termination();
        }
    }
}

fn wait_with_optional_timeout(
    inner: &ChildInner,
    timeout_override: Option<Duration>,
    output_exceeded: Option<(&Arc<AtomicBool>, &Arc<AtomicBool>)>,
    budget_exceeded: Option<&AtomicBool>,
    cancel: Option<&AtomicBool>,
) -> std::result::Result<(CommandStatus, bool), ExecError> {
    // The grace-period latch spans lock releases; clear it on every exit path.
    let _termination_guard = TerminationLatchGuard {
        child: &inner.child,
    };
    let spawned_at = {
        let guard = inner
            .child
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .as_ref()
            .map(vaeljs_std::exec::SpawnedChild::spawned_at)
    };
    let spawn_deadline =
        spawned_at.and_then(|start| inner.timeout.and_then(|d| start.checked_add(d)));
    let op_deadline = timeout_override.and_then(|d| Instant::now().checked_add(d));
    let deadline = match (spawn_deadline, op_deadline) {
        (Some(spawn), Some(op)) => Some(spawn.min(op)),
        (Some(spawn), None) => Some(spawn),
        (None, op) => op,
    };
    let mut sleep_dur = Duration::from_millis(1);
    let mut timed_out = false;
    let mut escalated = false;
    let mut escalate_at: Option<Instant> = None;

    loop {
        if budget_exceeded.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            let mut guard = inner
                .child
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(ref mut child) = *guard {
                let _ = child.kill(Signal::SigKill);
                let _ = child.wait();
                child.end_termination();
            }
            return Err(ExecError::OutputBudgetExceeded);
        }
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
            || inner.aborted.load(Ordering::Acquire)
        {
            let mut guard = inner
                .child
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(ref mut child) = *guard {
                escalate_dispose(child, inner.kill_signal, inner.kill_grace);
            }
            return Err(ExecError::Aborted);
        }
        if inner.disposed.load(Ordering::Acquire) {
            return Err(disposed_child_error());
        }
        {
            let mut guard = inner
                .child
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(ref mut child) = *guard else {
                return Err(disposed_child_error());
            };
            let now = Instant::now();
            if !timed_out && deadline.is_some_and(|dl| now >= dl) {
                timed_out = true;
                if let Some(mut status) = child.cached_status() {
                    child.mark_timed_out();
                    status.timed_out = true;
                    status.success = false;
                    return Ok((status, true));
                }
                let _ = child.kill(inner.kill_signal);
                if inner.kill_signal == Signal::SigKill || inner.kill_grace.is_zero() {
                    if inner.kill_signal != Signal::SigKill {
                        let _ = child.kill(Signal::SigKill);
                    }
                    escalated = true;
                } else {
                    child.latch_termination();
                    escalate_at = now.checked_add(inner.kill_grace);
                }
            }
            // During grace, do not reap. An exited leader still owns the group,
            // so the final SIGKILL must be sent to `-pgid` before `wait`.
            // `terminating` stays set across lock releases so a concurrent
            // `tryWait` cannot reap the leader first.
            if timed_out && !escalated {
                if child.leader_exited_unreaped() {
                    let _ = child.kill(Signal::SigKill);
                    let status = child.wait();
                    child.end_termination();
                    let mut status = status?;
                    child.mark_timed_out();
                    status.timed_out = true;
                    status.success = false;
                    return Ok((status, true));
                }
                if let Some(ea) = escalate_at
                    && now >= ea
                {
                    let _ = child.kill(Signal::SigKill);
                    child.end_termination();
                    escalated = true;
                }
            } else if child.poll_reap()?.is_some() {
                let status = child.wait();
                child.end_termination();
                let mut status = status?;
                if status.timed_out || timed_out || deadline.is_some_and(|dl| Instant::now() >= dl)
                {
                    timed_out = true;
                    child.mark_timed_out();
                    status.timed_out = true;
                    status.success = false;
                }
                return Ok((status, timed_out));
            }
            if let Some((out_ex, err_ex)) = output_exceeded
                && (out_ex.load(Ordering::Acquire) || err_ex.load(Ordering::Acquire))
            {
                let _ = child.kill(Signal::SigKill);
                let status = child.wait();
                child.end_termination();
                let mut status = status?;
                if timed_out {
                    child.mark_timed_out();
                    status.timed_out = true;
                    status.success = false;
                }
                return Ok((status, timed_out));
            }
        }
        std::thread::sleep(sleep_dur);
        sleep_dur = (sleep_dur * 2).min(Duration::from_millis(10));
    }
}

#[derive(Default)]
struct PipeDrainState {
    buf: Vec<u8>,
    done: bool,
    err: Option<io::Error>,
    budget: Option<vaeljs_std::exec::OutputBudgetHold>,
}

fn park_drain_budget(
    state: &mut PipeDrainState,
    hold: &mut Option<vaeljs_std::exec::OutputBudgetHold>,
) {
    if state.budget.is_none() {
        state.budget = hold.take();
    }
}

struct PipeDrainHandle {
    signal: Arc<(Mutex<PipeDrainState>, Condvar)>,
    cancel: Arc<AtomicBool>,
    thread_id: Arc<AtomicU32>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl PipeDrainHandle {
    fn collect(
        &self,
        deadline: Option<Instant>,
    ) -> (
        Vec<u8>,
        Option<io::Error>,
        Option<vaeljs_std::exec::OutputBudgetHold>,
    ) {
        let (lock, cvar) = &*self.signal;
        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = match deadline {
            None => cvar
                .wait_while(guard, |s| !s.done)
                .unwrap_or_else(|e| e.into_inner()),
            Some(dl) => {
                let remaining = dl.saturating_duration_since(Instant::now());
                if !guard.done && !remaining.is_zero() {
                    cvar.wait_timeout_while(guard, remaining, |s| !s.done)
                        .map(|(g, _)| g)
                        .unwrap_or_else(|e| e.into_inner().0)
                } else {
                    guard
                }
            }
        };
        (
            std::mem::take(&mut state.buf),
            state.err.take(),
            state.budget.take(),
        )
    }

    fn finish(self, force_stop: bool) {
        if let Some(join) = self.join {
            if force_stop {
                self.cancel.store(true, Ordering::Release);
                let thread_id = self.thread_id.load(Ordering::Acquire);
                loop {
                    vaeljs_std::exec::cancel_thread_io(thread_id);
                    if join.is_finished() {
                        let _ = join.join();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let _ = join.join();
        }
    }
}

#[cfg(unix)]
fn spawn_unix_pipe_drain<P: Into<OwnedFd>>(
    pipe: P,
    max_bytes: usize,
    exceeded: Arc<AtomicBool>,
    budget_exceeded: Arc<AtomicBool>,
    sibling_cancel: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
) -> PipeDrainHandle {
    let mut stream = std::fs::File::from(pipe.into());
    let signal = Arc::new((Mutex::new(PipeDrainState::default()), Condvar::new()));
    let worker_signal = Arc::clone(&signal);
    let worker_cancel = Arc::clone(&cancel);
    let join = std::thread::spawn(move || {
        let mut scratch = [0u8; 64 * 1024];
        let mut hold = vaeljs_std::exec::OutputBudgetHold::charge(0).ok();
        loop {
            if worker_cancel.load(Ordering::Acquire) || sibling_cancel.load(Ordering::Acquire) {
                let (lock, cvar) = &*worker_signal;
                let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                park_drain_budget(&mut state, &mut hold);
                state.done = true;
                cvar.notify_all();
                break;
            }
            match vaeljs_std::exec::read_cancellable(
                &mut stream,
                &mut scratch,
                &worker_cancel,
                None,
            ) {
                Ok(0) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    park_drain_budget(&mut state, &mut hold);
                    state.done = true;
                    cvar.notify_all();
                    break;
                }
                Ok(n) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if hold.is_none() {
                        hold = state.budget.take();
                    }
                    if hold.is_none() {
                        state.done = true;
                        cvar.notify_all();
                        break;
                    }
                    let remaining = max_bytes.saturating_sub(state.buf.len());
                    let take = n.min(remaining);
                    if !vaeljs_std::exec::charge_captured_chunk(
                        &mut hold,
                        take,
                        &budget_exceeded,
                        &sibling_cancel,
                    ) {
                        vaeljs_std::exec::discard_uncharged_capture(&mut state.buf);
                        state.budget = None;
                        state.done = true;
                        cvar.notify_all();
                        drop(state);
                        drop(stream);
                        break;
                    }
                    if n > remaining {
                        state.buf.extend_from_slice(&scratch[..remaining]);
                        exceeded.store(true, Ordering::Release);
                        park_drain_budget(&mut state, &mut hold);
                        state.done = true;
                        cvar.notify_all();
                        drop(state);
                        drop(stream);
                        break;
                    }
                    state.buf.extend_from_slice(&scratch[..n]);
                    park_drain_budget(&mut state, &mut hold);
                }
                Err(vaeljs_std::exec::ExecError::Aborted)
                | Err(vaeljs_std::exec::ExecError::Timeout { .. }) => continue,
                Err(err) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    state.err = Some(io::Error::other(err.to_string()));
                    park_drain_budget(&mut state, &mut hold);
                    state.done = true;
                    cvar.notify_all();
                    drop(state);
                    drop(stream);
                    break;
                }
            }
        }
    });
    PipeDrainHandle {
        signal,
        cancel,
        thread_id: Arc::new(AtomicU32::new(0)),
        join: Some(join),
    }
}

#[cfg(not(unix))]
fn spawn_generic_pipe_drain(
    mut pipe: impl io::Read + Send + 'static,
    max_bytes: usize,
    exceeded: Arc<AtomicBool>,
    budget_exceeded: Arc<AtomicBool>,
    sibling_cancel: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
) -> PipeDrainHandle {
    let signal = Arc::new((Mutex::new(PipeDrainState::default()), Condvar::new()));
    let worker_signal = Arc::clone(&signal);
    let worker_cancel = Arc::clone(&cancel);
    let thread_id = Arc::new(AtomicU32::new(0));
    let worker_tid = Arc::clone(&thread_id);
    let join = std::thread::spawn(move || {
        worker_tid.store(
            vaeljs_std::exec::current_exec_thread_id(),
            Ordering::Release,
        );
        let mut scratch = [0u8; 64 * 1024];
        let mut hold = vaeljs_std::exec::OutputBudgetHold::charge(0).ok();
        loop {
            if worker_cancel.load(Ordering::Acquire) || sibling_cancel.load(Ordering::Acquire) {
                let (lock, cvar) = &*worker_signal;
                let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                park_drain_budget(&mut state, &mut hold);
                state.done = true;
                cvar.notify_all();
                break;
            }
            match vaeljs_std::exec::interruptible_io(&worker_cancel, None, || {
                vaeljs_std::exec::read_cancellable(&mut pipe, &mut scratch, &worker_cancel, None)
            }) {
                Ok(0) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    park_drain_budget(&mut state, &mut hold);
                    state.done = true;
                    cvar.notify_all();
                    break;
                }
                Ok(n) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if hold.is_none() {
                        hold = state.budget.take();
                    }
                    if hold.is_none() {
                        state.done = true;
                        cvar.notify_all();
                        break;
                    }
                    let remaining = max_bytes.saturating_sub(state.buf.len());
                    let take = n.min(remaining);
                    if !vaeljs_std::exec::charge_captured_chunk(
                        &mut hold,
                        take,
                        &budget_exceeded,
                        &sibling_cancel,
                    ) {
                        vaeljs_std::exec::discard_uncharged_capture(&mut state.buf);
                        state.budget = None;
                        state.done = true;
                        cvar.notify_all();
                        drop(state);
                        drop(pipe);
                        break;
                    }
                    if n > remaining {
                        state.buf.extend_from_slice(&scratch[..remaining]);
                        exceeded.store(true, Ordering::Release);
                        park_drain_budget(&mut state, &mut hold);
                        state.done = true;
                        cvar.notify_all();
                        drop(state);
                        drop(pipe);
                        break;
                    }
                    state.buf.extend_from_slice(&scratch[..n]);
                    park_drain_budget(&mut state, &mut hold);
                }
                Err(vaeljs_std::exec::ExecError::Aborted)
                | Err(vaeljs_std::exec::ExecError::Timeout { .. }) => continue,
                Err(err) => {
                    let (lock, cvar) = &*worker_signal;
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    state.err = Some(io::Error::other(err.to_string()));
                    park_drain_budget(&mut state, &mut hold);
                    state.done = true;
                    cvar.notify_all();
                    break;
                }
            }
        }
    });
    PipeDrainHandle {
        signal,
        cancel,
        thread_id,
        join: Some(join),
    }
}

fn host_child_wait<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let Some(handle_val) = args.0.first() else {
            return Err(Exception::throw_type(ctx, "invalid ChildProcess handle"));
        };
        let timeout_ms = match parse_optional_timeout_ms(ctx, args.0.get(1))? {
            Ok(n) => n,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        let (_, inner) = match get_child_inner(ctx, handle_val)? {
            Ok(pair) => pair,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        let op_id = parse_op_id(args.0.get(2));
        let (cancel_token, guard) = begin_io_token(&inner, false, op_id);
        #[cfg(not(target_arch = "wasm32"))]
        let cancel = Some(CancelHandle::Custom(Box::new({
            let flag = Arc::clone(&cancel_token);
            move || flag.store(true, Ordering::Release)
        })));
        #[cfg(target_arch = "wasm32")]
        let cancel = None;
        let timeout_override = if timeout_ms == 0 {
            None
        } else {
            Some(Duration::from_millis(u64::from(timeout_ms)))
        };

        dispatch_exec_worker(
            ctx,
            cancel,
            move || {
                let _guard = guard;
                if cancel_token.load(Ordering::Acquire) {
                    let mut child_guard = inner
                        .child
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if let Some(ref mut child) = *child_guard {
                        escalate_dispose(child, inner.kill_signal, inner.kill_grace);
                    }
                    // The child was reaped above; release the runner
                    // temp-file guard just like the completed-wait path.
                    #[cfg(not(target_arch = "wasm32"))]
                    release_runner_guard(&inner);
                    return Err(ExecError::Aborted);
                }
                let waited = wait_with_optional_timeout(
                    &inner,
                    timeout_override,
                    None,
                    None,
                    Some(&cancel_token),
                )
                .map(|(s, _)| s);
                // Release the runner temp-file guard on every completed wait,
                // including Aborted/disposed error paths that reaped the child.
                #[cfg(not(target_arch = "wasm32"))]
                release_runner_guard(&inner);
                waited
            },
            |ctx, res| match res {
                Ok(status) => command_status_to_js(ctx, status),
                Err(e) => error_object(ctx, &e),
            },
        )
    })
}

fn host_child_output<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let Some(handle_val) = args.0.first() else {
            return Err(Exception::throw_type(ctx, "invalid ChildProcess handle"));
        };
        let mut max_output_bytes: Option<usize> = None;
        let mut timeout_override: Option<Duration> = None;
        let mut max_val: Option<Value<'js>> = None;
        let mut timeout_val: Option<Value<'js>> = None;
        let mut timeout_ms_val: Option<Value<'js>> = None;
        let mut unknown = false;
        parse_options(
            ctx,
            args.0.get(1),
            "waitWithOutput options must be a plain object",
            |_ctx, key, val| {
                if unknown {
                    return Ok(());
                }
                match key {
                    "maxOutputBytes" => max_val = Some(val.clone()),
                    "timeout" => timeout_val = Some(val.clone()),
                    "timeoutMs" => timeout_ms_val = Some(val.clone()),
                    _ => unknown = true,
                }
                Ok(())
            },
        )?;
        if unknown {
            return Err(Exception::throw_type(ctx, "unknown waitWithOutput option"));
        }
        if let Some(ref val) = max_val
            && !val.is_undefined()
        {
            let Some(num) = val.as_number().filter(|_| val.is_number()) else {
                return Err(Exception::throw_type(
                    ctx,
                    "maxOutputBytes must be a number",
                ));
            };
            if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > MAX_OUTPUT_BYTES as f64
            {
                return resolved_promise(
                    ctx,
                    error_object(
                        ctx,
                        &ExecError::InvalidArgument {
                            reason: "maxOutputBytes exceeds hard limit of 64 MiB",
                        },
                    )?
                    .into_value(),
                );
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                let n = num as usize;
                if let Err(e) = CommandSpec::new("p").and_then(|s| s.max_output_bytes(n)) {
                    return resolved_promise(ctx, error_object(ctx, &e)?.into_value());
                }
                max_output_bytes = Some(n);
            }
        }
        let eff_timeout = match (timeout_ms_val, timeout_val) {
            (Some(a), Some(b)) if !a.is_undefined() && !b.is_undefined() => {
                return resolved_promise(
                    ctx,
                    error_object(
                        ctx,
                        &ExecError::InvalidArgument {
                            reason: "cannot specify both timeout and timeoutMs",
                        },
                    )?
                    .into_value(),
                );
            }
            (Some(a), _) if !a.is_undefined() => Some(a),
            (_, Some(b)) if !b.is_undefined() => Some(b),
            _ => None,
        };
        if let Some(ref val) = eff_timeout {
            let dur = match parse_duration_ms(ctx, val, false, "timeout")? {
                Ok(d) => d,
                Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
            };
            if let Err(e) = CommandSpec::new("p").and_then(|s| s.timeout(dur)) {
                return resolved_promise(ctx, error_object(ctx, &e)?.into_value());
            }
            timeout_override = Some(dur);
        }

        let (_, inner) = match get_child_inner(ctx, handle_val)? {
            Ok(pair) => pair,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };

        inner.stdin_closed.store(true, Ordering::Release);
        if let Ok(mut g) = inner.stdin.try_lock() {
            drop(g.take());
        }
        let stdout_pipe = inner.stdout.try_lock().ok().and_then(|mut g| g.take());
        let stderr_pipe = inner.stderr.try_lock().ok().and_then(|mut g| g.take());
        if inner.disposed.load(Ordering::Acquire) {
            return resolved_promise(
                ctx,
                error_object(ctx, &disposed_child_error())?.into_value(),
            );
        }

        let op_id = parse_op_id(args.0.get(2));
        let (cancel_token, guard) = begin_io_token(&inner, false, op_id);
        #[cfg(not(target_arch = "wasm32"))]
        let cancel = Some(CancelHandle::Custom(Box::new({
            let flag = Arc::clone(&cancel_token);
            move || flag.store(true, Ordering::Release)
        })));
        #[cfg(target_arch = "wasm32")]
        let cancel = None;

        dispatch_exec_worker(
            ctx,
            cancel,
            move || {
                let _guard = guard;
                let overall_deadline = timeout_override
                    .or(inner.timeout)
                    .and_then(|d| Instant::now().checked_add(d));
                let max_bytes = max_output_bytes.unwrap_or(inner.max_output_bytes);
                let out_exceeded = Arc::new(AtomicBool::new(false));
                let err_exceeded = Arc::new(AtomicBool::new(false));
                let budget_exceeded = Arc::new(AtomicBool::new(false));
                let sibling_cancel = Arc::new(AtomicBool::new(false));

                #[cfg(unix)]
                let out_handle = stdout_pipe.map(|p| {
                    spawn_unix_pipe_drain(
                        p,
                        max_bytes,
                        Arc::clone(&out_exceeded),
                        Arc::clone(&budget_exceeded),
                        Arc::clone(&sibling_cancel),
                        Arc::clone(&cancel_token),
                    )
                });
                #[cfg(not(unix))]
                let out_handle = stdout_pipe.map(|p| {
                    spawn_generic_pipe_drain(
                        p,
                        max_bytes,
                        Arc::clone(&out_exceeded),
                        Arc::clone(&budget_exceeded),
                        Arc::clone(&sibling_cancel),
                        Arc::clone(&cancel_token),
                    )
                });

                #[cfg(unix)]
                let err_handle = stderr_pipe.map(|p| {
                    spawn_unix_pipe_drain(
                        p,
                        max_bytes,
                        Arc::clone(&err_exceeded),
                        Arc::clone(&budget_exceeded),
                        Arc::clone(&sibling_cancel),
                        Arc::clone(&cancel_token),
                    )
                });
                #[cfg(not(unix))]
                let err_handle = stderr_pipe.map(|p| {
                    spawn_generic_pipe_drain(
                        p,
                        max_bytes,
                        Arc::clone(&err_exceeded),
                        Arc::clone(&budget_exceeded),
                        Arc::clone(&sibling_cancel),
                        Arc::clone(&cancel_token),
                    )
                });

                let wait_res = wait_with_optional_timeout(
                    &inner,
                    timeout_override,
                    Some((&out_exceeded, &err_exceeded)),
                    Some(&budget_exceeded),
                    Some(&cancel_token),
                );
                let timed_out = wait_res.as_ref().is_ok_and(|(_, t)| *t);
                let exceeded =
                    out_exceeded.load(Ordering::Acquire) || err_exceeded.load(Ordering::Acquire);
                let _ = (timed_out, exceeded, overall_deadline);
                let drain_deadline = Instant::now().checked_add(Duration::from_millis(250));

                let (stdout, out_err, stdout_hold) = out_handle
                    .as_ref()
                    .map_or((Vec::new(), None, None), |h| h.collect(drain_deadline));
                let (stderr, err_err, stderr_hold) = err_handle
                    .as_ref()
                    .map_or((Vec::new(), None, None), |h| h.collect(drain_deadline));

                if drain_deadline.is_some() {
                    sibling_cancel.store(true, Ordering::Release);
                }
                if let Some(h) = out_handle {
                    h.finish(drain_deadline.is_some());
                }
                if let Some(h) = err_handle {
                    h.finish(drain_deadline.is_some());
                }

                // The child has been reaped by the wait above at this point on
                // every path (including Aborted/OutputTooLarge/
                // OutputBudgetExceeded errors): release the runner temp-file
                // guard deterministically instead of leaking it to disposal.
                #[cfg(not(target_arch = "wasm32"))]
                release_runner_guard(&inner);

                if budget_exceeded.load(Ordering::Acquire) {
                    return Err(ExecError::OutputBudgetExceeded);
                }
                let (status, timed_out) = wait_res?;
                if budget_exceeded.load(Ordering::Acquire) {
                    return Err(ExecError::OutputBudgetExceeded);
                }
                if out_exceeded.load(Ordering::Acquire) {
                    return Err(ExecError::OutputTooLarge {
                        limit: max_bytes,
                        stream: "stdout",
                        stdout,
                        stderr,
                        stdout_hold: stdout_hold.map(Arc::new),
                        stderr_hold: stderr_hold.map(Arc::new),
                    });
                }
                if err_exceeded.load(Ordering::Acquire) {
                    return Err(ExecError::OutputTooLarge {
                        limit: max_bytes,
                        stream: "stderr",
                        stdout,
                        stderr,
                        stdout_hold: stdout_hold.map(Arc::new),
                        stderr_hold: stderr_hold.map(Arc::new),
                    });
                }
                if let Some(e) = out_err.or(err_err)
                    && !timed_out
                {
                    return Err(ExecError::Io {
                        context: "read child process output",
                        source: e,
                    });
                }

                let mut budget = Vec::new();
                if let Some(hold) = stdout_hold {
                    budget.push(Arc::new(hold));
                }
                if let Some(hold) = stderr_hold {
                    budget.push(Arc::new(hold));
                }
                #[cfg(not(target_arch = "wasm32"))]
                release_runner_guard(&inner);
                Ok(CommandOutput {
                    code: status.code,
                    signal: status.signal,
                    success: status.success,
                    stdout,
                    stderr,
                    timed_out,
                    truncated: false,
                    budget,
                })
            },
            |ctx, res| match res {
                Ok(out) => command_output_to_js(ctx, out),
                Err(e) => error_object(ctx, &e),
            },
        )
    })
}

fn host_child_dispose<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let Some(handle_val) = args.0.first() else {
            return Err(Exception::throw_type(ctx, "invalid ChildProcess handle"));
        };
        let cls = handle_val
            .as_object()
            .and_then(Class::<ChildProcessBrand>::from_object)
            .ok_or_else(|| Exception::throw_type(ctx, "invalid ChildProcess receiver"))?;
        let (id, table_opt) = {
            let brand = cls.borrow();
            (brand.id, brand.table.upgrade())
        };
        let Some(inner) = table_opt.and_then(|table| table.borrow_mut().take(id)) else {
            return resolved_promise(ctx, ok_object(ctx)?.into_value());
        };
        inner.disposed.store(true, Ordering::Release);
        inner.stdin_closed.store(true, Ordering::Release);
        dispatch_exec_worker(
            ctx,
            None,
            move || inner.dispose_blocking(),
            |ctx, ()| ok_object(ctx),
        )
    })
}

fn parse_which_prepend<'js>(
    ctx: &Ctx<'js>,
    opt: Option<&Value<'js>>,
) -> Result<std::result::Result<Option<OsString>, ExecError>> {
    let Some(opt) = opt else {
        return Ok(Ok(None));
    };
    if opt.is_undefined() {
        return Ok(Ok(None));
    }
    if opt.is_string() {
        let s = match read_strict_string(
            ctx,
            opt,
            "prependPath must be a string",
            "prependPath contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        return Ok(Ok(Some(OsString::from(s))));
    }
    let mut prepend_val: Option<Value<'js>> = None;
    let mut unknown = false;
    parse_options(
        ctx,
        Some(opt),
        "which options must be a plain object or string",
        |_ctx, key, val| {
            if unknown {
                return Ok(());
            }
            match key {
                "prependPath" => {
                    if !val.is_undefined() {
                        prepend_val = Some(val.clone());
                    }
                }
                _ => unknown = true,
            }
            Ok(())
        },
    )?;
    if unknown {
        return Err(Exception::throw_type(ctx, "unknown which option"));
    }
    if let Some(ref val) = prepend_val {
        let s = match read_strict_string(
            ctx,
            val,
            "options.prependPath must be a string",
            "prependPath contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        return Ok(Ok(Some(OsString::from(s))));
    }
    Ok(Ok(None))
}

fn parse_which_args<'js>(
    ctx: &Ctx<'js>,
    args: &Rest<Value<'js>>,
    missing_msg: &str,
) -> Result<std::result::Result<(String, Option<OsString>), ExecError>> {
    let Some(name_val) = args.0.first() else {
        return Err(Exception::throw_type(ctx, missing_msg));
    };
    let name = match read_strict_string(
        ctx,
        name_val,
        "executable name must be a string",
        "executable name contains an unpaired UTF-16 surrogate",
    )? {
        Ok(s) => s,
        Err(e) => return Ok(Err(e)),
    };
    let prepend = match parse_which_prepend(ctx, args.0.get(1))? {
        Ok(p) => p,
        Err(e) => return Ok(Err(e)),
    };
    Ok(Ok((name, prepend)))
}

// ---------------------------------------------------------------------------
// script / runner host operations (native only)
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
fn script_output_to_js<'js>(ctx: &Ctx<'js>, out: ScriptExecution) -> Result<Object<'js>> {
    let success = out.is_ok();
    // Charge aggregate script output against the process-wide budget BEFORE
    // transferring either buffer into QuickJS; both views retain the hold.
    let total = out.stdout.len().saturating_add(out.stderr.len());
    let hold = match vaeljs_std::exec::OutputBudgetHold::charge(total) {
        Ok(hold) => hold,
        Err(err) => return error_object(ctx, &err),
    };
    let holds = vec![Arc::new(hold)];
    let stdout_ta = uint8_array_retaining_budget(ctx, out.stdout, holds.clone())?;
    let stderr_ta = uint8_array_retaining_budget(ctx, out.stderr, holds)?;
    let obj = ok_object(ctx)?;
    obj.prop(
        "code",
        Property::from(f64::from(out.code))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    obj.prop(
        "stdoutBytes",
        Property::from(stdout_ta)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    obj.prop(
        "stderrBytes",
        Property::from(stderr_ta)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    obj.prop(
        "signal",
        Property::from(Value::new_null(ctx.clone()))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    obj.prop(
        "success",
        Property::from(success)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    obj.prop(
        "timedOut",
        Property::from(out.timed_out)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    obj.prop(
        "stdoutTruncated",
        Property::from(out.stdout_truncated)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    obj.prop(
        "stderrTruncated",
        Property::from(out.stderr_truncated)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    let pairs = Array::new(ctx.clone())?;
    for (idx, (k, v)) in out.env.iter().take(MAX_ENV_ENTRIES).enumerate() {
        let pair = Array::new(ctx.clone())?;
        pair.as_object().prop(
            0,
            Property::from(JsString::from_str(ctx.clone(), k)?)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        pair.as_object().prop(
            1,
            Property::from(JsString::from_str(ctx.clone(), v)?)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        pairs.as_object().prop(
            idx as u32,
            Property::from(pair).writable().enumerable().configurable(),
        )?;
    }
    obj.prop(
        "envPairs",
        Property::from(pairs).writable().enumerable().configurable(),
    )?;
    Ok(obj)
}

#[cfg(not(target_arch = "wasm32"))]
struct ScriptDescriptor {
    source: Option<String>,
    file: Option<String>,
    options: ScriptOptions,
}

#[cfg(not(target_arch = "wasm32"))]
fn own_opt_string<'js>(
    ctx: &Ctx<'js>,
    obj: &Value<'js>,
    name: &'static std::ffi::CStr,
    label: &'static str,
) -> Result<std::result::Result<Option<String>, ExecError>> {
    let Some(val) = own_data_property(ctx, obj.as_raw(), name, "invalid script descriptor")? else {
        return Ok(Ok(None));
    };
    if val.is_undefined() {
        return Ok(Ok(None));
    }
    match read_strict_string(
        ctx,
        &val,
        label,
        "string contains an unpaired UTF-16 surrogate",
    )? {
        Ok(s) => Ok(Ok(Some(s))),
        Err(e) => Ok(Err(e)),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_script_descriptor<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
) -> Result<std::result::Result<ScriptDescriptor, ExecError>> {
    let source = match own_opt_string(ctx, val, c"source", "script source must be a string")? {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let file = match own_opt_string(ctx, val, c"file", "script file must be a string")? {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let mut options = ScriptOptions::default();
    if let Some(cwd_val) =
        own_data_property(ctx, val.as_raw(), c"cwd", "invalid script descriptor")?
        && !cwd_val.is_undefined()
    {
        match read_strict_string(
            ctx,
            &cwd_val,
            "options.cwd must be a string",
            "working directory contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => options.cwd = Some(PathBuf::from(s)),
            Err(e) => return Ok(Err(e)),
        }
    }
    if let Some(flag) =
        own_data_property(ctx, val.as_raw(), c"clearEnv", "invalid script descriptor")?
        && flag.as_bool() == Some(true)
    {
        options.clear_env = true;
    }
    if let Some(ops_val) =
        own_data_property(ctx, val.as_raw(), c"envOps", "invalid script descriptor")?
        && !ops_val.is_undefined()
        && let Some(ops_arr) = ops_val.as_array()
    {
        if ops_arr.len() > MAX_ENV_ENTRIES {
            return Ok(Err(ExecError::InvalidArgument {
                reason: "envOps exceeds maximum entry count",
            }));
        }
        for idx in 0..ops_arr.len() as u32 {
            let Some(op_val) = own_array_element(ctx, ops_arr, idx, "invalid env op")? else {
                continue;
            };
            let Some(op_arr) = op_val.as_array() else {
                continue;
            };
            let Some(kind_val) = own_array_element(ctx, op_arr, 0, "invalid env op")? else {
                continue;
            };
            let kind = JsString::from_value(kind_val)
                .and_then(|s| s.to_string())
                .unwrap_or_default();
            let Some(key_val) = own_array_element(ctx, op_arr, 1, "invalid env op")? else {
                continue;
            };
            let key = match read_strict_string(
                ctx,
                &key_val,
                "env key must be a string",
                "env key contains an unpaired UTF-16 surrogate",
            )? {
                Ok(k) => k,
                Err(e) => return Ok(Err(e)),
            };
            if kind == "remove" {
                options.env_remove.push(key);
            } else if kind == "set" {
                let Some(v_val) = own_array_element(ctx, op_arr, 2, "invalid env op")? else {
                    continue;
                };
                let v = match read_strict_string(
                    ctx,
                    &v_val,
                    "env value must be a string",
                    "env value contains an unpaired UTF-16 surrogate",
                )? {
                    Ok(v) => v,
                    Err(e) => return Ok(Err(e)),
                };
                options.env.push((key, v));
            }
        }
    }
    if let Some(args_val) =
        own_data_property(ctx, val.as_raw(), c"args", "invalid script descriptor")?
        && !args_val.is_undefined()
    {
        match parse_string_array_inner(ctx, &args_val, "options.args", false)? {
            Ok(a) => options.args = a,
            Err(e) => return Ok(Err(e)),
        }
    }
    if let Some(to_val) =
        own_data_property(ctx, val.as_raw(), c"timeoutMs", "invalid script descriptor")?
        && !to_val.is_undefined()
    {
        match parse_duration_ms(ctx, &to_val, false, "timeout")? {
            Ok(d) => options.timeout = Some(d),
            Err(e) => return Ok(Err(e)),
        }
    }
    if let Some(max_val) = own_data_property(
        ctx,
        val.as_raw(),
        c"maxOutputBytes",
        "invalid script descriptor",
    )? && !max_val.is_undefined()
    {
        let Some(num) = max_val.as_number().filter(|_| max_val.is_number()) else {
            return Err(Exception::throw_type(
                ctx,
                "maxOutputBytes must be a number",
            ));
        };
        if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > MAX_OUTPUT_BYTES as f64 {
            return Ok(Err(ExecError::InvalidArgument {
                reason: "maxOutputBytes exceeds hard limit of 64 MiB",
            }));
        }
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
        {
            options.max_output_bytes = Some(num as usize);
        }
    }
    if let Some(flag) = own_data_property(
        ctx,
        val.as_raw(),
        c"inheritStdio",
        "invalid script descriptor",
    )? && let Some(b) = flag.as_bool()
    {
        options.inherit_stdio = b;
    }
    if source.is_some() == file.is_some() {
        return Ok(Err(ExecError::InvalidArgument {
            reason: "script descriptor needs exactly one of source or file",
        }));
    }
    Ok(Ok(ScriptDescriptor {
        source,
        file,
        options,
    }))
}

#[cfg(not(target_arch = "wasm32"))]
fn run_script_descriptor(
    descriptor: &ScriptDescriptor,
) -> std::result::Result<ScriptExecution, ExecError> {
    descriptor.options.validate()?;
    if let Some(file) = &descriptor.file {
        exec_script_file(Path::new(file), &descriptor.options)
    } else if let Some(source) = &descriptor.source {
        exec_script(source, &descriptor.options)
    } else {
        Err(ExecError::InvalidArgument {
            reason: "script descriptor needs source or file",
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_script_validate<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(val) = args.0.first() else {
        return Err(Exception::throw_type(
            &ctx,
            "script source must be a string",
        ));
    };
    let source = match read_strict_string(
        &ctx,
        val,
        "script source must be a string",
        "script source contains an unpaired UTF-16 surrogate",
    )? {
        Ok(s) => s,
        Err(e) => return error_object(&ctx, &e),
    };
    match parse_script(&source) {
        Ok(()) => ok_object(&ctx),
        Err(e) => error_object(&ctx, &e),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_script_begin_cancel<'js>(ctx: Ctx<'js>, _args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let mut id = NEXT_SCRIPT_CANCEL.fetch_add(1, Ordering::AcqRel);
    if id == 0 {
        id = NEXT_SCRIPT_CANCEL.fetch_add(1, Ordering::AcqRel);
    }
    if let Ok(mut cancels) = SCRIPT_CANCELS.lock() {
        cancels.insert(id, Arc::new(AtomicBool::new(false)));
    }
    let out = ok_object(&ctx)?;
    out.prop(
        "id",
        Property::from(f64::from(id))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_script_cancel<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if let Some(id) = args.0.first().and_then(Value::as_number).map(|n| n as u32)
        && let Ok(cancels) = SCRIPT_CANCELS.lock()
        && let Some(flag) = cancels.get(&id)
    {
        flag.store(true, Ordering::Release);
    }
    ok_object(&ctx)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_script_end_cancel<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if let Some(id) = args.0.first().and_then(Value::as_number).map(|n| n as u32)
        && id != 0
        && let Ok(mut cancels) = SCRIPT_CANCELS.lock()
    {
        cancels.remove(&id);
    }
    ok_object(&ctx)
}

#[cfg(not(target_arch = "wasm32"))]
fn host_script_output_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "script descriptor required"));
    };
    let mut descriptor = match parse_script_descriptor(&ctx, val)? {
        Ok(d) => d,
        Err(e) => return error_object(&ctx, &e),
    };
    if !descriptor.options.clear_env {
        descriptor.options.env_base = script_env_base(&ctx);
    }
    match run_script_descriptor(&descriptor) {
        Ok(out) => script_output_to_js(&ctx, out),
        Err(e) => error_object(&ctx, &e),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_script_output_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let Some(val) = args.0.first() else {
            return Err(Exception::throw_type(ctx, "script descriptor required"));
        };
        let mut descriptor = match parse_script_descriptor(ctx, val)? {
            Ok(d) => d,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        if !descriptor.options.clear_env {
            descriptor.options.env_base = script_env_base(ctx);
        }
        let cancel_id = args
            .0
            .get(1)
            .and_then(Value::as_number)
            .map(|n| n as u32)
            .unwrap_or(0);
        if cancel_id != 0
            && let Ok(cancels) = SCRIPT_CANCELS.lock()
            && let Some(flag) = cancels.get(&cancel_id)
        {
            descriptor.options.cancel = Some(Arc::clone(flag));
        }
        // In-flight bound; released by the worker thread when the bounded
        // runner actually finishes (JS abort rejection is prompt via the
        // facade race, the background thread stays counted until done).
        if SCRIPT_IN_FLIGHT.fetch_add(1, Ordering::AcqRel) >= MAX_SCRIPT_IN_FLIGHT {
            SCRIPT_IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
            return resolved_promise(
                ctx,
                error_object(
                    ctx,
                    &ExecError::InvalidArgument {
                        reason: "maximum number of in-flight script executions exceeded",
                    },
                )?
                .into_value(),
            );
        }
        let _slot_guard = ScriptInFlightGuard;
        dispatch_exec_worker(
            ctx,
            None,
            move || {
                let _guard = _slot_guard;
                run_script_descriptor(&descriptor)
            },
            |ctx, res| match res {
                Ok(out) => script_output_to_js(ctx, out),
                Err(e) => error_object(ctx, &e),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
struct RunnerDescriptor {
    runner: ScriptRunner,
    kind: RunnerInputKind,
    input: String,
    args: Vec<String>,
    shell_args: Option<Vec<String>>,
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_runner_descriptor<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
) -> Result<std::result::Result<RunnerDescriptor, ExecError>> {
    let runner_name = match own_opt_string(ctx, val, c"runner", "runner must be a string")? {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let kind_name = match own_opt_string(ctx, val, c"kind", "runner kind must be a string")? {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let input = match own_opt_string(ctx, val, c"input", "runner input must be a string")? {
        Ok(v) => v.unwrap_or_default(),
        Err(e) => return Ok(Err(e)),
    };
    let mut args = Vec::new();
    if let Some(args_val) =
        own_data_property(ctx, val.as_raw(), c"args", "invalid runner descriptor")?
        && !args_val.is_undefined()
    {
        match parse_string_array_inner(ctx, &args_val, "runner args", false)? {
            Ok(a) => args = a,
            Err(e) => return Ok(Err(e)),
        }
    }
    let mut shell_args = None;
    if let Some(shell_val) =
        own_data_property(ctx, val.as_raw(), c"shellArgs", "invalid runner descriptor")?
        && !shell_val.is_undefined()
        && !shell_val.is_null()
    {
        match parse_string_array_inner(ctx, &shell_val, "runner shellArgs", false)? {
            Ok(a) => shell_args = Some(a),
            Err(e) => return Ok(Err(e)),
        }
    }
    let runner = runner_name
        .as_deref()
        .and_then(ScriptRunner::parse)
        .ok_or_else(|| ExecError::InvalidArgument {
            reason: "unknown script runner",
        });
    let runner = match runner {
        Ok(r) => r,
        Err(e) => return Ok(Err(e)),
    };
    let kind = kind_name
        .as_deref()
        .and_then(RunnerInputKind::parse)
        .ok_or_else(|| ExecError::InvalidArgument {
            reason: "unknown runner input kind",
        });
    let kind = match kind {
        Ok(k) => k,
        Err(e) => return Ok(Err(e)),
    };
    Ok(Ok(RunnerDescriptor {
        runner,
        kind,
        input,
        args,
        shell_args,
    }))
}

#[cfg(not(target_arch = "wasm32"))]
fn prepare_from_descriptor(
    descriptor: &RunnerDescriptor,
    spec: &CommandSpec,
) -> std::result::Result<PreparedRunnerCommand, ExecError> {
    prepare_runner_command_with_spec(
        descriptor.runner,
        descriptor.kind,
        &descriptor.input,
        &descriptor.args,
        descriptor.shell_args.as_deref(),
        spec,
    )
}

fn host_split_command_line<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "command line must be a string"));
    };
    let input = match read_strict_string(
        &ctx,
        val,
        "command line must be a string",
        "command line contains an unpaired UTF-16 surrogate",
    )? {
        Ok(s) => s,
        Err(e) => return error_object(&ctx, &e),
    };
    match split_command_line(&input) {
        Ok(tokens) => {
            let out = ok_object(&ctx)?;
            let arr = Array::new(ctx.clone())?;
            for (idx, tok) in tokens.iter().enumerate() {
                let js = JsString::from_str(ctx.clone(), tok)?;
                arr.as_object().prop(
                    idx as u32,
                    Property::from(js).writable().enumerable().configurable(),
                )?;
            }
            out.prop(
                "value",
                Property::from(arr).writable().enumerable().configurable(),
            )?;
            Ok(out)
        }
        Err(e) => error_object(&ctx, &e),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_runner_preview<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "runner descriptor required"));
    };
    let descriptor = match parse_runner_descriptor(&ctx, val)? {
        Ok(d) => d,
        Err(e) => return error_object(&ctx, &e),
    };
    // Preview is pure: nothing is created on disk and temp-backed inline
    // scripts appear as `<inline-script.*>` placeholders.
    match preview_runner_command(
        descriptor.runner,
        descriptor.kind,
        &descriptor.input,
        &descriptor.args,
        descriptor.shell_args.as_deref(),
    ) {
        Ok(tokens) => {
            let out = ok_object(&ctx)?;
            let arr = Array::new(ctx.clone())?;
            for (idx, tok) in tokens.iter().enumerate() {
                arr.as_object().prop(
                    idx as u32,
                    Property::from(JsString::from_str(ctx.clone(), tok)?)
                        .writable()
                        .enumerable()
                        .configurable(),
                )?;
            }
            out.prop(
                "value",
                Property::from(arr).writable().enumerable().configurable(),
            )?;
            Ok(out)
        }
        Err(e) => error_object(&ctx, &e),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_runner_output_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let (Some(desc_val), Some(spec_val)) = (args.0.first(), args.0.get(1)) else {
        return Err(Exception::throw_type(
            &ctx,
            "runner descriptor and spec required",
        ));
    };
    let descriptor = match parse_runner_descriptor(&ctx, desc_val)? {
        Ok(d) => d,
        Err(e) => return error_object(&ctx, &e),
    };
    let spec = match build_spec_from_js(&ctx, spec_val)?.and_then(|s| apply_runtime_env(&ctx, s)) {
        Ok(s) => s,
        Err(e) => return error_object(&ctx, &e),
    };
    let prepared = match prepare_from_descriptor(&descriptor, &spec) {
        Ok(p) => p,
        Err(e) => return error_object(&ctx, &e),
    };
    match exec_prepared_sync(&prepared, &spec) {
        Ok(out) => command_output_to_js(&ctx, out),
        Err(e) => error_object(&ctx, &e),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_runner_output_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let (Some(desc_val), Some(spec_val)) = (args.0.first(), args.0.get(1)) else {
            return Err(Exception::throw_type(
                ctx,
                "runner descriptor and spec required",
            ));
        };
        let descriptor = match parse_runner_descriptor(ctx, desc_val)? {
            Ok(d) => d,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        let spec = match build_spec_from_js(ctx, spec_val)?.and_then(|s| apply_runtime_env(ctx, s))
        {
            Ok(s) => s,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        dispatch_exec_worker(
            ctx,
            None,
            move || {
                let prepared = prepare_from_descriptor(&descriptor, &spec)?;
                exec_prepared_sync(&prepared, &spec)
            },
            |ctx, res| match res {
                Ok(out) => command_output_to_js(ctx, out),
                Err(e) => error_object(ctx, &e),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_runner_status_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let (Some(desc_val), Some(spec_val)) = (args.0.first(), args.0.get(1)) else {
        return Err(Exception::throw_type(
            &ctx,
            "runner descriptor and spec required",
        ));
    };
    let descriptor = match parse_runner_descriptor(&ctx, desc_val)? {
        Ok(d) => d,
        Err(e) => return error_object(&ctx, &e),
    };
    let spec = match build_spec_from_js(&ctx, spec_val)?.and_then(|s| apply_runtime_env(&ctx, s)) {
        Ok(s) => s,
        Err(e) => return error_object(&ctx, &e),
    };
    let prepared = match prepare_from_descriptor(&descriptor, &spec) {
        Ok(p) => p,
        Err(e) => return error_object(&ctx, &e),
    };
    match run_prepared_sync(&prepared, &spec) {
        Ok(status) => command_status_to_js(&ctx, status),
        Err(e) => error_object(&ctx, &e),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn host_runner_status_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let (Some(desc_val), Some(spec_val)) = (args.0.first(), args.0.get(1)) else {
            return Err(Exception::throw_type(
                ctx,
                "runner descriptor and spec required",
            ));
        };
        let descriptor = match parse_runner_descriptor(ctx, desc_val)? {
            Ok(d) => d,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        let spec = match build_spec_from_js(ctx, spec_val)?.and_then(|s| apply_runtime_env(ctx, s))
        {
            Ok(s) => s,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        dispatch_exec_worker(
            ctx,
            None,
            move || {
                let prepared = prepare_from_descriptor(&descriptor, &spec)?;
                run_prepared_sync(&prepared, &spec)
            },
            |ctx, res| match res {
                Ok(status) => command_status_to_js(ctx, status),
                Err(e) => error_object(ctx, &e),
            },
        )
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn host_runner_spawn<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let (Some(desc_val), Some(spec_val)) = (args.0.first(), args.0.get(1)) else {
        return Err(Exception::throw_type(
            &ctx,
            "runner descriptor and spec required",
        ));
    };
    let descriptor = match parse_runner_descriptor(&ctx, desc_val)? {
        Ok(d) => d,
        Err(e) => return error_object(&ctx, &e),
    };
    let spec = match build_spec_from_js(&ctx, spec_val)?.and_then(|s| apply_runtime_env(&ctx, s)) {
        Ok(s) => s,
        Err(e) => return error_object(&ctx, &e),
    };
    {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if state.exec_children.borrow().is_full() {
            let _ = &descriptor;
            return error_object(
                &ctx,
                &ExecError::InvalidArgument {
                    reason: "maximum number of open ChildProcess handles exceeded",
                },
            );
        }
    }
    let prepared = match prepare_from_descriptor(&descriptor, &spec) {
        Ok(p) => p,
        Err(e) => return error_object(&ctx, &e),
    };
    let max_output_bytes = spec.get_max_output_bytes();
    let timeout = spec.get_timeout();
    let kill_signal = spec.get_kill_signal();
    let kill_grace = spec.get_kill_grace();
    let (mut spawned, guard) = match spawn_prepared(prepared, &spec) {
        Ok(pair) => pair,
        Err(e) => return error_object(&ctx, &e),
    };
    let pid = spawned.pid();
    let stdin = spawned.take_stdin();
    let stdout = spawned.take_stdout();
    let stderr = spawned.take_stderr();
    let inner = Arc::new(ChildInner {
        max_output_bytes,
        timeout,
        kill_signal,
        kill_grace,
        child: Mutex::new(Some(spawned)),
        stdin: Arc::new(Mutex::new(stdin)),
        stdout: Arc::new(Mutex::new(stdout)),
        stderr: Arc::new(Mutex::new(stderr)),
        stdin_closed: AtomicBool::new(false),
        disposed: AtomicBool::new(false),
        aborted: AtomicBool::new(false),
        io_slots: Mutex::new(HashMap::new()),
        next_io: AtomicU64::new(1),
        stdin_tokens: Mutex::new(Vec::new()),
        runner_guard: Mutex::new(Some(guard)),
    });
    let (id, weak_table) = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(id) = state.exec_children.borrow_mut().insert(Arc::clone(&inner)) else {
            inner.dispose_blocking();
            return error_object(
                &ctx,
                &ExecError::InvalidArgument {
                    reason: "maximum number of open ChildProcess handles exceeded",
                },
            );
        };
        (id, Rc::downgrade(&state.exec_children))
    };
    let handle = Class::instance(
        ctx.clone(),
        ChildProcessBrand {
            id,
            table: weak_table,
        },
    )?;
    let out = ok_object(&ctx)?;
    out.prop(
        "handle",
        Property::from(handle)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "pid",
        Property::from(f64::from(pid))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(out)
}

fn runtime_which_snapshot(ctx: &Ctx<'_>) -> Option<(Option<String>, Option<String>)> {
    let state = ctx.userdata::<crate::vael::VaelState>()?;
    let entries = state.env_store.borrow().entries_snapshot();
    let find = |want: &str| -> Option<String> {
        entries
            .iter()
            .find(|(key, _)| key == want)
            .or_else(|| {
                entries
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(want))
            })
            .map(|(_, value)| value.clone())
    };
    Some((find("PATH"), find("PATHEXT")))
}

fn which_with_runtime_env(
    ctx: &Ctx<'_>,
    name: &str,
    prepend: Option<&std::ffi::OsStr>,
) -> std::result::Result<Option<std::path::PathBuf>, ExecError> {
    match runtime_which_snapshot(ctx) {
        Some((path, pathext)) => which_with_path(
            name,
            prepend,
            path.as_deref().map(std::ffi::OsStr::new),
            pathext.as_deref().map(std::ffi::OsStr::new),
        ),
        None => which(name, prepend),
    }
}

fn which_all_with_runtime_env(
    ctx: &Ctx<'_>,
    name: &str,
    prepend: Option<&std::ffi::OsStr>,
) -> std::result::Result<Vec<std::path::PathBuf>, ExecError> {
    match runtime_which_snapshot(ctx) {
        Some((path, pathext)) => which_all_with_path(
            name,
            prepend,
            path.as_deref().map(std::ffi::OsStr::new),
            pathext.as_deref().map(std::ffi::OsStr::new),
        ),
        None => which_all(name, prepend),
    }
}

fn host_which_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let (name, prepend) = match parse_which_args(&ctx, &args, "whichSync requires a name")? {
        Ok(pair) => pair,
        Err(e) => return error_object(&ctx, &e),
    };
    let found = match which_with_runtime_env(&ctx, &name, prepend.as_deref()) {
        Ok(p) => p,
        Err(e) => return error_object(&ctx, &e),
    };
    let out = ok_object(&ctx)?;
    let path_val = match found {
        Some(p) => JsString::from_str(ctx.clone(), &p.to_string_lossy())?.into_value(),
        None => Value::new_null(ctx.clone()),
    };
    out.prop(
        "path",
        Property::from(path_val)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(out)
}

fn host_which_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let (name, prepend) = match parse_which_args(ctx, &args, "whichAsync requires a name")? {
            Ok(pair) => pair,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        let path_snapshot = runtime_which_snapshot(ctx);
        dispatch_exec_worker(
            ctx,
            None,
            move || match &path_snapshot {
                Some((path, pathext)) => which_with_path(
                    &name,
                    prepend.as_deref(),
                    path.as_deref().map(std::ffi::OsStr::new),
                    pathext.as_deref().map(std::ffi::OsStr::new),
                ),
                None => which(&name, prepend.as_deref()),
            },
            |ctx, res| match res {
                Ok(found) => {
                    let out = ok_object(ctx)?;
                    let path_val = match found {
                        Some(p) => {
                            JsString::from_str(ctx.clone(), &p.to_string_lossy())?.into_value()
                        }
                        None => Value::new_null(ctx.clone()),
                    };
                    out.prop(
                        "path",
                        Property::from(path_val)
                            .writable()
                            .enumerable()
                            .configurable(),
                    )?;
                    Ok(out)
                }
                Err(e) => error_object(ctx, &e),
            },
        )
    })
}

fn host_which_all_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let (name, prepend) = match parse_which_args(&ctx, &args, "whichAllSync requires a name")? {
        Ok(pair) => pair,
        Err(e) => return error_object(&ctx, &e),
    };
    let found = match which_all_with_runtime_env(&ctx, &name, prepend.as_deref()) {
        Ok(p) => p,
        Err(e) => return error_object(&ctx, &e),
    };
    let arr = Array::new(ctx.clone())?;
    for (idx, p) in found.into_iter().enumerate() {
        arr.as_object().prop(
            idx as u32,
            Property::from(p.to_string_lossy().into_owned())
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    let out = ok_object(&ctx)?;
    out.prop(
        "paths",
        Property::from(arr).writable().enumerable().configurable(),
    )?;
    Ok(out)
}

fn host_which_all_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let (name, prepend) = match parse_which_args(ctx, &args, "whichAllAsync requires a name")? {
            Ok(pair) => pair,
            Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
        };
        let path_snapshot = runtime_which_snapshot(ctx);
        dispatch_exec_worker(
            ctx,
            None,
            move || match &path_snapshot {
                Some((path, pathext)) => which_all_with_path(
                    &name,
                    prepend.as_deref(),
                    path.as_deref().map(std::ffi::OsStr::new),
                    pathext.as_deref().map(std::ffi::OsStr::new),
                ),
                None => which_all(&name, prepend.as_deref()),
            },
            |ctx, res| match res {
                Ok(found) => {
                    let arr = Array::new(ctx.clone())?;
                    for (idx, p) in found.into_iter().enumerate() {
                        arr.as_object().prop(
                            idx as u32,
                            Property::from(p.to_string_lossy().into_owned())
                                .writable()
                                .enumerable()
                                .configurable(),
                        )?;
                    }
                    let out = ok_object(ctx)?;
                    out.prop(
                        "paths",
                        Property::from(arr).writable().enumerable().configurable(),
                    )?;
                    Ok(out)
                }
                Err(e) => error_object(ctx, &e),
            },
        )
    })
}

fn lock_limit_err() -> ExecError {
    ExecError::Io {
        context: "file lock limit",
        source: io::Error::other("maximum number of open file locks exceeded (1024)"),
    }
}

fn lock_error_object<'js>(ctx: &Ctx<'js>, err: &ExecError) -> Result<Object<'js>> {
    // `ExecError::NotFound` on a lock file path is a `CommandError`
    // (not `NotFoundOnPathError`), so omit `notFound`.
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    obj.prop(
        "ok",
        Property::from(false).writable().enumerable().configurable(),
    )?;
    obj.prop(
        "code",
        Property::from(err.code().as_str())
            .writable()
            .enumerable()
            .configurable(),
    )?;
    obj.prop(
        "message",
        Property::from(err.to_string())
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(obj)
}

fn parse_lock_file_args<'js>(
    ctx: &Ctx<'js>,
    args: &Rest<Value<'js>>,
    missing_msg: &str,
) -> Result<std::result::Result<(String, LockOptions), ExecError>> {
    let Some(path_val) = args.0.first() else {
        return Err(Exception::throw_type(ctx, missing_msg));
    };
    let path_str = match read_strict_string(
        ctx,
        path_val,
        "lock path must be a string",
        "lock path contains an unpaired UTF-16 surrogate",
    )? {
        Ok(s) => s,
        Err(e) => return Ok(Err(e)),
    };

    let mut lock_opts = LockOptions::default();
    let mut mode_val: Option<Value<'js>> = None;
    let mut create_val: Option<Value<'js>> = None;
    let mut non_blocking_val: Option<Value<'js>> = None;
    let mut timeout_ms_val: Option<Value<'js>> = None;
    let mut timeout_val: Option<Value<'js>> = None;
    let mut unknown = false;

    parse_options(
        ctx,
        args.0.get(1),
        "lock options must be a plain object",
        |_ctx, key, val| {
            if unknown {
                return Ok(());
            }
            match key {
                "mode" => mode_val = Some(val.clone()),
                "create" => create_val = Some(val.clone()),
                "nonBlocking" => non_blocking_val = Some(val.clone()),
                "timeoutMs" => timeout_ms_val = Some(val.clone()),
                "timeout" => timeout_val = Some(val.clone()),
                _ => unknown = true,
            }
            Ok(())
        },
    )?;
    if unknown {
        return Err(Exception::throw_type(ctx, "unknown lock option"));
    }

    if let Some(ref val) = mode_val
        && !val.is_undefined()
    {
        let mode_str = match read_strict_string(
            ctx,
            val,
            "lock mode must be a string",
            "lock mode contains an unpaired UTF-16 surrogate",
        )? {
            Ok(s) => s,
            Err(e) => return Ok(Err(e)),
        };
        lock_opts.mode = match mode_str.as_str() {
            "exclusive" => LockMode::Exclusive,
            "shared" => LockMode::Shared,
            _ => {
                return Ok(Err(ExecError::InvalidArgument {
                    reason: "lock mode must be 'exclusive' or 'shared'",
                }));
            }
        };
    }

    if let Some(ref val) = create_val
        && !val.is_undefined()
    {
        let Some(b) = val.as_bool() else {
            return Err(Exception::throw_type(
                ctx,
                "options.create must be a boolean",
            ));
        };
        lock_opts.create = b;
    }

    if let Some(ref val) = non_blocking_val
        && !val.is_undefined()
    {
        let Some(b) = val.as_bool() else {
            return Err(Exception::throw_type(
                ctx,
                "options.nonBlocking must be a boolean",
            ));
        };
        lock_opts.non_blocking = b;
    }

    let eff_timeout = match (timeout_ms_val, timeout_val) {
        (Some(a), Some(b)) if !a.is_undefined() && !b.is_undefined() => {
            return Ok(Err(ExecError::InvalidArgument {
                reason: "cannot specify both timeout and timeoutMs",
            }));
        }
        (Some(a), _) if !a.is_undefined() => Some(a),
        (_, Some(b)) if !b.is_undefined() => Some(b),
        _ => None,
    };
    if let Some(val) = eff_timeout {
        let dur = match parse_duration_ms(ctx, &val, false, "timeout")? {
            Ok(d) => d,
            Err(e) => return Ok(Err(e)),
        };
        lock_opts.timeout = Some(dur);
    }

    Ok(Ok((path_str, lock_opts)))
}

fn lock_to_js_result<'js>(ctx: &Ctx<'js>, lock: FileLock) -> Result<Object<'js>> {
    let mode_label = match lock.mode() {
        LockMode::Exclusive => "exclusive",
        LockMode::Shared => "shared",
    };

    let (id, weak_table) = {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        let Some(id) = state.exec_locks.borrow_mut().insert(lock) else {
            return error_object(ctx, &lock_limit_err());
        };
        (id, Rc::downgrade(&state.exec_locks))
    };

    let handle = Class::instance(
        ctx.clone(),
        FileLockBrand {
            id,
            table: weak_table,
        },
    )?;

    let out = ok_object(ctx)?;
    out.prop(
        "handle",
        Property::from(handle)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "mode",
        Property::from(mode_label)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(out)
}

fn host_lock_file_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let (path_str, lock_opts) =
        match parse_lock_file_args(&ctx, &args, "lockFileSync requires a path")? {
            Ok(pair) => pair,
            Err(e) => return error_object(&ctx, &e),
        };
    {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if state.exec_locks.borrow().is_full() {
            return error_object(&ctx, &lock_limit_err());
        }
    }

    let lock = match FileLock::acquire(Path::new(&path_str), &lock_opts) {
        Ok(l) => l,
        Err(e) => return lock_error_object(&ctx, &e),
    };
    lock_to_js_result(&ctx, lock)
}

fn host_lock_file_async<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    catch_to_rejected_promise(&ctx, |ctx| {
        let (path_str, lock_opts) =
            match parse_lock_file_args(ctx, &args, "lockFileAsync requires a path")? {
                Ok(pair) => pair,
                Err(e) => return resolved_promise(ctx, error_object(ctx, &e)?.into_value()),
            };
        {
            let state = ctx
                .userdata::<super::vael::VaelState>()
                .ok_or(rquickjs::Error::Unknown)?;
            if state.exec_locks.borrow().is_full() {
                return resolved_promise(ctx, error_object(ctx, &lock_limit_err())?.into_value());
            }
        }
        dispatch_exec_worker(
            ctx,
            None,
            move || FileLock::acquire(Path::new(&path_str), &lock_opts),
            |ctx, res| match res {
                Ok(lock) => lock_to_js_result(ctx, lock),
                Err(e) => lock_error_object(ctx, &e),
            },
        )
    })
}

fn host_lock_unlock<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let Some(handle_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "invalid FileLock handle"));
    };
    let cls = handle_val
        .as_object()
        .and_then(Class::<FileLockBrand>::from_object)
        .ok_or_else(|| Exception::throw_type(&ctx, "invalid FileLock receiver"))?;
    let (id, table_opt) = {
        let brand = cls.borrow();
        (brand.id, brand.table.upgrade())
    };
    if let Some(table) = table_opt {
        let taken = table.borrow_mut().take(id);
        if let Some(lock) = taken
            && let Err(e) = lock.unlock()
        {
            return error_object(&ctx, &e);
        }
    }
    ok_object(&ctx)
}

fn host_lock_is_locked<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<bool> {
    let Some(handle_val) = args.0.first() else {
        return Err(Exception::throw_type(&ctx, "invalid FileLock handle"));
    };
    let cls = handle_val
        .as_object()
        .and_then(Class::<FileLockBrand>::from_object)
        .ok_or_else(|| Exception::throw_type(&ctx, "invalid FileLock receiver"))?;
    let (id, table_opt) = {
        let brand = cls.borrow();
        (brand.id, brand.table.upgrade())
    };
    Ok(table_opt.is_some_and(|t| t.borrow().contains(id)))
}

fn host_decode_utf8_lossy<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<String> {
    let Some(val) = args.0.first() else {
        return Err(Exception::throw_type(
            &ctx,
            "decodeUtf8Lossy requires a Uint8Array",
        ));
    };
    with_uint8_array_bytes(&ctx, val, "expected Uint8Array", |slice| {
        Ok(String::from_utf8_lossy(slice).into_owned())
    })
}

fn host_lines_lossy<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Array<'js>> {
    let Some(val) = args.0.first() else {
        return Err(Exception::throw_type(
            &ctx,
            "linesLossy requires a Uint8Array",
        ));
    };
    let lines = with_uint8_array_bytes(&ctx, val, "expected Uint8Array", |slice| {
        let text = String::from_utf8_lossy(slice);
        Ok(text.lines().map(str::to_owned).collect::<Vec<String>>())
    })?;
    let arr = Array::new(ctx.clone())?;
    for (idx, line) in lines.into_iter().enumerate() {
        arr.as_object().prop(
            idx as u32,
            Property::from(line).writable().enumerable().configurable(),
        )?;
    }
    Ok(arr)
}

/// The native QuickJS module served for `vael:exec`.
pub(super) struct ExecModule;

impl ModuleDef for ExecModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, SPECIFIER, EXPORTS, false)
    }
}

/// Native module definition for `vael:exec/script` (native only).
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct ExecScriptModule;

#[cfg(not(target_arch = "wasm32"))]
impl ModuleDef for ExecScriptModule {
    fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
        for name in SCRIPT_EXPORTS {
            declarations.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &rquickjs::module::Exports<'js>) -> Result<()> {
        super::vael::export_builtin(ctx, exports, SCRIPT_SPECIFIER, SCRIPT_EXPORTS, false)
    }
}

macro_rules! runner_module_def {
    ($name:ident, $spec:expr) => {
        #[cfg(not(target_arch = "wasm32"))]
        pub(super) struct $name;

        #[cfg(not(target_arch = "wasm32"))]
        impl ModuleDef for $name {
            fn declare(declarations: &rquickjs::module::Declarations<'_>) -> Result<()> {
                for export in RUNNER_EXPORTS {
                    declarations.declare(*export)?;
                }
                Ok(())
            }

            fn evaluate<'js>(
                ctx: &Ctx<'js>,
                exports: &rquickjs::module::Exports<'js>,
            ) -> Result<()> {
                super::vael::export_builtin(ctx, exports, $spec, RUNNER_EXPORTS, false)
            }
        }
    };
}

runner_module_def!(ExecShModule, "vael:exec/sh");
runner_module_def!(ExecBashModule, "vael:exec/bash");
runner_module_def!(ExecPwshModule, "vael:exec/pwsh");
runner_module_def!(ExecPowershellModule, "vael:exec/powershell");
runner_module_def!(ExecCmdModule, "vael:exec/cmd");
runner_module_def!(ExecPythonModule, "vael:exec/python");
runner_module_def!(ExecUvModule, "vael:exec/uv");
runner_module_def!(ExecNodeModule, "vael:exec/node");
runner_module_def!(ExecDenoModule, "vael:exec/deno");
runner_module_def!(ExecBunModule, "vael:exec/bun");
runner_module_def!(ExecGoModule, "vael:exec/go");
runner_module_def!(ExecDotnetModule, "vael:exec/dotnet");
runner_module_def!(ExecRubyModule, "vael:exec/ruby");

// Keep unused error code imports honest for exhaustive lint coverage.
const _: fn(ExecErrorCode) -> &'static str = ExecErrorCode::as_str;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_lock_table_enforces_max_open_locks_cap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut table = ExecLockTable::new();
        let mut ids = Vec::with_capacity(MAX_OPEN_LOCKS);
        for idx in 0..MAX_OPEN_LOCKS {
            let path = dir.path().join(format!("lock-{idx}.lck"));
            let lock = FileLock::acquire(
                &path,
                &LockOptions {
                    mode: LockMode::Exclusive,
                    create: true,
                    non_blocking: true,
                    timeout: None,
                },
            )
            .expect("acquire lock");
            let id = table.insert(lock).expect("lock within cap");
            ids.push(id);
        }
        assert!(table.is_full());
        let extra_path = dir.path().join("lock-overflow.lck");
        let extra = FileLock::acquire(
            &extra_path,
            &LockOptions {
                mode: LockMode::Exclusive,
                create: true,
                non_blocking: true,
                timeout: None,
            },
        )
        .expect("acquire overflow lock");
        assert!(table.insert(extra).is_none());
        let removed = ids.pop().expect("id");
        assert!(table.take(removed).is_some());
        assert!(!table.is_full());
    }
}
