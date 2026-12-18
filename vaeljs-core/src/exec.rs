//! V8/`deno_core` host ops for `vael:exec`.
//!
//! All argv-only process spawning, bounded concurrent pipe draining, timeout
//! escalation, safe `PATH` lookup (`which` / `which_all`), and symlink-safe OS
//! advisory file locking live in the engine-neutral [`vaeljs_std::exec`] crate.
//! This module validates V8 arguments without consulting prototypes, getters,
//! or Proxy traps, tracks live [`ChildProcess`] and [`FileLock`] handles in the
//! isolate's `ResourceTable` for deterministic cleanup on dispose or runtime
//! drop, and offloads blocking operations onto `tokio::task::spawn_blocking`.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::io::{self, Write as _};
#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{ChildStderr, ChildStdin, ChildStdout};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex as StdMutex};
use std::time::{Duration, Instant};

use deno_core::FromV8;
use deno_core::OpState;
use deno_core::Resource;
use deno_core::ResourceId;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
use tokio::sync::Mutex as AsyncMutex;
use vaeljs_std::exec::{
    CommandOutput, CommandSpec, CommandStatus, ExecError, FileLock, LockMode, LockOptions,
    MAX_OUTPUT_BYTES, Signal, SpawnedChild, StdioMode, env_var, exec_sync, expand_env_path,
    is_executable_file, run_sync, spawn, split_command_line, which, which_all, which_all_with_path,
    which_with_path,
};
#[cfg(not(target_arch = "wasm32"))]
use vaeljs_std::exec::{
    PreparedRunnerCommand, RunnerInputKind, ScriptExecution, ScriptOptions, ScriptRunner,
    exec_prepared_sync, exec_script, exec_script_file, parse_script,
    prepare_runner_command_with_spec, preview_runner_command, run_prepared_sync, spawn_prepared,
};

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
const MAX_EXEC_ARGS: usize = 16_384;
const MAX_ENV_ENTRIES: usize = 4_096;
const MAX_OPEN_CHILDREN: usize = 256;
const MAX_SCRIPT_IN_FLIGHT: usize = 16;
const MAX_OPEN_LOCKS: usize = 1_024;
const DEFAULT_READ_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug)]
enum ExecBindingError {
    Type(&'static str),
    Exec {
        err: ExecError,
        file_name: Option<String>,
        allow_not_found_on_path: bool,
    },
}

impl ExecBindingError {
    fn invalid_arg(reason: &'static str) -> Self {
        Self::Exec {
            err: ExecError::InvalidArgument { reason },
            file_name: None,
            allow_not_found_on_path: false,
        }
    }

    fn exec(err: ExecError, file_name: Option<String>, allow_not_found_on_path: bool) -> Self {
        Self::Exec {
            err,
            file_name,
            allow_not_found_on_path,
        }
    }
}

impl From<ExecError> for ExecBindingError {
    fn from(err: ExecError) -> Self {
        Self::Exec {
            err,
            file_name: None,
            allow_not_found_on_path: false,
        }
    }
}

#[derive(Default)]
struct ExecCounts {
    open_children: AtomicUsize,
    open_locks: AtomicUsize,
}

struct ExecState {
    driver: Option<tokio::runtime::Handle>,
    counts: Arc<ExecCounts>,
    /// In-flight asynchronous `vael:exec/script` executions (background
    /// workers included until their blocking thread actually finishes).
    script_in_flight: Arc<AtomicUsize>,
    /// Cooperative cancellation flags for in-flight script executions,
    /// keyed by the id handed to JS from `op_vael_exec_script_begin_cancel`.
    script_cancels: StdMutex<HashMap<u32, Arc<AtomicBool>>>,
    next_script_cancel: AtomicU32,
}

impl ExecState {
    fn capture() -> Self {
        Self {
            driver: tokio::runtime::Handle::try_current().ok(),
            counts: Arc::new(ExecCounts::default()),
            script_in_flight: Arc::new(AtomicUsize::new(0)),
            script_cancels: StdMutex::new(HashMap::new()),
            next_script_cancel: AtomicU32::new(1),
        }
    }
}

/// Releases one in-flight async script slot when the worker closure
/// finishes, panics, or is dropped unrun (dispatch failure), so the slot
/// can never leak past the bound.
struct ScriptInFlightGuard {
    slot: Arc<AtomicUsize>,
}

impl Drop for ScriptInFlightGuard {
    fn drop(&mut self) {
        self.slot.fetch_sub(1, Ordering::AcqRel);
    }
}

fn spawn_blocking_work<F, R>(
    state: &Rc<RefCell<OpState>>,
    work: F,
) -> Result<tokio::task::JoinHandle<R>, ExecBindingError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        return Ok(tokio::task::spawn_blocking(work));
    }
    let driver = state
        .borrow()
        .try_borrow::<ExecState>()
        .and_then(|s| s.driver.clone());
    if let Some(driver) = driver {
        return Ok(driver.spawn_blocking(work));
    }
    Err(ExecBindingError::from(ExecError::Io {
        context: "spawn blocking task",
        source: io::Error::other("async exec requires a Tokio runtime"),
    }))
}

struct ChildInner {
    max_output_bytes: usize,
    timeout: Option<Duration>,
    kill_signal: Signal,
    kill_grace: Duration,
    child: StdMutex<Option<SpawnedChild>>,
    stdin: AsyncMutex<Option<ChildStdin>>,
    stdout: AsyncMutex<Option<ChildStdout>>,
    stderr: AsyncMutex<Option<ChildStderr>>,
    stdin_closed: AtomicBool,
    disposed: AtomicBool,
    /// Set only by dispose. Stream abort must not latch this.
    aborted: AtomicBool,
    /// Active per-operation cancel tokens. Removed when the op's guard drops.
    io_slots: StdMutex<HashMap<u64, Arc<AtomicBool>>>,
    next_io: AtomicU64,
    /// Stdin write tokens. `closeStdin` cancels these and does not signal waiters.
    stdin_tokens: StdMutex<Vec<Arc<AtomicBool>>>,
    /// Prepared runner temp-file guard, held across the child lifetime for
    /// `vael:exec/<runner>` spawns; released on reap/dispose. Native only.
    #[cfg(not(target_arch = "wasm32"))]
    runner_guard: StdMutex<Option<PreparedRunnerCommand>>,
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

struct ChildProcessResource {
    inner: Arc<ChildInner>,
    counts: Arc<ExecCounts>,
}

impl Drop for ChildProcessResource {
    fn drop(&mut self) {
        self.inner.disposed.store(true, Ordering::Release);
        self.inner.stdin_closed.store(true, Ordering::Release);
        self.inner.aborted.store(true, Ordering::Release);
        cancel_all_slots(&self.inner);
        if let Ok(mut guard) = self.inner.child.lock()
            && let Some(mut child) = guard.take()
        {
            escalate_dispose(&mut child, self.inner.kill_signal, self.inner.kill_grace);
        }
        #[cfg(not(target_arch = "wasm32"))]
        release_runner_guard(&self.inner);
        if let Ok(mut stdin_guard) = self.inner.stdin.try_lock() {
            drop(stdin_guard.take());
        }
        if let Ok(mut stdout_guard) = self.inner.stdout.try_lock() {
            drop(stdout_guard.take());
        }
        if let Ok(mut stderr_guard) = self.inner.stderr.try_lock() {
            drop(stderr_guard.take());
        }
        self.counts.open_children.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Resource for ChildProcessResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::exec::ChildProcess".into()
    }
}

struct FileLockResource {
    lock: RefCell<Option<FileLock>>,
    counts: Arc<ExecCounts>,
}

impl Drop for FileLockResource {
    fn drop(&mut self) {
        drop(self.lock.get_mut().take());
        self.counts.open_locks.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Resource for FileLockResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::exec::FileLock".into()
    }
}

// ---------------------------------------------------------------------------
// Null-prototype V8 result helpers
// ---------------------------------------------------------------------------

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn apply_runtime_env(
    state: &OpState,
    mut spec: CommandSpec,
) -> Result<CommandSpec, ExecBindingError> {
    if spec.is_env_cleared() {
        return Ok(spec);
    }
    if let Some(store) = state.try_borrow::<crate::runtime::WorkerEnvStore>() {
        spec = spec.env_base(store.entries_snapshot())?;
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
fn apply_runtime_env(_state: &OpState, spec: CommandSpec) -> Result<CommandSpec, ExecBindingError> {
    Ok(spec)
}

/// Worker-env snapshot for `vael:exec/script`, mirroring [`apply_runtime_env`]
/// on `Command`: the script runner is seeded from this block alone and never
/// reads the ambient host process environment.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
#[cfg(not(target_arch = "wasm32"))]
fn script_env_base(state: &OpState) -> Option<BTreeMap<String, String>> {
    state
        .try_borrow::<crate::runtime::WorkerEnvStore>()
        .map(|store| store.entries_snapshot().into_iter().collect())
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
#[cfg(not(target_arch = "wasm32"))]
fn script_env_base(_state: &OpState) -> Option<BTreeMap<String, String>> {
    None
}

/// PATH/PATHEXT snapshot from the runtime env store for `which` lookups,
/// so they agree with `process.env.PATH` mutations (NPROC-01/02 residual).
/// `None` means no store is installed (fall back to the host environment).
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn runtime_which_path_env(state: &OpState) -> Option<(Option<String>, Option<String>)> {
    let store = state.try_borrow::<crate::runtime::WorkerEnvStore>()?;
    let entries = store.entries_snapshot();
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

#[cfg(not(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
)))]
fn runtime_which_path_env(_state: &OpState) -> Option<(Option<String>, Option<String>)> {
    None
}

fn which_with_runtime_env(
    state: &OpState,
    name: &str,
    prepend: Option<&std::ffi::OsStr>,
) -> Result<Option<std::path::PathBuf>, ExecError> {
    match runtime_which_path_env(state) {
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
    state: &OpState,
    name: &str,
    prepend: Option<&std::ffi::OsStr>,
) -> Result<Vec<std::path::PathBuf>, ExecError> {
    match runtime_which_path_env(state) {
        Some((path, pathext)) => which_all_with_path(
            name,
            prepend,
            path.as_deref().map(std::ffi::OsStr::new),
            pathext.as_deref().map(std::ffi::OsStr::new),
        ),
        None => which_all(name, prepend),
    }
}

fn response_obj<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
    let prototype = v8::null(scope);
    v8::Object::with_prototype_and_properties(scope, prototype.into(), &[], &[])
}

fn set<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: v8::Local<'s, v8::Value>,
) {
    let Some(key) = v8::String::new(scope, name) else {
        return;
    };
    object.create_data_property(scope, key.into(), value);
}

fn set_string<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: &str,
) {
    let Some(value) = v8::String::new(scope, value) else {
        return;
    };
    set(scope, object, name, value.into());
}

fn set_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: bool,
) {
    set(scope, object, name, v8::Boolean::new(scope, value).into());
}

fn set_number<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: f64,
) {
    set(scope, object, name, v8::Number::new(scope, value).into());
}

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    failure: &ExecBindingError,
) {
    set_bool(scope, object, "ok", false);
    match failure {
        ExecBindingError::Type(msg) => {
            set_string(scope, object, "name", "TypeError");
            set_string(scope, object, "message", msg);
        }
        ExecBindingError::Exec {
            err,
            file_name,
            allow_not_found_on_path,
        } => {
            let is_not_found_on_path =
                *allow_not_found_on_path && err.code() == vaeljs_std::exec::ExecErrorCode::NotFound;
            if is_not_found_on_path {
                set_string(scope, object, "name", "NotFoundOnPathError");
            } else {
                set_string(scope, object, "name", "CommandError");
            }
            set_string(scope, object, "code", err.code().as_str());
            set_string(scope, object, "message", &err.to_string());
            if let Some(name) = file_name {
                set_string(scope, object, "fileName", name);
            }
            if let ExecError::OutputTooLarge {
                stdout,
                stderr,
                stdout_hold,
                stderr_hold,
                ..
            } = err
            {
                // Always a real `Uint8Array`. A missing prefix is empty, never
                // `undefined`, so `error.output.text()` cannot throw.
                let stdout_val = output_prefix_to_v8(scope, stdout, stdout_hold);
                set(scope, object, "stdout", stdout_val);
                let stderr_val = output_prefix_to_v8(scope, stderr, stderr_hold);
                set(scope, object, "stderr", stderr_val);
            }
        }
    }
}

#[op2]
fn op_vael_exec_clone_budgeted_bytes<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    #[buffer] bytes: &[u8],
) -> Result<v8::Local<'s, v8::Value>, JsErrorBox> {
    let owned = bytes.to_vec();
    let hold = vaeljs_std::exec::OutputBudgetHold::charge(owned.len())
        .map_err(|err| JsErrorBox::generic(err.to_string()))?;
    crate::exec_budget::uint8_array_retaining_budget(scope, owned, vec![Arc::new(hold)])
        .ok_or_else(|| JsErrorBox::generic("failed to allocate Uint8Array"))
}

fn empty_uint8_array<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
    let buffer = v8::ArrayBuffer::new(scope, 0);
    v8::Uint8Array::new(scope, buffer, 0, 0)
        .map(Into::into)
        .unwrap_or_else(|| {
            let fallback = v8::ArrayBuffer::new(scope, 0);
            v8::Uint8Array::new(scope, fallback, 0, 0)
                .map(Into::into)
                .unwrap_or_else(|| v8::ArrayBuffer::new(scope, 0).into())
        })
}

fn output_prefix_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: &[u8],
    hold: &Option<Arc<vaeljs_std::exec::OutputBudgetHold>>,
) -> v8::Local<'s, v8::Value> {
    if bytes.is_empty() {
        return empty_uint8_array(scope);
    }
    let holds = if let Some(existing) = hold {
        vec![Arc::clone(existing)]
    } else {
        match vaeljs_std::exec::OutputBudgetHold::charge(bytes.len()) {
            Ok(fresh) => vec![Arc::new(fresh)],
            Err(_) => return empty_uint8_array(scope),
        }
    };
    bytes_to_v8_with_budget(scope, bytes.to_vec(), holds)
        .unwrap_or_else(|_| empty_uint8_array(scope))
}

fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Result<v8::Local<'s, v8::Value>, ExecBindingError> {
    bytes_to_v8_with_budget(scope, bytes, Vec::new())
}

fn bytes_to_v8_with_budget<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
    holds: Vec<Arc<vaeljs_std::exec::OutputBudgetHold>>,
) -> Result<v8::Local<'s, v8::Value>, ExecBindingError> {
    crate::exec_budget::uint8_array_retaining_budget(scope, bytes, holds).ok_or_else(|| {
        ExecBindingError::from(ExecError::Io {
            context: "allocate Uint8Array",
            source: io::Error::other("failed to allocate Uint8Array"),
        })
    })
}

fn command_output_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    out: CommandOutput,
) -> Result<v8::Local<'s, v8::Object>, ExecBindingError> {
    // Each non-empty buffer retains every stream hold. `Arc` clones do not
    // double-charge; the cap is released when the last buffer is collected.
    let holds = out.budget;
    let stdout = bytes_to_v8_with_budget(scope, out.stdout, holds.clone())?;
    let stderr = bytes_to_v8_with_budget(scope, out.stderr, holds)?;
    let obj = response_obj(scope);
    set_number(scope, obj, "code", f64::from(out.code));
    match &out.signal {
        Some(sig) => set_string(scope, obj, "signal", sig),
        None => set(scope, obj, "signal", v8::null(scope).into()),
    }
    set_bool(scope, obj, "success", out.success);
    set(scope, obj, "stdout", stdout);
    set(scope, obj, "stderr", stderr);
    set_bool(scope, obj, "timedOut", out.timed_out);
    set_bool(scope, obj, "truncated", out.truncated);
    Ok(obj)
}

fn command_status_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    status: &CommandStatus,
) -> v8::Local<'s, v8::Object> {
    let obj = response_obj(scope);
    set_number(scope, obj, "code", f64::from(status.code));
    match &status.signal {
        Some(sig) => set_string(scope, obj, "signal", sig),
        None => set(scope, obj, "signal", v8::null(scope).into()),
    }
    set_bool(scope, obj, "success", status.success);
    set_bool(scope, obj, "timedOut", status.timed_out);
    obj
}

// ---------------------------------------------------------------------------
// Strict V8 argument & prototype-safe option parsing
// ---------------------------------------------------------------------------

fn copy_strict_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<String, ExecBindingError> {
    if !value.is_string() {
        return Err(ExecBindingError::Type(type_msg));
    }
    let string =
        v8::Local::<v8::String>::try_from(value).map_err(|_| ExecBindingError::Type(type_msg))?;
    let length = string.utf8_length(scope);
    let capacity = length
        .checked_add(4)
        .ok_or_else(|| ExecBindingError::invalid_arg("string exceeds maximum buffer length"))?;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(capacity).map_err(|_| {
        ExecBindingError::from(ExecError::Io {
            context: "allocate string buffer",
            source: io::Error::other("failed to allocate string buffer"),
        })
    })?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    buffer.truncate(written);
    String::from_utf8(buffer)
        .map_err(|_| ExecBindingError::invalid_arg("string contains an unpaired UTF-16 surrogate"))
}

fn read_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<Vec<u8>, ExecBindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(ExecBindingError::Type(type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(ExecBindingError::Type("Uint8Array buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(ExecBindingError::Type("Uint8Array buffer is detached"));
    }
    let length = view.byte_length();
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| {
        ExecBindingError::from(ExecError::Io {
            context: "allocate byte buffer",
            source: io::Error::other("failed to allocate byte buffer"),
        })
    })?;
    bytes.resize(length, 0);
    if length <= i32::MAX as usize {
        if view.copy_contents(&mut bytes) != length {
            return Err(ExecBindingError::Type(
                "Uint8Array buffer is detached or out of bounds",
            ));
        }
    } else {
        let store = buffer.get_backing_store();
        let offset = view.byte_offset();
        let end = offset
            .checked_add(length)
            .ok_or(ExecBindingError::Type("Uint8Array buffer is out of bounds"))?;
        let slice = store
            .get(offset..end)
            .ok_or(ExecBindingError::Type("Uint8Array buffer is out of bounds"))?;
        for (dst, src) in bytes.iter_mut().zip(slice.iter()) {
            *dst = src.get();
        }
    }
    Ok(bytes)
}

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, ExecBindingError> {
    let object = v8::Object::new(scope);
    object
        .get_prototype(scope)
        .ok_or(ExecBindingError::Type("options must be a plain object"))
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, ExecBindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(ExecBindingError::Type("options must be a plain object"));
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => object
            .get(scope, key.into())
            .map(Some)
            .ok_or(ExecBindingError::Type("options must be a plain object")),
        Some(false) => Ok(None),
        None => Err(ExecBindingError::Type("options must be a plain object")),
    }
}

fn own_descriptor_boolean(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, ExecBindingError> {
    let Some(value) = own_descriptor_field(scope, object, name)? else {
        return Err(ExecBindingError::Type("options must be a plain object"));
    };
    if !value.is_boolean() {
        return Err(ExecBindingError::Type("options must be a plain object"));
    }
    Ok(value.boolean_value(scope))
}

fn visit_plain_object_own<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    type_msg: &'static str,
    mut on_field: impl FnMut(
        &mut v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), ExecBindingError>,
) -> Result<(), ExecBindingError> {
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(ExecBindingError::Type(type_msg));
    }
    let object =
        v8::Local::<v8::Object>::try_from(value).map_err(|_| ExecBindingError::Type(type_msg))?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(ExecBindingError::Type(type_msg));
    };
    if !prototype.is_null() && prototype != plain_object_prototype(scope)? {
        return Err(ExecBindingError::Type(type_msg));
    }
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(ExecBindingError::Type(type_msg));
    };
    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(ExecBindingError::Type(type_msg));
        };
        if name_value.is_symbol() {
            return Err(ExecBindingError::Type(
                "options must not contain symbol properties",
            ));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(ExecBindingError::Type(type_msg));
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(ExecBindingError::Type(type_msg));
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(ExecBindingError::Type(type_msg));
        };
        if !own_descriptor_boolean(scope, descriptor, "enumerable")? {
            return Err(ExecBindingError::Type(
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, descriptor, "get")?.is_some()
            || own_descriptor_field(scope, descriptor, "set")?.is_some()
        {
            return Err(ExecBindingError::Type(
                "options must not contain accessor properties",
            ));
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(ExecBindingError::Type(type_msg));
        };
        let key = copy_strict_string(scope, key_str.into(), type_msg)?;
        let Some(field_value) = own_descriptor_field(scope, descriptor, "value")? else {
            return Err(ExecBindingError::Type(type_msg));
        };
        on_field(scope, &key, field_value)?;
    }
    Ok(())
}

fn read_string_array(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<Vec<String>, ExecBindingError> {
    if !value.is_array() || value.is_proxy() {
        return Err(ExecBindingError::Type(type_msg));
    }
    let arr =
        v8::Local::<v8::Array>::try_from(value).map_err(|_| ExecBindingError::Type(type_msg))?;
    let len = arr.length() as usize;
    if len > MAX_EXEC_ARGS {
        return Err(ExecBindingError::invalid_arg("argument list exceeds limit"));
    }
    let arr_obj: v8::Local<'_, v8::Object> = arr.into();
    let mut out = Vec::with_capacity(len);
    for index in 0..arr.length() {
        let idx_num = v8::Integer::new_from_unsigned(scope, index);
        let Some(key_str) = idx_num.to_string(scope) else {
            return Err(ExecBindingError::Type(type_msg));
        };
        let key: v8::Local<'_, v8::Name> = key_str.into();
        let Some(desc_val) = arr_obj.get_own_property_descriptor(scope, key) else {
            return Err(ExecBindingError::Type(type_msg));
        };
        let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
            return Err(ExecBindingError::Type(type_msg));
        };
        if own_descriptor_field(scope, desc, "get")?.is_some()
            || own_descriptor_field(scope, desc, "set")?.is_some()
        {
            return Err(ExecBindingError::Type(
                "arguments must not contain accessor properties",
            ));
        }
        let Some(elem) = own_descriptor_field(scope, desc, "value")? else {
            return Err(ExecBindingError::Type(type_msg));
        };
        out.push(copy_strict_string(scope, elem, type_msg)?);
    }
    Ok(out)
}

fn parse_stdio_mode(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    allow_bytes: bool,
) -> Result<StdioMode, ExecBindingError> {
    if value.is_string() {
        let s = copy_strict_string(scope, value, "stdio mode must be a string")?;
        return match s.as_str() {
            "inherit" => Ok(StdioMode::Inherit),
            "piped" => Ok(StdioMode::Piped),
            "null" => Ok(StdioMode::Null),
            _ => Err(ExecBindingError::invalid_arg(
                "stdio mode must be 'inherit', 'piped', or 'null'; pass literal bytes as { data }",
            )),
        };
    }
    if allow_bytes && value.is_uint8_array() {
        let bytes = read_uint8_array(scope, value, "stdin data must be a Uint8Array")?;
        return Ok(StdioMode::Bytes(bytes));
    }
    if allow_bytes && value.is_object() && !value.is_array() && !value.is_proxy() {
        let obj = v8::Local::<v8::Object>::try_from(value)
            .map_err(|_| ExecBindingError::Type("stdin data must be { data }"))?;
        let key = v8::String::new(scope, "data")
            .ok_or(ExecBindingError::Type("stdin data must be { data }"))?;
        let Some(desc) = obj.get_own_property_descriptor(scope, key.into()) else {
            return Err(ExecBindingError::Type("stdin data must be { data }"));
        };
        let desc = v8::Local::<v8::Object>::try_from(desc)
            .map_err(|_| ExecBindingError::invalid_arg("stdin must be a mode or { data }"))?;
        let Some(data) = own_descriptor_field(scope, desc, "value")? else {
            return Err(ExecBindingError::invalid_arg(
                "stdin must be a mode or { data }",
            ));
        };
        if data.is_string() {
            let s = copy_strict_string(scope, data, "stdin data must be a string or Uint8Array")?;
            return Ok(StdioMode::Bytes(s.into_bytes()));
        }
        if data.is_uint8_array() {
            let bytes = read_uint8_array(scope, data, "stdin data must be a string or Uint8Array")?;
            return Ok(StdioMode::Bytes(bytes));
        }
        return Err(ExecBindingError::Type(
            "stdin data must be a string or Uint8Array",
        ));
    }
    Err(ExecBindingError::Type(if allow_bytes {
        "stdin must be 'inherit', 'piped', 'null', a Uint8Array, or { data }"
    } else {
        "stdio mode must be 'inherit', 'piped', or 'null'"
    }))
}

fn parse_positive_duration_ms(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    zero_msg: &'static str,
) -> Result<Duration, ExecBindingError> {
    if !value.is_number() {
        return Err(ExecBindingError::Type(type_msg));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(ExecBindingError::Type(type_msg));
    };
    if !num.is_finite() || num <= 0.0 || num > MAX_SAFE_INTEGER_F64 {
        return Err(ExecBindingError::invalid_arg(zero_msg));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let millis = num.round() as u64;
    if millis == 0 {
        return Err(ExecBindingError::invalid_arg(zero_msg));
    }
    Ok(Duration::from_millis(millis))
}

fn parse_non_negative_duration_ms(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    invalid_msg: &'static str,
) -> Result<Duration, ExecBindingError> {
    if !value.is_number() {
        return Err(ExecBindingError::Type(type_msg));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(ExecBindingError::Type(type_msg));
    };
    if !num.is_finite() || num < 0.0 || num > MAX_SAFE_INTEGER_F64 {
        return Err(ExecBindingError::invalid_arg(invalid_msg));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let millis = num.round() as u64;
    Ok(Duration::from_millis(millis))
}

fn parse_max_output_bytes(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<usize, ExecBindingError> {
    if !value.is_number() {
        return Err(ExecBindingError::Type("maxOutputBytes must be a number"));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(ExecBindingError::Type("maxOutputBytes must be a number"));
    };
    if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > MAX_SAFE_INTEGER_F64 {
        return Err(ExecBindingError::invalid_arg(
            "maxOutputBytes must be a non-negative safe integer",
        ));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = num as u64;
    usize::try_from(n).map_err(|_| ExecBindingError::invalid_arg("maxOutputBytes exceeds limit"))
}

fn parse_env_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Vec<(String, Option<String>)>, ExecBindingError> {
    let mut pairs = Vec::new();
    visit_plain_object_own(
        scope,
        value,
        "env must be a plain object mapping strings to strings",
        |scope, key, val| {
            if pairs.len() >= MAX_ENV_ENTRIES {
                return Err(ExecBindingError::invalid_arg("too many env entries"));
            }
            if val.is_undefined() {
                pairs.push((key.to_owned(), None));
                return Ok(());
            }
            let v = copy_strict_string(scope, val, "env values must be strings")?;
            pairs.push((key.to_owned(), Some(v)));
            Ok(())
        },
    )?;
    Ok(pairs)
}

fn parse_command_spec_obj<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<CommandSpec, ExecBindingError> {
    let mut program: Option<String> = None;
    let mut args: Vec<String> = Vec::new();
    let mut cwd: Option<String> = None;
    let mut clear_env = false;
    let mut env_ops: Vec<(bool, String, Option<String>)> = Vec::new();
    let mut stdin: Option<StdioMode> = None;
    let mut stdout: Option<StdioMode> = None;
    let mut stderr: Option<StdioMode> = None;
    let mut timeout: Option<Duration> = None;
    let mut kill_signal: Option<Signal> = None;
    let mut kill_grace: Option<Duration> = None;
    let mut max_output_bytes: Option<usize> = None;

    visit_plain_object_own(
        scope,
        value,
        "command spec must be a plain object",
        |scope, key, val| match key {
            "program" => {
                program = Some(copy_strict_string(scope, val, "program must be a string")?);
                Ok(())
            }
            "args" => {
                if !val.is_undefined() {
                    args = read_string_array(scope, val, "args must be an array of strings")?;
                }
                Ok(())
            }
            "cwd" => {
                if !val.is_undefined() {
                    cwd = Some(copy_strict_string(scope, val, "cwd must be a string")?);
                }
                Ok(())
            }
            "clearEnv" => {
                if !val.is_undefined() {
                    if !val.is_boolean() {
                        return Err(ExecBindingError::Type("clearEnv must be a boolean"));
                    }
                    clear_env = val.boolean_value(scope);
                }
                Ok(())
            }
            "envOps" => {
                if val.is_undefined() {
                    return Ok(());
                }
                if !val.is_array() || val.is_proxy() {
                    return Err(ExecBindingError::Type("envOps must be an array"));
                }
                let arr = v8::Local::<v8::Array>::try_from(val)
                    .map_err(|_| ExecBindingError::Type("envOps must be an array"))?;
                let arr_obj: v8::Local<'_, v8::Object> = arr.into();
                for i in 0..arr.length() {
                    let idx_num = v8::Integer::new_from_unsigned(scope, i);
                    let Some(k_str) = idx_num.to_string(scope) else {
                        return Err(ExecBindingError::Type("invalid envOp"));
                    };
                    let Some(desc_val) = arr_obj.get_own_property_descriptor(scope, k_str.into())
                    else {
                        return Err(ExecBindingError::Type("invalid envOp"));
                    };
                    let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
                        return Err(ExecBindingError::Type("invalid envOp"));
                    };
                    let Some(entry_val) = own_descriptor_field(scope, desc, "value")? else {
                        return Err(ExecBindingError::Type("invalid envOp"));
                    };
                    if !entry_val.is_array() {
                        return Err(ExecBindingError::Type("invalid envOp"));
                    }
                    let entry = v8::Local::<v8::Array>::try_from(entry_val)
                        .map_err(|_| ExecBindingError::Type("invalid envOp"))?;
                    let entry_obj: v8::Local<'_, v8::Object> = entry.into();
                    let read_idx =
                        |idx: u32| -> Result<v8::Local<'_, v8::Value>, ExecBindingError> {
                            let n = v8::Integer::new_from_unsigned(scope, idx);
                            let ks = n
                                .to_string(scope)
                                .ok_or(ExecBindingError::Type("invalid envOp"))?;
                            let dv = entry_obj
                                .get_own_property_descriptor(scope, ks.into())
                                .ok_or(ExecBindingError::Type("invalid envOp"))?;
                            let d = v8::Local::<v8::Object>::try_from(dv)
                                .map_err(|_| ExecBindingError::Type("invalid envOp"))?;
                            own_descriptor_field(scope, d, "value")?
                                .ok_or(ExecBindingError::Type("invalid envOp"))
                        };
                    let op_kind = copy_strict_string(scope, read_idx(0)?, "invalid envOp kind")?;
                    let k = copy_strict_string(scope, read_idx(1)?, "env key must be a string")?;
                    if op_kind == "set" {
                        let v =
                            copy_strict_string(scope, read_idx(2)?, "env value must be a string")?;
                        env_ops.push((true, k, Some(v)));
                    } else if op_kind == "remove" {
                        env_ops.push((false, k, None));
                    } else {
                        return Err(ExecBindingError::Type("invalid envOp kind"));
                    }
                }
                Ok(())
            }
            "stdin" => {
                if !val.is_undefined() {
                    stdin = Some(parse_stdio_mode(scope, val, true)?);
                }
                Ok(())
            }
            "stdout" => {
                if !val.is_undefined() {
                    stdout = Some(parse_stdio_mode(scope, val, false)?);
                }
                Ok(())
            }
            "stderr" => {
                if !val.is_undefined() {
                    stderr = Some(parse_stdio_mode(scope, val, false)?);
                }
                Ok(())
            }
            "timeoutMs" => {
                if !val.is_undefined() {
                    timeout = Some(parse_positive_duration_ms(
                        scope,
                        val,
                        "timeoutMs must be a number",
                        "timeout must be greater than zero",
                    )?);
                }
                Ok(())
            }
            "killSignal" => {
                if !val.is_undefined() {
                    let s = copy_strict_string(scope, val, "killSignal must be a string")?;
                    kill_signal = Some(Signal::parse(&s)?);
                }
                Ok(())
            }
            "killGraceMs" => {
                if !val.is_undefined() {
                    kill_grace = Some(parse_non_negative_duration_ms(
                        scope,
                        val,
                        "killGraceMs must be a number",
                        "killGraceMs must be a non-negative finite number",
                    )?);
                }
                Ok(())
            }
            "maxOutputBytes" => {
                if !val.is_undefined() {
                    max_output_bytes = Some(parse_max_output_bytes(scope, val)?);
                }
                Ok(())
            }
            _ => Err(ExecBindingError::Type("unknown command spec field")),
        },
    )?;

    let program = program.ok_or(ExecBindingError::Type("program must be a string"))?;
    let mut spec = CommandSpec::new(program)?;
    spec = spec.args(args)?;
    if let Some(dir) = cwd {
        spec = spec.cwd(dir)?;
    }
    if clear_env {
        spec = spec.env_clear();
    }
    for (is_set, k, v) in env_ops {
        if is_set {
            spec = spec.env(k, v.unwrap_or_default())?;
        } else {
            spec = spec.env_remove(k)?;
        }
    }
    if let Some(m) = stdin {
        spec = spec.stdin(m);
    }
    if let Some(m) = stdout {
        spec = spec.stdout(m)?;
    }
    if let Some(m) = stderr {
        spec = spec.stderr(m)?;
    }
    if let Some(t) = timeout {
        spec = spec.timeout(t)?;
    }
    if let Some(sig) = kill_signal {
        spec = spec.kill_signal(sig);
    }
    if let Some(grace) = kill_grace {
        spec = spec.kill_grace(grace)?;
    }
    if let Some(max) = max_output_bytes {
        spec = spec.max_output_bytes(max)?;
    }
    Ok(spec)
}

fn parse_which_prepend<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<Option<OsString>, ExecBindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    if value.is_string() {
        let s = copy_strict_string(scope, value, "prependPath must be a string")?;
        return Ok(Some(OsString::from(s)));
    }
    let mut prepend: Option<OsString> = None;
    visit_plain_object_own(
        scope,
        value,
        "which options must be a string or plain object",
        |scope, key, val| match key {
            "prependPath" => {
                if !val.is_undefined() {
                    let s = copy_strict_string(scope, val, "options.prependPath must be a string")?;
                    prepend = Some(OsString::from(s));
                }
                Ok(())
            }
            _ => Err(ExecBindingError::Type("unknown which option")),
        },
    )?;
    Ok(prepend)
}

fn parse_lock_options<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<LockOptions, ExecBindingError> {
    let mut opts = LockOptions::default();
    if value.is_undefined() {
        return Ok(opts);
    }
    let mut timeout_ms: Option<Duration> = None;
    let mut timeout_alias: Option<Duration> = None;

    visit_plain_object_own(
        scope,
        value,
        "lock options must be a plain object",
        |scope, key, val| match key {
            "mode" => {
                if !val.is_undefined() {
                    let s = copy_strict_string(scope, val, "options.mode must be a string")?;
                    opts.mode = match s.as_str() {
                        "exclusive" => LockMode::Exclusive,
                        "shared" => LockMode::Shared,
                        _ => {
                            return Err(ExecBindingError::invalid_arg(
                                "lock mode must be 'exclusive' or 'shared'",
                            ));
                        }
                    };
                }
                Ok(())
            }
            "create" => {
                if !val.is_undefined() {
                    if !val.is_boolean() {
                        return Err(ExecBindingError::Type("options.create must be a boolean"));
                    }
                    opts.create = val.boolean_value(scope);
                }
                Ok(())
            }
            "nonBlocking" => {
                if !val.is_undefined() {
                    if !val.is_boolean() {
                        return Err(ExecBindingError::Type(
                            "options.nonBlocking must be a boolean",
                        ));
                    }
                    opts.non_blocking = val.boolean_value(scope);
                }
                Ok(())
            }
            "timeoutMs" => {
                if !val.is_undefined() {
                    timeout_ms = Some(parse_positive_duration_ms(
                        scope,
                        val,
                        "options.timeoutMs must be a number",
                        "timeoutMs must be greater than zero",
                    )?);
                }
                Ok(())
            }
            "timeout" => {
                if !val.is_undefined() {
                    timeout_alias = Some(parse_positive_duration_ms(
                        scope,
                        val,
                        "options.timeout must be a number",
                        "timeout must be greater than zero",
                    )?);
                }
                Ok(())
            }
            _ => Err(ExecBindingError::Type("unknown lockFile option")),
        },
    )?;

    if timeout_ms.is_some() && timeout_alias.is_some() {
        return Err(ExecBindingError::Type(
            "cannot specify both timeoutMs and timeout",
        ));
    }
    opts.timeout = timeout_ms.or(timeout_alias);
    Ok(opts)
}

// ---------------------------------------------------------------------------
// FromV8 / ToV8 wrappers for async ops
// ---------------------------------------------------------------------------

struct CommandSpecArg(Result<CommandSpec, ExecBindingError>);

impl<'a> FromV8<'a> for CommandSpecArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_command_spec_obj(scope, value)))
    }
}

struct WhichArgs {
    name: Result<String, ExecBindingError>,
}

impl<'a> FromV8<'a> for WhichArgs {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self {
            name: copy_strict_string(scope, value, "executable name must be a string"),
        })
    }
}

struct WhichPrependArg(Result<Option<OsString>, ExecBindingError>);

impl<'a> FromV8<'a> for WhichPrependArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_which_prepend(scope, value)))
    }
}

struct LockPathArg(Result<PathBuf, ExecBindingError>);

impl<'a> FromV8<'a> for LockPathArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(
            copy_strict_string(scope, value, "lock path must be a string").map(PathBuf::from),
        ))
    }
}

struct LockOptsArg(Result<LockOptions, ExecBindingError>);

impl<'a> FromV8<'a> for LockOptsArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_lock_options(scope, value)))
    }
}

struct StdinDataArg(Result<Vec<u8>, ExecBindingError>);

impl<'a> FromV8<'a> for StdinDataArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        let res = if value.is_string() {
            copy_strict_string(scope, value, "stdin data must be a string or Uint8Array")
                .map(String::into_bytes)
        } else if value.is_uint8_array() {
            read_uint8_array(scope, value, "stdin data must be a string or Uint8Array")
        } else {
            Err(ExecBindingError::Type(
                "stdin data must be a string or Uint8Array",
            ))
        };
        Ok(Self(res))
    }
}

struct ReadMaxBytesArg(Result<usize, ExecBindingError>);

impl<'a> FromV8<'a> for ReadMaxBytesArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        let res = if value.is_undefined() {
            Ok(DEFAULT_READ_CHUNK_BYTES)
        } else {
            parse_max_output_bytes(scope, value)
        };
        Ok(Self(res))
    }
}

enum ExecOpOutcome {
    Unit,
    Output(CommandOutput),
    Status(CommandStatus),
    #[cfg(not(target_arch = "wasm32"))]
    Script(ScriptExecution),
    Bytes(Vec<u8>),
    WhichOne(Option<String>),
    WhichAll(Vec<String>),
    LockCreated {
        rid: ResourceId,
        mode: &'static str,
    },
    Err(ExecBindingError),
}

impl<'a> ToV8<'a> for ExecOpOutcome {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let obj = response_obj(scope);
        match self {
            Self::Unit => set_bool(scope, obj, "ok", true),
            Self::Output(out) => match command_output_to_v8(scope, out) {
                Ok(val) => {
                    set_bool(scope, obj, "ok", true);
                    set(scope, obj, "value", val.into());
                }
                Err(err) => set_failure(scope, obj, &err),
            },
            Self::Status(status) => {
                set_bool(scope, obj, "ok", true);
                let val = command_status_to_v8(scope, &status);
                set(scope, obj, "value", val.into());
            }
            #[cfg(not(target_arch = "wasm32"))]
            Self::Script(out) => match script_output_to_v8(scope, out) {
                Ok(val) => {
                    set_bool(scope, obj, "ok", true);
                    set(scope, obj, "value", val.into());
                }
                Err(err) => set_failure(scope, obj, &err),
            },
            Self::Bytes(bytes) => match bytes_to_v8(scope, bytes) {
                Ok(val) => {
                    set_bool(scope, obj, "ok", true);
                    set(scope, obj, "value", val);
                }
                Err(err) => set_failure(scope, obj, &err),
            },
            Self::WhichOne(path) => {
                set_bool(scope, obj, "ok", true);
                match path {
                    Some(p) => set_string(scope, obj, "value", &p),
                    None => set(scope, obj, "value", v8::null(scope).into()),
                }
            }
            Self::WhichAll(paths) => {
                set_bool(scope, obj, "ok", true);
                let items: Vec<v8::Local<'_, v8::Value>> = paths
                    .iter()
                    .map(|p| {
                        v8::String::new(scope, p)
                            .map(Into::into)
                            .unwrap_or_else(|| v8::String::empty(scope).into())
                    })
                    .collect();
                let arr = v8::Array::new_with_elements(scope, &items);
                set(scope, obj, "value", arr.into());
            }
            Self::LockCreated { rid, mode } => {
                set_bool(scope, obj, "ok", true);
                set_number(scope, obj, "id", f64::from(rid));
                set_string(scope, obj, "mode", mode);
            }
            Self::Err(err) => set_failure(scope, obj, &err),
        }
        Ok(obj.into())
    }
}

// ---------------------------------------------------------------------------
// Eager Command builder validation ops
// ---------------------------------------------------------------------------

#[op2(fast)]
fn op_vael_exec_is_proxy(value: v8::Local<v8::Value>) -> bool {
    value.is_proxy()
}

#[op2]
fn op_vael_exec_validate_program<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = copy_strict_string(scope, value, "program must be a string")
        .and_then(|p| CommandSpec::new(p).map_err(ExecBindingError::from));
    match res {
        Ok(spec) => {
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", spec.program());
        }
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_arg<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = copy_strict_string(scope, value, "arg must be a string").and_then(|a| {
        CommandSpec::new("p")?
            .arg(a)
            .map_err(ExecBindingError::from)
    });
    match res {
        Ok(_) => set_bool(scope, obj, "ok", true),
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_args<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = read_string_array(scope, value, "args must be an array of strings").and_then(|vs| {
        CommandSpec::new("p")?
            .args(vs.clone())
            .map(|_| vs)
            .map_err(ExecBindingError::from)
    });
    match res {
        Ok(vs) => {
            set_bool(scope, obj, "ok", true);
            let items: Vec<v8::Local<'s, v8::Value>> = vs
                .iter()
                .map(|s| {
                    v8::String::new(scope, s)
                        .map(Into::into)
                        .unwrap_or_else(|| v8::String::empty(scope).into())
                })
                .collect();
            let arr = v8::Array::new_with_elements(scope, &items);
            set(scope, obj, "value", arr.into());
        }
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_cwd<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = copy_strict_string(scope, value, "cwd must be a string").and_then(|dir| {
        CommandSpec::new("p")?
            .cwd(dir)
            .map_err(ExecBindingError::from)
    });
    match res {
        Ok(_) => set_bool(scope, obj, "ok", true),
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_env_entry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Value>,
    val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = (|| -> Result<(), ExecBindingError> {
        let k = copy_strict_string(scope, key, "env key must be a string")?;
        let v = copy_strict_string(scope, val, "env value must be a string")?;
        CommandSpec::new("p")?.env(k, v)?;
        Ok(())
    })();
    match res {
        Ok(()) => set_bool(scope, obj, "ok", true),
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_envs<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = (|| -> Result<Vec<(String, Option<String>)>, ExecBindingError> {
        let pairs = parse_env_object(scope, value)?;
        let mut spec = CommandSpec::new("p")?;
        for (k, v) in &pairs {
            spec = match v {
                Some(v) => spec.env(k, v)?,
                None => spec.env_remove(k)?,
            };
        }
        Ok(pairs)
    })();
    match res {
        Ok(pairs) => {
            set_bool(scope, obj, "ok", true);
            let items: Vec<v8::Local<'s, v8::Value>> = pairs
                .iter()
                .map(|(k, v)| {
                    let ks = v8::String::new(scope, k)
                        .map(Into::into)
                        .unwrap_or_else(|| v8::String::empty(scope).into());
                    let vs = match v.as_deref() {
                        Some(v) => v8::String::new(scope, v)
                            .map(Into::into)
                            .unwrap_or_else(|| v8::String::empty(scope).into()),
                        None => v8::null(scope).into(),
                    };
                    v8::Array::new_with_elements(scope, &[ks, vs]).into()
                })
                .collect();
            let arr = v8::Array::new_with_elements(scope, &items);
            set(scope, obj, "value", arr.into());
        }
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_env_remove<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    key: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = copy_strict_string(scope, key, "env key must be a string").and_then(|k| {
        CommandSpec::new("p")?
            .env_remove(k)
            .map_err(ExecBindingError::from)
    });
    match res {
        Ok(_) => set_bool(scope, obj, "ok", true),
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_stdin<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    match parse_stdio_mode(scope, value, true) {
        Ok(StdioMode::Inherit) => {
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", "inherit");
        }
        Ok(StdioMode::Piped) => {
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", "piped");
        }
        Ok(StdioMode::Null) => {
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", "null");
        }
        Ok(StdioMode::Bytes(bytes)) => match bytes_to_v8(scope, bytes) {
            Ok(arr) => {
                set_bool(scope, obj, "ok", true);
                set(scope, obj, "value", arr);
            }
            Err(err) => set_failure(scope, obj, &err),
        },
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_stdio<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    match parse_stdio_mode(scope, value, false) {
        Ok(StdioMode::Inherit) => {
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", "inherit");
        }
        Ok(StdioMode::Piped) => {
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", "piped");
        }
        Ok(StdioMode::Null) => {
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", "null");
        }
        Ok(StdioMode::Bytes(_)) => unreachable!(),
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_timeout<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = parse_positive_duration_ms(
        scope,
        value,
        "timeout must be a number",
        "timeout must be greater than zero",
    )
    .and_then(|d| {
        CommandSpec::new("p")?
            .timeout(d)
            .map(|_| d)
            .map_err(ExecBindingError::from)
    });
    match res {
        Ok(d) => {
            set_bool(scope, obj, "ok", true);
            #[allow(clippy::cast_precision_loss)]
            set_number(scope, obj, "value", d.as_millis() as f64);
        }
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_max_output<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = parse_max_output_bytes(scope, value).and_then(|n| {
        CommandSpec::new("p")?
            .max_output_bytes(n)
            .map(|_| n)
            .map_err(ExecBindingError::from)
    });
    match res {
        Ok(n) => {
            set_bool(scope, obj, "ok", true);
            #[allow(clippy::cast_precision_loss)]
            set_number(scope, obj, "value", n as f64);
        }
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_signal<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = copy_strict_string(scope, value, "signal must be a string")
        .and_then(|s| Signal::parse(&s).map_err(ExecBindingError::from));
    match res {
        Ok(sig) => {
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", sig.as_str());
        }
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_validate_kill_grace<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = parse_non_negative_duration_ms(
        scope,
        value,
        "killGrace must be a number",
        "killGrace must be a non-negative finite number",
    )
    .and_then(|d| {
        CommandSpec::new("p")?
            .kill_grace(d)
            .map(|_| d)
            .map_err(ExecBindingError::from)
    });
    match res {
        Ok(d) => {
            set_bool(scope, obj, "ok", true);
            #[allow(clippy::cast_precision_loss)]
            set_number(scope, obj, "value", d.as_millis() as f64);
        }
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
fn op_vael_exec_parse_command_options<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    if value.is_undefined() {
        set_bool(scope, obj, "ok", true);
        let empty = response_obj(scope);
        set(scope, obj, "value", empty.into());
        return obj.into();
    }

    let out = response_obj(scope);
    let mut timeout_ms_seen: Option<f64> = None;
    let mut timeout_alias_seen: Option<f64> = None;
    let mut kill_grace_ms_seen: Option<f64> = None;
    let mut kill_grace_alias_seen: Option<f64> = None;

    let res = visit_plain_object_own(
        scope,
        value,
        "command options must be a plain object",
        |scope, key, val| match key {
            "args" => {
                if !val.is_undefined() {
                    let vs =
                        read_string_array(scope, val, "options.args must be an array of strings")?;
                    CommandSpec::new("p")?.args(vs.clone())?;
                    let items: Vec<v8::Local<'s, v8::Value>> = vs
                        .iter()
                        .map(|s| {
                            v8::String::new(scope, s)
                                .map(Into::into)
                                .unwrap_or_else(|| v8::String::empty(scope).into())
                        })
                        .collect();
                    let arr = v8::Array::new_with_elements(scope, &items);
                    set(scope, out, "args", arr.into());
                }
                Ok(())
            }
            "cwd" => {
                if !val.is_undefined() {
                    let dir = copy_strict_string(scope, val, "options.cwd must be a string")?;
                    CommandSpec::new("p")?.cwd(&dir)?;
                    set_string(scope, out, "cwd", &dir);
                }
                Ok(())
            }
            "clearEnv" => {
                if !val.is_undefined() {
                    if !val.is_boolean() {
                        return Err(ExecBindingError::Type("options.clearEnv must be a boolean"));
                    }
                    set_bool(scope, out, "clearEnv", val.boolean_value(scope));
                }
                Ok(())
            }
            "env" => {
                if !val.is_undefined() {
                    let pairs = parse_env_object(scope, val)?;
                    let mut spec = CommandSpec::new("p")?;
                    for (k, v) in &pairs {
                        spec = match v {
                            Some(v) => spec.env(k, v)?,
                            None => spec.env_remove(k)?,
                        };
                    }
                    let items: Vec<v8::Local<'s, v8::Value>> = pairs
                        .iter()
                        .map(|(k, v)| {
                            let ks = v8::String::new(scope, k)
                                .map(Into::into)
                                .unwrap_or_else(|| v8::String::empty(scope).into());
                            let vs = match v {
                                Some(v) => v8::String::new(scope, v)
                                    .map(Into::into)
                                    .unwrap_or_else(|| v8::String::empty(scope).into()),
                                None => v8::null(scope).into(),
                            };
                            v8::Array::new_with_elements(scope, &[ks, vs]).into()
                        })
                        .collect();
                    let arr = v8::Array::new_with_elements(scope, &items);
                    set(scope, out, "env", arr.into());
                }
                Ok(())
            }
            "envRemove" => {
                if !val.is_undefined() {
                    let keys = read_string_array(
                        scope,
                        val,
                        "options.envRemove must be an array of strings",
                    )?;
                    let mut spec = CommandSpec::new("p")?;
                    for k in &keys {
                        spec = spec.env_remove(k)?;
                    }
                    let items: Vec<v8::Local<'s, v8::Value>> = keys
                        .iter()
                        .map(|s| {
                            v8::String::new(scope, s)
                                .map(Into::into)
                                .unwrap_or_else(|| v8::String::empty(scope).into())
                        })
                        .collect();
                    let arr = v8::Array::new_with_elements(scope, &items);
                    set(scope, out, "envRemove", arr.into());
                }
                Ok(())
            }
            "stdin" => {
                if !val.is_undefined() {
                    match parse_stdio_mode(scope, val, true)? {
                        StdioMode::Inherit => set_string(scope, out, "stdin", "inherit"),
                        StdioMode::Piped => set_string(scope, out, "stdin", "piped"),
                        StdioMode::Null => set_string(scope, out, "stdin", "null"),
                        StdioMode::Bytes(bytes) => {
                            let arr = bytes_to_v8(scope, bytes)?;
                            set(scope, out, "stdin", arr);
                        }
                    }
                }
                Ok(())
            }
            "stdout" => {
                if !val.is_undefined() {
                    match parse_stdio_mode(scope, val, false)? {
                        StdioMode::Inherit => set_string(scope, out, "stdout", "inherit"),
                        StdioMode::Piped => set_string(scope, out, "stdout", "piped"),
                        StdioMode::Null => set_string(scope, out, "stdout", "null"),
                        StdioMode::Bytes(_) => unreachable!(),
                    }
                }
                Ok(())
            }
            "stderr" => {
                if !val.is_undefined() {
                    match parse_stdio_mode(scope, val, false)? {
                        StdioMode::Inherit => set_string(scope, out, "stderr", "inherit"),
                        StdioMode::Piped => set_string(scope, out, "stderr", "piped"),
                        StdioMode::Null => set_string(scope, out, "stderr", "null"),
                        StdioMode::Bytes(_) => unreachable!(),
                    }
                }
                Ok(())
            }
            "timeoutMs" => {
                if !val.is_undefined() {
                    let d = parse_positive_duration_ms(
                        scope,
                        val,
                        "options.timeoutMs must be a number",
                        "timeoutMs must be greater than zero",
                    )?;
                    CommandSpec::new("p")?.timeout(d)?;
                    #[allow(clippy::cast_precision_loss)]
                    {
                        timeout_ms_seen = Some(d.as_millis() as f64);
                    }
                }
                Ok(())
            }
            "timeout" => {
                if !val.is_undefined() {
                    let d = parse_positive_duration_ms(
                        scope,
                        val,
                        "options.timeout must be a number",
                        "timeout must be greater than zero",
                    )?;
                    CommandSpec::new("p")?.timeout(d)?;
                    #[allow(clippy::cast_precision_loss)]
                    {
                        timeout_alias_seen = Some(d.as_millis() as f64);
                    }
                }
                Ok(())
            }
            "killSignal" => {
                if !val.is_undefined() {
                    let s = copy_strict_string(scope, val, "options.killSignal must be a string")?;
                    let sig = Signal::parse(&s)?;
                    set_string(scope, out, "killSignal", sig.as_str());
                }
                Ok(())
            }
            "killGraceMs" => {
                if !val.is_undefined() {
                    let d = parse_non_negative_duration_ms(
                        scope,
                        val,
                        "options.killGraceMs must be a number",
                        "killGraceMs must be a non-negative finite number",
                    )?;
                    CommandSpec::new("p")?.kill_grace(d)?;
                    #[allow(clippy::cast_precision_loss)]
                    {
                        kill_grace_ms_seen = Some(d.as_millis() as f64);
                    }
                }
                Ok(())
            }
            "killGrace" => {
                if !val.is_undefined() {
                    let d = parse_non_negative_duration_ms(
                        scope,
                        val,
                        "options.killGrace must be a number",
                        "killGrace must be a non-negative finite number",
                    )?;
                    CommandSpec::new("p")?.kill_grace(d)?;
                    #[allow(clippy::cast_precision_loss)]
                    {
                        kill_grace_alias_seen = Some(d.as_millis() as f64);
                    }
                }
                Ok(())
            }
            "maxOutputBytes" => {
                if !val.is_undefined() {
                    let n = parse_max_output_bytes(scope, val)?;
                    CommandSpec::new("p")?.max_output_bytes(n)?;
                    #[allow(clippy::cast_precision_loss)]
                    set_number(scope, out, "maxOutputBytes", n as f64);
                }
                Ok(())
            }
            "shellArgs" => {
                if !val.is_undefined() {
                    let vs = read_string_array(
                        scope,
                        val,
                        "options.shellArgs must be an array of strings",
                    )?;
                    let items: Vec<v8::Local<'s, v8::Value>> = vs
                        .iter()
                        .map(|s| {
                            v8::String::new(scope, s)
                                .map(Into::into)
                                .unwrap_or_else(|| v8::String::empty(scope).into())
                        })
                        .collect();
                    let arr = v8::Array::new_with_elements(scope, &items);
                    set(scope, out, "shellArgs", arr.into());
                }
                Ok(())
            }
            "inheritStdio" => {
                if !val.is_undefined() {
                    if !val.is_boolean() {
                        return Err(ExecBindingError::Type(
                            "options.inheritStdio must be a boolean",
                        ));
                    }
                    set_bool(scope, out, "inheritStdio", val.boolean_value(scope));
                }
                Ok(())
            }
            "signal" => Ok(()),
            "log" => {
                if !val.is_undefined() {
                    if !val.is_function() {
                        return Err(ExecBindingError::Type("options.log must be a function"));
                    }
                    set_bool(scope, out, "hasLog", true);
                }
                Ok(())
            }
            _ => Err(ExecBindingError::Type("unknown command option")),
        },
    );

    if let Err(err) = res {
        set_failure(scope, obj, &err);
        return obj.into();
    }
    if timeout_ms_seen.is_some() && timeout_alias_seen.is_some() {
        set_failure(
            scope,
            obj,
            &ExecBindingError::Type("cannot specify both timeoutMs and timeout"),
        );
        return obj.into();
    }
    if let Some(ms) = timeout_ms_seen.or(timeout_alias_seen) {
        set_number(scope, out, "timeoutMs", ms);
    }
    if kill_grace_ms_seen.is_some() && kill_grace_alias_seen.is_some() {
        set_failure(
            scope,
            obj,
            &ExecBindingError::Type("cannot specify both killGraceMs and killGrace"),
        );
        return obj.into();
    }
    if let Some(ms) = kill_grace_ms_seen.or(kill_grace_alias_seen) {
        set_number(scope, out, "killGraceMs", ms);
    }

    set_bool(scope, obj, "ok", true);
    set(scope, obj, "value", out.into());
    obj.into()
}

#[op2]
fn op_vael_exec_parse_path_finder_options<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let out = response_obj(scope);
    let mut name_seen: Option<String> = None;

    let res = visit_plain_object_own(
        scope,
        options,
        "PathFinder options must be a plain object",
        |scope, key, val| match key {
            "name" => {
                let s = copy_strict_string(scope, val, "options.name must be a string")?;
                if s.is_empty() || s.contains('\0') {
                    return Err(ExecBindingError::Type(
                        "options.name must be a non-empty string without NUL bytes",
                    ));
                }
                set_string(scope, out, "name", &s);
                name_seen = Some(s);
                Ok(())
            }
            "executable" => {
                if !val.is_undefined() {
                    let s = copy_strict_string(scope, val, "options.executable must be a string")?;
                    if s.contains('\0') {
                        return Err(ExecBindingError::Type(
                            "options.executable must not contain NUL bytes",
                        ));
                    }
                    set_string(scope, out, "executable", &s);
                }
                Ok(())
            }
            "envVariable" => {
                if !val.is_undefined() {
                    let s = copy_strict_string(scope, val, "options.envVariable must be a string")?;
                    if s.contains('\0') || s.contains('=') {
                        return Err(ExecBindingError::Type(
                            "options.envVariable must not contain '=' or NUL bytes",
                        ));
                    }
                    set_string(scope, out, "envVariable", &s);
                }
                Ok(())
            }
            "cached" => {
                if !val.is_undefined() {
                    let s = copy_strict_string(scope, val, "options.cached must be a string")?;
                    if s.contains('\0') {
                        return Err(ExecBindingError::Type(
                            "options.cached must not contain NUL bytes",
                        ));
                    }
                    set_string(scope, out, "cached", &s);
                }
                Ok(())
            }
            "noCache" => {
                if !val.is_undefined() {
                    if !val.is_boolean() {
                        return Err(ExecBindingError::Type("options.noCache must be a boolean"));
                    }
                    set_bool(scope, out, "noCache", val.boolean_value(scope));
                }
                Ok(())
            }
            "windows" | "linux" | "darwin" => {
                if !val.is_undefined() {
                    let items = read_string_array(
                        scope,
                        val,
                        "platform path list must be an array of strings",
                    )?;
                    for item in &items {
                        if item.contains('\0') {
                            return Err(ExecBindingError::Type(
                                "platform path candidate must not contain NUL bytes",
                            ));
                        }
                    }
                    let elems: Vec<v8::Local<'s, v8::Value>> = items
                        .iter()
                        .map(|s| {
                            v8::String::new(scope, s)
                                .map(Into::into)
                                .unwrap_or_else(|| v8::String::empty(scope).into())
                        })
                        .collect();
                    let arr = v8::Array::new_with_elements(scope, &elems);
                    set(scope, out, key, arr.into());
                }
                Ok(())
            }
            _ => Err(ExecBindingError::Type("unknown PathFinder option")),
        },
    );

    if let Err(err) = res {
        set_failure(scope, obj, &err);
        return obj.into();
    }
    if name_seen.is_none() {
        set_failure(
            scope,
            obj,
            &ExecBindingError::Type("options.name must be a non-empty string"),
        );
        return obj.into();
    }

    set_bool(scope, obj, "ok", true);
    set(scope, obj, "value", out.into());
    obj.into()
}

#[op2(fast)]
fn op_vael_exec_is_executable_file(#[string] path: String) -> bool {
    is_executable_file(Path::new(&path))
}

#[op2]
#[string]
fn op_vael_exec_env_var(#[string] name: String) -> Option<String> {
    env_var(&name)
}

#[op2]
#[string]
fn op_vael_exec_expand_env_path(#[string] template: String) -> Option<String> {
    expand_env_path(&template)
}

#[op2]
#[string]
fn op_vael_exec_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "windows",
        "macos" => "darwin",
        _ => "linux",
    }
}

// ---------------------------------------------------------------------------
// Command execution ops (sync + async)
// ---------------------------------------------------------------------------

#[op2]
fn op_vael_exec_output_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    spec_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let spec =
        match parse_command_spec_obj(scope, spec_val).and_then(|s| apply_runtime_env(state, s)) {
            Ok(s) => s,
            Err(err) => {
                set_failure(scope, obj, &err);
                return obj.into();
            }
        };
    let program = spec.program().to_owned();
    match exec_sync(&spec) {
        Ok(out) => match command_output_to_v8(scope, out) {
            Ok(val) => {
                set_bool(scope, obj, "ok", true);
                set(scope, obj, "value", val.into());
            }
            Err(err) => set_failure(scope, obj, &err),
        },
        Err(err) => set_failure(
            scope,
            obj,
            &ExecBindingError::exec(err, Some(program), true),
        ),
    }
    obj.into()
}

#[op2]
async fn op_vael_exec_output_async(
    state: Rc<RefCell<OpState>>,
    #[scoped] spec: CommandSpecArg,
) -> ExecOpOutcome {
    let spec = match spec.0.and_then(|s| {
        let borrowed = state.borrow();
        apply_runtime_env(&borrowed, s)
    }) {
        Ok(s) => s,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let program = spec.program().to_owned();
    let join = match spawn_blocking_work(&state, move || exec_sync(&spec)) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    match join.await {
        Ok(Ok(out)) => ExecOpOutcome::Output(out),
        Ok(Err(err)) => ExecOpOutcome::Err(ExecBindingError::exec(err, Some(program), true)),
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "exec worker task",
            source: io::Error::other("exec worker task panicked or was cancelled"),
        })),
    }
}

#[op2]
fn op_vael_exec_status_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    spec_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let spec =
        match parse_command_spec_obj(scope, spec_val).and_then(|s| apply_runtime_env(state, s)) {
            Ok(s) => s,
            Err(err) => {
                set_failure(scope, obj, &err);
                return obj.into();
            }
        };
    let program = spec.program().to_owned();
    match run_sync(&spec) {
        Ok(status) => {
            set_bool(scope, obj, "ok", true);
            let val = command_status_to_v8(scope, &status);
            set(scope, obj, "value", val.into());
        }
        Err(err) => set_failure(
            scope,
            obj,
            &ExecBindingError::exec(err, Some(program), true),
        ),
    }
    obj.into()
}

#[op2]
async fn op_vael_exec_status_async(
    state: Rc<RefCell<OpState>>,
    #[scoped] spec: CommandSpecArg,
) -> ExecOpOutcome {
    let spec = match spec.0.and_then(|s| {
        let borrowed = state.borrow();
        apply_runtime_env(&borrowed, s)
    }) {
        Ok(s) => s,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let program = spec.program().to_owned();
    let join = match spawn_blocking_work(&state, move || run_sync(&spec)) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    match join.await {
        Ok(Ok(status)) => ExecOpOutcome::Status(status),
        Ok(Err(err)) => ExecOpOutcome::Err(ExecBindingError::exec(err, Some(program), true)),
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "run worker task",
            source: io::Error::other("run worker task panicked or was cancelled"),
        })),
    }
}

#[op2]
fn op_vael_exec_decode_utf8_lossy<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let bytes = match read_uint8_array(scope, value, "bytes must be a Uint8Array") {
        Ok(b) => b,
        Err(err) => {
            let obj = response_obj(scope);
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let text = String::from_utf8_lossy(&bytes);
    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", true);
    set_string(scope, obj, "value", &text);
    obj.into()
}

// ---------------------------------------------------------------------------
// ChildProcess ops (spawn + streaming stdio + kill + wait + output + dispose)
// ---------------------------------------------------------------------------

#[op2]
fn op_vael_exec_spawn<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    spec_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let spec =
        match parse_command_spec_obj(scope, spec_val).and_then(|s| apply_runtime_env(state, s)) {
            Ok(s) => s,
            Err(err) => {
                set_failure(scope, obj, &err);
                return obj.into();
            }
        };

    let counts = state
        .try_borrow::<ExecState>()
        .map(|s| Arc::clone(&s.counts))
        .unwrap_or_default();
    let prev = counts.open_children.fetch_add(1, Ordering::Relaxed);
    if prev >= MAX_OPEN_CHILDREN {
        counts.open_children.fetch_sub(1, Ordering::Relaxed);
        set_failure(
            scope,
            obj,
            &ExecBindingError::invalid_arg("maximum number of open ChildProcess handles exceeded"),
        );
        return obj.into();
    }

    let program = spec.program().to_owned();
    let max_output_bytes = spec.get_max_output_bytes();
    let timeout = spec.get_timeout();
    let kill_signal = spec.get_kill_signal();
    let kill_grace = spec.get_kill_grace();

    let mut spawned = match spawn(&spec) {
        Ok(child) => child,
        Err(err) => {
            counts.open_children.fetch_sub(1, Ordering::Relaxed);
            set_failure(
                scope,
                obj,
                &ExecBindingError::exec(err, Some(program), true),
            );
            return obj.into();
        }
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
        child: StdMutex::new(Some(spawned)),
        stdin: AsyncMutex::new(stdin),
        stdout: AsyncMutex::new(stdout),
        stderr: AsyncMutex::new(stderr),
        stdin_closed: AtomicBool::new(false),
        disposed: AtomicBool::new(false),
        aborted: AtomicBool::new(false),
        io_slots: StdMutex::new(HashMap::new()),
        next_io: AtomicU64::new(1),
        stdin_tokens: StdMutex::new(Vec::new()),
        #[cfg(not(target_arch = "wasm32"))]
        runner_guard: StdMutex::new(None),
    });

    let rid = state
        .resource_table
        .add(ChildProcessResource { inner, counts });

    set_bool(scope, obj, "ok", true);
    set_number(scope, obj, "id", f64::from(rid));
    set_number(scope, obj, "pid", f64::from(pid));
    obj.into()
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

fn cancel_registered(tokens: &StdMutex<Vec<Arc<AtomicBool>>>) {
    if let Ok(guard) = tokens.lock() {
        for token in guard.iter() {
            token.store(true, Ordering::Release);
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

/// Registers a per-operation token. The guard removes it on drop so completed
/// tokens never accumulate and never cancel a later sibling op.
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

fn escalate_dispose(child: &mut vaeljs_std::exec::SpawnedChild, signal: Signal, grace: Duration) {
    let mut guard = child.begin_termination();
    let child = guard.child();
    if signal != Signal::SigKill && !grace.is_zero() {
        let _ = child.kill(signal);
        // Do not reap during grace: an exited leader still owns the process group.
        std::thread::sleep(grace);
    }
    let _ = child.kill(Signal::SigKill);
    let _ = child.wait();
    child.end_termination();
}

fn get_child_inner(
    state: &Rc<RefCell<OpState>>,
    rid: ResourceId,
) -> Result<Arc<ChildInner>, ExecBindingError> {
    let borrowed = state.borrow();
    let res = borrowed
        .resource_table
        .get::<ChildProcessResource>(rid)
        .map_err(|_| ExecBindingError::invalid_arg("child process handle is disposed"))?;
    if res.inner.disposed.load(Ordering::Acquire) {
        return Err(ExecBindingError::invalid_arg(
            "child process handle is disposed",
        ));
    }
    Ok(Arc::clone(&res.inner))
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
        .unwrap_or_else(|poisoned| poisoned.into_inner());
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

#[op2]
fn op_vael_exec_child_begin_cancel<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] rid: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let Ok(res) = state.resource_table.get::<ChildProcessResource>(rid) else {
        set_failure(
            scope,
            obj,
            &ExecBindingError::invalid_arg("child process handle is disposed"),
        );
        return obj.into();
    };
    let id = register_cancel_slot(&res.inner);
    set_bool(scope, obj, "ok", true);
    set_number(scope, obj, "id", id as f64);
    obj.into()
}

#[op2]
fn op_vael_exec_child_cancel_op<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] rid: ResourceId,
    #[smi] op_id: u32,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    if let Ok(res) = state.resource_table.get::<ChildProcessResource>(rid) {
        cancel_slot(&res.inner, u64::from(op_id));
    }
    set_bool(scope, obj, "ok", true);
    obj.into()
}

#[op2]
fn op_vael_exec_child_end_cancel<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] rid: ResourceId,
    #[smi] op_id: u32,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    if let Ok(res) = state.resource_table.get::<ChildProcessResource>(rid) {
        release_cancel_slot(&res.inner, u64::from(op_id));
    }
    set_bool(scope, obj, "ok", true);
    obj.into()
}

#[op2]
async fn op_vael_exec_child_write_stdin(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] data: StdinDataArg,
    #[smi] timeout_ms: u32,
    #[smi] op_id: u32,
) -> ExecOpOutcome {
    let bytes = match data.0 {
        Ok(b) => b,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let inner = match get_child_inner(&state, rid) {
        Ok(i) => i,
        Err(err) => return ExecOpOutcome::Err(err),
    };

    let pipe = {
        let mut stdin_guard = inner.stdin.lock().await;
        if inner.stdin_closed.load(Ordering::Acquire) || inner.disposed.load(Ordering::Acquire) {
            drop(stdin_guard.take());
            return ExecOpOutcome::Err(ExecBindingError::invalid_arg(
                "child stdin is not piped or already closed",
            ));
        }
        let Some(pipe) = stdin_guard.take() else {
            return ExecOpOutcome::Err(ExecBindingError::invalid_arg(
                "child stdin is not piped or already closed",
            ));
        };
        pipe
    };
    let (cancel, _guard) = begin_io_token(&inner, true, u64::from(op_id));
    let cancel_for_worker = Arc::clone(&cancel);
    let deadline = combined_deadline(&inner, timeout_from_ms(timeout_ms));
    let join = match spawn_blocking_work(&state, move || {
        let mut pipe = pipe;
        let res = vaeljs_std::exec::interruptible_io(&cancel_for_worker, deadline, || {
            vaeljs_std::exec::write_cancellable(&mut pipe, &bytes, &cancel_for_worker, deadline)?;
            pipe.flush().map_err(|err| ExecError::Io {
                context: "flush child stdin",
                source: err,
            })?;
            Ok(())
        });
        (pipe, res)
    }) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };

    match join.await {
        Ok((pipe, res)) => {
            if !inner.stdin_closed.load(Ordering::Acquire)
                && !inner.disposed.load(Ordering::Acquire)
                && !cancel.load(Ordering::Acquire)
            {
                *inner.stdin.lock().await = Some(pipe);
            }
            match res {
                Ok(()) => ExecOpOutcome::Unit,
                Err(err) => ExecOpOutcome::Err(ExecBindingError::from(err)),
            }
        }
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "write child stdin",
            source: io::Error::other("stdin writer task panicked or was cancelled"),
        })),
    }
}

#[op2]
fn op_vael_exec_child_close_stdin<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] rid: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    if let Ok(res) = state.resource_table.get::<ChildProcessResource>(rid) {
        res.inner.stdin_closed.store(true, Ordering::Release);
        cancel_registered(&res.inner.stdin_tokens);
        if let Ok(mut guard) = res.inner.stdin.try_lock() {
            drop(guard.take());
        }
    }
    set_bool(scope, obj, "ok", true);
    obj.into()
}

fn map_stream_err(err: ExecError, context: &'static str) -> ExecError {
    match err {
        ExecError::Aborted | ExecError::Timeout { .. } | ExecError::InvalidArgument { .. } => err,
        other => ExecError::Io {
            context,
            source: io::Error::other(other.to_string()),
        },
    }
}

#[cfg(unix)]
fn read_pipe_chunk(
    pipe: &mut impl std::os::fd::AsRawFd,
    max_bytes: usize,
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
    context: &'static str,
) -> Result<Vec<u8>, ExecError> {
    if max_bytes == 0 {
        return Ok(Vec::new());
    }
    let mut buf = vec![0u8; max_bytes.min(DEFAULT_READ_CHUNK_BYTES)];
    let n = vaeljs_std::exec::read_cancellable(pipe, &mut buf, cancel, deadline)
        .map_err(|err| map_stream_err(err, context))?;
    buf.truncate(n);
    Ok(buf)
}

#[cfg(not(unix))]
fn read_pipe_chunk(
    pipe: &mut impl io::Read,
    max_bytes: usize,
    cancel: &Arc<AtomicBool>,
    deadline: Option<Instant>,
    context: &'static str,
) -> Result<Vec<u8>, ExecError> {
    if max_bytes == 0 {
        return Ok(Vec::new());
    }
    let mut buf = vec![0u8; max_bytes.min(DEFAULT_READ_CHUNK_BYTES)];
    let n = vaeljs_std::exec::read_cancellable(pipe, &mut buf, cancel, deadline)
        .map_err(|err| map_stream_err(err, context))?;
    buf.truncate(n);
    Ok(buf)
}

#[op2]
async fn op_vael_exec_child_read_stdout(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] max_bytes: ReadMaxBytesArg,
    #[smi] timeout_ms: u32,
    #[smi] op_id: u32,
) -> ExecOpOutcome {
    let max_bytes = match max_bytes.0 {
        Ok(n) => n,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    if max_bytes > MAX_OUTPUT_BYTES {
        return ExecOpOutcome::Err(ExecBindingError::invalid_arg(
            "maxBytes exceeds hard limit of 64 MiB",
        ));
    }
    let inner = match get_child_inner(&state, rid) {
        Ok(i) => i,
        Err(err) => return ExecOpOutcome::Err(err),
    };

    let pipe = {
        let mut guard = inner.stdout.lock().await;
        let Some(pipe) = guard.take() else {
            return ExecOpOutcome::Err(ExecBindingError::invalid_arg(
                "child stdout is not piped or already taken",
            ));
        };
        pipe
    };
    let (cancel, _guard) = begin_io_token(&inner, false, u64::from(op_id));
    let cancel_for_worker = Arc::clone(&cancel);
    let deadline = combined_deadline(&inner, timeout_from_ms(timeout_ms));
    let join = match spawn_blocking_work(&state, move || {
        let mut pipe = pipe;
        let res = vaeljs_std::exec::interruptible_io(&cancel_for_worker, deadline, || {
            read_pipe_chunk(
                &mut pipe,
                max_bytes,
                &cancel_for_worker,
                deadline,
                "read child stdout",
            )
        });
        (pipe, res)
    }) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };

    match join.await {
        Ok((pipe, res)) => {
            if !inner.disposed.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
                *inner.stdout.lock().await = Some(pipe);
            }
            match res {
                Ok(bytes) => ExecOpOutcome::Bytes(bytes),
                Err(err) => ExecOpOutcome::Err(ExecBindingError::from(err)),
            }
        }
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "read child stdout",
            source: io::Error::other("stdout reader task panicked or was cancelled"),
        })),
    }
}

#[op2]
async fn op_vael_exec_child_read_stderr(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] max_bytes: ReadMaxBytesArg,
    #[smi] timeout_ms: u32,
    #[smi] op_id: u32,
) -> ExecOpOutcome {
    let max_bytes = match max_bytes.0 {
        Ok(n) => n,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    if max_bytes > MAX_OUTPUT_BYTES {
        return ExecOpOutcome::Err(ExecBindingError::invalid_arg(
            "maxBytes exceeds hard limit of 64 MiB",
        ));
    }
    let inner = match get_child_inner(&state, rid) {
        Ok(i) => i,
        Err(err) => return ExecOpOutcome::Err(err),
    };

    let pipe = {
        let mut guard = inner.stderr.lock().await;
        let Some(pipe) = guard.take() else {
            return ExecOpOutcome::Err(ExecBindingError::invalid_arg(
                "child stderr is not piped or already taken",
            ));
        };
        pipe
    };
    let (cancel, _guard) = begin_io_token(&inner, false, u64::from(op_id));
    let cancel_for_worker = Arc::clone(&cancel);
    let deadline = combined_deadline(&inner, timeout_from_ms(timeout_ms));
    let join = match spawn_blocking_work(&state, move || {
        let mut pipe = pipe;
        let res = vaeljs_std::exec::interruptible_io(&cancel_for_worker, deadline, || {
            read_pipe_chunk(
                &mut pipe,
                max_bytes,
                &cancel_for_worker,
                deadline,
                "read child stderr",
            )
        });
        (pipe, res)
    }) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };

    match join.await {
        Ok((pipe, res)) => {
            if !inner.disposed.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
                *inner.stderr.lock().await = Some(pipe);
            }
            match res {
                Ok(bytes) => ExecOpOutcome::Bytes(bytes),
                Err(err) => ExecOpOutcome::Err(ExecBindingError::from(err)),
            }
        }
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "read child stderr",
            source: io::Error::other("stderr reader task panicked or was cancelled"),
        })),
    }
}

#[op2]
fn op_vael_exec_child_cancel<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] rid: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    if let Ok(res) = state.resource_table.get::<ChildProcessResource>(rid) {
        cancel_all_slots(&res.inner);
    }
    set_bool(scope, obj, "ok", true);
    obj.into()
}

#[op2]
fn op_vael_exec_child_kill<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] rid: ResourceId,
    signal_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let signal = if signal_val.is_undefined() {
        Signal::SigTerm
    } else {
        match copy_strict_string(scope, signal_val, "signal must be a string")
            .and_then(|s| Signal::parse(&s).map_err(ExecBindingError::from))
        {
            Ok(sig) => sig,
            Err(err) => {
                set_failure(scope, obj, &err);
                return obj.into();
            }
        }
    };

    let inner = match state.resource_table.get::<ChildProcessResource>(rid) {
        Ok(res) if !res.inner.disposed.load(Ordering::Acquire) => Arc::clone(&res.inner),
        _ => {
            set_failure(
                scope,
                obj,
                &ExecBindingError::invalid_arg("child process handle is disposed"),
            );
            return obj.into();
        }
    };

    let mut guard = inner
        .child
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(ref mut child) = *guard else {
        set_bool(scope, obj, "ok", true);
        return obj.into();
    };
    match child.kill(signal) {
        Ok(()) => set_bool(scope, obj, "ok", true),
        Err(err) => set_failure(scope, obj, &ExecBindingError::from(err)),
    }
    obj.into()
}

fn wait_child_inner_blocking(
    inner: &ChildInner,
    timeout_override: Option<Duration>,
    cancel: &AtomicBool,
) -> Result<CommandStatus, ExecError> {
    let (status, _) = wait_with_optional_timeout(inner, timeout_override, None, None, cancel)?;
    Ok(status)
}

#[op2]
fn op_vael_exec_child_try_wait<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] rid: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let inner = {
        let Some(res) = state.resource_table.get::<ChildProcessResource>(rid).ok() else {
            set_failure(
                scope,
                obj,
                &ExecBindingError::invalid_arg("child process handle is disposed"),
            );
            return obj.into();
        };
        if res.inner.disposed.load(Ordering::Acquire) {
            set_failure(
                scope,
                obj,
                &ExecBindingError::invalid_arg("child process handle is disposed"),
            );
            return obj.into();
        }
        Arc::clone(&res.inner)
    };

    let mut guard = inner
        .child
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(ref mut child) = *guard else {
        set_failure(
            scope,
            obj,
            &ExecBindingError::invalid_arg("child process handle is disposed"),
        );
        return obj.into();
    };
    if child.is_terminating() {
        set_bool(scope, obj, "ok", true);
        let null_val: v8::Local<'s, v8::Value> = v8::null(scope).into();
        set(scope, obj, "value", null_val);
        return obj.into();
    }
    match child.try_wait() {
        // `try_wait` refuses to reap while the termination latch is set.
        Ok(Some(status)) => {
            #[cfg(not(target_arch = "wasm32"))]
            release_runner_guard(&inner);
            set_bool(scope, obj, "ok", true);
            let val = command_status_to_v8(scope, &status);
            set(scope, obj, "value", val.into());
        }
        Ok(None) => {
            set_bool(scope, obj, "ok", true);
            let null_val: v8::Local<'s, v8::Value> = v8::null(scope).into();
            set(scope, obj, "value", null_val);
        }
        Err(err) => set_failure(scope, obj, &ExecBindingError::from(err)),
    }
    obj.into()
}

#[op2]
async fn op_vael_exec_child_wait(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[smi] timeout_ms: u32,
    #[smi] op_id: u32,
) -> ExecOpOutcome {
    let inner = match get_child_inner(&state, rid) {
        Ok(i) => i,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let (cancel, _guard) = begin_io_token(&inner, false, u64::from(op_id));
    let timeout_override = if timeout_ms == 0 {
        None
    } else {
        Some(Duration::from_millis(u64::from(timeout_ms)))
    };
    #[cfg(not(target_arch = "wasm32"))]
    let release_inner = Arc::clone(&inner);
    let join = match spawn_blocking_work(&state, move || {
        wait_child_inner_blocking(&inner, timeout_override, &cancel)
    }) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    match join.await {
        Ok(Ok(status)) => {
            #[cfg(not(target_arch = "wasm32"))]
            release_runner_guard(&release_inner);
            ExecOpOutcome::Status(status)
        }
        Ok(Err(err)) => {
            // Errored waits that already reaped the child (Aborted,
            // OutputTooLarge, OutputBudgetExceeded, disposed) must still
            // release the runner temp-file guard deterministically.
            #[cfg(not(target_arch = "wasm32"))]
            release_runner_guard(&release_inner);
            ExecOpOutcome::Err(ExecBindingError::from(err))
        }
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "wait for child process",
            source: io::Error::other("child wait task panicked or was cancelled"),
        })),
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
    signal: Arc<(StdMutex<PipeDrainState>, Condvar)>,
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
    let signal = Arc::new((StdMutex::new(PipeDrainState::default()), Condvar::new()));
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
                        // Drop sole FD so kernel `soclose()` disconnects peer (`EPIPE`).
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
    let signal = Arc::new((StdMutex::new(PipeDrainState::default()), Condvar::new()));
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

/// Clears the child's termination latch whenever the wait loop exits.
struct TerminationLatchGuard<'a> {
    child: &'a StdMutex<Option<SpawnedChild>>,
}

impl Drop for TerminationLatchGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self
            .child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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
    cancel: &AtomicBool,
) -> Result<(CommandStatus, bool), ExecError> {
    // The grace-period latch spans lock releases; clear it on every exit path.
    let _termination_guard = TerminationLatchGuard {
        child: &inner.child,
    };
    let spawned_at = {
        let guard = inner
            .child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(ref mut child) = *guard {
                let _ = child.kill(Signal::SigKill);
                let _ = child.wait();
                child.end_termination();
            }
            return Err(ExecError::OutputBudgetExceeded);
        }
        if cancel.load(Ordering::Acquire) {
            let mut guard = inner
                .child
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(ref mut child) = *guard {
                escalate_dispose(child, inner.kill_signal, inner.kill_grace);
            }
            return Err(ExecError::Aborted);
        }
        if inner.disposed.load(Ordering::Acquire) {
            return Err(ExecError::InvalidArgument {
                reason: "child process handle is disposed",
            });
        }
        {
            let mut guard = inner
                .child
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(ref mut child) = *guard else {
                return Err(ExecError::InvalidArgument {
                    reason: "child process handle is disposed",
                });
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
struct ChildOutputOptions {
    max_output_bytes: Option<usize>,
    timeout: Option<Duration>,
}

struct ChildOutputOptionsArg(Result<ChildOutputOptions, ExecBindingError>);

impl<'a> FromV8<'a> for ChildOutputOptionsArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        if value.is_undefined() {
            return Ok(Self(Ok(ChildOutputOptions::default())));
        }
        let mut parsed = ChildOutputOptions::default();
        let res = visit_plain_object_own(
            scope,
            value,
            "waitWithOutput options must be a plain object",
            |scope, key, val| match key {
                "maxOutputBytes" => {
                    if !val.is_undefined() {
                        let n = parse_max_output_bytes(scope, val)?;
                        CommandSpec::new("p")?.max_output_bytes(n)?;
                        parsed.max_output_bytes = Some(n);
                    }
                    Ok(())
                }
                "timeout" | "timeoutMs" => {
                    if !val.is_undefined() {
                        let d = parse_positive_duration_ms(
                            scope,
                            val,
                            "timeout must be a number",
                            "timeout must be greater than zero",
                        )?;
                        CommandSpec::new("p")?.timeout(d)?;
                        parsed.timeout = Some(d);
                    }
                    Ok(())
                }
                "signal" => Ok(()),
                _ => Err(ExecBindingError::Type("unknown waitWithOutput option")),
            },
        );
        Ok(Self(res.map(|()| parsed)))
    }
}

#[op2]
async fn op_vael_exec_child_output(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] opts: ChildOutputOptionsArg,
    #[smi] op_id: u32,
) -> ExecOpOutcome {
    let opts = match opts.0 {
        Ok(o) => o,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let inner = match get_child_inner(&state, rid) {
        Ok(i) => i,
        Err(err) => return ExecOpOutcome::Err(err),
    };

    inner.stdin_closed.store(true, Ordering::Release);
    if let Ok(mut stdin_guard) = inner.stdin.try_lock() {
        drop(stdin_guard.take());
    }
    let stdout_pipe = if let Ok(mut g) = inner.stdout.try_lock() {
        g.take()
    } else {
        None
    };
    let stderr_pipe = if let Ok(mut g) = inner.stderr.try_lock() {
        g.take()
    } else {
        None
    };
    if inner.disposed.load(Ordering::Acquire) {
        return ExecOpOutcome::Err(ExecBindingError::invalid_arg(
            "child process handle is disposed",
        ));
    }

    let overall_deadline = opts
        .timeout
        .or(inner.timeout)
        .and_then(|d| Instant::now().checked_add(d));

    let (cancel, _guard) = begin_io_token(&inner, false, u64::from(op_id));
    #[cfg(not(target_arch = "wasm32"))]
    let release_inner = Arc::clone(&inner);
    let join = match spawn_blocking_work(&state, move || {
        let max_bytes = opts.max_output_bytes.unwrap_or(inner.max_output_bytes);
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
                Arc::clone(&cancel),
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
                Arc::clone(&cancel),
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
                Arc::clone(&cancel),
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
                Arc::clone(&cancel),
            )
        });

        let wait_res = wait_with_optional_timeout(
            &inner,
            opts.timeout,
            Some((&out_exceeded, &err_exceeded)),
            Some(&budget_exceeded),
            &cancel,
        );
        let timed_out = wait_res.as_ref().is_ok_and(|(_, t)| *t);
        let exceeded = out_exceeded.load(Ordering::Acquire) || err_exceeded.load(Ordering::Acquire);
        let _ = (timed_out, exceeded, overall_deadline);
        let drain_deadline = Instant::now().checked_add(Duration::from_millis(250));

        let (stdout, out_err, stdout_hold) = out_handle
            .as_ref()
            .map_or((Vec::new(), None, None), |h| h.collect(drain_deadline));
        let (stderr, err_err, stderr_hold) = err_handle
            .as_ref()
            .map_or((Vec::new(), None, None), |h| h.collect(drain_deadline));

        if drain_deadline.is_some() {
            cancel.store(true, Ordering::Release);
        }
        if let Some(h) = out_handle {
            h.finish(drain_deadline.is_some());
        }
        if let Some(h) = err_handle {
            h.finish(drain_deadline.is_some());
        }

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
    }) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };

    match join.await {
        Ok(Ok(out)) => {
            #[cfg(not(target_arch = "wasm32"))]
            release_runner_guard(&release_inner);
            ExecOpOutcome::Output(out)
        }
        Ok(Err(err)) => {
            // Same release discipline as `wait`: errored paths that reaped
            // the child (Aborted/OutputTooLarge/OutputBudgetExceeded) drop
            // the runner temp-file guard here instead of leaking it.
            #[cfg(not(target_arch = "wasm32"))]
            release_runner_guard(&release_inner);
            ExecOpOutcome::Err(ExecBindingError::from(err))
        }
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "wait_with_output child process",
            source: io::Error::other("child output task panicked or was cancelled"),
        })),
    }
}

#[op2]
async fn op_vael_exec_child_dispose(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
) -> ExecOpOutcome {
    let resource = {
        let mut borrowed = state.borrow_mut();
        borrowed.resource_table.take::<ChildProcessResource>(rid)
    };
    let Ok(resource) = resource else {
        return ExecOpOutcome::Unit;
    };
    resource.inner.disposed.store(true, Ordering::Release);
    resource.inner.stdin_closed.store(true, Ordering::Release);
    let inner = Arc::clone(&resource.inner);
    if let Ok(join) = spawn_blocking_work(&state, move || {
        let mut guard = inner
            .child
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(mut child) = guard.take() {
            escalate_dispose(&mut child, inner.kill_signal, inner.kill_grace);
        }
    }) {
        let _ = join.await;
    }
    #[cfg(not(target_arch = "wasm32"))]
    release_runner_guard(&resource.inner);
    if let Ok(mut g) = resource.inner.stdin.try_lock() {
        drop(g.take());
    }
    if let Ok(mut g) = resource.inner.stdout.try_lock() {
        drop(g.take());
    }
    if let Ok(mut g) = resource.inner.stderr.try_lock() {
        drop(g.take());
    }
    // `resource` drops here and decrements `open_children` (child already taken & reaped).
    drop(resource);
    ExecOpOutcome::Unit
}

// ---------------------------------------------------------------------------
// split_command_line / script / runner ops (native script+runners)
// ---------------------------------------------------------------------------

#[op2]
fn op_vael_exec_split_command_line<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = copy_strict_string(scope, value, "command line must be a string")
        .and_then(|s| split_command_line(&s).map_err(ExecBindingError::from));
    match res {
        Ok(tokens) => {
            set_bool(scope, obj, "ok", true);
            let items: Vec<v8::Local<'s, v8::Value>> = tokens
                .iter()
                .map(|s| {
                    v8::String::new(scope, s)
                        .map(Into::into)
                        .unwrap_or_else(|| v8::String::empty(scope).into())
                })
                .collect();
            let arr = v8::Array::new_with_elements(scope, &items);
            set(scope, obj, "value", arr.into());
        }
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[cfg(not(target_arch = "wasm32"))]
fn script_output_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    out: ScriptExecution,
) -> Result<v8::Local<'s, v8::Object>, ExecBindingError> {
    let success = out.is_ok();
    // Charge the aggregate script output against the process-wide budget
    // BEFORE transferring either buffer into V8; both JS buffers retain the
    // same hold (Arc clones never double-charge).
    let total = out.stdout.len().saturating_add(out.stderr.len());
    let hold = vaeljs_std::exec::OutputBudgetHold::charge(total).map_err(ExecBindingError::from)?;
    let holds = vec![Arc::new(hold)];
    let stdout = bytes_to_v8_with_budget(scope, out.stdout, holds.clone())?;
    let stderr = bytes_to_v8_with_budget(scope, out.stderr, holds)?;
    let obj = response_obj(scope);
    set_number(scope, obj, "code", f64::from(out.code));
    set(scope, obj, "stdout", stdout);
    set(scope, obj, "stderr", stderr);
    set_bool(scope, obj, "stdoutTruncated", out.stdout_truncated);
    set_bool(scope, obj, "stderrTruncated", out.stderr_truncated);
    set_bool(scope, obj, "timedOut", out.timed_out);
    set_bool(scope, obj, "success", success);
    let env_items: Vec<v8::Local<'s, v8::Value>> = out
        .env
        .iter()
        .take(MAX_ENV_ENTRIES)
        .map(|(k, v)| {
            let ks = v8::String::new(scope, k)
                .map(Into::into)
                .unwrap_or_else(|| v8::String::empty(scope).into());
            let vs = v8::String::new(scope, v)
                .map(Into::into)
                .unwrap_or_else(|| v8::String::empty(scope).into());
            v8::Array::new_with_elements(scope, &[ks, vs]).into()
        })
        .collect();
    let env_arr = v8::Array::new_with_elements(scope, &env_items);
    set(scope, obj, "envPairs", env_arr.into());
    Ok(obj)
}

/// Parsed script descriptor: exactly one of `source` / `file` plus options.
#[cfg(not(target_arch = "wasm32"))]
struct ScriptDescriptor {
    source: Option<String>,
    file: Option<String>,
    options: ScriptOptions,
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_script_descriptor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<ScriptDescriptor, ExecBindingError> {
    let mut source: Option<String> = None;
    let mut file: Option<String> = None;
    let mut options = ScriptOptions::default();
    visit_plain_object_own(
        scope,
        value,
        "script descriptor must be a plain object",
        |scope, key, val| match key {
            "source" => {
                if !val.is_undefined() {
                    source = Some(copy_strict_string(
                        scope,
                        val,
                        "script source must be a string",
                    )?);
                }
                Ok(())
            }
            "file" => {
                if !val.is_undefined() {
                    file = Some(copy_strict_string(
                        scope,
                        val,
                        "script file must be a string",
                    )?);
                }
                Ok(())
            }
            "cwd" => {
                if !val.is_undefined() {
                    options.cwd = Some(PathBuf::from(copy_strict_string(
                        scope,
                        val,
                        "options.cwd must be a string",
                    )?));
                }
                Ok(())
            }
            "clearEnv" => {
                if !val.is_undefined() {
                    if !val.is_boolean() {
                        return Err(ExecBindingError::Type("options.clearEnv must be a boolean"));
                    }
                    options.clear_env = val.boolean_value(scope);
                }
                Ok(())
            }
            "envOps" => {
                if !val.is_undefined() {
                    if !val.is_array() || val.is_proxy() {
                        return Err(ExecBindingError::Type("envOps must be an array"));
                    }
                    let arr = v8::Local::<v8::Array>::try_from(val)
                        .map_err(|_| ExecBindingError::Type("envOps must be an array"))?;
                    let arr_obj: v8::Local<'_, v8::Object> = arr.into();
                    if arr.length() as usize > MAX_ENV_ENTRIES {
                        return Err(ExecBindingError::Type("envOps exceeds maximum entry count"));
                    }
                    for i in 0..arr.length() {
                        let idx_num = v8::Integer::new_from_unsigned(scope, i);
                        let Some(k_str) = idx_num.to_string(scope) else {
                            return Err(ExecBindingError::Type("invalid envOp"));
                        };
                        let Some(desc_val) =
                            arr_obj.get_own_property_descriptor(scope, k_str.into())
                        else {
                            return Err(ExecBindingError::Type("invalid envOp"));
                        };
                        let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
                            return Err(ExecBindingError::Type("invalid envOp"));
                        };
                        let Some(entry_val) = own_descriptor_field(scope, desc, "value")? else {
                            return Err(ExecBindingError::Type("invalid envOp"));
                        };
                        if !entry_val.is_array() {
                            return Err(ExecBindingError::Type("invalid envOp"));
                        }
                        let entry = v8::Local::<v8::Array>::try_from(entry_val)
                            .map_err(|_| ExecBindingError::Type("invalid envOp"))?;
                        let entry_obj: v8::Local<'_, v8::Object> = entry.into();
                        let read_idx =
                            |idx: u32| -> Result<v8::Local<'_, v8::Value>, ExecBindingError> {
                                let n = v8::Integer::new_from_unsigned(scope, idx);
                                let ks = n
                                    .to_string(scope)
                                    .ok_or(ExecBindingError::Type("invalid envOp"))?;
                                let dv = entry_obj
                                    .get_own_property_descriptor(scope, ks.into())
                                    .ok_or(ExecBindingError::Type("invalid envOp"))?;
                                let d = v8::Local::<v8::Object>::try_from(dv)
                                    .map_err(|_| ExecBindingError::Type("invalid envOp"))?;
                                own_descriptor_field(scope, d, "value")?
                                    .ok_or(ExecBindingError::Type("invalid envOp"))
                            };
                        let op_kind =
                            copy_strict_string(scope, read_idx(0)?, "invalid envOp kind")?;
                        let k =
                            copy_strict_string(scope, read_idx(1)?, "env key must be a string")?;
                        if op_kind == "set" {
                            let v = copy_strict_string(
                                scope,
                                read_idx(2)?,
                                "env value must be a string",
                            )?;
                            options.env.push((k, v));
                        } else if op_kind == "remove" {
                            options.env_remove.push(k);
                        } else {
                            return Err(ExecBindingError::Type("invalid envOp kind"));
                        }
                    }
                }
                Ok(())
            }
            "args" => {
                if !val.is_undefined() {
                    options.args =
                        read_string_array(scope, val, "options.args must be an array of strings")?;
                }
                Ok(())
            }
            "timeoutMs" => {
                if !val.is_undefined() {
                    options.timeout = Some(parse_positive_duration_ms(
                        scope,
                        val,
                        "options.timeoutMs must be a number",
                        "timeoutMs must be greater than zero",
                    )?);
                }
                Ok(())
            }
            "maxOutputBytes" => {
                if !val.is_undefined() {
                    options.max_output_bytes = Some(parse_max_output_bytes(scope, val)?);
                }
                Ok(())
            }
            "inheritStdio" => {
                if !val.is_undefined() {
                    if !val.is_boolean() {
                        return Err(ExecBindingError::Type(
                            "options.inheritStdio must be a boolean",
                        ));
                    }
                    options.inherit_stdio = val.boolean_value(scope);
                }
                Ok(())
            }
            _ => Err(ExecBindingError::Type("unknown script descriptor field")),
        },
    )?;
    if source.is_some() == file.is_some() {
        return Err(ExecBindingError::Type(
            "script descriptor needs exactly one of source or file",
        ));
    }
    Ok(ScriptDescriptor {
        source,
        file,
        options,
    })
}

#[cfg(not(target_arch = "wasm32"))]
struct ScriptDescriptorArg(Result<ScriptDescriptor, ExecBindingError>);

#[cfg(not(target_arch = "wasm32"))]
impl<'a> FromV8<'a> for ScriptDescriptorArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_script_descriptor(scope, value)))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run_script_descriptor(
    descriptor: &ScriptDescriptor,
) -> Result<ScriptExecution, ExecBindingError> {
    descriptor
        .options
        .validate()
        .map_err(ExecBindingError::from)?;
    if let Some(file) = &descriptor.file {
        exec_script_file(Path::new(file), &descriptor.options).map_err(ExecBindingError::from)
    } else if let Some(source) = &descriptor.source {
        exec_script(source, &descriptor.options).map_err(ExecBindingError::from)
    } else {
        Err(ExecBindingError::Type(
            "script descriptor needs source or file",
        ))
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[op2]
fn op_vael_exec_script_validate<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = copy_strict_string(scope, value, "script source must be a string")
        .and_then(|source| parse_script(&source).map_err(ExecBindingError::from));
    match res {
        Ok(()) => set_bool(scope, obj, "ok", true),
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[cfg(not(target_arch = "wasm32"))]
#[op2]
fn op_vael_exec_script_output_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[scoped] descriptor: ScriptDescriptorArg,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let mut descriptor = match descriptor.0 {
        Ok(d) => d,
        Err(err) => {
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    if !descriptor.options.clear_env {
        descriptor.options.env_base = script_env_base(state);
    }
    match run_script_descriptor(&descriptor) {
        Ok(out) => match script_output_to_v8(scope, out) {
            Ok(val) => {
                set_bool(scope, obj, "ok", true);
                set(scope, obj, "value", val.into());
            }
            Err(err) => set_failure(scope, obj, &err),
        },
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

/// Allocates a cooperative cancellation slot for one async script run.
/// Returns `{ ok, id }`; JS passes the id to
/// `op_vael_exec_script_output_async` and to
/// `op_vael_exec_script_cancel` when its `AbortSignal` fires.
#[cfg(not(target_arch = "wasm32"))]
#[op2]
fn op_vael_exec_script_begin_cancel<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let id = state
        .try_borrow::<ExecState>()
        .map(|exec_state| {
            let id = exec_state.next_script_cancel.fetch_add(1, Ordering::AcqRel);
            let id = if id == 0 {
                exec_state.next_script_cancel.fetch_add(1, Ordering::AcqRel)
            } else {
                id
            };
            if let Ok(mut cancels) = exec_state.script_cancels.lock() {
                cancels.insert(id, Arc::new(AtomicBool::new(false)));
            }
            id
        })
        .unwrap_or(0);
    set_bool(scope, obj, "ok", true);
    set_number(scope, obj, "id", f64::from(id));
    obj.into()
}

/// Flips the cooperative cancellation flag registered by
/// `op_vael_exec_script_begin_cancel`. The async op observes the flag and
/// rejects promptly with `VAEL_EXEC_ABORTED`; the blocking runner (which has
/// no external cancel handle upstream) finishes under its own timeout in
/// the background under the in-flight bound.
#[cfg(not(target_arch = "wasm32"))]
#[op2]
fn op_vael_exec_script_cancel<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] cancel_id: u32,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    if let Some(exec_state) = state.try_borrow::<ExecState>()
        && let Ok(cancels) = exec_state.script_cancels.lock()
        && let Some(flag) = cancels.get(&cancel_id)
    {
        flag.store(true, Ordering::Release);
    }
    set_bool(scope, obj, "ok", true);
    obj.into()
}

/// Drops a cancellation slot allocated by `op_vael_exec_script_begin_cancel`.
#[cfg(not(target_arch = "wasm32"))]
#[op2]
fn op_vael_exec_script_end_cancel<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] cancel_id: u32,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    if cancel_id != 0
        && let Some(exec_state) = state.try_borrow::<ExecState>()
        && let Ok(mut cancels) = exec_state.script_cancels.lock()
    {
        cancels.remove(&cancel_id);
    }
    set_bool(scope, obj, "ok", true);
    obj.into()
}

#[cfg(not(target_arch = "wasm32"))]
#[op2]
async fn op_vael_exec_script_output_async(
    state: Rc<RefCell<OpState>>,
    #[scoped] descriptor: ScriptDescriptorArg,
    #[smi] cancel_id: u32,
) -> ExecOpOutcome {
    let mut descriptor = match descriptor.0 {
        Ok(d) => d,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let (cancel_flag, in_flight_slot) = {
        let borrowed = state.borrow();
        if !descriptor.options.clear_env {
            descriptor.options.env_base = script_env_base(&borrowed);
        }
        let flag = if cancel_id == 0 {
            None
        } else {
            borrowed.try_borrow::<ExecState>().and_then(|exec_state| {
                exec_state
                    .script_cancels
                    .lock()
                    .ok()
                    .and_then(|cancels| cancels.get(&cancel_id).map(Arc::clone))
            })
        };
        let slot = borrowed
            .try_borrow::<ExecState>()
            .map(|exec_state| Arc::clone(&exec_state.script_in_flight))
            .unwrap_or_else(|| Arc::new(AtomicUsize::new(0)));
        (flag, slot)
    };
    descriptor.options.cancel = cancel_flag.clone();
    // In-flight bound: the slot is released by the blocking thread itself
    // when the runner actually finishes, so an aborted JS promise never
    // leaks an unbounded background worker past the bound.
    if in_flight_slot.fetch_add(1, Ordering::AcqRel) >= MAX_SCRIPT_IN_FLIGHT {
        in_flight_slot.fetch_sub(1, Ordering::AcqRel);
        return ExecOpOutcome::Err(ExecBindingError::invalid_arg(
            "maximum number of in-flight script executions exceeded",
        ));
    }
    // The RAII guard moves into the worker closure: it releases the slot
    // when the runner finishes, and also when the closure is dropped
    // unrun on dispatch failure (or unwinds on panic). The error branch
    // below must not decrement again — the dropped closure already did.
    let guard = ScriptInFlightGuard {
        slot: Arc::clone(&in_flight_slot),
    };
    let join = match spawn_blocking_work(&state, move || {
        let _guard = guard;
        run_script_descriptor(&descriptor)
    }) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    tokio::pin!(join);
    loop {
        tokio::select! {
            biased;
            result = join.as_mut() => {
                return match result {
                    Ok(Ok(out)) => ExecOpOutcome::Script(out),
                    Ok(Err(err)) => ExecOpOutcome::Err(err),
                    Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
                        context: "script worker task",
                        source: io::Error::other("script worker task panicked or was cancelled"),
                    })),
                };
            }
            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                if cancel_flag
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Acquire))
                {
                    return ExecOpOutcome::Err(ExecBindingError::from(ExecError::Aborted));
                }
            }
        }
    }
}

/// Parsed runner descriptor.
#[cfg(not(target_arch = "wasm32"))]
struct RunnerDescriptor {
    runner: ScriptRunner,
    kind: RunnerInputKind,
    input: String,
    args: Vec<String>,
    shell_args: Option<Vec<String>>,
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_runner_descriptor<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> Result<RunnerDescriptor, ExecBindingError> {
    let mut runner_name: Option<String> = None;
    let mut kind_name: Option<String> = None;
    let mut input: Option<String> = None;
    let mut args: Vec<String> = Vec::new();
    let mut shell_args: Option<Vec<String>> = None;
    visit_plain_object_own(
        scope,
        value,
        "runner descriptor must be a plain object",
        |scope, key, val| match key {
            "runner" => {
                if !val.is_undefined() {
                    runner_name = Some(copy_strict_string(scope, val, "runner must be a string")?);
                }
                Ok(())
            }
            "kind" => {
                if !val.is_undefined() {
                    kind_name = Some(copy_strict_string(
                        scope,
                        val,
                        "runner kind must be a string",
                    )?);
                }
                Ok(())
            }
            "input" => {
                if !val.is_undefined() {
                    input = Some(copy_strict_string(
                        scope,
                        val,
                        "runner input must be a string",
                    )?);
                }
                Ok(())
            }
            "args" => {
                if !val.is_undefined() {
                    args =
                        read_string_array(scope, val, "runner args must be an array of strings")?;
                }
                Ok(())
            }
            "shellArgs" => {
                if !val.is_undefined() && !val.is_null() {
                    shell_args = Some(read_string_array(
                        scope,
                        val,
                        "runner shellArgs must be an array of strings",
                    )?);
                }
                Ok(())
            }
            _ => Err(ExecBindingError::Type("unknown runner descriptor field")),
        },
    )?;
    let runner = runner_name
        .as_deref()
        .and_then(ScriptRunner::parse)
        .ok_or(ExecBindingError::invalid_arg("unknown script runner"))?;
    let kind = kind_name
        .as_deref()
        .and_then(RunnerInputKind::parse)
        .ok_or(ExecBindingError::invalid_arg("unknown runner input kind"))?;
    Ok(RunnerDescriptor {
        runner,
        kind,
        input: input.unwrap_or_default(),
        args,
        shell_args,
    })
}

#[cfg(not(target_arch = "wasm32"))]
struct RunnerDescriptorArg(Result<RunnerDescriptor, ExecBindingError>);

#[cfg(not(target_arch = "wasm32"))]
impl<'a> FromV8<'a> for RunnerDescriptorArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_runner_descriptor(scope, value)))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn prepare_from_descriptor(
    descriptor: &RunnerDescriptor,
    spec: &CommandSpec,
) -> Result<PreparedRunnerCommand, ExecBindingError> {
    prepare_runner_command_with_spec(
        descriptor.runner,
        descriptor.kind,
        &descriptor.input,
        &descriptor.args,
        descriptor.shell_args.as_deref(),
        spec,
    )
    .map_err(|err| ExecBindingError::exec(err, Some(descriptor.runner.as_str().to_owned()), false))
}

#[cfg(not(target_arch = "wasm32"))]
#[op2]
fn op_vael_exec_runner_preview<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    #[scoped] descriptor: RunnerDescriptorArg,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let descriptor = match descriptor.0 {
        Ok(d) => d,
        Err(err) => {
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    // Preview is pure: it materializes nothing on disk and emits synthetic
    // `<inline-script.*>` placeholders for temp-file-backed inline scripts.
    match preview_runner_command(
        descriptor.runner,
        descriptor.kind,
        &descriptor.input,
        &descriptor.args,
        descriptor.shell_args.as_deref(),
    ) {
        Ok(tokens) => {
            set_bool(scope, obj, "ok", true);
            let items: Vec<v8::Local<'s, v8::Value>> = tokens
                .iter()
                .map(|s| {
                    v8::String::new(scope, s)
                        .map(Into::into)
                        .unwrap_or_else(|| v8::String::empty(scope).into())
                })
                .collect();
            let arr = v8::Array::new_with_elements(scope, &items);
            set(scope, obj, "value", arr.into());
        }
        Err(err) => set_failure(
            scope,
            obj,
            &ExecBindingError::exec(err, Some(descriptor.runner.as_str().to_owned()), false),
        ),
    }
    obj.into()
}

#[cfg(not(target_arch = "wasm32"))]
#[op2]
fn op_vael_exec_runner_output_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[scoped] descriptor: RunnerDescriptorArg,
    spec_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let descriptor = match descriptor.0 {
        Ok(d) => d,
        Err(err) => {
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let spec =
        match parse_command_spec_obj(scope, spec_val).and_then(|s| apply_runtime_env(state, s)) {
            Ok(s) => s,
            Err(err) => {
                set_failure(scope, obj, &err);
                return obj.into();
            }
        };
    let prepared = match prepare_from_descriptor(&descriptor, &spec) {
        Ok(p) => p,
        Err(err) => {
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    match exec_prepared_sync(&prepared, &spec) {
        Ok(out) => match command_output_to_v8(scope, out) {
            Ok(val) => {
                set_bool(scope, obj, "ok", true);
                set(scope, obj, "value", val.into());
            }
            Err(err) => set_failure(scope, obj, &err),
        },
        Err(err) => set_failure(
            scope,
            obj,
            &ExecBindingError::exec(err, Some(prepared.program()), true),
        ),
    }
    obj.into()
}

#[cfg(not(target_arch = "wasm32"))]
#[op2]
async fn op_vael_exec_runner_output_async(
    state: Rc<RefCell<OpState>>,
    #[scoped] descriptor: RunnerDescriptorArg,
    #[scoped] spec: CommandSpecArg,
) -> ExecOpOutcome {
    let descriptor = match descriptor.0 {
        Ok(d) => d,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let spec = match spec.0.and_then(|s| {
        let borrowed = state.borrow();
        apply_runtime_env(&borrowed, s)
    }) {
        Ok(s) => s,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let join = match spawn_blocking_work(&state, move || {
        let prepared = prepare_from_descriptor(&descriptor, &spec)?;
        let program = prepared.program();
        exec_prepared_sync(&prepared, &spec)
            .map_err(|err| ExecBindingError::exec(err, Some(program), true))
        // `prepared` drops when this closure returns.
    }) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    match join.await {
        Ok(Ok(out)) => ExecOpOutcome::Output(out),
        Ok(Err(err)) => ExecOpOutcome::Err(err),
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "runner worker task",
            source: io::Error::other("runner worker task panicked or was cancelled"),
        })),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[op2]
fn op_vael_exec_runner_status_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[scoped] descriptor: RunnerDescriptorArg,
    spec_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let descriptor = match descriptor.0 {
        Ok(d) => d,
        Err(err) => {
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let spec =
        match parse_command_spec_obj(scope, spec_val).and_then(|s| apply_runtime_env(state, s)) {
            Ok(s) => s,
            Err(err) => {
                set_failure(scope, obj, &err);
                return obj.into();
            }
        };
    let prepared = match prepare_from_descriptor(&descriptor, &spec) {
        Ok(p) => p,
        Err(err) => {
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    match run_prepared_sync(&prepared, &spec) {
        Ok(status) => {
            set_bool(scope, obj, "ok", true);
            let val = command_status_to_v8(scope, &status);
            set(scope, obj, "value", val.into());
        }
        Err(err) => set_failure(
            scope,
            obj,
            &ExecBindingError::exec(err, Some(prepared.program()), true),
        ),
    }
    obj.into()
}

#[cfg(not(target_arch = "wasm32"))]
#[op2]
async fn op_vael_exec_runner_status_async(
    state: Rc<RefCell<OpState>>,
    #[scoped] descriptor: RunnerDescriptorArg,
    #[scoped] spec: CommandSpecArg,
) -> ExecOpOutcome {
    let descriptor = match descriptor.0 {
        Ok(d) => d,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let spec = match spec.0.and_then(|s| {
        let borrowed = state.borrow();
        apply_runtime_env(&borrowed, s)
    }) {
        Ok(s) => s,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let join = match spawn_blocking_work(&state, move || {
        let prepared = prepare_from_descriptor(&descriptor, &spec)?;
        let program = prepared.program();
        run_prepared_sync(&prepared, &spec)
            .map_err(|err| ExecBindingError::exec(err, Some(program), true))
    }) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    match join.await {
        Ok(Ok(status)) => ExecOpOutcome::Status(status),
        Ok(Err(err)) => ExecOpOutcome::Err(err),
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "runner worker task",
            source: io::Error::other("runner worker task panicked or was cancelled"),
        })),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[op2]
fn op_vael_exec_runner_spawn<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[scoped] descriptor: RunnerDescriptorArg,
    spec_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let descriptor = match descriptor.0 {
        Ok(d) => d,
        Err(err) => {
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let spec =
        match parse_command_spec_obj(scope, spec_val).and_then(|s| apply_runtime_env(state, s)) {
            Ok(s) => s,
            Err(err) => {
                set_failure(scope, obj, &err);
                return obj.into();
            }
        };
    // The open-children bound is charged BEFORE materializing any runner
    // temp script, so a rejected spawn never touches the filesystem.
    let counts = state
        .try_borrow::<ExecState>()
        .map(|s| Arc::clone(&s.counts))
        .unwrap_or_default();
    let prev = counts.open_children.fetch_add(1, Ordering::Relaxed);
    if prev >= MAX_OPEN_CHILDREN {
        counts.open_children.fetch_sub(1, Ordering::Relaxed);
        set_failure(
            scope,
            obj,
            &ExecBindingError::invalid_arg("maximum number of open ChildProcess handles exceeded"),
        );
        return obj.into();
    }
    let prepared = match prepare_from_descriptor(&descriptor, &spec) {
        Ok(p) => p,
        Err(err) => {
            counts.open_children.fetch_sub(1, Ordering::Relaxed);
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let (mut spawned, guard) = match spawn_prepared(prepared, &spec) {
        Ok(pair) => pair,
        Err(err) => {
            counts.open_children.fetch_sub(1, Ordering::Relaxed);
            set_failure(
                scope,
                obj,
                &ExecBindingError::exec(err, Some(spec.program().to_owned()), true),
            );
            return obj.into();
        }
    };
    let pid = spawned.pid();
    let max_output_bytes = spec.get_max_output_bytes();
    let timeout = spec.get_timeout();
    let kill_signal = spec.get_kill_signal();
    let kill_grace = spec.get_kill_grace();
    let stdin = spawned.take_stdin();
    let stdout = spawned.take_stdout();
    let stderr = spawned.take_stderr();
    let inner = Arc::new(ChildInner {
        max_output_bytes,
        timeout,
        kill_signal,
        kill_grace,
        child: StdMutex::new(Some(spawned)),
        stdin: AsyncMutex::new(stdin),
        stdout: AsyncMutex::new(stdout),
        stderr: AsyncMutex::new(stderr),
        stdin_closed: AtomicBool::new(false),
        disposed: AtomicBool::new(false),
        aborted: AtomicBool::new(false),
        io_slots: StdMutex::new(HashMap::new()),
        next_io: AtomicU64::new(1),
        stdin_tokens: StdMutex::new(Vec::new()),
        runner_guard: StdMutex::new(Some(guard)),
    });
    let rid = state
        .resource_table
        .add(ChildProcessResource { inner, counts });
    set_bool(scope, obj, "ok", true);
    set_number(scope, obj, "id", f64::from(rid));
    set_number(scope, obj, "pid", f64::from(pid));
    obj.into()
}

// ---------------------------------------------------------------------------
// which / whichAll ops (sync + async)
// ---------------------------------------------------------------------------

#[op2]
fn op_vael_exec_which_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    name_val: v8::Local<'s, v8::Value>,
    opts_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = (|| -> Result<Option<PathBuf>, ExecBindingError> {
        let name = copy_strict_string(scope, name_val, "executable name must be a string")?;
        let prepend = parse_which_prepend(scope, opts_val)?;
        which_with_runtime_env(state, &name, prepend.as_deref()).map_err(ExecBindingError::from)
    })();
    match res {
        Ok(Some(p)) => {
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", &p.to_string_lossy());
        }
        Ok(None) => {
            set_bool(scope, obj, "ok", true);
            set(scope, obj, "value", v8::null(scope).into());
        }
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
async fn op_vael_exec_which_async(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: WhichArgs,
    #[scoped] prepend: WhichPrependArg,
) -> ExecOpOutcome {
    let name = match name.name {
        Ok(n) => n,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let prepend = match prepend.0 {
        Ok(p) => p,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let path_snapshot = {
        let borrowed = state.borrow();
        runtime_which_path_env(&borrowed)
    };
    let join = match spawn_blocking_work(&state, move || match &path_snapshot {
        Some((path, pathext)) => which_with_path(
            &name,
            prepend.as_deref(),
            path.as_deref().map(std::ffi::OsStr::new),
            pathext.as_deref().map(std::ffi::OsStr::new),
        ),
        None => which(&name, prepend.as_deref()),
    }) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    match join.await {
        Ok(Ok(opt)) => ExecOpOutcome::WhichOne(opt.map(|p| p.to_string_lossy().into_owned())),
        Ok(Err(err)) => ExecOpOutcome::Err(ExecBindingError::from(err)),
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "which lookup",
            source: io::Error::other("which task panicked or was cancelled"),
        })),
    }
}

#[op2]
fn op_vael_exec_which_all_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    name_val: v8::Local<'s, v8::Value>,
    opts_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let res = (|| -> Result<Vec<PathBuf>, ExecBindingError> {
        let name = copy_strict_string(scope, name_val, "executable name must be a string")?;
        let prepend = parse_which_prepend(scope, opts_val)?;
        which_all_with_runtime_env(state, &name, prepend.as_deref()).map_err(ExecBindingError::from)
    })();
    match res {
        Ok(paths) => {
            set_bool(scope, obj, "ok", true);
            let items: Vec<v8::Local<'s, v8::Value>> = paths
                .iter()
                .map(|p| {
                    v8::String::new(scope, &p.to_string_lossy())
                        .map(Into::into)
                        .unwrap_or_else(|| v8::String::empty(scope).into())
                })
                .collect();
            let arr = v8::Array::new_with_elements(scope, &items);
            set(scope, obj, "value", arr.into());
        }
        Err(err) => set_failure(scope, obj, &err),
    }
    obj.into()
}

#[op2]
async fn op_vael_exec_which_all_async(
    state: Rc<RefCell<OpState>>,
    #[scoped] name: WhichArgs,
    #[scoped] prepend: WhichPrependArg,
) -> ExecOpOutcome {
    let name = match name.name {
        Ok(n) => n,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let prepend = match prepend.0 {
        Ok(p) => p,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let path_snapshot = {
        let borrowed = state.borrow();
        runtime_which_path_env(&borrowed)
    };
    let join = match spawn_blocking_work(&state, move || match &path_snapshot {
        Some((path, pathext)) => which_all_with_path(
            &name,
            prepend.as_deref(),
            path.as_deref().map(std::ffi::OsStr::new),
            pathext.as_deref().map(std::ffi::OsStr::new),
        ),
        None => which_all(&name, prepend.as_deref()),
    }) {
        Ok(h) => h,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    match join.await {
        Ok(Ok(paths)) => ExecOpOutcome::WhichAll(
            paths
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
        ),
        Ok(Err(err)) => ExecOpOutcome::Err(ExecBindingError::from(err)),
        Err(_) => ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
            context: "whichAll lookup",
            source: io::Error::other("whichAll task panicked or was cancelled"),
        })),
    }
}

// ---------------------------------------------------------------------------
// FileLock ops (sync + async + unlock)
// ---------------------------------------------------------------------------

const fn lock_mode_str(mode: LockMode) -> &'static str {
    match mode {
        LockMode::Exclusive => "exclusive",
        LockMode::Shared => "shared",
    }
}

#[op2]
fn op_vael_exec_lock_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    path_val: v8::Local<'s, v8::Value>,
    opts_val: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let (path, opts) = match (
        copy_strict_string(scope, path_val, "lock path must be a string"),
        parse_lock_options(scope, opts_val),
    ) {
        (Ok(p), Ok(o)) => (PathBuf::from(p), o),
        (Err(e), _) | (_, Err(e)) => {
            set_failure(scope, obj, &e);
            return obj.into();
        }
    };

    let counts = state
        .try_borrow::<ExecState>()
        .map(|s| Arc::clone(&s.counts))
        .unwrap_or_default();
    let prev = counts.open_locks.fetch_add(1, Ordering::Relaxed);
    if prev >= MAX_OPEN_LOCKS {
        counts.open_locks.fetch_sub(1, Ordering::Relaxed);
        set_failure(
            scope,
            obj,
            &ExecBindingError::invalid_arg("maximum number of open FileLock handles exceeded"),
        );
        return obj.into();
    }

    match FileLock::acquire(&path, &opts) {
        Ok(lock) => {
            let mode = lock_mode_str(lock.mode());
            let rid = state.resource_table.add(FileLockResource {
                lock: RefCell::new(Some(lock)),
                counts,
            });
            set_bool(scope, obj, "ok", true);
            set_number(scope, obj, "id", f64::from(rid));
            set_string(scope, obj, "mode", mode);
        }
        Err(err) => {
            counts.open_locks.fetch_sub(1, Ordering::Relaxed);
            set_failure(scope, obj, &ExecBindingError::from(err));
        }
    }
    obj.into()
}

#[op2]
async fn op_vael_exec_lock_async(
    state: Rc<RefCell<OpState>>,
    #[scoped] path: LockPathArg,
    #[scoped] opts: LockOptsArg,
) -> ExecOpOutcome {
    let path = match path.0 {
        Ok(p) => p,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let opts = match opts.0 {
        Ok(o) => o,
        Err(err) => return ExecOpOutcome::Err(err),
    };
    let counts = state
        .borrow()
        .try_borrow::<ExecState>()
        .map(|s| Arc::clone(&s.counts))
        .unwrap_or_default();
    let prev = counts.open_locks.fetch_add(1, Ordering::Relaxed);
    if prev >= MAX_OPEN_LOCKS {
        counts.open_locks.fetch_sub(1, Ordering::Relaxed);
        return ExecOpOutcome::Err(ExecBindingError::invalid_arg(
            "maximum number of open FileLock handles exceeded",
        ));
    }

    let join = match spawn_blocking_work(&state, move || FileLock::acquire(&path, &opts)) {
        Ok(h) => h,
        Err(err) => {
            counts.open_locks.fetch_sub(1, Ordering::Relaxed);
            return ExecOpOutcome::Err(err);
        }
    };

    match join.await {
        Ok(Ok(lock)) => {
            let mode = lock_mode_str(lock.mode());
            let rid = state.borrow_mut().resource_table.add(FileLockResource {
                lock: RefCell::new(Some(lock)),
                counts,
            });
            ExecOpOutcome::LockCreated { rid, mode }
        }
        Ok(Err(err)) => {
            counts.open_locks.fetch_sub(1, Ordering::Relaxed);
            ExecOpOutcome::Err(ExecBindingError::from(err))
        }
        Err(_) => {
            counts.open_locks.fetch_sub(1, Ordering::Relaxed);
            ExecOpOutcome::Err(ExecBindingError::from(ExecError::Io {
                context: "acquire file lock",
                source: io::Error::other("lock task panicked or was cancelled"),
            }))
        }
    }
}

#[op2]
fn op_vael_exec_lock_unlock<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] rid: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    let Ok(resource) = state.resource_table.take::<FileLockResource>(rid) else {
        set_bool(scope, obj, "ok", true);
        return obj.into();
    };
    let taken = resource.lock.borrow_mut().take();
    if let Some(lock) = taken
        && let Err(err) = lock.unlock()
    {
        set_failure(scope, obj, &ExecBindingError::from(err));
        return obj.into();
    }
    set_bool(scope, obj, "ok", true);
    obj.into()
}

deno_core::extension!(
    vaeljs_exec,
    ops = [
        op_vael_exec_is_proxy,
        op_vael_exec_validate_program,
        op_vael_exec_validate_arg,
        op_vael_exec_validate_args,
        op_vael_exec_validate_cwd,
        op_vael_exec_validate_env_entry,
        op_vael_exec_validate_envs,
        op_vael_exec_validate_env_remove,
        op_vael_exec_validate_stdin,
        op_vael_exec_validate_stdio,
        op_vael_exec_validate_timeout,
        op_vael_exec_validate_max_output,
        op_vael_exec_validate_signal,
        op_vael_exec_validate_kill_grace,
        op_vael_exec_parse_command_options,
        op_vael_exec_parse_path_finder_options,
        op_vael_exec_is_executable_file,
        op_vael_exec_env_var,
        op_vael_exec_expand_env_path,
        op_vael_exec_platform,
        op_vael_exec_output_sync,
        op_vael_exec_output_async,
        op_vael_exec_status_sync,
        op_vael_exec_status_async,
        op_vael_exec_decode_utf8_lossy,
        op_vael_exec_spawn,
        op_vael_exec_child_write_stdin,
        op_vael_exec_child_close_stdin,
        op_vael_exec_child_cancel,
        op_vael_exec_child_begin_cancel,
        op_vael_exec_child_end_cancel,
        op_vael_exec_child_cancel_op,
        op_vael_exec_child_read_stdout,
        op_vael_exec_child_read_stderr,
        op_vael_exec_child_kill,
        op_vael_exec_child_try_wait,
        op_vael_exec_child_wait,
        op_vael_exec_child_output,
        op_vael_exec_child_dispose,
        op_vael_exec_clone_budgeted_bytes,
        op_vael_exec_which_sync,
        op_vael_exec_which_async,
        op_vael_exec_which_all_sync,
        op_vael_exec_which_all_async,
        op_vael_exec_lock_sync,
        op_vael_exec_lock_async,
        op_vael_exec_lock_unlock,
        op_vael_exec_split_command_line,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_script_validate,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_script_output_sync,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_script_output_async,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_script_begin_cancel,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_script_cancel,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_script_end_cancel,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_runner_preview,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_runner_output_sync,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_runner_output_async,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_runner_status_sync,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_runner_status_async,
        #[cfg(not(target_arch = "wasm32"))]
        op_vael_exec_runner_spawn,
    ],
    state = |state| {
        state.put(ExecState::capture());
    },
    docs = "Argv-only process execution, PATH lookup, and advisory file locking ops behind `Vael.getBuiltInModule(\"vael:exec\")`."
);
