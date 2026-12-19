//! The embeddable runtime.
//!
//! Each [`Runtime`] owns one V8 isolate and runs at most one entry module. It
//! owns two Tokio runtimes. A multi-thread `driver` with one worker thread is
//! entered while the isolate is created, because deno_core records the Tokio
//! handle present at that point and uses it to schedule V8's delayed foreground
//! tasks; it also supplies the bounded blocking pool for `crypto`'s
//! asynchronous hashing. A current-thread `ops` runtime drives the isolate in
//! [`Runtime::run_file`], because deno_core spawns its async-op driver with
//! `deno_unsync::spawn`, which requires a current-thread runtime on the isolate
//! thread. The runtimes stay alive until the isolate is gone.
//!
//! [`Runtime::run_file_async`] does not drive `ops`; an asynchronous `crypto`
//! call made there needs an ambient Tokio current-thread runtime and fails with
//! `VAEL_CRYPTO_NO_EXECUTOR` otherwise.
//!
//! The type is not `Send` and must be used from the thread that created it.

use std::cell::{Cell, RefCell};

thread_local! {
    static VAEL_IS_WORKER: Cell<bool> = const { Cell::new(false) };
}

// Cumulative nanoseconds this thread's isolate spent idle (parked inside
// event-loop futures between polls). Thread-local so each isolate thread
// (main or worker) accounts its own loop; `eventLoopUtilization()` reads
// deltas of this counter. Zero overhead when the loop never pends.
thread_local! {
    static EVENT_LOOP_IDLE_NANOS: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
}

/// Handle to this thread's cumulative event-loop idle nanosecond counter.
pub(crate) fn event_loop_idle_handle() -> Arc<AtomicU64> {
    EVENT_LOOP_IDLE_NANOS.with(Arc::clone)
}

/// Cumulative event-loop idle nanoseconds recorded on this thread.
#[cfg(feature = "node-compat")]
pub(crate) fn event_loop_idle_nanos() -> u64 {
    EVENT_LOOP_IDLE_NANOS.with(|counter| counter.load(Ordering::Relaxed))
}

/// Wraps an event-loop-driving future so the span between a `Poll::Pending`
/// and the next poll (time the executor spends parked waiting for timers /
/// async ops) is credited to this thread's idle counter. This is real
/// host idle accounting with no timers of its own: the wrapper is a plain
/// `poll_fn` that timestamps pending polls.
fn track_event_loop_idle<F>(fut: F) -> impl std::future::Future<Output = F::Output>
where
    F: std::future::Future,
{
    let idle = event_loop_idle_handle();
    let mut fut = Box::pin(fut);
    let mut last_pending: Option<std::time::Instant> = None;
    std::future::poll_fn(move |cx| {
        if let Some(pending_since) = last_pending.take() {
            idle.fetch_add(pending_since.elapsed().as_nanos() as u64, Ordering::Relaxed);
        }
        match fut.as_mut().poll(cx) {
            std::task::Poll::Ready(output) => std::task::Poll::Ready(output),
            std::task::Poll::Pending => {
                last_pending = Some(std::time::Instant::now());
                std::task::Poll::Pending
            }
        }
    })
}

/// Returns whether the current thread is a worker isolate.
///
/// Owned by the runtime, not by `node-compat`.
pub(crate) fn is_worker() -> bool {
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    if crate::worker_threads::is_worker() {
        return true;
    }
    VAEL_IS_WORKER.with(|flag| flag.get())
}

/// Marks the current thread as a worker isolate.
///
/// Embeddings that grow a worker mechanism without `node-compat` call this
/// before running worker code so `vael:unix` permission gates stay armed.
#[allow(dead_code)]
pub(crate) fn set_is_worker(value: bool) {
    VAEL_IS_WORKER.with(|flag| flag.set(value));
}
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use deno_core::JsRuntime;
use deno_core::PollEventLoopOptions;
use deno_core::RuntimeOptions as DenoRuntimeOptions;
use deno_core::url::Url;
use deno_core::v8;
use vaeljs_manifest::ImportResolver;
use vaeljs_module_policy::host::{
    HostMarshalLimits, HostModule, HostValue, JsFunctionHandle, NATIVE_HOST_SCHEME_PREFIX,
    validate_host_modules,
};

use crate::Error;
use crate::age::vaeljs_age;
use crate::assert::vaeljs_assert;
use crate::builtins::{self, vael_shim};
use crate::cron::vaeljs_cron;
use crate::crypto::vaeljs_crypto;
use crate::crypto_blake::vaeljs_crypto_blake;
use crate::crypto_cipher::vaeljs_crypto_cipher;
use crate::crypto_hash::vaeljs_crypto_hash;
use crate::crypto_shamir::vaeljs_crypto_shamir;
#[cfg(feature = "vael-db")]
use crate::db::vaeljs_db;
#[cfg(feature = "vael-db")]
use crate::db_migrate::vaeljs_db_migrate;
use crate::fs::vaeljs_fs;
use crate::fs_acl::vaeljs_fs_acl;
use crate::host_bridge::{
    HostIoSinks, HostPluginRegistry, OutputSink, SharedHostCallbackRegistry,
    generate_native_module_source, host_value_to_v8, io_override_extension,
    poll_sync_module_future, v8_to_host_value, vaeljs_host_plugin,
};
use crate::jsr_loader::JsrModuleLoader;
use crate::jsr_loader::Limits as JsrLimits;
use crate::jsr_loader::RemoteRegistry;
use crate::loader::FileModuleLoader;
use crate::loader::HostModuleTable;
use crate::loader::ModuleFormat;
use crate::loader::PreparedEntry;
use crate::loader::module_format;
#[cfg(feature = "npm")]
use crate::npm_loader::NpmOptions;
use crate::os::vaeljs_os;
use crate::path::vaeljs_path;
use crate::remote_redact::redact_core_error;
use crate::ssh::vaeljs_ssh;
use crate::stdio::vaeljs_stdio;
use crate::typescript;
use crate::uuid::vaeljs_uuid;
use vaeljs_remote::Redactions;
use vaeljs_remote::RemoteClient;
use vaeljs_remote::RemoteOptions;
use vaeljs_remote::diagnostic_url;
use vaeljs_remote::display_url;
use vaeljs_remote::github_url;
use vaeljs_remote::validate_url;

#[cfg(all(feature = "repl", not(target_arch = "wasm32")))]
mod repl;
#[cfg(all(feature = "repl", not(target_arch = "wasm32")))]
pub use repl::ReplSession;

/// Builds the shim script that installs the five formatted console methods
/// from `vaeljs_builtins::console` onto a fresh V8 `globalThis.console`.
///
/// deno_core's built-in console sends every method to stdout, drops
/// `console.info`, and installs 18 extra inspector methods that silently do
/// nothing without a console delegate. The shared installer replaces the
/// global with a fresh object holding only the documented five methods, so V8
/// and QuickJS expose the same surface: strings print unchanged, objects are
/// bounded and type-aware, and `warn` and `error` write to stderr.
fn console_shim() -> &'static str {
    static SHIM: OnceLock<&'static str> = OnceLock::new();
    SHIM.get_or_init(|| {
        Box::leak(
            format!(
                "(function () {{ const target = {{}}; globalThis.console = target; const call = Function.prototype.call; const uncurry = (fn) => call.bind(fn); const host = {{ print: Deno.core.print, target, isProxy: Deno.core.ops.op_vael_console_is_proxy, getRegExpParts: Deno.core.ops.op_vael_console_regexp_parts, ownKeysBounded: Deno.core.ops.op_vael_console_own_keys, isError: Deno.core.ops.op_vael_console_is_error, stringCharCodeAt: uncurry(String.prototype.charCodeAt), stringSlice: uncurry(String.prototype.slice), stringIndexOf: uncurry(String.prototype.indexOf), stringToUpperCase: uncurry(String.prototype.toUpperCase), arrayJoin: uncurry(Array.prototype.join) }}; (\n{}\n)(host); host.getRegExpParts(/./); }})();",
                vaeljs_builtins::console::INSTALLER_SOURCE
            )
            .into_boxed_str(),
        )
    })
}

/// Tracks built-in ESM facade specifiers already evaluated in a [`JsRuntime`]
/// so duplicate registrations fail before touching `ModuleMap`.
#[derive(Default)]
struct NativeModuleRegistry(std::collections::HashSet<String>);

/// Builds an ESM facade source that captures own properties from `global_expr`
/// at eager evaluation time, optionally exporting a named property as `default`.
#[allow(dead_code)]
pub(crate) fn build_esm_facade_with_default(
    global_expr: &str,
    export_names: &[&str],
    default_prop: Option<&str>,
) -> String {
    debug_assert!(
        !(default_prop.is_some() && export_names.contains(&"default")),
        "build_esm_facade_with_default: export_names must not contain \"default\""
    );
    debug_assert!(
        {
            let mut seen = std::collections::HashSet::with_capacity(export_names.len());
            export_names.iter().all(|name| seen.insert(*name))
        },
        "build_esm_facade_with_default: duplicate export name in {export_names:?}"
    );
    let mut code = format!("const m = {global_expr};\n");
    let mut exports = Vec::with_capacity(export_names.len() + usize::from(default_prop.is_some()));
    let mut default_binding: Option<String> = None;
    // Live bindings (`let`, not `const`) so `module.syncBuiltinESMExports`
    // can re-read patched CJS exports into them (NMOD-05). Importers
    // still observe read-only bindings; only the facade's registered
    // sync closure assigns.
    let mut sync_assignments: Vec<String> = Vec::new();
    for (index, &name) in export_names.iter().enumerate() {
        let key = crate::builtins::js_string(name);
        let binding = format!("_e{index}");
        code.push_str(&format!("let {binding} = __vael_get_own(m, {key});\n"));
        sync_assignments.push(format!("{binding} = __vael_get_own(m, {key});"));
        if default_prop == Some(name) {
            default_binding = Some(binding.clone());
        }
        exports.push(format!("{binding} as {key}"));
    }
    if let Some(prop) = default_prop {
        let binding = default_binding.unwrap_or_else(|| {
            let key = crate::builtins::js_string(prop);
            code.push_str(&format!("let _d = __vael_get_own(m, {key});\n"));
            sync_assignments.push(format!("_d = __vael_get_own(m, {key});"));
            "_d".to_string()
        });
        exports.insert(0, format!("{binding} as default"));
    }
    if !sync_assignments.is_empty() {
        code.push_str(&format!(
            "if (typeof __vael_register_sync === \"function\") {{ __vael_register_sync(() => {{ {} }}); }}\n",
            sync_assignments.join(" ")
        ));
    }
    if !exports.is_empty() {
        code.push_str("export {\n  ");
        code.push_str(&exports.join(",\n  "));
        code.push_str(",\n};\n");
    }
    code
}

/// Builds an ESM facade source that captures own properties from `global_expr`
/// at eager evaluation time.
#[allow(dead_code)]
pub(crate) fn build_esm_facade(
    global_expr: &str,
    export_names: &[&str],
    include_default: bool,
) -> String {
    debug_assert!(
        !(include_default && export_names.contains(&"default")),
        "build_esm_facade: export_names must not contain \"default\" when include_default is true"
    );
    debug_assert!(
        {
            let mut seen = std::collections::HashSet::with_capacity(export_names.len());
            export_names.iter().all(|name| seen.insert(*name))
        },
        "build_esm_facade: duplicate export name in {export_names:?}"
    );
    let mut code = format!("const m = {global_expr};\n");
    let mut exports = Vec::with_capacity(export_names.len() + usize::from(include_default));
    if include_default {
        exports.push("m as default".to_string());
    }
    // Live `let` bindings + sync registration (NMOD-05); see
    // `build_esm_facade_with_default`.
    let mut sync_assignments: Vec<String> = Vec::new();
    for (index, &name) in export_names.iter().enumerate() {
        let key = crate::builtins::js_string(name);
        let binding = format!("_e{index}");
        code.push_str(&format!("let {binding} = __vael_get_own(m, {key});\n"));
        sync_assignments.push(format!("{binding} = __vael_get_own(m, {key});"));
        exports.push(format!("{binding} as {key}"));
    }
    if !sync_assignments.is_empty() {
        code.push_str(&format!(
            "if (typeof __vael_register_sync === \"function\") {{ __vael_register_sync(() => {{ {} }}); }}\n",
            sync_assignments.join(" ")
        ));
    }
    if !exports.is_empty() {
        code.push_str("export {\n  ");
        code.push_str(&exports.join(",\n  "));
        code.push_str(",\n};\n");
    }
    code
}

/// Eagerly compiles, instantiates, and evaluates an ESM facade in `js`,
/// rejecting duplicate specifiers before modifying the module map.
#[allow(dead_code)]
pub(crate) fn register_native_esm_module(
    js: &mut JsRuntime,
    specifier: &str,
    code: deno_core::ModuleCodeString,
) -> Result<(), String> {
    let canonical = deno_core::ModuleSpecifier::parse(specifier)
        .map_err(|error| format!("invalid native module specifier `{specifier}`: {error}"))?
        .to_string();
    let already_registered = {
        let state = js.op_state();
        let state = state.borrow();
        state
            .try_borrow::<NativeModuleRegistry>()
            .is_some_and(|registry| registry.0.contains(&canonical))
    };
    if already_registered {
        return Err(format!("native module `{canonical}` is already registered"));
    }
    js.lazy_load_es_module_with_code(canonical.clone(), code)
        .map_err(|error| error.to_string())?;
    let state = js.op_state();
    let mut state = state.borrow_mut();
    if let Some(registry) = state.try_borrow_mut::<NativeModuleRegistry>() {
        registry.0.insert(canonical);
    } else {
        let mut registry = NativeModuleRegistry::default();
        registry.0.insert(canonical);
        state.put(registry);
    }
    Ok(())
}

/// Records `specifier` in [`NativeModuleRegistry`] without eagerly parsing or
/// evaluating a V8 module facade at startup. Used when `node:*` ESM facades are
/// loaded on demand by `FileModuleLoader`.
#[cfg(feature = "node-compat")]
pub(crate) fn register_native_esm_alias(js: &mut JsRuntime, specifier: &str) -> Result<(), String> {
    let canonical = deno_core::ModuleSpecifier::parse(specifier)
        .map_err(|error| format!("invalid native module specifier `{specifier}`: {error}"))?
        .to_string();
    let already_registered = {
        let state = js.op_state();
        let state = state.borrow();
        state
            .try_borrow::<NativeModuleRegistry>()
            .is_some_and(|registry| registry.0.contains(&canonical))
    };
    if already_registered {
        return Err(format!("native module `{canonical}` is already registered"));
    }
    let state = js.op_state();
    let mut state = state.borrow_mut();
    if let Some(registry) = state.try_borrow_mut::<NativeModuleRegistry>() {
        registry.0.insert(canonical);
    } else {
        let mut registry = NativeModuleRegistry::default();
        registry.0.insert(canonical);
        state.put(registry);
    }
    Ok(())
}

/// JS lifecycle dispatchers registered by the `node:process` factory
/// (`exit`/`beforeExit` finish, signal delivery). Invoked by the runtime
/// drain so `process.on("exit")` and friends fire on every engine path.
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
#[derive(Default)]
pub(crate) struct ProcessLifecycleState {
    pub(crate) finish: Option<v8::Global<v8::Function>>,
    pub(crate) finish_fatal: Option<v8::Global<v8::Function>>,
    pub(crate) signal: Option<v8::Global<v8::Function>>,
    /// Private `unhandledRejection` dispatcher used by `vael:test`
    /// (never exposed as a guest-visible `process` property).
    pub(crate) unhandled: Option<v8::Global<v8::Function>>,
}

/// Maximum OS signals queued for JS dispatch before extras are coalesced
/// away (the queue stores Copy signal tags, not strings).
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) const MAX_PENDING_PROCESS_SIGNALS: usize = 256;

/// OS signal subscriptions backing `process.on("SIGINT")` and friends
/// (NPROC-18), plus tty `SIGWINCH` resize delivery (NTTY-04).
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) struct ProcessSignalState {
    pub(crate) subscriptions:
        std::collections::HashMap<String, vaeljs_std::os::signals::Subscription>,
    pub(crate) pending: Arc<Mutex<std::collections::VecDeque<vaeljs_std::os::signals::Signal>>>,
    /// Wakes the drain loop's select when a signal arrives. Using a
    /// Notify (instead of `terminate_execution`) keeps pending timer/op
    /// futures alive across signal dispatch.
    pub(crate) notify: Arc<tokio::sync::Notify>,
    pub(crate) in_drain: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) alive: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
impl ProcessSignalState {
    pub(crate) fn new() -> Self {
        Self {
            subscriptions: std::collections::HashMap::new(),
            pending: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            notify: Arc::new(tokio::sync::Notify::new()),
            in_drain: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            alive: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        }
    }

    /// Drops every OS subscription (restoring default dispositions).
    /// Called from runtime drop before the isolate is freed.
    pub(crate) fn clear_subscriptions(&mut self) {
        self.alive.store(false, Ordering::Release);
        self.in_drain.store(false, Ordering::Release);
        self.subscriptions.clear();
    }

    pub(crate) fn take_pending(&self) -> Vec<String> {
        let mut guard = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .drain(..)
            .map(|signal| signal.as_str().to_owned())
            .collect()
    }

    pub(crate) fn has_pending(&self) -> bool {
        !self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    }
}

/// Shared per-runtime exit state mutated by `node:process` (`exit` / `exitCode`).
#[derive(Debug, Default)]
pub(crate) struct ProcessExitState {
    #[allow(dead_code)]
    pub(crate) exited: bool,
    #[allow(dead_code)]
    pub(crate) exit_code: Option<i32>,
    pub(crate) node_test_managed: bool,
    pub(crate) node_test_entry_active: bool,
    pub(crate) node_test_entry_done: Option<v8::Global<v8::Function>>,
    /// Wakes any in-flight event-loop await when `process.exit()` is called.
    pub(crate) exit_notify: Arc<tokio::sync::Notify>,
}

/// Minimum V8 heap limit enforced when [`RuntimeOptions::with_memory_limit`] is
/// configured, so startup snapshots and built-in extensions can initialize.
#[cfg_attr(
    not(all(feature = "node-compat", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
pub(crate) const MIN_V8_HEAP_LIMIT_BYTES: usize = 8 * 1024 * 1024;

/// Clamps a requested V8 heap limit up to [`MIN_V8_HEAP_LIMIT_BYTES`], matching
/// the actual heap ceiling enforced when constructing a V8 isolate.
pub(crate) fn effective_v8_memory_limit(limit: usize) -> usize {
    limit.max(MIN_V8_HEAP_LIMIT_BYTES)
}

/// Shared per-worker environment backing both `vael:os/env`, `vael:ansi`/`vael:fmt`
/// env lookups, and `node:process` (`process.env`).
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
#[derive(Clone, Default)]
pub(crate) struct WorkerEnvStore {
    inner: Arc<Mutex<WorkerEnvData>>,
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
#[derive(Default)]
struct WorkerEnvData {
    /// Mutation counter backing the JS process.env snapshot cache (NPROC-06).
    #[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
    version: u64,
    #[cfg(feature = "vael-env")]
    memory: vaeljs_std::env::MemoryEnvStore,
    #[cfg(feature = "vael-env")]
    extra: HashMap<String, String>,
    #[cfg(not(feature = "vael-env"))]
    vars: HashMap<String, String>,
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
fn process_env_key_valid(key: &str) -> bool {
    !key.is_empty() && !key.contains('=') && !key.contains('\0')
}

/// JS-visible `process.env` keys (including inherited worker snapshots) may
/// contain `=`; only empty keys and NUL bytes are refused.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn process_env_snapshot_key_valid(key: &str) -> bool {
    !key.is_empty() && !key.contains('\0')
}

/// Win32 per-drive working-directory key (`=C:`): the one legal
/// `=`-containing environment key, read by `path.win32.resolve`.
#[cfg(feature = "node-compat")]
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn is_win32_drive_cwd_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    bytes.len() == 3 && bytes[0] == b'=' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':'
}

/// Explicit bounds for JS-visible `process.env` entries and worker snapshots.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
const MAX_PROCESS_ENV_KEY_BYTES: usize = 4 * 1024;
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
const MAX_PROCESS_ENV_VALUE_BYTES: usize = 1024 * 1024;
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
const MAX_PROCESS_ENV_ENTRIES: usize = 4_096;
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
const MAX_PROCESS_ENV_TOTAL_BYTES: usize = 16 * 1024 * 1024;

#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn process_env_value_valid(value: &str) -> bool {
    !value.contains('\0')
}

#[cfg(feature = "vael-env")]
fn process_env_store_error(error: vaeljs_std::env::StdEnvError) -> ProcessEnvError {
    use vaeljs_std::env::StdEnvError;
    match error {
        StdEnvError::InvalidKey { .. } => ProcessEnvError::InvalidKey,
        StdEnvError::NulValue => ProcessEnvError::InvalidValue,
        _ => ProcessEnvError::StoreRejected,
    }
}

/// Rejection reasons for bounded JS-visible `process.env` mutations and
/// explicit worker environment snapshots.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessEnvError {
    /// The key is empty or contains a NUL byte.
    InvalidKey,
    /// The key exceeds [`MAX_PROCESS_ENV_KEY_BYTES`].
    KeyTooLarge,
    /// The value contains a NUL byte.
    InvalidValue,
    /// The value exceeds [`MAX_PROCESS_ENV_VALUE_BYTES`].
    ValueTooLarge,
    /// Adding the entry would exceed [`MAX_PROCESS_ENV_ENTRIES`].
    TooManyEntries,
    /// Adding or updating the entry would exceed [`MAX_PROCESS_ENV_TOTAL_BYTES`].
    TotalBytesExceeded,
    /// The backing environment store rejected the update for another reason.
    ///
    /// Only `vael-env` maps `vaeljs_std::env::StdEnvError` onto this variant.
    /// `node-compat` and the telemetry features still compile the enum.
    #[cfg_attr(not(feature = "vael-env"), allow(dead_code))]
    StoreRejected,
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
impl ProcessEnvError {
    /// Human-readable, non-secret description of the rejected environment write.
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::InvalidKey => "process.env key must be non-empty and must not contain NUL",
            Self::KeyTooLarge => "process.env key exceeds the supported byte limit",
            Self::InvalidValue => "process.env value must not contain NUL",
            Self::ValueTooLarge => "process.env value exceeds the supported byte limit",
            Self::TooManyEntries => "process.env exceeds the supported entry limit",
            Self::TotalBytesExceeded => "process.env exceeds the supported total byte limit",
            Self::StoreRejected => "process.env backing store rejected the environment update",
        }
    }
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
impl std::fmt::Display for ProcessEnvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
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
fn validate_process_env_entry(key: &str, value: &str) -> Result<(), ProcessEnvError> {
    if !process_env_snapshot_key_valid(key) {
        return Err(ProcessEnvError::InvalidKey);
    }
    if key.len() > MAX_PROCESS_ENV_KEY_BYTES {
        return Err(ProcessEnvError::KeyTooLarge);
    }
    if !process_env_value_valid(value) {
        return Err(ProcessEnvError::InvalidValue);
    }
    if value.len() > MAX_PROCESS_ENV_VALUE_BYTES {
        return Err(ProcessEnvError::ValueTooLarge);
    }
    Ok(())
}

/// Sorts snapshot entries by key and, on Windows, collapses case-equivalent
/// aliases deterministically so materialization never depends on `HashMap`
/// iteration order.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn sorted_process_env_snapshot(snapshot: &HashMap<String, String>) -> Vec<(&String, &String)> {
    sorted_process_env_snapshot_with_alias_collapse(snapshot, cfg!(windows))
}

/// Sorts snapshot entries by key and optionally collapses case-equivalent
/// aliases, keeping the lexicographically first spelling.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn sorted_process_env_snapshot_with_alias_collapse(
    snapshot: &HashMap<String, String>,
    collapse_aliases: bool,
) -> Vec<(&String, &String)> {
    let mut entries: Vec<(&String, &String)> = snapshot.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    if collapse_aliases {
        let mut seen_aliases = HashSet::new();
        entries.retain(|(key, _)| seen_aliases.insert(process_env_key_alias(key)));
    }
    entries
}

/// Rejects an explicit worker environment snapshot whose entries cannot all be
/// admitted identically; `Ok(())` means the snapshot fits every process-env bound.
#[cfg(any(
    feature = "vael-env",
    feature = "node-compat",
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
pub(crate) fn validate_process_env_snapshot(
    snapshot: &HashMap<String, String>,
) -> Result<(), ProcessEnvError> {
    let mut total_bytes = 0usize;
    for (entries, (key, value)) in sorted_process_env_snapshot(snapshot)
        .into_iter()
        .enumerate()
    {
        validate_process_env_entry(key, value)?;
        let entry_bytes = key.len().saturating_add(value.len());
        let next_total = total_bytes.saturating_add(entry_bytes);
        if entries >= MAX_PROCESS_ENV_ENTRIES {
            return Err(ProcessEnvError::TooManyEntries);
        }
        if next_total > MAX_PROCESS_ENV_TOTAL_BYTES {
            return Err(ProcessEnvError::TotalBytesExceeded);
        }
        total_bytes = next_total;
    }
    Ok(())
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
fn process_env_key_alias(key: &str) -> String {
    key.to_uppercase()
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
fn process_env_keys_equal(candidate: &str, key: &str) -> bool {
    #[cfg(windows)]
    {
        process_env_key_alias(candidate) == process_env_key_alias(key)
    }
    #[cfg(not(windows))]
    {
        candidate == key
    }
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
fn process_env_map_get(map: &HashMap<String, String>, key: &str) -> Option<String> {
    if !process_env_snapshot_key_valid(key) {
        return None;
    }
    if cfg!(windows) {
        map.iter()
            .find(|(candidate, _)| process_env_keys_equal(candidate, key))
            .map(|(_, value)| value.clone())
    } else {
        map.get(key).cloned()
    }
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
#[allow(dead_code)]
fn process_env_map_remove(map: &mut HashMap<String, String>, key: &str) {
    if !process_env_snapshot_key_valid(key) {
        return;
    }
    if cfg!(windows) {
        if let Some(actual) = map
            .keys()
            .find(|candidate| process_env_keys_equal(candidate, key))
            .cloned()
        {
            map.remove(&actual);
        }
    } else {
        map.remove(key);
    }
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
fn process_env_map_insert(map: &mut HashMap<String, String>, key: &str, value: &str) {
    if !process_env_snapshot_key_valid(key) || !process_env_value_valid(value) {
        return;
    }
    if cfg!(windows)
        && let Some(actual) = map
            .keys()
            .find(|candidate| process_env_keys_equal(candidate, key))
            .cloned()
    {
        map.insert(actual, value.to_owned());
        return;
    }
    map.insert(key.to_owned(), value.to_owned());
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
#[cfg(feature = "vael-env")]
fn admit_env_write(
    data: &WorkerEnvData,
    key: &str,
    value: &str,
) -> Result<(), vaeljs_std::env::StdEnvError> {
    match data.check_entry(key, value) {
        Ok(()) => Ok(()),
        Err(ProcessEnvError::InvalidKey) => Err(vaeljs_std::env::StdEnvError::InvalidKey {
            key: key.to_owned(),
        }),
        Err(ProcessEnvError::InvalidValue) => Err(vaeljs_std::env::StdEnvError::NulValue),
        Err(_) => Err(vaeljs_std::env::StdEnvError::LimitExceeded),
    }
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
impl WorkerEnvStore {
    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    pub(crate) fn from_snapshot(
        snapshot: &HashMap<String, String>,
    ) -> Result<Self, ProcessEnvError> {
        validate_process_env_snapshot(snapshot)?;
        let mut data = WorkerEnvData::default();
        for (key, value) in sorted_process_env_snapshot(snapshot) {
            data.insert_snapshot(key, value)?;
        }
        Ok(Self {
            inner: Arc::new(Mutex::new(data)),
        })
    }

    /// Creates the per-runtime overlay store seeded from the host process
    /// environment snapshot. On `wasm32` the base snapshot is empty and the
    /// store is a pure in-memory environment.
    #[cfg_attr(
        not(any(
            feature = "vael-env",
            feature = "vael-ansi",
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-trace"
        )),
        allow(dead_code)
    )]
    pub(crate) fn from_host_env() -> Self {
        let mut data = WorkerEnvData::default();
        #[cfg(not(target_arch = "wasm32"))]
        for (key, value) in std::env::vars_os() {
            let Ok(key) = key.into_string() else {
                continue;
            };
            let value = value.to_string_lossy().into_owned();
            if key.is_empty() || key.contains('=') || key.contains('\0') || value.contains('\0') {
                continue;
            }
            data.insert_host(&key, &value);
        }
        Self {
            inner: Arc::new(Mutex::new(data)),
        }
    }

    #[cfg(any(
        feature = "vael-env",
        feature = "vael-ansi",
        feature = "vael-fmt",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-trace"
    ))]
    #[cfg_attr(
        not(any(
            feature = "vael-env",
            feature = "vael-ansi",
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-trace"
        )),
        allow(dead_code)
    )]
    pub(crate) fn vael_get(&self, key: &str) -> Option<String> {
        if key.is_empty() || key.contains('=') || key.contains('\0') {
            return None;
        }
        let guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        #[cfg(feature = "vael-env")]
        {
            guard
                .memory
                .get(key)
                .or_else(|| process_env_map_get(&guard.extra, key))
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_get(&guard.vars, key)
        }
    }

    /// Exclusive env-store lookup for `vael:s3` `fromEnv()`: reads only
    /// this configured store, never the host process environment.
    #[cfg(feature = "vael-s3")]
    pub(crate) fn s3_get(&self, key: &str) -> Option<String> {
        if key.is_empty() || key.contains('=') || key.contains('\0') {
            return None;
        }
        let guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        #[cfg(feature = "vael-env")]
        {
            guard
                .memory
                .get(key)
                .or_else(|| process_env_map_get(&guard.extra, key))
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_get(&guard.vars, key)
        }
    }

    #[cfg(feature = "vael-env")]
    pub(crate) fn vael_set(
        &self,
        key: &str,
        value: &str,
    ) -> Result<(), vaeljs_std::env::StdEnvError> {
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        admit_env_write(&guard, key, value)?;
        guard.memory.set(key, value)?;
        process_env_map_remove(&mut guard.extra, key);
        guard.version = guard.version.wrapping_add(1);
        Ok(())
    }

    /// Applies a `PATH` mutation through the unified admission limit.
    #[cfg(feature = "vael-env")]
    pub(crate) fn vael_update_path(
        &self,
        mutate: impl FnOnce(
            &mut vaeljs_std::env::MemoryEnvStore,
        ) -> Result<(), vaeljs_std::env::StdEnvError>,
    ) -> Result<(), vaeljs_std::env::StdEnvError> {
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        let path_key = guard.memory.platform().path_key();
        let previous = if guard.memory.has(path_key) {
            Some(guard.memory.get(path_key).unwrap_or_default())
        } else {
            None
        };
        let mut trial = guard.memory.clone();
        mutate(&mut trial)?;
        let new_present = trial.has(path_key);
        let new = trial.get(path_key).unwrap_or_default();
        if new_present {
            admit_env_write(&guard, path_key, &new)?;
        }
        let changed = new_present != previous.is_some()
            || new_present && previous.as_deref() != Some(new.as_str());
        guard.memory = trial;
        if changed {
            process_env_map_remove(&mut guard.extra, path_key);
            guard.version = guard.version.wrapping_add(1);
        }
        Ok(())
    }

    #[cfg(feature = "vael-env")]
    pub(crate) fn vael_has(&self, key: &str) -> bool {
        self.vael_get(key).is_some()
    }

    #[cfg(feature = "vael-env")]
    pub(crate) fn vael_remove(&self, key: &str) -> Result<(), vaeljs_std::env::StdEnvError> {
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        guard.memory.remove(key)?;
        process_env_map_remove(&mut guard.extra, key);
        guard.version = guard.version.wrapping_add(1);
        Ok(())
    }

    #[cfg(feature = "vael-env")]
    pub(crate) fn vael_to_object(&self) -> Vec<(String, String)> {
        let guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        let mut out = guard.memory.to_object();
        for (k, v) in &guard.extra {
            if !k.is_empty() && !k.contains('=') && !k.contains('\0') {
                out.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        out.into_iter().collect()
    }

    #[cfg(feature = "vael-env")]
    pub(crate) fn vael_merge(
        &self,
        entries: &[(String, Option<String>)],
    ) -> Result<(), vaeljs_std::env::StdEnvError> {
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        for (key, val) in entries {
            match val {
                Some(v) => {
                    admit_env_write(&guard, key, v)?;
                    guard.memory.set(key, v)?;
                    process_env_map_remove(&mut guard.extra, key);
                }
                None => {
                    guard.memory.remove(key)?;
                    process_env_map_remove(&mut guard.extra, key);
                }
            }
        }
        guard.version = guard.version.wrapping_add(1);
        Ok(())
    }

    #[cfg(feature = "vael-env")]
    pub(crate) fn vael_union(
        &self,
        entries: &[(String, Option<String>)],
    ) -> Result<(), vaeljs_std::env::StdEnvError> {
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        for (key, val) in entries {
            if let Some(v) = val {
                vaeljs_std::env::validate_store_key(key)?;
                vaeljs_std::env::validate_value(v)?;
                if !guard.memory.has(key) && process_env_map_get(&guard.extra, key).is_none() {
                    admit_env_write(&guard, key, v)?;
                    guard.memory.set(key, v)?;
                    process_env_map_remove(&mut guard.extra, key);
                }
            } else {
                vaeljs_std::env::validate_store_key(key)?;
            }
        }
        guard.version = guard.version.wrapping_add(1);
        Ok(())
    }

    #[cfg(feature = "vael-env")]
    pub(crate) fn vael_with_memory<R>(
        &self,
        f: impl FnOnce(&vaeljs_std::env::MemoryEnvStore) -> R,
    ) -> R {
        let guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        f(&guard.memory)
    }

    #[cfg(feature = "vael-env")]
    #[allow(dead_code)]
    pub(crate) fn vael_with_memory_mut<R>(
        &self,
        f: impl FnOnce(&mut vaeljs_std::env::MemoryEnvStore) -> R,
    ) -> R {
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        f(&mut guard.memory)
    }

    #[cfg(feature = "vael-env")]
    pub(crate) fn vael_command_base_env(&self) -> std::collections::BTreeMap<String, String> {
        let guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        guard
            .memory
            .entries()
            .iter()
            .chain(guard.extra.iter())
            .filter(|(k, v)| process_env_key_valid(k) && process_env_value_valid(v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }

    #[cfg(feature = "node-compat")]
    pub(crate) fn process_get(&self, key: &str) -> Option<String> {
        if !process_env_snapshot_key_valid(key) {
            return None;
        }
        let guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        #[cfg(feature = "vael-env")]
        {
            guard
                .memory
                .get(key)
                .or_else(|| process_env_map_get(&guard.extra, key))
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_get(&guard.vars, key)
        }
    }

    #[cfg(feature = "node-compat")]
    pub(crate) fn process_set(&self, key: &str, value: &str) -> Result<(), ProcessEnvError> {
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        let result = guard.insert_checked(key, value);
        if result.is_ok() {
            guard.version = guard.version.wrapping_add(1);
        }
        result
    }

    /// Monotonic mutation counter for the JS `process.env` snapshot cache.
    #[cfg(feature = "node-compat")]
    pub(crate) fn version(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .version
    }

    #[cfg(feature = "node-compat")]
    pub(crate) fn process_delete(&self, key: &str) {
        if !process_env_snapshot_key_valid(key) {
            return;
        }
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        #[cfg(feature = "vael-env")]
        {
            if !key.contains('=') {
                let _ = guard.memory.remove(key);
            }
            process_env_map_remove(&mut guard.extra, key);
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_remove(&mut guard.vars, key);
        }
        guard.version = guard.version.wrapping_add(1);
    }

    /// Full snapshot of the store, for consumers (e.g. `vael:config`)
    /// that need the isolated environment as owned pairs.
    #[cfg_attr(
        not(any(
            feature = "vael-config",
            all(feature = "vael-env", feature = "node-compat")
        )),
        allow(dead_code)
    )]
    pub(crate) fn entries_snapshot(&self) -> Vec<(String, String)> {
        let guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        #[cfg(feature = "vael-env")]
        {
            let mut out: Vec<(String, String)> = guard
                .memory
                .entries()
                .iter()
                .chain(guard.extra.iter())
                .filter(|(k, v)| process_env_key_valid(k) && process_env_value_valid(v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            out.sort();
            out
        }
        #[cfg(not(feature = "vael-env"))]
        {
            let mut out: Vec<(String, String)> = guard
                .vars
                .iter()
                .filter(|(k, v)| process_env_key_valid(k) && process_env_value_valid(v))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            out.sort();
            out
        }
    }

    #[cfg(feature = "node-compat")]
    pub(crate) fn process_entries(&self) -> Vec<(String, String)> {
        let guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        let mut entries: Vec<(String, String)> = {
            #[cfg(feature = "vael-env")]
            {
                guard
                    .memory
                    .entries()
                    .iter()
                    .chain(guard.extra.iter())
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            }
            #[cfg(not(feature = "vael-env"))]
            {
                guard
                    .vars
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            }
        };
        entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        entries
    }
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
impl WorkerEnvData {
    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    fn current_usage(&self) -> (usize, usize) {
        let mut entries = 0usize;
        let mut total_bytes = 0usize;
        #[cfg(feature = "vael-env")]
        {
            for (key, value) in self.memory.entries() {
                entries += 1;
                total_bytes = total_bytes.saturating_add(key.len().saturating_add(value.len()));
            }
            for (key, value) in &self.extra {
                entries += 1;
                total_bytes = total_bytes.saturating_add(key.len().saturating_add(value.len()));
            }
        }
        #[cfg(not(feature = "vael-env"))]
        {
            for (key, value) in &self.vars {
                entries += 1;
                total_bytes = total_bytes.saturating_add(key.len().saturating_add(value.len()));
            }
        }
        (entries, total_bytes)
    }

    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    fn existing_entry_bytes(&self, key: &str) -> Option<(usize, usize)> {
        #[cfg(feature = "vael-env")]
        {
            self.memory
                .entries()
                .iter()
                .find(|(candidate, _)| process_env_keys_equal(candidate, key))
                .map(|(candidate, value)| (candidate.len(), value.len()))
                .or_else(|| {
                    self.extra
                        .iter()
                        .find(|(candidate, _)| process_env_keys_equal(candidate, key))
                        .map(|(candidate, value)| (candidate.len(), value.len()))
                })
        }
        #[cfg(not(feature = "vael-env"))]
        {
            self.vars
                .iter()
                .find(|(candidate, _)| process_env_keys_equal(candidate, key))
                .map(|(candidate, value)| (candidate.len(), value.len()))
        }
    }

    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    fn check_entry(&self, key: &str, value: &str) -> Result<(), ProcessEnvError> {
        validate_process_env_entry(key, value)?;
        let (entries, total_bytes) = self.current_usage();
        match self.existing_entry_bytes(key) {
            Some((old_key_len, old_value_bytes)) => {
                // An existing entry may stay under its stored spelling
                // (case-insensitive matches on Windows in `memory`/`vars`) or
                // move from `extra` to `memory` under the new spelling, which
                // can be longer in UTF-8 (e.g. case folding). Account for both
                // the old key and value being replaced, using the longer of
                // the old and new key lengths, so the move can never exceed
                // the total-byte budget.
                let new_total = total_bytes
                    .saturating_sub(old_key_len.saturating_add(old_value_bytes))
                    .saturating_add(key.len().max(old_key_len))
                    .saturating_add(value.len());
                if new_total > MAX_PROCESS_ENV_TOTAL_BYTES {
                    return Err(ProcessEnvError::TotalBytesExceeded);
                }
            }
            None => {
                if entries >= MAX_PROCESS_ENV_ENTRIES {
                    return Err(ProcessEnvError::TooManyEntries);
                }
                let new_total = total_bytes
                    .saturating_add(key.len())
                    .saturating_add(value.len());
                if new_total > MAX_PROCESS_ENV_TOTAL_BYTES {
                    return Err(ProcessEnvError::TotalBytesExceeded);
                }
            }
        }
        Ok(())
    }

    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    fn insert_checked(&mut self, key: &str, value: &str) -> Result<(), ProcessEnvError> {
        // Node.js silently ignores invalid-syntax environment writes and writes
        // to brand-new keys containing `=`. Existing non-OS keys seeded by an
        // explicit worker snapshot remain mutable.
        if !process_env_snapshot_key_valid(key) || !process_env_value_valid(value) {
            return Ok(());
        }
        #[cfg(feature = "node-compat")]
        let is_drive_cwd_key = is_win32_drive_cwd_key(key);
        #[cfg(not(feature = "node-compat"))]
        let is_drive_cwd_key = false;
        if key.contains('=') && !is_drive_cwd_key && self.existing_entry_bytes(key).is_none() {
            return Ok(());
        }
        self.check_entry(key, value)?;
        self.insert_snapshot(key, value)
    }

    /// Loads a native host process-environment entry without applying the
    /// worker `process.env` admission bounds. Host environments can legitimately
    /// exceed the JS-visible limits, and startup must not silently truncate
    /// them (especially in builds without `vael-env`).
    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    fn insert_host(&mut self, key: &str, value: &str) {
        #[cfg(feature = "vael-env")]
        {
            if key.contains('=') {
                process_env_map_insert(&mut self.extra, key, value);
                return;
            }
            match self.memory.set(key, value) {
                Ok(()) => process_env_map_remove(&mut self.extra, key),
                Err(_) => {
                    let _ = self.memory.remove(key);
                    process_env_map_insert(&mut self.extra, key, value);
                }
            }
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_insert(&mut self.vars, key, value);
        }
    }

    /// Seeds a worker `process.env` snapshot. Explicit worker environments may
    /// include non-OS keys such as `odd=key`; those remain JS-visible only and
    /// are filtered out of OS child-process environment snapshots. Keys
    /// rejected by `MemoryEnvStore` for size/count/NUL reasons never fall back
    /// into the overlay map.
    fn insert_snapshot(&mut self, key: &str, value: &str) -> Result<(), ProcessEnvError> {
        validate_process_env_entry(key, value)?;
        #[cfg(feature = "vael-env")]
        {
            if key.contains('=') {
                process_env_map_insert(&mut self.extra, key, value);
                return Ok(());
            }
            match self.memory.set(key, value) {
                Ok(()) => {
                    process_env_map_remove(&mut self.extra, key);
                    Ok(())
                }
                Err(vaeljs_std::env::StdEnvError::InvalidKey { .. }) => {
                    let _ = self.memory.remove(key);
                    process_env_map_insert(&mut self.extra, key, value);
                    Ok(())
                }
                Err(error) => Err(process_env_store_error(error)),
            }
        }
        #[cfg(not(feature = "vael-env"))]
        {
            process_env_map_insert(&mut self.vars, key, value);
            Ok(())
        }
    }
}
/// Unwind grace added once when V8's near-heap-limit callback fires.
const V8_OOM_UNWIND_GRACE_BYTES: usize = 4 * 1024 * 1024;

thread_local! {
    // Runtime construction runs synchronously on the isolate thread and does
    // not execute guest code or call back into the Vael embedder.
    static DENO_BOOTSTRAP_HEAP_LIMIT_REACHED: Cell<bool> = const { Cell::new(false) };
}

extern "C" fn deno_bootstrap_near_heap_limit(
    _data: *mut std::ffi::c_void,
    current_limit: usize,
    _initial_limit: usize,
) -> usize {
    if DENO_BOOTSTRAP_HEAP_LIMIT_REACHED.replace(true) {
        current_limit
    } else {
        current_limit.saturating_add(V8_OOM_UNWIND_GRACE_BYTES)
    }
}

fn install_deno_bootstrap_heap_callback<'s>(
    scope: &mut v8::PinScope<'s, '_, ()>,
    template: v8::Local<'s, v8::ObjectTemplate>,
) -> v8::Local<'s, v8::ObjectTemplate> {
    scope.add_near_heap_limit_callback(deno_bootstrap_near_heap_limit, std::ptr::null_mut());
    template
}

static NEXT_RUNTIME_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LifecycleState {
    Fresh,
    SingleShotConsumed,
    SessionActive,
}

/// Handle to an ECMAScript or TypeScript module loaded into a multi-turn
/// [`Runtime`] session via [`Runtime::load_file`] or [`Runtime::load_source`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedModule {
    runtime_id: u64,
    module_id: deno_core::ModuleId,
    specifier: String,
}

impl LoadedModule {
    /// Returns the canonical module specifier URL for this loaded module.
    #[must_use]
    pub fn specifier(&self) -> &str {
        &self.specifier
    }
}

/// Async cancellation signal for a V8 worker's event loop.
///
/// `worker.terminate()` and a parent `Runtime::drop` set the flag, run any
/// registered native cancellation hooks (such as active `fetch()` socket
/// shutdowns), and notify a [`tokio::sync::Notify`], so a worker parked on a
/// long ref'd timer or stalled network read unwinds promptly.
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
type WorkerCancelHook = Arc<dyn Fn() + Send + Sync>;

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
#[derive(Clone, Default)]
pub(crate) struct WorkerTermination {
    terminated: Arc<AtomicBool>,
    interrupt: Arc<Mutex<()>>,
    notify: Arc<tokio::sync::Notify>,
    cancel_hooks: Arc<Mutex<Vec<WorkerCancelHook>>>,
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
impl std::fmt::Debug for WorkerTermination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerTermination")
            .field("terminated", &self.terminated.load(Ordering::Acquire))
            .finish()
    }
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
impl WorkerTermination {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn add_cancel_hook(&self, hook: WorkerCancelHook) {
        let mut hooks = self
            .cancel_hooks
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if self.is_terminated() {
            drop(hooks);
            hook();
            return;
        }
        hooks.push(hook);
    }

    /// Serialize V8 interruption with VM deadline cleanup. Do not run JS or
    /// native cancellation hooks while holding this lock.
    pub(crate) fn serialize_interrupt<T>(&self, action: impl FnOnce() -> T) -> T {
        let _guard = self.interrupt.lock().unwrap_or_else(|err| err.into_inner());
        action()
    }

    pub(crate) fn terminate(&self, interrupt: impl FnOnce()) {
        self.serialize_interrupt(|| {
            self.terminated.store(true, Ordering::Release);
            interrupt();
        });
        let hooks: Vec<WorkerCancelHook> = {
            let mut guard = self
                .cancel_hooks
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            std::mem::take(&mut *guard)
        };
        for hook in hooks {
            hook();
        }
        self.notify.notify_waiters();
    }

    pub(crate) fn is_terminated(&self) -> bool {
        self.terminated.load(Ordering::Acquire)
    }

    /// Resolves once termination has been requested.
    async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            if self.terminated.load(Ordering::Acquire) {
                return;
            }
            notified.await;
        }
    }
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
thread_local! {
    /// Termination signal for the worker runtime running on this thread.
    static WORKER_TERMINATION: RefCell<Option<WorkerTermination>> = const { RefCell::new(None) };
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
fn install_worker_termination(termination: Option<WorkerTermination>) {
    WORKER_TERMINATION.with(|slot| *slot.borrow_mut() = termination);
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
fn current_worker_termination() -> Option<WorkerTermination> {
    WORKER_TERMINATION.with(|slot| slot.borrow().clone())
}

/// An ECMAScript runtime with a local-file module loader, optional HTTPS
/// and JSR module loading, embedder host plugin support, and multi-turn session
/// execution.
///
/// Single-shot execution ([`Runtime::run_file`], [`Runtime::run_url`],
/// [`Runtime::run_source`]) runs at most one entry module. Multi-turn session
/// execution ([`Runtime::load_file`], [`Runtime::load_source`],
/// [`Runtime::call_function`], [`Runtime::call_export`]) keeps the VM open
/// across arbitrary loads and callback invocations until the `Runtime` is
/// dropped. `.ts`, `.mts`, and `.vts` entry and imported files are type-stripped before
/// V8 sees them. The loader reads any path the process can read and, when
/// remote loading is enabled, fetches `https:` URLs and resolves `jsr:`
/// imports. It does not check permissions, so this type is not a sandbox.
pub struct Runtime {
    /// Unique identifier for validating [`LoadedModule`] ownership.
    runtime_id: u64,
    /// The isolate. It is an `Option` so `Drop` can destroy it before the
    /// drivers are stopped; it is `None` only while dropping.
    js: Option<JsRuntime>,
    /// Execution mode guard separating single-shot `run_*` and session `load_*`/`call_*`.
    lifecycle: LifecycleState,
    /// Specifiers already loaded in session mode (`load_file` / `load_source`).
    loaded_specifiers: HashSet<String>,
    /// Process exit state populated when `node:process` sets `exitCode` or calls `exit()`.
    exit_state: Rc<RefCell<ProcessExitState>>,
    /// Captured JS function registry shared with `OpState` and the V8 isolate slot.
    callbacks: SharedHostCallbackRegistry,
    /// Active value marshaling resource bounds.
    marshal_limits: HostMarshalLimits,
    /// Set to `true` when V8's near-heap-limit callback terminates execution.
    oom_flag: Arc<AtomicBool>,
    /// The remote client, when [`Runtime::with_remote`] enabled HTTPS loading.
    /// The loader holds a clone; entry loading uses this copy so both paths
    /// apply the same limits.
    remote: Option<RemoteClient>,
    /// Module URLs whose queries must be redacted from generated V8
    /// diagnostics. It is shared with the loader's remote client.
    redactions: Option<Redactions>,
    /// The file module loader, kept so a remote entry can be handed to it
    /// before loading starts. It is `None` for the crate's test-only JSR
    /// runtime, which installs a different loader.
    loader: Option<Rc<FileModuleLoader>>,
    /// Services V8's delayed foreground tasks (GC memory-reducer work and other
    /// timer tasks) and supplies the bounded blocking pool for asynchronous
    /// hashing. deno_core records the Tokio handle that is current when the
    /// isolate is created and aborts the process when a delayed task is posted
    /// without one, so `new` enters this runtime while creating the isolate and
    /// keeps it alive. It has one worker thread, which is enough to honor delays
    /// while the isolate itself is advanced on the owning thread.
    ///
    /// It is an `Option` so `Drop` can shut it down without blocking; see the
    /// `Drop` implementation.
    driver: Option<tokio::runtime::Runtime>,
    /// A current-thread runtime that drives the isolate for
    /// [`Runtime::run_file`] and hosts deno_core's async-op driver.
    ///
    /// deno_core spawns the op driver with `deno_unsync::spawn`, which requires
    /// a current-thread Tokio runtime. Driving the isolate inside this runtime
    /// keeps the isolate, the op futures, and their non-`Send` state on one
    /// thread. [`Runtime::run_file_async`] uses the caller's executor instead;
    /// see that method's documentation for the asynchronous-hashing condition.
    ops: Option<tokio::runtime::Runtime>,
    /// Worker-only cancellation signal raced against the event loop.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_termination: Option<WorkerTermination>,
    /// Optional name-substring filter passed to the host test-runner call.
    test_filter: Option<String>,
}

/// Cumulative counts from the `test` built-in in one runtime.
///
/// `total` counts executed tests, including pending ones. `passed`, `failed`,
/// `pending`, and `skipped` partition it. `unhandled` is separate: it counts unhandled
/// Promise rejections observed while the test module was active. A run is
/// successful only when [`TestReport::all_passed`] is true, which requires no
/// failure, no pending test, and no unhandled rejection.
///
/// The counts are cumulative across explicit `run()` calls and the host's
/// final call, so catching a failure from `run()` cannot hide it from the host.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TestReport {
    /// Tests executed so far, including pending tests.
    pub total: u32,
    /// Tests that returned without throwing or rejecting.
    pub passed: u32,
    /// Tests that threw, rejected, timed out, or returned an unsupported value.
    pub failed: u32,
    /// Tests registered without a callback.
    pub pending: u32,
    /// Managed Node tests that were skipped, filtered, or marked todo.
    pub skipped: u32,
    /// Unhandled Promise rejections observed while the test module was active.
    pub unhandled: u32,
    /// 1 when unhandled-rejection tracking overflowed and the exact count is
    /// unavailable. This is a failure and is not added to [`Self::unhandled`].
    pub unhandled_overflow: u32,
    /// 1 when the event loop still reported pending work after the bounded
    /// settle window, otherwise 0. An unsettled verdict is a failure.
    pub unsettled: u32,
    /// One summary line per failure, in execution order.
    pub failures: Vec<String>,
}

impl TestReport {
    /// True when no test failed, none is pending, no rejection was unhandled,
    /// and no event-loop work was left unsettled.
    pub fn all_passed(&self) -> bool {
        self.failed == 0
            && self.pending == 0
            && self.unhandled == 0
            && self.unhandled_overflow == 0
            && self.unsettled == 0
    }
}

/// Configuration for constructing a [`Runtime`].
///
/// Defaults to local-only module loading with no import-map or workspace
/// resolver, no implicit `vael.jsonc` discovery, and `node-compat` enabled
/// (when compiled with the `node-compat` Cargo feature).
#[derive(Clone, Debug)]
pub struct RuntimeOptions {
    script_argv: Option<Vec<String>>,
    exec_argv: Option<Vec<String>>,
    remote: Option<RemoteOptions>,
    import_resolver: Option<ImportResolver>,
    #[cfg(feature = "npm")]
    npm: NpmOptions,
    node_compat: bool,
    #[cfg(feature = "node-compat")]
    sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
    allow_native: bool,
    allow_ffi: Option<bool>,
    node_globals: bool,
    #[cfg(feature = "npm")]
    npm_cjs: bool,
    bare_node_specifiers: bool,
    #[cfg(not(target_arch = "wasm32"))]
    local_cjs_root: Option<std::path::PathBuf>,
    host_modules: Vec<HostModule>,
    marshal_limits: HostMarshalLimits,
    stdout: Option<OutputSink>,
    stdin: Option<vaeljs_builtins::stdio::Stdin>,
    stderr: Option<OutputSink>,
    force_tty: Option<bool>,
    memory_limit: Option<usize>,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_host: bool,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_entry_policy: vaeljs_node_core::worker_threads::WorkerEntryPolicy,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_termination: Option<WorkerTermination>,
    blocked_builtins: Vec<String>,
    telemetry_provider_lock: bool,
    telemetry_sink: Option<crate::builtins::TelemetrySink>,
    test_filter: Option<String>,
    permissions: std::sync::Arc<vaeljs_module_policy::permissions::PermissionEngine>,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self {
            remote: None,
            import_resolver: None,
            #[cfg(feature = "npm")]
            npm: NpmOptions::default(),
            node_compat: true,
            #[cfg(feature = "node-compat")]
            sea_assets: None,
            allow_native: false,
            allow_ffi: None,
            node_globals: false,
            script_argv: None,
            exec_argv: None,
            #[cfg(feature = "npm")]
            npm_cjs: true,
            bare_node_specifiers: false,
            #[cfg(not(target_arch = "wasm32"))]
            local_cjs_root: None,
            host_modules: Vec::new(),
            marshal_limits: HostMarshalLimits::default(),
            stdout: None,
            stdin: None,
            stderr: None,
            force_tty: None,
            memory_limit: None,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_host: true,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_entry_policy: default_worker_entry_policy(),
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_termination: None,
            blocked_builtins: Vec::new(),
            telemetry_provider_lock: false,
            telemetry_sink: None,
            test_filter: None,
            permissions: std::sync::Arc::new(
                vaeljs_module_policy::permissions::PermissionEngine::allow_all(),
            ),
        }
    }
}

/// Native addon access is a local-only grant. Remote `https:`, `jsr:`, `gh:`,
/// and `npm:` code must never reach `process.dlopen`, so the library API
/// enforces the same rule the CLI does.
fn validate_allow_native_remote(options: &RuntimeOptions) -> Result<(), Error> {
    if options.allow_native && options.remote.is_some() {
        return Err(Error::NativeBuiltins(
            "ERR_NATIVE_DENIED: --allow-native requires local-only loading".to_owned(),
        ));
    }
    Ok(())
}

impl RuntimeOptions {
    /// Authorize trusted local native addons with full process privileges.
    /// Off by default. Has no effect on workers or a build without the
    /// `native-addons` feature (which reports `ERR_NATIVE_NOT_BUILT`).
    ///
    /// Native access cannot be combined with [`Self::with_remote`]: remote
    /// modules must never reach `process.dlopen`. [`Runtime::with_options`]
    /// rejects that combination with `ERR_NATIVE_DENIED`.
    #[must_use = "RuntimeOptions is a builder; use the returned value"]
    pub fn with_allow_native(mut self, allowed: bool) -> Self {
        self.allow_native = allowed;
        self
    }

    /// Sets the runtime permission engine checked by the Rust `env`/`fs`
    /// adapters on both the `vael:*` and `node:*` surfaces and exposed to
    /// guests as the frozen `Vael.permissions` facade.
    ///
    /// The default is a sealed `allow_all` engine (the zero-overhead
    /// unrestricted fast path). Passing a scoped engine enables checked
    /// dispatch; the engine is locked before guest evaluation. The same
    /// `Arc` is propagated to `node:worker_threads` children, so a child
    /// can never widen rights beyond its parent and a parent revocation
    /// narrows live children immediately.
    #[must_use = "RuntimeOptions is a builder; use the returned value"]
    pub fn with_permissions(
        mut self,
        engine: vaeljs_module_policy::permissions::PermissionEngine,
    ) -> Self {
        self.permissions = std::sync::Arc::new(engine);
        self
    }

    /// Sets the runtime permission engine from a shared `Arc`, for sharing
    /// one engine across runtimes and `node:worker_threads` children.
    #[must_use = "RuntimeOptions is a builder; use the returned value"]
    pub fn with_permissions_arc(
        mut self,
        engine: std::sync::Arc<vaeljs_module_policy::permissions::PermissionEngine>,
    ) -> Self {
        self.permissions = engine;
        self
    }

    /// Returns the shared permission engine for this runtime.
    #[must_use]
    pub fn permissions(
        &self,
    ) -> std::sync::Arc<vaeljs_module_policy::permissions::PermissionEngine> {
        std::sync::Arc::clone(&self.permissions)
    }

    /// Authorizes native `node:ffi` calls.
    ///
    /// Native FFI is enabled by default for local-only runtimes and denied when
    /// remote module loading is configured (remote code must not receive a
    /// native C ABI capability without an explicit grant). Passing `false`
    /// makes every `node:ffi` entry point throw `ERR_ACCESS_DENIED`; passing
    /// `true` restores the capability for a runtime that also loads remote
    /// modules. This is a runtime capability decision, not a sandbox.
    #[must_use = "RuntimeOptions is a builder; use the returned value"]
    pub fn with_allow_ffi(mut self, allowed: bool) -> Self {
        self.allow_ffi = Some(allowed);
        self
    }

    /// Creates default options: local-only loading with no import resolver and
    /// `node:*` compatibility modules enabled (when compiled with `node-compat`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Enables remote `https:`, `gh:`/`github:`, and `jsr:` module loading
    /// with the given limits and cache settings.
    pub fn with_remote(mut self, options: RemoteOptions) -> Self {
        self.remote = Some(options);
        self
    }

    /// Installs a `vael.jsonc` [`ImportResolver`] for local `file:` modules.
    ///
    /// Remote (`https:` and `jsr:`) referrers never consult the project import
    /// resolver, and remote targets in `imports` still require
    /// [`RuntimeOptions::with_remote`].
    pub fn with_import_resolver(mut self, resolver: ImportResolver) -> Self {
        self.import_resolver = Some(resolver);
        self
    }

    /// Configures `npm:` and `package.json` module resolution.
    #[cfg(feature = "npm")]
    pub fn with_npm(mut self, options: NpmOptions) -> Self {
        self.npm = options;
        self
    }

    /// Disables `npm:` and `package.json` module resolution at runtime.
    #[cfg(feature = "npm")]
    pub fn without_npm(mut self) -> Self {
        self.npm = self.npm.with_enabled(false);
        self
    }

    /// Refuses npm resolution not already pinned in `vael.lock`.
    #[cfg(feature = "npm")]
    pub fn with_frozen_lockfile(mut self, frozen: bool) -> Self {
        self.npm = self.npm.with_frozen_lockfile(frozen);
        self
    }

    /// Auto-installs missing required npm `peerDependencies` when
    /// `true` (the default); `false` (`--no-peer`) fails closed on a
    /// missing required peer.
    #[cfg(feature = "npm")]
    pub fn with_auto_install_peers(mut self, enabled: bool) -> Self {
        self.npm = self.npm.with_auto_install_peers(enabled);
        self
    }

    /// Refuses network fetches for npm packages, serving strictly from `CasStore`.
    #[cfg(feature = "npm")]
    pub fn with_offline(mut self, offline: bool) -> Self {
        self.npm = self.npm.with_offline(offline);
        self
    }

    /// Overrides the `CasStore` root directory used for npm packages.
    #[cfg(feature = "npm")]
    pub fn with_npm_cache_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.npm = self.npm.with_cache_dir(dir);
        self
    }

    /// Uses a fixed 64-entry npm package metadata cache for saturation tests.
    #[cfg(all(
        test,
        feature = "npm",
        feature = "node-compat",
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn with_small_package_meta_cache_for_tests(mut self) -> Self {
        self.npm = self.npm.with_small_package_meta_cache_for_tests();
        self
    }

    /// Enables or disables canonical `node:*` compatibility modules at runtime.
    ///
    /// Has no effect when compiled without the `node-compat` Cargo feature.
    pub fn with_node_compat(mut self, enabled: bool) -> Self {
        self.node_compat = enabled;
        self
    }

    /// Injects a bounded, read-only single-executable application asset
    /// bundle exposed through `node:sea`.
    ///
    /// The bundle is built with [`vaeljs_node_core::sea::SeaAssets`], which
    /// validates key and byte caps at insertion time. When unset, `node:sea`
    /// reports `isSea() === false` and the asset getters throw
    /// `ERR_NOT_IN_SINGLE_EXECUTABLE_APPLICATION`. Asset bytes are copied into
    /// fresh `ArrayBuffer`/`Blob` values on every read, so guest mutation never
    /// changes the injected bundle.
    ///
    /// Has no effect when compiled without the `node-compat` Cargo feature.
    #[cfg(feature = "node-compat")]
    #[must_use]
    pub fn with_sea_assets(mut self, assets: vaeljs_node_core::sea::SeaAssets) -> Self {
        self.sea_assets = Some(Arc::new(assets));
        self
    }

    /// Worker-inheritance form of [`Self::with_sea_assets`]: shares the
    /// parent runtime's bundle by refcount instead of cloning it.
    #[cfg(feature = "node-compat")]
    #[must_use]
    pub(crate) fn with_sea_assets_arc(
        mut self,
        assets: Arc<vaeljs_node_core::sea::SeaAssets>,
    ) -> Self {
        self.sea_assets = Some(assets);
        self
    }

    /// Enables or disables opt-in Node.js globals on `globalThis`.
    ///
    /// Defaults to `false`. When `false`, this runtime does not evaluate the
    /// shared installer and leaves `globalThis` untouched: `Buffer`, `process`,
    /// timers, `URL`, `TextEncoder`, `crypto`, `performance`, streams, and the
    /// WHATWG event/abort constructors stay absent.
    ///
    /// When `true` and `node-compat` is enabled, the shared installer runs before
    /// user code and before `npm:` CommonJS or the entry module is evaluated.
    /// The flag is a no-op — it does not crash and does not leak helpers — when
    /// `node-compat` is disabled, when this crate was compiled without the
    /// `node-compat` feature, or on `wasm32`.
    ///
    /// The installed `EventTarget` accepts at most 1024 listeners and rejects
    /// event type names longer than 1024 characters, both with `TypeError`.
    /// These bounds are intentional and are not Node's limits.
    #[must_use]
    pub fn with_node_globals(mut self, enabled: bool) -> Self {
        self.node_globals = enabled;
        self
    }

    /// Overrides the script argument vector exposed by process introspection.
    pub fn with_script_argv(mut self, argv: Vec<String>) -> Self {
        self.script_argv = Some(argv);
        self
    }

    /// Overrides the `process.execArgv` vector exposed by process
    /// introspection (NWT-02). Workers inherit the parent runtime's
    /// exec argv followed by their own `options.execArgv`.
    pub fn with_exec_argv(mut self, argv: Vec<String>) -> Self {
        self.exec_argv = Some(argv);
        self
    }

    /// Enables or disables CommonJS evaluation inside `npm:`.
    ///
    /// Defaults to `true` when the `npm` feature is enabled. `false` restores
    /// the historical ESM-only package errors. This does not allow user-script
    /// CommonJS.
    #[cfg(feature = "npm")]
    #[must_use]
    pub fn with_npm_cjs(mut self, enabled: bool) -> Self {
        self.npm_cjs = enabled;
        self
    }

    /// When `true` and `node-compat` is enabled, local `file:` modules may
    /// resolve bare shipped Node builtin names such as `"fs"` to `node:fs`.
    ///
    /// Defaults to `false`. This is the Phase 2b embedder hook for bundled
    /// GitHub Actions, not a CLI default.
    #[must_use]
    pub fn with_bare_node_specifiers(mut self, enabled: bool) -> Self {
        self.bare_node_specifiers = enabled;
        self
    }

    /// Opts in to confined local CommonJS execution strictly inside `dir`.
    ///
    /// Defaults to `None`. User scripts stay ESM. `run_cjs_file` and
    /// `createRequire` for paths inside `dir` use the shared CommonJS runtime.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_local_cjs_root(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.local_cjs_root = Some(dir.into());
        self
    }

    /// Like [`Self::with_local_cjs_root`], but keeps an explicitly configured
    /// root when one is already set.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_local_cjs_root_if_unset(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        if self.local_cjs_root.is_none() {
            self.local_cjs_root = Some(dir.into());
        }
        self
    }

    /// Registers an embedder [`HostModule`] to expose to JavaScript modules.
    ///
    /// Validated during [`Runtime::with_options`]; collisions with active
    /// built-ins fail unless [`HostModule::allow_override_builtin`]`(true)` is set.
    #[must_use]
    pub fn with_host_module(mut self, module: HostModule) -> Self {
        self.host_modules.push(module);
        self
    }

    /// Registers multiple embedder [`HostModule`]s from an iterator.
    #[must_use]
    pub fn with_host_modules<I>(mut self, modules: I) -> Self
    where
        I: IntoIterator<Item = HostModule>,
    {
        self.host_modules.extend(modules);
        self
    }

    /// Sets [`HostMarshalLimits`] enforced across the JS <-> Rust [`HostValue`] boundary.
    #[must_use]
    pub fn with_marshal_limits(mut self, limits: HostMarshalLimits) -> Self {
        self.marshal_limits = limits;
        self
    }

    /// Redirects standard output from `console`, `Deno.core.print`, `vael:test`,
    /// `vael:fmt`, `vael:stdio`, and `node:process` to `writer`.
    #[must_use]
    pub fn with_stdout<W: io::Write + Send + 'static>(mut self, writer: Arc<Mutex<W>>) -> Self {
        self.stdout = Some(OutputSink::new(writer));
        self
    }

    /// Redirects standard error from `console`, `Deno.core.print`, `vael:test`,
    /// `vael:stdio`, and `node:process` to `writer`.
    #[must_use]
    pub fn with_stderr<W: io::Write + Send + 'static>(mut self, writer: Arc<Mutex<W>>) -> Self {
        self.stderr = Some(OutputSink::new(writer));
        self
    }

    /// Restricts `run_tests` to tests whose name contains `filter`.
    #[must_use = "RuntimeOptions is a builder; use the returned value"]
    pub fn with_test_filter(mut self, filter: impl Into<String>) -> Self {
        self.test_filter = Some(filter.into());
        self
    }

    /// Installs already-cloned host output sinks (used to propagate a parent
    /// runtime's `vael:stdio`/console sinks into a worker runtime).
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) fn with_output_sinks(
        mut self,
        stdout: Option<OutputSink>,
        stderr: Option<OutputSink>,
    ) -> Self {
        if stdout.is_some() {
            self.stdout = stdout;
        }
        if stderr.is_some() {
            self.stderr = stderr;
        }
        self
    }

    /// Supplies a blocking reader to `vael:stdio`. Defaults to unavailable.
    /// Closing the JS wrapper does not close the reader or propagate it to workers.
    #[must_use]
    pub fn with_stdin<R: io::Read + Send + 'static>(mut self, reader: Arc<Mutex<R>>) -> Self {
        self.stdin = Some(vaeljs_builtins::stdio::Stdin::new(reader));
        self
    }

    /// Supplies the real process stdin as the `vael:stdio` reader,
    /// preserving terminal detection for `node:tty` / `process.stdin`.
    #[must_use]
    pub fn with_stdin_from_stdin(mut self) -> Self {
        self.stdin = Some(vaeljs_builtins::stdio::Stdin::from_stdin());
        self
    }

    /// Locks the `vael:log`/`vael:trace`/`vael:metrics` default providers
    /// against replacement from JavaScript (`setDefaultProvider` and kin then
    /// throw `TelemetryError` with code `VAEL_TELEMETRY_PROVIDER_LOCKED`).
    /// Embedders use this when the host owns the telemetry pipeline, so an
    /// untrusted script cannot mute or intercept host logging. The library
    /// itself never installs a global Rust `tracing` subscriber.
    #[must_use]
    pub fn with_telemetry_provider_lock(mut self, locked: bool) -> Self {
        self.telemetry_provider_lock = locked;
        self
    }

    /// Configures a host-owned telemetry event sink invoked with
    /// `(level, target, message)` for JavaScript telemetry records.
    ///
    /// Combine with [`Self::with_telemetry_provider_lock`] when the host owns
    /// the telemetry pipeline and wants to prevent untrusted scripts from
    /// replacing or muting default providers. Never installs a global Rust
    /// `tracing` subscriber.
    #[must_use]
    pub fn with_telemetry_sink<F>(mut self, sink: F) -> Self
    where
        F: Fn(&str, &str, &str) + Send + Sync + 'static,
    {
        self.telemetry_sink = Some(crate::builtins::TelemetrySink::new(sink));
        self
    }

    /// Overrides TTY detection (`isStdoutTty` / `node:tty` `isatty`) across
    /// `vael:ansi`, `node:process`, and `node:tty`.
    ///
    /// When unset and a custom stdout/stderr sink is configured, TTY detection
    /// defaults to `false`.
    #[must_use]
    pub fn with_force_tty(mut self, is_tty: bool) -> Self {
        self.force_tty = Some(is_tty);
        self
    }

    /// Sets an upper bound (in bytes) on V8's managed JS heap (`heap_limits`)
    /// with non-aborting OOM termination returning [`Error::MemoryLimitExceeded`].
    ///
    /// Values below 8 MiB are clamped up to 8 MiB so V8 startup snapshots and
    /// built-in extensions can initialize. This bounds V8's managed JS heap
    /// (not arbitrary Rust allocations inside host ops, and a single monolithic
    /// JS allocation significantly larger than `bytes + 4 MiB` may still hit
    /// V8's internal OOM handler before the near-heap-limit callback fires).
    #[must_use]
    pub fn with_memory_limit(mut self, bytes: usize) -> Self {
        self.memory_limit = Some(bytes);
        self
    }

    /// Enables the V8 `node:worker_threads` worker host bridge.
    ///
    /// When enabled, `node:worker_threads` exports a `Worker` that starts a
    /// fresh [`Runtime`] on its own OS thread, and a runtime running inside such
    /// a worker exposes `isMainThread === false`, its own `threadId`, the
    /// spawn-time `workerData`, and a host-backed `parentPort`.
    ///
    /// The default is `true` for the `vjs` engine, matching Node: `Worker`
    /// starts a real OS thread. Disable it with `with_worker_host(false)` to
    /// keep the shared in-isolate Phase 1A transport and its
    /// `ERR_NOT_IMPLEMENTED` `Worker`. Worker runtimes always inherit the
    /// parent's value, so a disabled parent cannot widen a child.
    ///
    /// This is a runtime capability, not a sandbox: an enabled host starts
    /// threads with the process's authority. Worker entrypoints are classified
    /// with [`vaeljs_node_core::worker_threads::resolve_worker_entry`] under the
    /// inherited [`RuntimeOptions::with_worker_entry_policy`], and `SHARE_ENV`
    /// is rejected.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn with_worker_host(mut self, enabled: bool) -> Self {
        self.worker_host = enabled;
        self
    }

    /// Returns whether the V8 worker host bridge is enabled.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn worker_host_enabled(&self) -> bool {
        self.worker_host
    }

    /// Restricts the transport a `Worker` entrypoint may use.
    ///
    /// The policy is inherited by every nested worker; a worker can never widen
    /// it. The default permits inline `eval`, local paths, `file:` URLs, and
    /// `data:` URLs, matching the unrestricted parent. This controls worker
    /// *entrypoints*, not the `vael:fs` calls the worker's own code makes.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn with_worker_entry_policy(
        mut self,
        policy: vaeljs_node_core::worker_threads::WorkerEntryPolicy,
    ) -> Self {
        self.worker_entry_policy = policy;
        self
    }

    /// Returns the worker entrypoint policy this runtime delegates to workers.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn worker_entry_policy(&self) -> vaeljs_node_core::worker_threads::WorkerEntryPolicy {
        self.worker_entry_policy
    }

    /// Installs the worker cancellation signal raced against the event loop.
    ///
    /// Used by the V8 worker bridge; not part of the stable embedding API.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) fn with_worker_termination(mut self, termination: WorkerTermination) -> Self {
        self.worker_termination = Some(termination);
        self
    }

    /// Blocks the given canonical built-in specifiers (for example
    /// `node:ffi`, `node:fs`, or `vael:crypto`) for ESM import, CommonJS
    /// `require`, `process.getBuiltinModule`, and `Vael.getBuiltInModule`.
    ///
    /// This replaces any previously configured blocked list rather than
    /// extending it; pass an empty vector to clear the list. Blocking
    /// `node:util` also blocks its legacy `node:sys` alias. Loader imports,
    /// `process.getBuiltinModule`, and lazy internal lookups fail closed
    /// instead of bypassing the block.
    #[must_use]
    pub fn with_blocked_builtins(mut self, blocked: Vec<String>) -> Self {
        self.blocked_builtins = blocked;
        self
    }
}

/// Default worker entrypoint transport: inline source, local paths, `file:`,
/// and `data:` URLs. Remote and `npm:` stay denied.
#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
fn default_worker_entry_policy() -> vaeljs_node_core::worker_threads::WorkerEntryPolicy {
    vaeljs_node_core::worker_threads::WorkerEntryPolicy {
        allow_eval: true,
        allow_file: true,
        allow_file_url: true,
        allow_data_url: true,
        ..vaeljs_node_core::worker_threads::WorkerEntryPolicy::deny_all()
    }
}

pub(crate) struct ScriptArgv(pub Vec<String>);

#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) struct ScriptExecArgv(pub Vec<String>);

// Under `node-compat` the worker bridge defaults on, which a derive cannot
// express. Every other feature combination has only plain-default fields, so
// derive there and keep the manual impl behind the same cfg that adds the
// worker fields.
#[cfg_attr(
    not(all(feature = "node-compat", not(target_arch = "wasm32"))),
    derive(Default)
)]
struct HostRuntimeConfig {
    #[cfg(feature = "native-addons")]
    allow_native: bool,
    #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
    ffi_allowed: bool,
    /// Directory that confines `process.dlopen`, mirroring the confined
    /// CommonJS root. Only consumed by the native-addons extension.
    #[cfg(feature = "native-addons")]
    local_cjs_root: Option<std::path::PathBuf>,
    script_argv: Option<Vec<String>>,
    exec_argv: Option<Vec<String>>,
    #[cfg(feature = "node-compat")]
    sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
    host_modules: Vec<HostModule>,
    marshal_limits: HostMarshalLimits,
    io_sinks: HostIoSinks,
    stdin: Option<vaeljs_builtins::stdio::Stdin>,
    memory_limit: Option<usize>,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_host: bool,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_entry_policy: vaeljs_node_core::worker_threads::WorkerEntryPolicy,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_termination: Option<WorkerTermination>,
    blocked_builtins: Vec<String>,
    telemetry_provider_lock: bool,
    telemetry_sink: Option<crate::builtins::TelemetrySink>,
    test_filter: Option<String>,
    permissions: std::sync::Arc<vaeljs_module_policy::permissions::PermissionEngine>,
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
impl Default for HostRuntimeConfig {
    fn default() -> Self {
        Self {
            #[cfg(feature = "native-addons")]
            allow_native: false,
            #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
            ffi_allowed: true,
            #[cfg(feature = "native-addons")]
            local_cjs_root: None,
            host_modules: Vec::new(),
            script_argv: None,
            exec_argv: None,
            #[cfg(feature = "node-compat")]
            sea_assets: None,
            marshal_limits: HostMarshalLimits::default(),
            io_sinks: HostIoSinks::default(),
            stdin: None,
            memory_limit: None,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_host: true,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_entry_policy: default_worker_entry_policy(),
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_termination: None,
            blocked_builtins: Vec::new(),
            telemetry_provider_lock: false,
            telemetry_sink: None,
            test_filter: None,
            permissions: std::sync::Arc::new(
                vaeljs_module_policy::permissions::PermissionEngine::allow_all(),
            ),
        }
    }
}

impl Runtime {
    /// Creates a runtime and installs the console and built-in module shims.
    ///
    /// The runtime has one realm. The core built-in modules (`age`, `assert`,
    /// `chars`, `console`, `cron`, `crypto`, `fs`, `fs/acl`, `os`, `os/dirs`,
    /// `path`, `slices`, `ssh`, `stdio`, `strings`, `test`, `uuid`) plus
    /// enabled feature modules (`ansi`, `archive`, `db`, `exec`, `fetch`,
    /// `fmt`, `http`, `template`, and `node:*` compatibility modules) are cached
    /// in that realm, and only their canonical `vael:`/`node:` import
    /// specifiers resolve to them; a bare name such as `age` is not a built-in
    /// module specifier. A new `Runtime` creates a new realm, new functions,
    /// and new module instances. The global `Vael` reports `engine` `"vael"`,
    /// and `Vael.getBuiltInModulesList` returns one frozen array of the
    /// canonical `vael:` specifiers in registration order. Native Rust ops are
    /// registered in that realm before user code runs; `chars` and `strings` are
    /// native Rust modules with no ECMAScript source, `slices` and `test` are
    /// plain ECMAScript, and `assert` calls one private Promise-observation host
    /// op. The `cron` ops take the runtime's own Tokio timer and resource table,
    /// so an undisposed job keeps the event loop alive. The `console` module's
    /// object is the console object the runtime installed: its default export's
    /// value is that object, and its named exports are that object's method
    /// values when the module is evaluated. Importing it shares function
    /// identity and stream behaviour at that point, and does not follow a
    /// replacement of the whole global property.
    ///
    /// This creates the V8 isolate inside a Tokio driver runtime with one worker
    /// thread, which stays alive for the life of the `Runtime` and services V8's
    /// delayed foreground tasks. That is required: without a Tokio handle, V8's
    /// delayed GC tasks abort the process. It also creates a current-thread
    /// runtime for [`Runtime::run_file`] and deno_core's async-op driver. Neither
    /// runtime depends on whether the caller is inside Tokio.
    ///
    /// Fails if a runtime cannot be started, or if a shim cannot be installed,
    /// which indicates a broken embedded script. V8 creates its isolate on a
    /// single thread; create one `Runtime` per thread and per entry module.
    pub fn new() -> Result<Self, Error> {
        Self::with_shims(
            deno_core::ModuleCodeString::from_static(console_shim()),
            deno_core::ModuleCodeString::from_static(vael_shim()),
        )
    }

    /// Creates a runtime that can also load modules from `https:` URLs.
    ///
    /// This is the explicit opt-in for remote loading. [`Runtime::new`] never
    /// performs a network request, and a URL entry or HTTPS import there fails
    /// with [`Error::RemoteDisabled`] or [`Error::Core`]. The returned runtime
    /// accepts an HTTPS entry through [`Runtime::run_url`] or
    /// [`Runtime::run_url_async`], and any running module may import an
    /// absolute `https:` URL. Relative imports inside a remote module resolve
    /// against that module's URL and therefore stay remote.
    ///
    /// An entry URL must be `https:` or a GitHub `gh:`/`github:` specifier. A
    /// module's imports may additionally be relative references inside a
    /// remote module and `jsr:` imports (see below). A GitHub specifier is
    /// normalized to one credential-free
    /// `https://raw.githubusercontent.com/owner/repo/ref/path` URL before it is
    /// fetched, so it has the same limits, redirect policy, cache, and module
    /// identity as that HTTPS URL. `http:`, `data:`, `blob:`, and `file:` are
    /// not remote transports, and a remote module cannot import `file:`.
    ///
    /// This opt-in also enables `jsr:@scope/name[@constraint][/subpath]`
    /// imports. They resolve through the public JSR registry: package metadata
    /// selects an exact version, version metadata resolves the entrypoint, and
    /// each file's length and SHA-256 are verified against the version manifest
    /// before it reaches TypeScript stripping or V8. That proves consistency
    /// with the retrieved metadata, not publisher identity, and the cache is
    /// mutable local state rather than an authentication boundary. Metadata and
    /// files use this runtime's HTTPS client, redirect policy, deadlines,
    /// request/byte budgets, and user cache. Resolution is synchronous, so the
    /// first request for a package or version blocks the isolate thread. A
    /// direct `https://jsr.io/...` import from a local or ordinary remote module
    /// is an ordinary HTTPS module, not a `jsr:` import; an explicit jsr.io URL
    /// imported inside a JSR graph is verified against the manifest. If the same
    /// canonical URL is already pending from a `jsr:` resolution (including a
    /// bare `import.meta.resolve` or a failed verified load), a later direct
    /// load of that URL takes the verified path because the original specifier
    /// is not recoverable at load time; that is conservative verification, not
    /// a bypass. There is no
    /// lockfile, publisher signature, dist-tag, private registry, `npm:`,
    /// `node:`, or import-map support.
    ///
    /// Redirects are followed one hop at a time: the target must be
    /// credential-free HTTPS and within `options.max_redirects`; a downgrade to
    /// HTTP or another scheme is refused before the target is requested.
    /// Cross-origin HTTPS redirects are allowed because no cookie,
    /// authorization header, or referrer is sent.
    ///
    /// When a fetch follows redirects, the module map registers the module
    /// under the final URL and aliases the requested URL to it, as a browser
    /// does. `import.meta.url` is the final URL, relative imports resolve
    /// against it, and a later import of either spelling reaches the same
    /// instance. Two URLs that differ only by query are two modules.
    ///
    /// The transport is the blocking `ureq` client over `rustls` with the
    /// bundled Mozilla root store. It sends no ambient credentials, does not
    /// read proxy settings from the environment, and does not accept a URL with
    /// a username or password. Idle connection pooling is disabled so ureq cannot
    /// hide a retry of a request whose reused connection was closed. Downloaded
    /// modules are cached in one
    /// user-profile package cache, `$XDG_CACHE_HOME/vaeljs/packages` or
    /// `$HOME/.cache/vaeljs/packages`, keyed by the SHA-256 of the canonical URL
    /// including its query. A fresh `Cache-Control: max-age` entry is reused;
    /// freshness includes the upstream `Age` and `Date`; a stale entry is
    /// revalidated with `If-None-Match` and `If-Modified-Since`; `no-store` does
    /// not store the body and leaves an absent-entry tombstone. Writes are atomic
    /// and concurrent processes cannot publish a
    /// partial body. Each entry records and verifies the body length and SHA-256
    /// digest, so corruption is a cache miss. A per-key lock and persistent
    /// monotonic revision files make a `200` lose to a newer entry or no-store
    /// tombstone, make a `304` use its request revision and not a later
    /// completion token, and compare a representation (validator plus actual
    /// body digest) separately from publication revisions, so a newer `304` for
    /// the same bytes can supersede an older one while a weak ETag shared by
    /// different bytes cannot. A newer `304` merges only headers it actually
    /// supplied into the current representation, so it cannot undo an earlier
    /// `no-cache` by omitting Cache-Control. A `304` without usable Date/Age
    /// derives age from the current entry under the lock. Ordering is independent of the wall
    /// clock. Lock waits are capped at 250 ms and the remaining fetch deadline.
    /// With a longer deadline an unavailable lock skips the cache operation and
    /// the fetch continues to the network; with a deadline at or below the cap,
    /// the lock may consume it and the fetch times out before transport. There is
    /// no signature or content-addressed store: the
    /// cache is not integrity protection against someone who can write it and
    /// pins no version. See [`RemoteOptions`] to change the directory or disable
    /// it.
    ///
    /// One runtime's remote graph is bounded by per-module body, aggregate
    /// byte, and module-count limits. A module and its bytes are admitted before
    /// the network or cache is consulted, a body is read only up to the
    /// remaining aggregate allowance, and a rejected module is neither fetched
    /// nor published to the cache. Each distinct requested URL consumes one
    /// module slot even when its fetch fails; retrying the same URL reuses that
    /// slot but repeats the I/O. A separate request limit counts every network
    /// request, including retries and redirect hops. A failed entry preflight
    /// refunds module, byte, and redaction charges but not the request already
    /// spent; create a new `Runtime` for a fresh request budget. The deadline is
    /// per module, not for the whole wall-clock execution of a program. These are
    /// resource bounds, not a sandbox or a CPU or V8 heap bound.
    ///
    /// Generated V8 errors redact known remote module URLs from frame locations
    /// and only from messages whose name and prefix match a generated
    /// diagnostic. Module identity and `import.meta.url` are unchanged, and a
    /// script-supplied exception message, including text shaped like "Cannot
    /// find module" or ` at <URL>:`, and a custom stack are preserved, so a
    /// program can still expose a URL it puts in its own error. A user-thrown
    /// `SyntaxError`/`TypeError` that exactly copies a generated prefix and
    /// location shape is indistinguishable from V8's text and may be redacted.
    /// Do not treat a module specifier as secret storage.
    ///
    /// Remote loading is not SSRF protection: there is no host allowlist,
    /// private-address rejection, or DNS pinning, so the program can fetch any
    /// HTTPS URL the process's network allows. Remote code runs with the same
    /// authority as local code; this is not a sandbox.
    ///
    /// The fetch and its limits are applied synchronously on the isolate thread
    /// when the entry future is polled or an imported module is loaded.
    /// Cancelling [`Runtime::run_url_async`] before its first poll performs no
    /// I/O and leaves the runtime unused; a fetch already in progress cannot be
    /// interrupted, and cancelling after loading starts leaves the runtime
    /// consumed.
    pub fn with_remote(options: RemoteOptions) -> Result<Self, Error> {
        Self::with_options(RuntimeOptions::new().with_remote(options))
    }

    /// Creates a local-only runtime with an explicit `vael.jsonc`
    /// [`ImportResolver`].
    ///
    /// [`Runtime::new`] performs zero implicit manifest discovery. Embedders
    /// opt in by depending on `vaeljs-manifest`, calling
    /// `vaeljs_manifest::discover_manifest` (plus `Workspace::load` when
    /// `workspaces` is non-empty), and passing `ImportResolver::from_manifest`
    /// or `ImportResolver::from_workspace` here or via [`Runtime::with_options`].
    /// Remote targets in `imports` (`https:`, `gh:`, `jsr:`) still fail closed
    /// because remote loading is disabled.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use vaeljs_core::{ImportResolver, Runtime};
    /// use vaeljs_manifest::{Workspace, discover_manifest};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// if let Some(found) = discover_manifest(".", None)? {
    ///     let resolver = if found.manifest.workspaces.is_empty() {
    ///         ImportResolver::from_manifest(&found)
    ///     } else {
    ///         let ws = Workspace::load(&found.path)?;
    ///         ImportResolver::from_workspace(&ws, None)?
    ///     };
    ///     Runtime::with_import_resolver(resolver)?.run_file("main.ts")?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn with_import_resolver(resolver: ImportResolver) -> Result<Self, Error> {
        Self::with_options(RuntimeOptions::new().with_import_resolver(resolver))
    }

    /// Creates a runtime configured by [`RuntimeOptions`].
    ///
    /// Combines optional remote loading, an optional `vael.jsonc`
    /// [`ImportResolver`], and npm options without implicit `vael.jsonc` discovery.
    pub fn with_options(options: RuntimeOptions) -> Result<Self, Error> {
        validate_host_modules(&options.host_modules, builtins::active_specifiers())?;
        validate_allow_native_remote(&options)?;
        let remote_cache_dir = options
            .remote
            .as_ref()
            .and_then(|r| r.cache_dir().map(Path::to_path_buf));
        let ffi_allowed = options.allow_ffi.unwrap_or(options.remote.is_none());
        #[cfg(not(all(feature = "node-ffi", not(target_arch = "wasm32"))))]
        let _ = ffi_allowed;
        let remote = options.remote.map(RemoteClient::new);
        let host_config = HostRuntimeConfig {
            #[cfg(feature = "native-addons")]
            allow_native: options.allow_native,
            #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
            ffi_allowed,
            #[cfg(feature = "native-addons")]
            local_cjs_root: {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    options.local_cjs_root.clone()
                }
                #[cfg(target_arch = "wasm32")]
                {
                    None
                }
            },
            script_argv: options.script_argv,
            exec_argv: options.exec_argv,
            #[cfg(feature = "node-compat")]
            sea_assets: options.sea_assets,
            host_modules: options.host_modules,
            marshal_limits: options.marshal_limits,
            stdin: options.stdin,
            io_sinks: HostIoSinks {
                stdout: options.stdout,
                stderr: options.stderr,
                force_tty: options.force_tty,
            },
            memory_limit: options.memory_limit,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_host: options.worker_host,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_entry_policy: options.worker_entry_policy,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_termination: options.worker_termination,
            blocked_builtins: options.blocked_builtins,
            telemetry_provider_lock: options.telemetry_provider_lock,
            telemetry_sink: options.telemetry_sink,
            test_filter: options.test_filter,
            permissions: options.permissions,
        };
        Self::build(
            deno_core::ModuleCodeString::from_static(console_shim()),
            deno_core::ModuleCodeString::from_static(vael_shim()),
            remote,
            remote_cache_dir,
            options.import_resolver,
            #[cfg(feature = "npm")]
            options.npm,
            options.node_compat,
            options.node_globals,
            #[cfg(feature = "npm")]
            options.npm_cjs,
            options.bare_node_specifiers,
            #[cfg(not(target_arch = "wasm32"))]
            options.local_cjs_root,
            host_config,
        )
    }

    /// Creates a runtime over an injected remote transport.
    ///
    /// This exists only with the off-by-default `test-support` feature, so a
    /// test can drive remote loading without a network or a real host. It is not
    /// part of the stable embedding API.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn with_remote_transport<F>(options: RemoteOptions, fetch: F) -> Result<Self, Error>
    where
        F: Fn(
                &str,
                std::time::Duration,
                Option<&str>,
                Option<&str>,
            ) -> Result<vaeljs_remote::TestRemoteResponse, String>
            + Send
            + Sync
            + 'static,
    {
        Self::with_options_and_transport(RuntimeOptions::new().with_remote(options), fetch)
    }

    /// Creates a runtime over an injected remote transport and an
    /// [`ImportResolver`].
    ///
    /// Compiled only with `test-support` for testing manifest `imports` that
    /// target `https:`, `gh:`, or `jsr:` without a real network.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn with_remote_transport_and_resolver<F>(
        options: RemoteOptions,
        resolver: ImportResolver,
        fetch: F,
    ) -> Result<Self, Error>
    where
        F: Fn(
                &str,
                std::time::Duration,
                Option<&str>,
                Option<&str>,
            ) -> Result<vaeljs_remote::TestRemoteResponse, String>
            + Send
            + Sync
            + 'static,
    {
        Self::with_options_and_transport(
            RuntimeOptions::new()
                .with_remote(options)
                .with_import_resolver(resolver),
            fetch,
        )
    }

    /// Creates a runtime configured by [`RuntimeOptions`] over an injected
    /// remote transport (for `test-support` only).
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn with_options_and_transport<F>(options: RuntimeOptions, fetch: F) -> Result<Self, Error>
    where
        F: Fn(
                &str,
                std::time::Duration,
                Option<&str>,
                Option<&str>,
            ) -> Result<vaeljs_remote::TestRemoteResponse, String>
            + Send
            + Sync
            + 'static,
    {
        let transport = vaeljs_remote::test_transport(fetch);
        Self::with_options_and_transport_impl(options, transport)
    }

    /// Creates a runtime configured by [`RuntimeOptions`] over an injected
    /// remote transport that also inspects `Authorization` headers (for
    /// `test-support` only).
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn with_options_and_auth_transport<F>(
        options: RuntimeOptions,
        fetch: F,
    ) -> Result<Self, Error>
    where
        F: Fn(
                &str,
                std::time::Duration,
                Option<&str>,
                Option<&str>,
                Option<&str>,
            ) -> Result<vaeljs_remote::TestRemoteResponse, String>
            + Send
            + Sync
            + 'static,
    {
        let transport = vaeljs_remote::test_transport_with_auth(fetch);
        Self::with_options_and_transport_impl(options, transport)
    }

    #[cfg(feature = "test-support")]
    fn with_options_and_transport_impl(
        options: RuntimeOptions,
        transport: std::sync::Arc<dyn vaeljs_remote::RemoteTransport>,
    ) -> Result<Self, Error> {
        validate_host_modules(&options.host_modules, builtins::active_specifiers())?;
        validate_allow_native_remote(&options)?;
        let remote_cache_dir = options
            .remote
            .as_ref()
            .and_then(|r| r.cache_dir().map(Path::to_path_buf));
        let ffi_allowed = options.allow_ffi.unwrap_or(options.remote.is_none());
        #[cfg(not(all(feature = "node-ffi", not(target_arch = "wasm32"))))]
        let _ = ffi_allowed;
        let remote = options
            .remote
            .map(|opts| RemoteClient::with_transport(opts, transport));
        let host_config = HostRuntimeConfig {
            #[cfg(feature = "native-addons")]
            allow_native: options.allow_native,
            #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
            ffi_allowed,
            #[cfg(feature = "native-addons")]
            local_cjs_root: {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    options.local_cjs_root.clone()
                }
                #[cfg(target_arch = "wasm32")]
                {
                    None
                }
            },
            script_argv: options.script_argv,
            exec_argv: options.exec_argv,
            #[cfg(feature = "node-compat")]
            sea_assets: options.sea_assets,
            host_modules: options.host_modules,
            marshal_limits: options.marshal_limits,
            stdin: options.stdin,
            io_sinks: HostIoSinks {
                stdout: options.stdout,
                stderr: options.stderr,
                force_tty: options.force_tty,
            },
            memory_limit: options.memory_limit,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_host: options.worker_host,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_entry_policy: options.worker_entry_policy,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_termination: options.worker_termination,
            blocked_builtins: options.blocked_builtins,
            telemetry_provider_lock: options.telemetry_provider_lock,
            telemetry_sink: options.telemetry_sink,
            test_filter: options.test_filter,
            permissions: options.permissions,
        };
        Self::build(
            deno_core::ModuleCodeString::from_static(console_shim()),
            deno_core::ModuleCodeString::from_static(vael_shim()),
            remote,
            remote_cache_dir,
            options.import_resolver,
            #[cfg(feature = "npm")]
            options.npm,
            options.node_compat,
            options.node_globals,
            #[cfg(feature = "npm")]
            options.npm_cjs,
            options.bare_node_specifiers,
            #[cfg(not(target_arch = "wasm32"))]
            options.local_cjs_root,
            host_config,
        )
    }

    /// Creates a runtime and installs the given shim scripts.
    ///
    /// [`Runtime::new`] passes the production shims. The parameters exist so a
    /// unit test can hand in a failing script and prove that the shim error is
    /// returned unchanged, without panicking while the driver is torn down
    /// inside a Tokio context.
    ///
    /// The isolate is adopted by a `Runtime` before the shims run, so every
    /// error path drops the isolate first and then stops the driver through
    /// [`Runtime`]'s `Drop`, which does not block. Building the runtimes is the
    /// only failure before a `Runtime` exists.
    fn with_shims(
        console: deno_core::ModuleCodeString,
        builtins: deno_core::ModuleCodeString,
    ) -> Result<Self, Error> {
        Self::with_module_loader(
            console,
            builtins,
            Rc::new(FileModuleLoader::new(None, None)),
        )
    }

    /// Creates a runtime with an explicit module loader.
    ///
    /// [`Runtime::new`] installs [`FileModuleLoader`]. The crate's JSR tests use
    /// this to install a loader backed by an in-memory registry. This method is
    /// crate-private; [`Runtime::with_remote`] is the public constructor that
    /// enables remote and `jsr:` loading.
    fn with_module_loader(
        console: deno_core::ModuleCodeString,
        builtins: deno_core::ModuleCodeString,
        module_loader: Rc<dyn deno_core::ModuleLoader>,
    ) -> Result<Self, Error> {
        Self::assemble(
            console,
            builtins,
            module_loader,
            None,
            None,
            true,
            false,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            Rc::new(
                crate::npm_cjs::NpmCjsPolicy::new(
                    #[cfg(feature = "npm")]
                    None,
                    None,
                )
                .map_err(Error::NativeBuiltins)?,
            ),
            HostRuntimeConfig::default(),
        )
    }

    /// Creates a runtime with an optional remote client and optional import
    /// resolver.
    ///
    /// The remote client's file loader is kept separately so a prepared remote
    /// entry can be handed to it before loading starts. When remote loading is
    /// enabled, the loader is a [`JsrModuleLoader`] so `jsr:` imports resolve
    /// through the same transport, cache, and limits.
    #[allow(clippy::too_many_arguments)]
    fn build(
        console: deno_core::ModuleCodeString,
        builtins: deno_core::ModuleCodeString,
        remote: Option<RemoteClient>,
        remote_cache_dir: Option<std::path::PathBuf>,
        import_resolver: Option<ImportResolver>,
        #[cfg(feature = "npm")] npm_options: NpmOptions,
        node_compat: bool,
        node_globals: bool,
        #[cfg(feature = "npm")] npm_cjs: bool,
        bare_node_specifiers: bool,
        #[cfg(not(target_arch = "wasm32"))] local_cjs_root: Option<std::path::PathBuf>,
        host_config: HostRuntimeConfig,
    ) -> Result<Self, Error> {
        let host_table = HostModuleTable::from_modules(&host_config.host_modules);
        let inherited_blocked_builtins = host_config.blocked_builtins.clone();
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        let inherited_blocked_builtins = {
            let mut blocked = inherited_blocked_builtins;
            let is_dep = |name: &str| {
                matches!(
                    name,
                    "vael:fetch"
                        | "vael:log"
                        | "vael:log/json"
                        | "vael:log/file"
                        | "vael:trace"
                        | "vael:metrics"
                )
            };
            let blocked_dep = blocked.iter().any(|name| is_dep(name))
                || host_table
                    .overridden_builtins()
                    .iter()
                    .any(|name| is_dep(name));
            if blocked_dep && !blocked.iter().any(|n| n == "vael:otel") {
                blocked.push("vael:otel".to_owned());
            }
            blocked
        };
        #[cfg(feature = "npm")]
        let files = {
            let mut loader = FileModuleLoader::with_npm(
                remote.clone(),
                remote_cache_dir,
                import_resolver,
                npm_options,
            )
            .with_node_compat(node_compat)
            .with_host_modules(host_table)
            .with_blocked_builtins(inherited_blocked_builtins.clone())
            .with_bare_node_specifiers(bare_node_specifiers && node_compat);
            loader.set_npm_cjs(npm_cjs && node_compat);
            Rc::new(loader)
        };
        #[cfg(not(feature = "npm"))]
        let files = {
            let _ = remote_cache_dir;
            Rc::new(
                FileModuleLoader::new(remote.clone(), import_resolver)
                    .with_node_compat(node_compat)
                    .with_host_modules(host_table)
                    .with_blocked_builtins(inherited_blocked_builtins.clone())
                    .with_bare_node_specifiers(bare_node_specifiers && node_compat),
            )
        };
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let cjs_policy = {
            #[cfg(feature = "npm")]
            let npm = Some(files.npm_handle());
            #[cfg(not(feature = "npm"))]
            let _ = node_compat;
            let policy = Rc::new(
                crate::npm_cjs::NpmCjsPolicy::new(
                    #[cfg(feature = "npm")]
                    npm,
                    local_cjs_root,
                )
                .map_err(Error::NativeBuiltins)?,
            );
            policy.set_blocked_builtins(inherited_blocked_builtins.clone());
            #[cfg(feature = "npm")]
            files.set_cjs_minted(policy.minted_handle());
            #[cfg(feature = "npm")]
            files.set_require_esm(policy.require_esm_scope());
            policy
        };
        #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
        let _ = bare_node_specifiers;
        #[cfg(all(not(feature = "npm"), not(target_arch = "wasm32")))]
        let _ = local_cjs_root;
        let module_loader: Rc<dyn deno_core::ModuleLoader> = match remote.clone() {
            Some(remote_client) => Rc::new(JsrModuleLoader::new(
                Rc::new(RemoteRegistry::new(remote_client)),
                files.clone(),
                JsrLimits::default(),
            )),
            None => files.clone(),
        };
        Self::assemble(
            console,
            builtins,
            module_loader,
            Some(files),
            remote,
            node_compat,
            node_globals,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            cjs_policy,
            host_config,
        )
    }

    /// Builds the runtimes, isolate, extensions, and shims.
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        console: deno_core::ModuleCodeString,
        builtins: deno_core::ModuleCodeString,
        module_loader: Rc<dyn deno_core::ModuleLoader>,
        loader: Option<Rc<FileModuleLoader>>,
        remote: Option<RemoteClient>,
        node_compat: bool,
        node_globals: bool,
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))] cjs_policy: Rc<
            crate::npm_cjs::NpmCjsPolicy,
        >,
        host_config: HostRuntimeConfig,
    ) -> Result<Self, Error> {
        let effective_blocked_builtins = host_config.blocked_builtins.clone();
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        let (effective_blocked_builtins, otel_allowed) = {
            let overridden_builtins =
                HostModuleTable::from_modules(&host_config.host_modules).overridden_builtins();
            let mut blocked = effective_blocked_builtins;
            let is_dep = |name: &str| {
                matches!(
                    name,
                    "vael:fetch"
                        | "vael:log"
                        | "vael:log/json"
                        | "vael:log/file"
                        | "vael:trace"
                        | "vael:metrics"
                )
            };
            let blocked_dep = blocked.iter().any(|name| is_dep(name))
                || overridden_builtins.iter().any(|name| is_dep(name));
            if blocked_dep && !blocked.iter().any(|name| name == "vael:otel") {
                blocked.push("vael:otel".to_owned());
            }
            let denied = blocked
                .iter()
                .any(|name| name == "vael:otel" || is_dep(name))
                || overridden_builtins.iter().any(|name| {
                    name == "vael:otel"
                        || matches!(
                            name.as_str(),
                            "vael:fetch"
                                | "vael:log"
                                | "vael:log/json"
                                | "vael:log/file"
                                | "vael:trace"
                                | "vael:metrics"
                        )
                });
            (blocked, !denied)
        };
        #[cfg(not(all(feature = "vael-otel", not(target_arch = "wasm32"))))]
        let otel_allowed = false;
        let log_file_allowed = {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let overridden_builtins =
                    HostModuleTable::from_modules(&host_config.host_modules).overridden_builtins();
                let is_blocked = |name: &str| {
                    vaeljs_module_policy::is_builtin_blocked(
                        name,
                        effective_blocked_builtins.iter().map(String::as_str),
                    )
                };
                !is_blocked("vael:log/file")
                    && !is_blocked("vael:fs")
                    && !overridden_builtins
                        .iter()
                        .any(|name| name == "vael:log/file" || name == "vael:fs")
            }
            #[cfg(target_arch = "wasm32")]
            {
                false
            }
        };
        let mut driver_builder = tokio::runtime::Builder::new_multi_thread();
        driver_builder
            .worker_threads(1)
            // Bounded pool for `vael:crypto` asynchronous hashing and password
            // work. Four threads
            // is a deliberate cap: queued work waits instead of spawning
            // unbounded blocking threads.
            .max_blocking_threads(4)
            .enable_time()
            .thread_name("vaeljs-v8");
        #[cfg(any(
            feature = "vael-http",
            feature = "vael-redis",
            feature = "vael-nats",
            feature = "vael-amqp",
            feature = "node-compat"
        ))]
        driver_builder.enable_io();
        let driver = driver_builder.build().map_err(Error::Executor)?;

        let mut ops_builder = tokio::runtime::Builder::new_current_thread();
        ops_builder.enable_time().thread_name("vaeljs-ops");
        #[cfg(any(
            feature = "vael-http",
            feature = "vael-redis",
            feature = "vael-nats",
            feature = "vael-amqp",
            feature = "vael-db-postgres",
            feature = "vael-db-mysql",
            feature = "vael-db-mariadb",
            feature = "vael-db-mssql",
            feature = "vael-db-all",
            feature = "node-compat"
        ))]
        ops_builder.enable_io();
        let ops = match ops_builder.build() {
            Ok(ops) => ops,
            Err(error) => {
                // The driver is already built. Shut it down without blocking so
                // an error during `Runtime::new` inside a Tokio context does not
                // drop a runtime from an async context.
                driver.shutdown_background();
                return Err(Error::Executor(error));
            }
        };
        #[allow(unused_mut)]
        let mut extensions = vec![
            crate::builtins::vaeljs_builtins_lazy::init(),
            vaeljs_age::init(),
            vaeljs_assert::init(),
            vaeljs_cron::init(),
            vaeljs_crypto::init(),
            vaeljs_crypto_blake::init(),
            vaeljs_crypto_cipher::init(),
            vaeljs_crypto_hash::init(),
            vaeljs_crypto_shamir::init(),
            vaeljs_fs::init(),
            vaeljs_fs_acl::init(),
            vaeljs_os::init(),
            vaeljs_path::init(),
            vaeljs_ssh::init(),
            vaeljs_stdio::init(),
            vaeljs_uuid::init(),
            crate::web_platform::vaeljs_web_platform::init(),
            crate::permissions_api::vaeljs_permissions_api::init(),
        ];
        #[cfg(feature = "vael-archive")]
        extensions.push(crate::archive::vaeljs_archive::init());
        #[cfg(feature = "vael-keepass")]
        extensions.push(crate::keepass::vaeljs_keepass::init());
        #[cfg(feature = "vael-db")]
        extensions.push(vaeljs_db::init());
        #[cfg(feature = "vael-db")]
        extensions.push(vaeljs_db_migrate::init());
        #[cfg(feature = "vael-dotenv")]
        extensions.push(crate::dotenv::vaeljs_dotenv::init());
        #[cfg(feature = "vael-config")]
        extensions.push(crate::config::vaeljs_config::init());
        #[cfg(feature = "vael-env")]
        extensions.push(crate::env::vaeljs_env::init());
        #[cfg(any(
            feature = "vael-ansi",
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-trace",
            feature = "vael-metrics"
        ))]
        extensions.push(crate::ansi_fmt::vaeljs_ansi_fmt_env::init());
        #[cfg(any(
            feature = "vael-ansi",
            feature = "vael-log",
            feature = "vael-trace",
            feature = "vael-metrics"
        ))]
        extensions.push(crate::ansi_fmt::vaeljs_ansi::init());
        #[cfg(feature = "vael-fmt")]
        extensions.push(crate::ansi_fmt::vaeljs_fmt::init());
        #[cfg(feature = "vael-exec")]
        extensions.push(crate::exec::vaeljs_exec::init());
        #[cfg(feature = "vael-fetch")]
        extensions.push(crate::fetch::vaeljs_fetch::init());
        #[cfg(feature = "vael-s3")]
        extensions.push(crate::s3::vaeljs_s3::init());
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        extensions.push(crate::otel::vaeljs_otel::init());
        #[cfg(feature = "vael-html")]
        extensions.push(crate::html::vaeljs_html::init());
        #[cfg(feature = "vael-http")]
        extensions.push(crate::http::vaeljs_http::init());
        #[cfg(feature = "vael-resilience")]
        extensions.push(crate::resilience_clock::vaeljs_resilience_clock::init());
        #[cfg(feature = "vael-redis")]
        extensions.push(crate::messaging::vaeljs_redis::init());
        #[cfg(feature = "vael-nats")]
        extensions.push(crate::messaging::vaeljs_nats::init());
        #[cfg(feature = "vael-amqp")]
        extensions.push(crate::messaging::vaeljs_amqp::init());
        #[cfg(feature = "vael-template")]
        extensions.push(crate::template::vaeljs_template::init());
        #[cfg(feature = "vael-unix")]
        extensions.push(crate::platform_os::unix::vaeljs_unix::init());
        #[cfg(feature = "vael-linux")]
        extensions.push(crate::platform_os::linux::vaeljs_linux::init());
        #[cfg(feature = "vael-darwin")]
        extensions.push(crate::platform_os::darwin::vaeljs_darwin::init());
        #[cfg(feature = "vael-darwin-plist")]
        extensions.push(crate::platform_os::darwin_plist::vaeljs_darwin_plist::init());
        #[cfg(feature = "vael-freebsd")]
        extensions.push(crate::platform_os::freebsd::vaeljs_freebsd::init());
        #[cfg(feature = "vael-os-facades")]
        extensions.push(crate::platform_os::os_facades::vaeljs_os_facades::init());
        #[cfg(feature = "vael-win32")]
        extensions.push(crate::win32::vaeljs_win32::init());
        #[cfg(any(feature = "vael-win32", feature = "vael-win32-pe"))]
        extensions.push(crate::win32_pe::vaeljs_win32_pe::init());
        #[cfg(feature = "node-compat")]
        if node_compat {
            extensions.push(crate::node_compat::vaeljs_node_compat::init({
                #[cfg(feature = "native-addons")]
                {
                    host_config.allow_native
                }
                #[cfg(not(feature = "native-addons"))]
                {
                    false
                }
            }));
            #[cfg(feature = "native-addons")]
            extensions.push(vaeljs_napi::extension(
                host_config.allow_native,
                // Canonicalize (L1): a relative or symlinked
                // `local_cjs_root` must match canonical CJS origin
                // names in `is_local_cjs_frame`.
                host_config
                    .local_cjs_root
                    .clone()
                    .map(|root| root.canonicalize().unwrap_or(root)),
            ));
            #[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
            extensions.push(crate::node_quic::vaeljs_node_quic::init());
            #[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
            extensions.push(crate::node_compat::sqlite::vaeljs_node_sqlite::init());
            #[cfg(feature = "npm")]
            extensions.push(crate::node_compat::vaeljs_node_npm_fs::init());
            #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
            extensions.push(crate::node_compat::vaeljs_node_ffi::init());
        }
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if node_compat {
            extensions.push(crate::worker_threads::vaeljs_worker_threads::init());
        }
        #[cfg(all(feature = "node-http2", not(target_arch = "wasm32")))]
        if node_compat {
            extensions.push(crate::node_http2::vaeljs_node_http2::init());
        }
        #[cfg(not(feature = "node-compat"))]
        let _ = node_compat;
        extensions.push(vaeljs_host_plugin::init());
        extensions.push(io_override_extension());
        #[cfg(feature = "test-support")]
        extensions.push(crate::cron::test_support_extension());
        #[cfg(feature = "test-support")]
        extensions.push(crate::crypto_hash::test_support_extension());
        #[cfg(all(feature = "vael-http", feature = "test-support"))]
        extensions.push(crate::http::test_support_extension());
        let redactions = remote.as_ref().map(RemoteClient::redactions);
        let effective_memory_limit = host_config.memory_limit.map(effective_v8_memory_limit);
        let create_params = effective_memory_limit
            .map(|effective_limit| v8::Isolate::create_params().heap_limits(0, effective_limit));
        let js_result = {
            let _guard = driver.enter();
            if effective_memory_limit.is_some() {
                // Deno compiles its own sources inside try_new, before Vael
                // can install the usual terminating callback. V8 only gives
                // old space ~2 MiB at the 8 MiB floor; GC timing can make
                // that phase hit the limit. Let trusted bootstrap unwind
                // normally (Deno expects its own scripts to complete), then
                // reject the runtime, never running guest code on the grace.
                DENO_BOOTSTRAP_HEAP_LIMIT_REACHED.set(false);
                extensions.push(deno_core::Extension {
                    name: "vaeljs_bootstrap_heap_guard",
                    global_template_middleware: Some(install_deno_bootstrap_heap_callback),
                    ..Default::default()
                });
            }
            let result = JsRuntime::try_new(DenoRuntimeOptions {
                module_loader: Some(module_loader),
                extensions,
                create_params,
                validate_import_attributes_cb: Some(Box::new(validate_import_attributes)),
                ..Default::default()
            });
            let result = result.map(|mut js| {
                if effective_memory_limit.is_some() {
                    js.v8_isolate()
                        .remove_near_heap_limit_callback(deno_bootstrap_near_heap_limit, 0);
                }
                js
            });
            if effective_memory_limit.is_some() && DENO_BOOTSTRAP_HEAP_LIMIT_REACHED.replace(false)
            {
                drop(result);
                Err(Error::MemoryLimitExceeded)
            } else {
                result.map_err(Error::Core)
            }
        };
        let js = match js_result {
            Ok(js) => js,
            Err(error) => {
                // Match Runtime::drop: construction may be called from within
                // another Tokio runtime, where blocking on shutdown can panic.
                ops.shutdown_background();
                driver.shutdown_background();
                return Err(error);
            }
        };
        js.op_state()
            .borrow_mut()
            .put(crate::builtins::VaelActivityFactory(
                js.runtime_activity_stats_factory(),
            ));
        let exit_state = Rc::new(RefCell::new(ProcessExitState::default()));
        let callbacks = SharedHostCallbackRegistry::new(host_config.marshal_limits);
        let oom_flag = Arc::new(AtomicBool::new(false));
        let runtime_id = NEXT_RUNTIME_ID.fetch_add(1, Ordering::Relaxed);
        let mut runtime = Self {
            runtime_id,
            js: Some(js),
            lifecycle: LifecycleState::Fresh,
            loaded_specifiers: HashSet::new(),
            exit_state: exit_state.clone(),
            callbacks: callbacks.clone(),
            marshal_limits: host_config.marshal_limits,
            oom_flag: Arc::clone(&oom_flag),
            remote,
            redactions,
            loader,
            driver: Some(driver),
            ops: Some(ops),
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_termination: host_config.worker_termination.clone(),
            test_filter: host_config.test_filter,
        };
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let runtime_termination = runtime.worker_termination.clone();
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        install_worker_termination(runtime.worker_termination.clone());
        #[cfg(any(
            feature = "vael-env",
            feature = "node-compat",
            feature = "vael-ansi",
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-trace"
        ))]
        let env_store = {
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            {
                if crate::worker_threads::is_worker() {
                    WorkerEnvStore::from_snapshot(&crate::worker_threads::current_process_env())
                        .map_err(|error| {
                            Error::NativeBuiltins(format!(
                                "invalid worker process environment: {error}"
                            ))
                        })?
                } else {
                    WorkerEnvStore::from_host_env()
                }
            }
            #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
            {
                WorkerEnvStore::from_host_env()
            }
        };
        let js = runtime
            .js
            .as_mut()
            .expect("the isolate is present until Drop");
        {
            let state = js.op_state();
            let mut state = state.borrow_mut();
            state.put(NativeModuleRegistry::default());
            state.put(crate::builtins::TelemetryHostState {
                locked: host_config.telemetry_provider_lock,
                sink: host_config.telemetry_sink,
                otel_allowed,
                log_file_allowed,
            });
            #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
            state.put(crate::otel::OtelState::new(otel_allowed));
            state.put(host_config.io_sinks);
            if let Some(stdin) = host_config.stdin {
                state.put(stdin);
            }
            if let Some(argv) = host_config.script_argv {
                state.put(ScriptArgv(argv));
            }
            if let Some(argv) = host_config.exec_argv {
                state.put(ScriptExecArgv(argv));
            }
            state.put(HostPluginRegistry::new(
                &host_config.host_modules,
                host_config.marshal_limits,
            ));
            state.put(callbacks.clone());
            #[cfg(feature = "node-compat")]
            state.put(Rc::new(crate::node_vm::VmState::new(
                Arc::clone(&oom_flag),
                Rc::clone(&exit_state),
                #[cfg(not(target_arch = "wasm32"))]
                runtime_termination.clone(),
            )));
            #[cfg(all(feature = "npm", feature = "node-compat"))]
            if let Some(loader) = &runtime.loader {
                state.put(loader.npm_handle());
            }
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            state.put(Rc::clone(&cjs_policy));
            #[cfg(any(
                feature = "vael-env",
                feature = "node-compat",
                feature = "vael-ansi",
                feature = "vael-fmt",
                feature = "vael-log",
                feature = "vael-metrics",
                feature = "vael-trace"
            ))]
            state.put(env_store);
            // Guest runtimes start locked: listener registration from guest
            // code is refused with VAEL_PERMISSIONS_LOCKED.
            host_config.permissions.lock();
            let permission_state = crate::perm_state::PermissionRuntimeState::new(
                std::sync::Arc::clone(&host_config.permissions),
            );
            let fs_permissions = permission_state.engine.clone();
            let fs_cwd = permission_state.startup_cwd.clone();
            state.put(permission_state);
            crate::fs::configure_backend_permissions(&mut state, fs_permissions, fs_cwd);
        }
        js.v8_isolate().set_slot(callbacks);
        if host_config.memory_limit.is_some() {
            let isolate_handle = js.v8_isolate().thread_safe_handle();
            let oom = Arc::clone(&oom_flag);
            let mut grace_used = false;
            js.add_near_heap_limit_callback(move |current_limit, _initial_limit| {
                oom.store(true, Ordering::Release);
                isolate_handle.terminate_execution();
                if !grace_used {
                    grace_used = true;
                    current_limit.saturating_add(V8_OOM_UNWIND_GRACE_BYTES)
                } else {
                    current_limit
                }
            });
        }
        let init_result = (|| -> Result<(), Error> {
            // deno_core installs its native Wasm streaming hook even without
            // deno_web, but that hook panics if the runtime did not register
            // a JS handler. Reject both streaming APIs through its supported
            // abort path; ordinary byte-buffer Wasm compilation is unchanged.
            js.execute_script(
                "<vaeljs:wasm-streaming>",
                deno_core::ModuleCodeString::from_static(
                    r#"(() => {
                        const { setWasmStreamingCallback, abortWasmStreaming } = Deno.core;
                        const TypeErrorCtor = TypeError;
                        const define = Object.defineProperty;
                        setWasmStreamingCallback((_source, rid) => {
                            const error = new TypeErrorCtor("WebAssembly streaming is not supported");
                            define(error, "code", { __proto__: null, value: "ERR_NOT_IMPLEMENTED" });
                            abortWasmStreaming(rid, error);
                        });
                    })();"#,
                ),
            )
            .map_err(|error| Error::Core(error.into()))?;
            // Install the frozen promise-hook multiplexer before any guest or
            // lazy module runs. The carrier is not published on globalThis:
            // native hooks close over the adopted registry, and internal
            // factories receive the same carrier object. A guest-planted
            // `Symbol.for("vael.telemetry.promiseHooks")` is never consulted.
            let promise_hooks_carrier = js
                .execute_script("<vaeljs:promise-hooks>", promise_hooks_bootstrap_source())
                .map_err(|error| Error::Core(error.into()))?;
            // Immutable global lexical binding (not a globalThis property).
            // Native eager facades and the private lazy node registry share
            // this bootstrap own-read boundary; no guest .call lookup occurs.
            js.execute_script(
                "<vaeljs:facade-own-read>",
                deno_core::ModuleCodeString::from_static(
                    r#"const __vael_get_own = (() => {
                        const apply = Reflect.apply;
                        const hasOwn = Object.prototype.hasOwnProperty;
                        return (m, key) => m != null && apply(hasOwn, m, [key]) ? m[key] : undefined;
                    })();"#,
                ),
            )
            .map_err(|error| Error::Core(error.into()))?;
            #[cfg(feature = "vael-chars")]
            crate::chars::install(js).map_err(Error::NativeBuiltins)?;
            #[cfg(feature = "vael-strings")]
            if let Err(error) = crate::strings::install(js).map_err(Error::NativeBuiltins) {
                #[cfg(feature = "vael-chars")]
                let _ = crate::chars::remove_entries_global(js);
                return Err(error);
            }
            let shim_result = (|| -> Result<(), Error> {
                js.execute_script("<vaeljs:console>", console)
                    .map_err(|error| Error::Core(error.into()))?;
                publish_promise_hooks_carrier(js, &promise_hooks_carrier)?;
                let builtins_result = js.execute_script("<vaeljs:builtins>", builtins);
                clear_promise_hooks_carrier(js);
                builtins_result.map_err(|error| Error::Core(error.into()))?;
                Ok(())
            })();
            #[cfg(feature = "vael-chars")]
            let chars_cleanup =
                crate::chars::remove_entries_global(js).map_err(Error::NativeBuiltins);
            #[cfg(feature = "vael-strings")]
            let strings_cleanup =
                crate::strings::remove_entries_global(js).map_err(Error::NativeBuiltins);
            shim_result?;
            #[cfg(feature = "vael-chars")]
            chars_cleanup?;
            #[cfg(feature = "vael-strings")]
            strings_cleanup?;
            let host_reg_result = install_vael_host_modules(js, &host_config.host_modules);
            let disable_result = if host_reg_result.is_ok() {
                disable_vael_builtins(js, &effective_blocked_builtins)
            } else {
                Ok(())
            };
            host_reg_result?;
            disable_result?;
            if !cfg!(feature = "node-compat") || !node_compat {
                let allow_crypto = !["vael:crypto", "node:crypto"].iter().any(|name| {
                    vaeljs_module_policy::is_builtin_blocked(
                        name,
                        host_config.blocked_builtins.iter().map(String::as_str),
                    )
                });
                crate::web_platform::install(js, allow_crypto).map_err(Error::NativeBuiltins)?;
            }
            #[cfg(feature = "node-compat")]
            if node_compat {
                #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
                let enable_cjs = cjs_should_install(&cjs_policy);
                #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
                let enable_cjs = false;
                #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
                let _worker_install = crate::worker_threads::install_context(
                    host_config.worker_host,
                    node_globals && node_compat,
                    effective_memory_limit,
                    host_config.worker_entry_policy,
                    {
                        let mut child_blocked = effective_blocked_builtins.clone();
                        for overridden in HostModuleTable::from_modules(&host_config.host_modules)
                            .overridden_builtins()
                        {
                            if !child_blocked.contains(&overridden) {
                                child_blocked.push(overridden);
                            }
                        }
                        #[cfg(feature = "vael-otel")]
                        if host_config.telemetry_provider_lock
                            && !child_blocked.iter().any(|name| name == "vael:otel")
                        {
                            child_blocked.push("vael:otel".to_owned());
                        }
                        child_blocked
                    },
                    {
                        #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
                        {
                            host_config.ffi_allowed
                        }
                        #[cfg(not(all(feature = "node-ffi", not(target_arch = "wasm32"))))]
                        {
                            true
                        }
                    },
                    host_config.sea_assets.clone(),
                );
                crate::node_compat::install(
                    js,
                    exit_state,
                    enable_cjs,
                    node_globals && node_compat,
                    host_config.memory_limit,
                    &effective_blocked_builtins,
                    host_config.sea_assets.clone(),
                    &promise_hooks_carrier,
                )
                .map_err(Error::NativeBuiltins)?;
                #[cfg(all(feature = "node-ffi", not(target_arch = "wasm32")))]
                crate::node_ffi::configure(js, host_config.ffi_allowed);
                #[cfg(all(feature = "node-sqlite", not(target_arch = "wasm32")))]
                crate::node_compat::configure_sqlite(
                    js,
                    ["node:fs", "node:fs/promises", "vael:fs"]
                        .iter()
                        .any(|name| {
                            vaeljs_module_policy::is_builtin_blocked(
                                name,
                                effective_blocked_builtins.iter().map(String::as_str),
                            )
                        }),
                );
            }
            // Eagerly latch the messaging AbortSignal/EventTarget brand
            // checks NOW — after BOTH Web-globals paths above installed
            // the genuine globals, and strictly before any user code
            // runs. The hook global is deleted before invocation, so no
            // public global is left behind; later user mutation of
            // AbortSignal/EventTarget prototypes cannot be captured by
            // the messaging facades at first import.
            js.execute_script(
                "<vaeljs:messaging-intrinsics>",
                deno_core::ModuleCodeString::from_static(
                    r#"(() => {
                        const hook = globalThis.__vaelCaptureMessagingIntrinsics;
                        if (typeof hook === "function") {
                            delete globalThis.__vaelCaptureMessagingIntrinsics;
                            hook();
                        }
                    })();"#,
                ),
            )
            .map_err(|error| Error::Core(error.into()))?;
            remove_builtin_registry_hooks(js);
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            if let Some(termination) = runtime_termination.as_ref()
                && let Some(hook) = crate::node_compat::web_fetch_cancel_hook(js)
            {
                termination.add_cancel_hook(hook);
            }
            #[cfg(not(feature = "node-compat"))]
            let _ = node_globals;
            let scrub_web_globals = !cfg!(feature = "node-compat") || !node_compat;
            js.execute_script("<vaeljs:fs-intrinsics>", crate::fs::configure_js())
                .map_err(|error| Error::Core(error.into()))?;
            #[cfg(feature = "vael-http")]
            js.execute_script("<vaeljs:http-intrinsics>", crate::http::configure_js())
                .map_err(|error| Error::Core(error.into()))?;
            // `deno_core` and the builtin scripts close over `Deno.core` during
            // install. User and npm code must not see a truthy `globalThis.Deno`
            // without `args` — `supports-color` / `chalk` take that branch and
            // crash on `argv.indexOf`. Under `--no-node-compat`, also remove
            // Web globals like `queueMicrotask` that `deno_core` pre-installs.
            hide_deno_namespace(js, scrub_web_globals)?;
            // The web-globals installer hands the private
            // `inspectWebResponseBody` helper to the vael.js
            // bootstrap's private slot through the temporary
            // `__vaelHttpInspectSink` setter (never through a
            // the legacy global inspect carrier carrier,
            // which must never exist at any point). Delete the sink
            // UNCONDITIONALLY here — after every installer (web
            // globals and node-compat alike) — so it can never exist
            // in user code under any feature combination. The
            // `__vaelAbortSignalSink` setter gets the same treatment:
            // it has delivered the pristine abort hooks into the
            // vael.js private slot for `vael:fetch` by now.
            js.execute_script(
                "<vaeljs:http-inspect-carrier-cleanup>",
                "try { delete globalThis.__vaelHttpInspectSink; } catch {}\ntry { delete globalThis.__vaelAbortSignalSink; } catch {}",
            )
            .map_err(|error| Error::Core(error.into()))?;
            Ok(())
        })();
        if oom_flag.load(Ordering::Acquire) {
            js.v8_isolate().cancel_terminate_execution();
            return Err(Error::MemoryLimitExceeded);
        }
        init_result?;
        Ok(runtime)
    }

    /// Returns a thread-safe V8 isolate handle for cooperative termination.
    ///
    /// Used by the `node:worker_threads` bridge: another OS thread may call
    /// [`v8::IsolateHandle::terminate_execution`] to interrupt this isolate.
    /// The handle is valid only while this runtime's isolate is alive.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) fn isolate_handle(&mut self) -> v8::IsolateHandle {
        self.js
            .as_mut()
            .expect("the isolate is present until Drop")
            .v8_isolate()
            .thread_safe_handle()
    }

    /// Returns the exit code set by `node:process` (`process.exitCode` or
    /// `process.exit(code)`), if any.
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_state.borrow().exit_code
    }

    /// Report `node:test` through `run_tests()` instead of standalone TAP.
    /// Call before evaluating the test entry module.
    pub fn use_node_test_harness(&mut self) {
        self.exit_state.borrow_mut().node_test_managed = true;
    }

    /// Creates a JSR test runtime with explicit resource limits.
    ///
    /// The module-graph tests use small limits to cross a bound through real
    /// V8 loading. No production build compiles this constructor.
    #[cfg(test)]
    pub(crate) fn with_jsr_registry_limits(
        registry: Rc<dyn crate::jsr_loader::Registry>,
        limits: crate::jsr_loader::Limits,
    ) -> Result<Self, Error> {
        let loader = crate::jsr_loader::JsrModuleLoader::with_limits(registry, limits);
        Self::with_module_loader(
            deno_core::ModuleCodeString::from_static(console_shim()),
            deno_core::ModuleCodeString::from_static(vael_shim()),
            Rc::new(loader),
        )
    }

    /// Runs one entry module to completion and blocks until it finishes.
    ///
    /// A `Runtime` runs at most one entry module. Once loading starts, later
    /// calls return [`Error::RuntimeConsumed`], including after a load or
    /// evaluation failure. Failures before loading — an unsupported format, an
    /// unreadable path, or TypeScript that cannot be type-stripped — leave the
    /// runtime unused.
    ///
    /// Relative imports resolve against the file's URL, not the process working
    /// directory. An uncaught exception or rejected top-level promise is
    /// returned as [`Error::Core`]. This method itself writes nothing, but the
    /// module's console calls write to the process streams.
    ///
    /// A consumed runtime returns [`Error::RuntimeConsumed`] first. Otherwise,
    /// calling from inside a Tokio runtime returns
    /// [`Error::BlockingInAsyncContext`]; use [`Runtime::run_file_async`] there.
    /// This blocks the calling thread by driving the runtime's own current-thread
    /// Tokio runtime; it does not require the caller to be outside Tokio for any
    /// other reason, and a runtime created inside a Tokio context can be run
    /// outside it. Asynchronous `crypto` calls work here, because this method
    /// drives the async-op driver.
    pub fn run_file(&mut self, path: impl AsRef<Path>) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        let redactions = self.redactions.clone();
        let Self {
            js,
            lifecycle,
            exit_state,
            oom_flag,
            ops,
            ..
        } = self;
        let js = js.as_mut().expect("the isolate is present until Drop");
        let ops = ops.as_ref().expect("the ops runtime is present until Drop");
        let res = ops
            .block_on(run_entry(js, lifecycle, path.as_ref()))
            .map_err(|error| redact_error(error, redactions.as_ref()));
        handle_unit_run_result(js, exit_state, oom_flag, res)
    }

    /// Executes a local CommonJS file inside the opted-in `local_cjs_root`.
    ///
    /// The file must canonicalize strictly inside that root. Relative `require`,
    /// JSON, and shipped `node:` builtins stay confined. This does not wrap user
    /// ESM entrypoints and does not install `Buffer` or `process` on `globalThis`.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub fn run_cjs_file(&mut self, path: &Path) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        self.run_cjs_file_inner(path)
    }

    /// Asynchronous counterpart of [`Runtime::run_cjs_file`].
    ///
    /// Does not call the blocking entrypoint, so it can run inside an active
    /// Tokio runtime. Containment is checked before the runtime is consumed.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub async fn run_cjs_file_async(&mut self, path: &Path) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        self.run_cjs_file_inner(path)
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    fn run_cjs_file_inner(&mut self, path: &Path) -> Result<(), Error> {
        let path_buf = path.to_path_buf();
        let (id, dirname) = self.authorize_local_cjs_entry(&path_buf)?;
        self.lifecycle = LifecycleState::SingleShotConsumed;
        let exit_state = Rc::clone(&self.exit_state);
        let oom_flag = Arc::clone(&self.oom_flag);
        let js = self.js.as_mut().expect("the isolate is present until Drop");
        let result = crate::npm_cjs::call_run_local_cjs_file(js, &id, &dirname).map_err(|reason| {
            Error::UnsupportedEntry {
                path: path_buf,
                reason,
            }
        });
        handle_unit_run_result(js, &exit_state, &oom_flag, result)
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    fn authorize_local_cjs_entry(&self, path: &Path) -> Result<(String, String), Error> {
        let js = self.js.as_ref().expect("the isolate is present until Drop");
        let state = js.op_state();
        let state = state.borrow();
        let Some(policy) = state.try_borrow::<Rc<crate::npm_cjs::NpmCjsPolicy>>() else {
            return Err(Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: "local CommonJS is not enabled".to_owned(),
            });
        };
        let Some(root) = policy.local_root.as_ref() else {
            return Err(Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: "local CommonJS is not enabled".to_owned(),
            });
        };
        let open = vaeljs_node_core::cjs_local::LocalCjsRoot::open(root).map_err(|err| {
            Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: err.message,
            }
        })?;
        match open.gate(&path.to_string_lossy()) {
            Ok(Some((id, dirname))) => {
                policy.authorize(&id);
                Ok((id, dirname))
            }
            Ok(None) => Err(Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: "require() path escaped the confined local CommonJS root".to_owned(),
            }),
            Err(err) => Err(Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: err.message,
            }),
        }
    }

    /// Runs one remote entry module to completion and blocks until it finishes.
    ///
    /// This is [`Runtime::run_file`] for a URL. Remote loading must have been
    /// enabled with [`Runtime::with_remote`]; otherwise it returns
    /// [`Error::RemoteDisabled`] without a network request. The entry must be
    /// an `https:` URL, which must have a host and no username or password, or
    /// a `gh:`/`github:` GitHub specifier. A GitHub specifier is rewritten to
    /// its raw HTTPS URL before fetching; see [`vaeljs_remote::github`] for the
    /// accepted grammar.
    ///
    /// Entry preparation follows the same single-use rule as [`Runtime::run_file`]:
    /// a parse, scheme, fetch, limit, UTF-8, or unsupported-format failure
    /// happens before V8 loads the module and leaves the runtime unused. A
    /// TypeScript stripping failure is [`Error::RemoteTypeScript`]. Once loading
    /// starts, the runtime is consumed.
    ///
    /// The fetch happens synchronously on the calling thread. If the response
    /// redirects, the final URL becomes the module's identity and the requested
    /// URL becomes an alias for it; relative imports resolve against the final
    /// URL.
    ///
    /// This method blocks; calling it from inside a Tokio runtime returns
    /// [`Error::BlockingInAsyncContext`]. Use [`Runtime::run_url_async`] there.
    pub fn run_url(&mut self, url: &str) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        let remote = self.remote.clone().ok_or(Error::RemoteDisabled)?;
        let loader = self.loader.clone().ok_or(Error::RemoteDisabled)?;
        let redactions = self.redactions.clone();
        let Self {
            js,
            lifecycle,
            exit_state,
            oom_flag,
            ops,
            ..
        } = self;
        let js = js.as_mut().expect("the isolate is present until Drop");
        let ops = ops.as_ref().expect("the ops runtime is present until Drop");
        let res = ops
            .block_on(run_remote_entry(
                js,
                lifecycle,
                loader.as_ref(),
                &remote,
                url,
            ))
            .map_err(|error| redact_error(error, redactions.as_ref()));
        handle_unit_run_result(js, exit_state, oom_flag, res)
    }

    /// Runs one remote entry module to completion on the caller's executor.
    ///
    /// This is the asynchronous form of [`Runtime::run_url`], with the same URL
    /// policy, single-use rule, and identity rule. It can be polled on any
    /// executor and does not need an ambient Tokio runtime.
    ///
    /// The fetch is not offloaded: it runs synchronously on the thread that
    /// polls the future, before the runtime is marked consumed. Dropping the
    /// future before its first poll performs no I/O and leaves the runtime
    /// unused. A fetch already in progress cannot be cancelled. After loading
    /// starts, dropping the future leaves the runtime consumed and the module
    /// may already have run.
    pub async fn run_url_async(&mut self, url: &str) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        let remote = self.remote.clone().ok_or(Error::RemoteDisabled)?;
        let loader = self.loader.clone().ok_or(Error::RemoteDisabled)?;
        let redactions = self.redactions.clone();
        let js = self.js.as_mut().expect("the isolate is present until Drop");
        let res = run_remote_entry(js, &mut self.lifecycle, loader.as_ref(), &remote, url)
            .await
            .map_err(|error| redact_error(error, redactions.as_ref()));
        handle_unit_run_result(js, &self.exit_state, &self.oom_flag, res)
    }

    /// Runs one entry module to completion on the caller's executor.
    ///
    /// This is the asynchronous form of [`Runtime::run_file`]. It has the same
    /// single-entry and printing behaviour, and it can be polled on any executor;
    /// it neither needs nor uses an ambient Tokio runtime. V8's delayed
    /// foreground tasks are serviced by the runtime's own driver thread.
    ///
    /// Asynchronous `crypto` calls (`hashAsync`, `hmacAsync`, `pbkdf2Async`,
    /// `bcryptHashAsync`, and `bcryptVerifyAsync`) and async `vael:db` calls
    /// need a Tokio current-thread runtime to host deno_core's async-op driver.
    /// They work when this future is polled inside such a runtime, as it is
    /// under [`Runtime::run_file`]; without an active Tokio runtime, async
    /// `crypto` calls fail with `VAEL_CRYPTO_NO_EXECUTOR` and async `vael:db`
    /// calls fail with `DbError` (`code: "DATABASE"`). The synchronous hash,
    /// HMAC, PBKDF2, and bcrypt API does not depend on the executor.
    ///
    /// Entry preparation is not offloaded: the file read and any TypeScript type
    /// stripping run synchronously on the thread that polls this future, and
    /// imported modules are read and stripped synchronously during module
    /// loading. Module compilation and evaluation also run on that thread. Use a
    /// runtime with a blocking-friendly polling thread, or keep entry files
    /// modest, when that matters.
    ///
    /// The returned future does work only when polled. Dropping it before the
    /// first poll leaves the runtime unused. A preflight failure (unsupported
    /// format, unreadable path, or TypeScript that cannot be type-stripped) also
    /// leaves it unused. Once preflight succeeds, the runtime is consumed before
    /// loading starts. Cancelling the future after that point leaves the runtime
    /// consumed even if evaluation has not finished, and the module may already
    /// have run and produced console output or other observable effects. The
    /// partially loaded module graph is abandoned with the future; nothing retries
    /// it. Create a new runtime for any later work. Cancelling the future stops
    /// polling but does not drop the isolate's pending op futures or resources;
    /// a queued `crypto` job is aborted only when the [`Runtime`] is dropped,
    /// and a job already running on the blocking pool cannot be stopped.
    pub async fn run_file_async(&mut self, path: impl AsRef<Path>) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        let redactions = self.redactions.clone();
        let js = self.js.as_mut().expect("the isolate is present until Drop");
        let res = run_entry(js, &mut self.lifecycle, path.as_ref())
            .await
            .map_err(|error| redact_error(error, redactions.as_ref()));
        handle_unit_run_result(js, &self.exit_state, &self.oom_flag, res)
    }

    /// Runs an in-memory JavaScript or erasable TypeScript module once and
    /// blocks until its event loop drains.
    ///
    /// `name` determines module format (`.ts`, `.mts`, and `.vts` strip erasable
    /// TypeScript) and serves as the base for relative imports. Single-shot:
    /// shares the [`Error::RuntimeConsumed`] rule with [`Runtime::run_file`].
    /// Calling inside a Tokio runtime returns [`Error::BlockingInAsyncContext`];
    /// use [`Runtime::run_source_async`] there.
    pub fn run_source(&mut self, name: &str, source: &str) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        let redactions = self.redactions.clone();
        let Self {
            js,
            lifecycle,
            exit_state,
            oom_flag,
            ops,
            ..
        } = self;
        let js = js.as_mut().expect("the isolate is present until Drop");
        let ops = ops.as_ref().expect("the ops runtime is present until Drop");
        let res = ops
            .block_on(run_source_entry(js, lifecycle, name, source))
            .map_err(|error| redact_error(error, redactions.as_ref()));
        handle_unit_run_result(js, exit_state, oom_flag, res)
    }

    /// Asynchronous counterpart of [`Runtime::run_source`].
    pub async fn run_source_async(&mut self, name: &str, source: &str) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        let redactions = self.redactions.clone();
        let js = self.js.as_mut().expect("the isolate is present until Drop");
        let res = run_source_entry(js, &mut self.lifecycle, name, source)
            .await
            .map_err(|error| redact_error(error, redactions.as_ref()));
        handle_unit_run_result(js, &self.exit_state, &self.oom_flag, res)
    }

    fn check_ready_for_single_shot(&self) -> Result<(), Error> {
        if self.oom_flag.load(Ordering::Acquire) {
            return Err(Error::MemoryLimitExceeded);
        }
        if self.lifecycle != LifecycleState::Fresh || self.exit_state.borrow().exited {
            return Err(Error::RuntimeConsumed);
        }
        Ok(())
    }

    fn check_ready_for_session(&self) -> Result<(), Error> {
        if self.oom_flag.load(Ordering::Acquire) {
            return Err(Error::MemoryLimitExceeded);
        }
        if self.lifecycle == LifecycleState::SingleShotConsumed || self.exit_state.borrow().exited {
            return Err(Error::RuntimeConsumed);
        }
        Ok(())
    }

    fn check_ready_for_tests(&self) -> Result<(), Error> {
        if self.oom_flag.load(Ordering::Acquire) {
            return Err(Error::MemoryLimitExceeded);
        }
        if self.exit_state.borrow().exited {
            return Err(Error::RuntimeConsumed);
        }
        Ok(())
    }

    /// Loads and evaluates a local ECMAScript or erasable TypeScript file in
    /// multi-turn session mode, keeping the runtime reusable for subsequent
    /// [`Runtime::load_file`], [`Runtime::load_source`],
    /// [`Runtime::call_function`], and [`Runtime::call_export`] calls.
    ///
    /// Calling inside a Tokio runtime returns [`Error::BlockingInAsyncContext`];
    /// use [`Runtime::load_file_async`] there.
    pub fn load_file(&mut self, path: impl AsRef<Path>) -> Result<LoadedModule, Error> {
        self.check_ready_for_session()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        let ops = self
            .ops
            .take()
            .expect("the ops runtime is present until Drop");
        let res = ops.block_on(self.load_file_async(path));
        self.ops = Some(ops);
        res
    }

    /// Asynchronous counterpart of [`Runtime::load_file`].
    pub async fn load_file_async(&mut self, path: impl AsRef<Path>) -> Result<LoadedModule, Error> {
        self.check_ready_for_session()?;
        let (specifier, source) = prepare_entry(path.as_ref())?;
        self.load_prepared_module(specifier, source).await
    }

    /// Loads and evaluates an in-memory ECMAScript or erasable TypeScript
    /// module in multi-turn session mode, keeping the runtime reusable.
    ///
    /// Calling inside a Tokio runtime returns [`Error::BlockingInAsyncContext`];
    /// use [`Runtime::load_source_async`] there.
    pub fn load_source(&mut self, name: &str, source: &str) -> Result<LoadedModule, Error> {
        self.check_ready_for_session()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        let ops = self
            .ops
            .take()
            .expect("the ops runtime is present until Drop");
        let res = ops.block_on(self.load_source_async(name, source));
        self.ops = Some(ops);
        res
    }

    /// Asynchronous counterpart of [`Runtime::load_source`].
    pub async fn load_source_async(
        &mut self,
        name: &str,
        source: &str,
    ) -> Result<LoadedModule, Error> {
        self.check_ready_for_session()?;
        let (specifier, stripped) = prepare_source(name, source)?;
        self.load_prepared_module(specifier, stripped).await
    }

    async fn load_prepared_module(
        &mut self,
        specifier: Url,
        source: String,
    ) -> Result<LoadedModule, Error> {
        let spec_str = specifier.to_string();
        if self.loaded_specifiers.contains(&spec_str) {
            return Err(Error::HostMarshal(format!(
                "module `{spec_str}` is already loaded in this session"
            )));
        }
        self.lifecycle = LifecycleState::SessionActive;
        let redactions = self.redactions.clone();
        let exit_state = self.exit_state.clone();
        let js = self.js.as_mut().expect("the isolate is present until Drop");
        let res = async {
            let mod_id = js
                .load_side_es_module_from_code(&specifier, source)
                .await
                .map_err(Error::Core)?;
            let eval_fut = js.mod_evaluate(mod_id);
            if await_or_exit(
                Some(&exit_state),
                js.with_event_loop_promise(eval_fut, PollEventLoopOptions::default()),
            )
            .await?
            .is_none()
            {
                js.v8_isolate().cancel_terminate_execution();
            }
            Ok::<deno_core::ModuleId, Error>(mod_id)
        }
        .await
        .map_err(|error| redact_error(error, redactions.as_ref()));

        match handle_run_result(js, &self.exit_state, &self.oom_flag, res) {
            Ok(mod_id) => {
                self.loaded_specifiers.insert(spec_str.clone());
                Ok(LoadedModule {
                    runtime_id: self.runtime_id,
                    module_id: mod_id,
                    specifier: spec_str,
                })
            }
            Err(err) => Err(err),
        }
    }

    /// Invokes a previously captured [`JsFunctionHandle`] with `args`, driving
    /// any returned Promise and async host ops until settlement.
    ///
    /// Calling inside a Tokio runtime returns [`Error::BlockingInAsyncContext`];
    /// use [`Runtime::call_function_async`] there.
    pub fn call_function(
        &mut self,
        handle: JsFunctionHandle,
        args: Vec<HostValue>,
    ) -> Result<HostValue, Error> {
        self.check_ready_for_session()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        let ops = self
            .ops
            .take()
            .expect("the ops runtime is present until Drop");
        let res = ops.block_on(self.call_function_async(handle, args));
        self.ops = Some(ops);
        res
    }

    /// Asynchronous counterpart of [`Runtime::call_function`].
    pub async fn call_function_async(
        &mut self,
        handle: JsFunctionHandle,
        args: Vec<HostValue>,
    ) -> Result<HostValue, Error> {
        self.check_ready_for_session()?;
        self.lifecycle = LifecycleState::SessionActive;
        let func_global = self
            .callbacks
            .callbacks
            .borrow()
            .get(handle)
            .ok_or_else(|| Error::InvalidFunctionHandle(handle.as_raw()))?;
        self.call_global_function_async(&func_global, args).await
    }

    /// Looks up an exported function `export_name` on a loaded module and calls
    /// it with `args`, driving any returned Promise to settlement.
    ///
    /// Calling inside a Tokio runtime returns [`Error::BlockingInAsyncContext`];
    /// use [`Runtime::call_export_async`] there.
    pub fn call_export(
        &mut self,
        module: &LoadedModule,
        export_name: &str,
        args: Vec<HostValue>,
    ) -> Result<HostValue, Error> {
        self.check_ready_for_session()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        let ops = self
            .ops
            .take()
            .expect("the ops runtime is present until Drop");
        let res = ops.block_on(self.call_export_async(module, export_name, args));
        self.ops = Some(ops);
        res
    }

    /// Asynchronous counterpart of [`Runtime::call_export`].
    pub async fn call_export_async(
        &mut self,
        module: &LoadedModule,
        export_name: &str,
        args: Vec<HostValue>,
    ) -> Result<HostValue, Error> {
        self.check_ready_for_session()?;
        self.lifecycle = LifecycleState::SessionActive;
        if module.runtime_id != self.runtime_id {
            return Err(Error::ExportNotFound {
                module: module.specifier.clone(),
                export: export_name.to_string(),
            });
        }
        let js = self.js.as_mut().expect("the isolate is present until Drop");
        let ns_res = js
            .get_module_namespace(module.module_id)
            .map_err(Error::Core);
        let Some(ns_global) = handle_value_result(js, &self.exit_state, &self.oom_flag, ns_res)?
        else {
            return Ok(HostValue::Undefined);
        };
        let func_res = {
            deno_core::scope!(scope, js);
            let ns = v8::Local::new(scope, ns_global);
            match v8::String::new(scope, export_name) {
                None => Err(Error::HostMarshal(
                    "V8 export name allocation failed".to_string(),
                )),
                Some(key) if ns.has_own_property(scope, key.into()) != Some(true) => {
                    Err(Error::ExportNotFound {
                        module: module.specifier.clone(),
                        export: export_name.to_string(),
                    })
                }
                Some(key) => match ns.get(scope, key.into()) {
                    None => Err(Error::ExportNotFound {
                        module: module.specifier.clone(),
                        export: export_name.to_string(),
                    }),
                    Some(val) => match v8::Local::<v8::Function>::try_from(val) {
                        Ok(func) => Ok(v8::Global::new(scope, func)),
                        Err(_) => Err(Error::HostMarshal(format!(
                            "export `{export_name}` on `{}` is not a function",
                            module.specifier
                        ))),
                    },
                },
            }
        };
        let Some(func_global) =
            handle_value_result(js, &self.exit_state, &self.oom_flag, func_res)?
        else {
            return Ok(HostValue::Undefined);
        };
        self.call_global_function_async(&func_global, args).await
    }

    async fn call_global_function_async(
        &mut self,
        func_global: &v8::Global<v8::Function>,
        args: Vec<HostValue>,
    ) -> Result<HostValue, Error> {
        let js = self.js.as_mut().expect("the isolate is present until Drop");
        let v8_args_res = {
            deno_core::scope!(scope, js);
            let mut out = Vec::with_capacity(args.len());
            let mut marshal_err = None;
            for arg in &args {
                match host_value_to_v8(scope, arg, &self.callbacks, self.marshal_limits) {
                    Ok(local) => out.push(v8::Global::new(scope, local)),
                    Err(err) => {
                        marshal_err = Some(err.into_crate_error());
                        break;
                    }
                }
            }
            match marshal_err {
                Some(err) => Err(err),
                None => Ok(out),
            }
        };
        let Some(v8_args) = handle_value_result(js, &self.exit_state, &self.oom_flag, v8_args_res)?
        else {
            return Ok(HostValue::Undefined);
        };
        let redactions = self.redactions.clone();
        let exit_state = self.exit_state.clone();
        let call_fut = js.call_with_args(func_global, &v8_args);
        let call_res = await_or_exit(
            Some(&exit_state),
            js.with_event_loop_promise(call_fut, PollEventLoopOptions::default()),
        )
        .await;
        let res = match call_res {
            Ok(None) => {
                js.v8_isolate().cancel_terminate_execution();
                return Ok(HostValue::Undefined);
            }
            Ok(Some(settled)) => Ok(settled),
            Err(error) => Err(redact_error(error, redactions.as_ref())),
        };

        let Some(settled) = handle_value_result(js, &self.exit_state, &self.oom_flag, res)? else {
            return Ok(HostValue::Undefined);
        };
        let host_res = {
            deno_core::scope!(scope, js);
            let local = v8::Local::new(scope, settled);
            v8_to_host_value(scope, local, &self.callbacks).map_err(|err| err.into_crate_error())
        };
        match handle_value_result(js, &self.exit_state, &self.oom_flag, host_res)? {
            Some(val) => Ok(val),
            None => Ok(HostValue::Undefined),
        }
    }

    /// Releases a captured [`JsFunctionHandle`] back to V8's garbage collector.
    ///
    /// Returns `true` if the handle was active and removed, or `false` if it
    /// was already released or did not belong to this runtime.
    pub fn release_function(&mut self, handle: JsFunctionHandle) -> bool {
        self.callbacks.callbacks.borrow_mut().release(handle)
    }

    /// Runs the tests registered through the `test` built-in and returns their
    /// cumulative report.
    ///
    /// Call this after [`Runtime::run_file`] so tests registered after a
    /// top-level await are included. It can also be called on a fresh runtime;
    /// the report is then empty. The method blocks on this runtime's own
    /// current-thread executor, so it must not be called from inside a Tokio
    /// runtime; use [`Runtime::run_tests_async`] there.
    ///
    /// A failing test, a pending test, an unhandled rejection, or a bounded
    /// settle window that still reports event-loop work is recorded in the
    /// returned [`TestReport`], not as an `Err`. `Err` means the runner itself
    /// failed or its counts were inconsistent. The test module prints
    /// `ok`/`not ok` lines and a summary to the process's standard output; a
    /// test can replace `Deno.core`, so that output is observable but not a
    /// security boundary. The runtime is not a sandbox and a synchronous
    /// callback that never returns still hangs the process.
    ///
    /// The runner waits up to about 100 ms of event-loop turns after the tests.
    /// If the runtime still reports pending timers, async ops, imports, or
    /// rejection events, the verdict is marked unsettled and fails. Unrefed
    /// work that the event loop does not report is outside this check. The
    /// report does not cancel outstanding work; dropping the runtime discards
    /// it.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use vaeljs_core::Runtime;
    ///
    /// # fn main() -> Result<(), vaeljs_core::Error> {
    /// let mut runtime = Runtime::new()?;
    /// runtime.run_file("example.test.js")?;
    /// let report = runtime.run_tests()?;
    /// assert!(report.all_passed(), "{:?}", report.failures);
    /// # Ok(())
    /// # }
    /// ```
    pub fn run_tests(&mut self) -> Result<TestReport, Error> {
        self.check_ready_for_tests()?;
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        let Self {
            js,
            exit_state,
            ops,
            oom_flag,
            ..
        } = self;
        let js = js.as_mut().expect("the isolate is present until Drop");
        let ops = ops.as_ref().expect("the ops runtime is present until Drop");
        let res = ops.block_on(run_tests(js, self.test_filter.as_deref()));
        let Some(report) = handle_value_result(js, exit_state, oom_flag, res)? else {
            return Err(Error::TestRunner(
                "process exited before test runner completed".to_string(),
            ));
        };
        Ok(report)
    }

    /// Runs the registered tests on the caller's executor.
    ///
    /// This is the asynchronous form of [`Runtime::run_tests`]. It has the same
    /// reporting contract and can be polled on any executor; the runtime's own
    /// driver thread services V8's delayed foreground tasks. A callback that
    /// never settles is bounded by its per-test timeout (30 seconds by default),
    /// but a callback that blocks the isolate synchronously is not interruptible.
    pub async fn run_tests_async(&mut self) -> Result<TestReport, Error> {
        self.check_ready_for_tests()?;
        let js = self.js.as_mut().expect("the isolate is present until Drop");
        let res = run_tests(js, self.test_filter.as_deref()).await;
        let Some(report) = handle_value_result(js, &self.exit_state, &self.oom_flag, res)? else {
            return Err(Error::TestRunner(
                "process exited before test runner completed".to_string(),
            ));
        };
        Ok(report)
    }
}

/// Redacts remote module URLs from a V8 error when remote loading is enabled.
fn redact_error(error: Error, redactions: Option<&Redactions>) -> Error {
    match (error, redactions) {
        (Error::Core(error), Some(redactions)) => Error::Core(redact_core_error(error, redactions)),
        (other, _) => other,
    }
}

/// Normalizes an OOM termination or `node:process` `exit()` termination into the
/// appropriate [`Error`] / `Ok` result while clearing V8's termination flag.
fn handle_run_result<T>(
    js: &mut JsRuntime,
    exit_state: &Rc<RefCell<ProcessExitState>>,
    oom_flag: &AtomicBool,
    result: Result<T, Error>,
) -> Result<T, Error> {
    if oom_flag.load(Ordering::Acquire) {
        js.v8_isolate().cancel_terminate_execution();
        return Err(Error::MemoryLimitExceeded);
    }
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    if current_worker_termination().is_some_and(|t| t.is_terminated()) {
        js.v8_isolate().cancel_terminate_execution();
    }
    if exit_state.borrow().exited {
        js.v8_isolate().cancel_terminate_execution();
        // `run_*` callers expect `Ok(())`; `load_*` callers cannot continue if `process.exit` ran.
    }
    result
}

/// Variant of [`handle_run_result`] specifically for `run_*` (`Result<(), Error>`)
/// where `process.exit()` succeeds cleanly as `Ok(())`.
fn handle_unit_run_result(
    js: &mut JsRuntime,
    exit_state: &Rc<RefCell<ProcessExitState>>,
    oom_flag: &AtomicBool,
    result: Result<(), Error>,
) -> Result<(), Error> {
    if oom_flag.load(Ordering::Acquire) {
        js.v8_isolate().cancel_terminate_execution();
        return Err(Error::MemoryLimitExceeded);
    }
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    if current_worker_termination().is_some_and(|t| t.is_terminated()) {
        js.v8_isolate().cancel_terminate_execution();
        return Ok(());
    }
    if exit_state.borrow().exited {
        js.v8_isolate().cancel_terminate_execution();
        return Ok(());
    }
    result
}

fn handle_value_result<T>(
    js: &mut JsRuntime,
    exit_state: &Rc<RefCell<ProcessExitState>>,
    oom_flag: &AtomicBool,
    result: Result<T, Error>,
) -> Result<Option<T>, Error> {
    if oom_flag.load(Ordering::Acquire) {
        js.v8_isolate().cancel_terminate_execution();
        return Err(Error::MemoryLimitExceeded);
    }
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    if current_worker_termination().is_some_and(|t| t.is_terminated()) {
        js.v8_isolate().cancel_terminate_execution();
        return Ok(None);
    }
    if exit_state.borrow().exited {
        js.v8_isolate().cancel_terminate_execution();
        return Ok(None);
    }
    result.map(Some)
}

impl Drop for Runtime {
    /// Stops the isolate and then the driver without blocking.
    ///
    /// Captured `v8::Global<v8::Function>` handles and near-heap-limit callbacks
    /// are cleared before dropping `JsRuntime`, while `driver` is entered so any
    /// pending futures or resources (such as `vael:db` / `sqlx` pool
    /// connections) that spawn cleanup work on drop see a live Tokio context.
    fn drop(&mut self) {
        {
            let _guard = self.driver.as_ref().map(tokio::runtime::Runtime::enter);
            self.callbacks.callbacks.borrow_mut().clear();
            if let Some(js) = self.js.as_mut() {
                #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
                crate::otel::shutdown_state(js);
                crate::fs::shutdown(js);
                #[cfg(feature = "node-compat")]
                crate::node_compat::cancel_web_fetches(js);
                #[cfg(feature = "node-compat")]
                {
                    let op_state_rc = js.op_state();
                    let mut op_state = op_state_rc.borrow_mut();
                    if let Some(signals) = op_state.try_borrow_mut::<ProcessSignalState>() {
                        // Dropping subscriptions restores default signal
                        // dispositions while the isolate is still alive.
                        signals.clear_subscriptions();
                    }
                    if let Some(process) =
                        op_state.try_borrow_mut::<crate::node_compat::NodeProcessState>()
                    {
                        // Release only this runtime's raw-mode leases.
                        process.release_raw_mode_leases();
                    }
                }
                js.v8_isolate().cancel_terminate_execution();
                #[cfg(feature = "native-addons")]
                vaeljs_napi::shutdown(js);
                js.remove_near_heap_limit_callback(0);
                js.v8_isolate().remove_slot::<SharedHostCallbackRegistry>();
            }
            drop(self.js.take());
        }
        if let Some(ops) = self.ops.take() {
            ops.shutdown_background();
        }
        if let Some(driver) = self.driver.take() {
            driver.shutdown_background();
        }
    }
}

#[cfg(test)]
mod fs_lifecycle_tests {
    use super::*;

    // Critical GC/teardown ownership cannot be forced by a portable JS module.
    #[test]
    fn fs_native_weak_finalizer_releases_unreachable_receiver() {
        let directory = tempfile::tempdir().unwrap();
        let path = serde_json::to_string(directory.path().join("file").to_str().unwrap()).unwrap();
        let mut runtime = Runtime::new().unwrap();
        let js = runtime.js.as_mut().unwrap();
        let table = crate::fs::resource_table(js);
        js.execute_script(
            "create-fs-resource",
            format!("globalThis.kept = Vael.getBuiltInModule('vael:fs').createSync({path});"),
        )
        .unwrap();
        assert_eq!(table.len(), 1);
        js.v8_isolate().low_memory_notification();
        assert_eq!(table.len(), 1, "live receiver must be retained");
        js.execute_script("release-fs-resource", "globalThis.kept = null;")
            .unwrap();
        js.v8_isolate().low_memory_notification();
        assert_eq!(table.len(), 0, "native weak callback must finalize");
    }

    // Critical shutdown-vs-lease race requires dropping the owning Rust runtime.
    #[cfg(unix)]
    #[test]
    fn fs_teardown_cancels_active_lock_and_releases_lease() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("file");
        let blocker = std::fs::File::create(&path).unwrap();
        blocker.lock().unwrap();
        let path = serde_json::to_string(path.to_str().unwrap()).unwrap();
        let mut runtime = Runtime::new().unwrap();
        let driver = runtime.ops.as_ref().unwrap().handle().clone();
        let _entered = driver.enter();
        let js = runtime.js.as_mut().unwrap();
        let table = crate::fs::resource_table(js);
        js.execute_script(
            "pending-fs-lock",
            format!(
                r#"
            globalThis.kept = Vael.getBuiltInModule("vael:fs").openSync({path});
            globalThis.pending = kept.lock();
        "#
            ),
        )
        .unwrap();
        assert_eq!(table.len(), 1);
        drop(runtime);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !table.is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            table.is_empty(),
            "shutdown must cancel lock polling and collect ownership"
        );
        blocker.unlock().unwrap();
    }
}

/// Pre-loads every [`HostModule`]'s internal `"vael-host-native:*"` module
/// before `hide_deno_namespace` removes `globalThis.Deno`, and registers all
/// `vael:*` embedder [`HostModule`]s into the `Vael` built-in registry so
/// `Vael.getBuiltInModule` and `Vael.getBuiltInModulesList` match ESM `import`s.
fn install_vael_host_modules(js: &mut JsRuntime, modules: &[HostModule]) -> Result<(), Error> {
    for (idx, module) in modules.iter().enumerate() {
        let module_id = u32::try_from(idx).expect("host module count fits u32");
        let native_specifier = module.native_specifier();
        let native_source = generate_native_module_source(module_id, module);
        js.lazy_load_es_module_with_code(native_specifier, native_source)
            .map_err(Error::Core)?;

        if !module.specifier().starts_with("vael:") {
            continue;
        }
        let spec_url = Url::parse(module.specifier()).map_err(|err| {
            Error::NativeBuiltins(format!(
                "invalid host module specifier `{}`: {err}",
                module.specifier()
            ))
        })?;
        let mod_id = poll_sync_module_future(Box::pin(js.load_side_es_module(&spec_url)))?;
        let eval_fut = js.mod_evaluate(mod_id);
        poll_sync_module_future(Box::pin(
            js.with_event_loop_promise(eval_fut, PollEventLoopOptions::default()),
        ))?;
        let ns_global = js.get_module_namespace(mod_id)?;
        deno_core::scope!(scope, js);
        let global = scope.get_current_context().global(scope);
        let hook_key = v8::String::new(scope, "__vaelRegisterHostModule")
            .ok_or_else(|| Error::NativeBuiltins("V8 string allocation failed".to_string()))?;
        let Some(hook_val) = global.get(scope, hook_key.into()) else {
            continue;
        };
        let Ok(hook_fn) = v8::Local::<v8::Function>::try_from(hook_val) else {
            continue;
        };
        let spec_v8 = v8::String::new(scope, module.specifier())
            .ok_or_else(|| Error::NativeBuiltins("V8 string allocation failed".to_string()))?;
        let ns_local = v8::Local::new(scope, ns_global);
        let recv = v8::undefined(scope).into();
        if hook_fn
            .call(scope, recv, &[spec_v8.into(), ns_local.into()])
            .is_none()
        {
            return Err(Error::NativeBuiltins(format!(
                "failed to register host module `{}` on Vael registry",
                module.specifier()
            )));
        }
    }
    Ok(())
}

/// Removes built-in specifiers from the `Vael` registry when the parent runtime
/// overrode those built-ins, so children cannot restore overridden originals via
/// `Vael.getBuiltInModule`.
fn disable_vael_builtins(js: &mut JsRuntime, blocked: &[String]) -> Result<(), Error> {
    let blocked_iter = || blocked.iter().map(String::as_str);
    let mut vael_specs: Vec<&str> = blocked
        .iter()
        .map(String::as_str)
        .filter(|spec| spec.starts_with("vael:"))
        .collect();
    for spec in crate::builtins::active_specifiers() {
        if vaeljs_module_policy::is_builtin_blocked(spec, blocked_iter())
            && !vael_specs.contains(&spec)
        {
            vael_specs.push(spec);
        }
    }
    if vael_specs.is_empty() {
        return Ok(());
    }
    deno_core::scope!(scope, js);
    let global = scope.get_current_context().global(scope);
    let Some(hook_key) = v8::String::new(scope, "__vaelDisableBuiltIn") else {
        return Err(Error::NativeBuiltins(
            "V8 string allocation failed".to_string(),
        ));
    };
    let Some(hook_val) = global.get(scope, hook_key.into()) else {
        return Ok(());
    };
    let Ok(hook_fn) = v8::Local::<v8::Function>::try_from(hook_val) else {
        return Ok(());
    };
    let recv = v8::undefined(scope).into();
    for specifier in vael_specs {
        let Some(spec_v8) = v8::String::new(scope, specifier) else {
            return Err(Error::NativeBuiltins(
                "V8 string allocation failed".to_string(),
            ));
        };
        if hook_fn.call(scope, recv, &[spec_v8.into()]).is_none() {
            return Err(Error::NativeBuiltins(format!(
                "failed to disable overridden built-in `{specifier}`"
            )));
        }
    }
    Ok(())
}

/// Removes all temporary built-in registry hooks from `globalThis`.
fn remove_builtin_registry_hooks(js: &mut JsRuntime) {
    deno_core::scope!(scope, js);
    let global = scope.get_current_context().global(scope);
    for name in [
        "__vaelRegisterHostModule",
        "__vaelDisableBuiltIn",
        "__vaelRegisterNodeBuiltIns",
    ] {
        if let Some(key) = v8::String::new(scope, name) {
            let _ = global.delete(scope, key.into());
        }
    }
}

const PROMISE_HOOKS_TEMP: &str = "__vaelPromiseHooksCarrier";

/// Bootstrap script that creates the private promise-hook carrier and, when
/// `Deno.core.setPromiseHooks` exists, adopts the multiplexer into it.
///
/// The carrier is the script's completion value. It is not stored on
/// `globalThis`.
fn promise_hooks_bootstrap_source() -> String {
    let mut script = String::from(
        r#"(() => {
            const carrier = "#,
    );
    script.push_str(vaeljs_builtins::PROMISE_HOOKS_CARRIER_SOURCE);
    script.push_str(
        r#";
            const core = globalThis.Deno && globalThis.Deno.core;
            const setPromiseHooks = core && core.setPromiseHooks;
            if (typeof setPromiseHooks !== "function" || typeof carrier.adopt !== "function") {
                return carrier;
            }
            const freeze = Object.freeze;
            const create = Object.create;
            const WeakMapCtor = WeakMap;
            const weakMapGet = Function.prototype.call.bind(WeakMap.prototype.get);
            const weakMapSet = Function.prototype.call.bind(WeakMap.prototype.set);
            const arrayPush = Function.prototype.call.bind(Array.prototype.push);
            const subs = [];
            const states = new WeakMapCtor();
            let stackTop = null;
            const registry = {
                __proto__: null,
                __vaelHookInstalled: true,
                register(capture, restore, _isActive, resolve) {
                    if (typeof capture !== "function" || typeof restore !== "function") return;
                    arrayPush(subs, { __proto__: null, capture, restore, resolve });
                },
                __resolve(promise) {
                    if (subs.length === 0) return;
                    let m = null;
                    try {
                        m = weakMapGet(states, promise);
                    } catch {
                        m = null;
                    }
                    if (!m) return;
                    for (let i = 0; i < subs.length; i += 1) {
                        const resolve = subs[i].resolve;
                        if (typeof resolve !== "function") continue;
                        try {
                            resolve(m[i]);
                        } catch {
                            // A failing subscriber must not block the others.
                        }
                    }
                },
                __init(promise) {
                    if (subs.length === 0) return;
                    const m = create(null);
                    for (let i = 0; i < subs.length; i += 1) {
                        try {
                            m[i] = subs[i].capture();
                        } catch {
                            m[i] = undefined;
                        }
                    }
                    try {
                        weakMapSet(states, promise, m);
                    } catch {
                        // Non-object promises cannot carry context; ignore.
                    }
                },
                __before(promise) {
                    if (subs.length === 0) {
                        stackTop = { __proto__: null, prevs: null, count: 0, prev: stackTop };
                        return;
                    }
                    let m = null;
                    try {
                        m = weakMapGet(states, promise);
                    } catch {
                        m = null;
                    }
                    if (!m) {
                        stackTop = { __proto__: null, prevs: null, count: 0, prev: stackTop };
                        return;
                    }
                    const prevs = create(null);
                    for (let i = 0; i < subs.length; i += 1) {
                        try {
                            prevs[i] = subs[i].restore(m[i]);
                        } catch {
                            prevs[i] = undefined;
                        }
                    }
                    stackTop = { __proto__: null, prevs, count: subs.length, prev: stackTop };
                },
                __after() {
                    const node = stackTop;
                    if (!node) return;
                    stackTop = node.prev;
                    const prevs = node.prevs;
                    if (!prevs) return;
                    for (let i = node.count - 1; i >= 0; i -= 1) {
                        try {
                            subs[i].restore(prevs[i]);
                        } catch {
                            // Isolate a failing hook from the others.
                        }
                    }
                },
            };
            freeze(registry);
            carrier.adopt(registry);
            setPromiseHooks(
                (promise) => registry.__init(promise),
                (promise) => registry.__before(promise),
                () => registry.__after(),
                (promise) => registry.__resolve(promise),
            );
            return carrier;
        })()"#,
    );
    script
}

/// Puts the bootstrap carrier on `globalThis` for the immediately following
/// builtins script. The script must delete the property before it returns;
/// [`clear_promise_hooks_carrier`] removes it if that script throws.
fn publish_promise_hooks_carrier(
    js: &mut JsRuntime,
    carrier: &v8::Global<v8::Value>,
) -> Result<(), Error> {
    deno_core::scope!(scope, js);
    let global = scope.get_current_context().global(scope);
    let Some(key) = v8::String::new(scope, PROMISE_HOOKS_TEMP) else {
        return Err(Error::NativeBuiltins(
            "cannot allocate promise-hooks carrier key".to_string(),
        ));
    };
    let value = v8::Local::new(scope, carrier);
    if global.set(scope, key.into(), value).is_none() {
        return Err(Error::NativeBuiltins(
            "cannot install promise-hooks carrier".to_string(),
        ));
    }
    Ok(())
}

/// Removes the temporary promise-hooks carrier property, if present.
fn clear_promise_hooks_carrier(js: &mut JsRuntime) {
    deno_core::scope!(scope, js);
    let global = scope.get_current_context().global(scope);
    if let Some(key) = v8::String::new(scope, PROMISE_HOOKS_TEMP) {
        let _ = global.delete(scope, key.into());
    }
}

/// Deletes `globalThis.Deno` and `globalThis.__bootstrap` after bootstrap has
/// captured `Deno.core`, and scrubs dangerous ops from `Deno.core.ops`.
///
/// `deno_core`'s `00_infra.js`, `01_core.js`, and `02_timers.js` close over
/// `Deno.core` before this runs, and vael builtins capture `Deno.core.ops` the
/// same way. Event-loop polling and dynamic `import()` keep those closures, so
/// removing the globals does not break `poll_event_loop`.
fn hide_deno_namespace(js: &mut JsRuntime, scrub_web_globals: bool) -> Result<(), Error> {
    #[cfg(feature = "test-support")]
    const TEST_SUPPORT_STASH: &str = r#"
  if (core && ops) {
    const support = Object.create(null);
    for (const name of [
      "op_vael_cron_test_advance",
      "op_vael_http_set_test_timeouts",
      "op_vael_crypto_test_worker_placement",
      "op_vael_crypto_test_password_placement",
      "op_vael_crypto_test_shamir_placement",
      "op_vael_crypto_async_submit",
      "op_vael_crypto_pbkdf2_async_submit",
    ]) {
      if (typeof ops[name] === "function") {
        support[name] = ops[name];
      }
    }
    if (typeof core.createTimer === "function") {
      support.createTimer = core.createTimer.bind(core);
    }
    Object.freeze(support);
    Object.defineProperty(globalThis, "__vaelTestSupport", {
      value: support,
      enumerable: false,
      writable: false,
      configurable: false,
    });
  }
"#;
    #[cfg(not(feature = "test-support"))]
    const TEST_SUPPORT_STASH: &str = "";

    static HIDE_DEFAULT: OnceLock<&'static str> = OnceLock::new();
    static HIDE_SCRUB_WEB: OnceLock<&'static str> = OnceLock::new();
    let cache = if scrub_web_globals {
        &HIDE_SCRUB_WEB
    } else {
        &HIDE_DEFAULT
    };
    let script: &'static str = cache.get_or_init(|| {
        let scrub_queue_microtask = if scrub_web_globals {
            r#"
  if ("queueMicrotask" in globalThis) {
    if (delete globalThis.queueMicrotask !== true || typeof globalThis.queueMicrotask !== "undefined") {
      throw new Error("cannot scrub globalThis.queueMicrotask");
    }
  }"#
        } else {
            ""
        };
        Box::leak(
            format!(
                r#""use strict";
(function hideDenoNamespace() {{
  const deno = globalThis.Deno;
  const core = deno && deno.core;
  const ops = core && core.ops;
  if (ops) {{
    for (const name of [
      "op_import_sync",
      "op_import_sync_with_source",
      "op_eval_context",
      "op_compile_function",
    ]) {{
      if (name in ops) {{
        if (delete ops[name] !== true || typeof ops[name] !== "undefined" || name in ops) {{
          throw new Error("cannot scrub Deno.core.ops." + name);
        }}
      }}
    }}
  }}
  {TEST_SUPPORT_STASH}
  for (const key of ["Deno", "__bootstrap"]) {{
    const desc = Object.getOwnPropertyDescriptor(globalThis, key);
    if (desc !== undefined && desc.configurable === false) {{
      throw new Error("cannot hide globalThis." + key);
    }}
    if (key in globalThis) {{
      if (delete globalThis[key] !== true) {{
        throw new Error("cannot delete globalThis." + key);
      }}
    }}
    if (typeof globalThis[key] !== "undefined" || key in globalThis) {{
      throw new Error("globalThis." + key + " is still visible");
    }}
  }}
  {scrub_queue_microtask}
  return true;
}})()"#,
            )
            .into_boxed_str(),
        )
    });

    js.execute_script("<vaeljs:hide-deno>", script)
        .map(|_| ())
        .map_err(|error| Error::Core(error.into()))
}

/// Loads, evaluates, and runs one entry module on an existing isolate.
async fn run_entry(
    js: &mut JsRuntime,
    lifecycle: &mut LifecycleState,
    path: &Path,
) -> Result<(), Error> {
    if *lifecycle != LifecycleState::Fresh {
        return Err(Error::RuntimeConsumed);
    }
    let (specifier, source) = prepare_entry(path)?;
    evaluate_entry(js, lifecycle, specifier, source).await
}

/// Loads, evaluates, and runs one in-memory module on an existing isolate.
async fn run_source_entry(
    js: &mut JsRuntime,
    lifecycle: &mut LifecycleState,
    name: &str,
    source: &str,
) -> Result<(), Error> {
    if *lifecycle != LifecycleState::Fresh {
        return Err(Error::RuntimeConsumed);
    }
    let (specifier, stripped) = prepare_source(name, source)?;
    evaluate_entry(js, lifecycle, specifier, stripped).await
}

/// Loads and runs one remote entry module on an existing isolate.
async fn run_remote_entry(
    js: &mut JsRuntime,
    lifecycle: &mut LifecycleState,
    loader: &FileModuleLoader,
    remote: &RemoteClient,
    url: &str,
) -> Result<(), Error> {
    if *lifecycle != LifecycleState::Fresh {
        return Err(Error::RuntimeConsumed);
    }
    let entry = prepare_url_entry(remote, url)?;
    let specifier = entry.requested.clone();
    loader.set_entry(entry);
    *lifecycle = LifecycleState::SingleShotConsumed;
    let module = js.load_main_es_module(&specifier).await?;
    finish_entry(js, module).await
}

/// Marks the runtime consumed, then loads, evaluates, and drains one module.
///
/// Preparation has already succeeded, so every failure from here on leaves the
/// runtime consumed.
async fn evaluate_entry(
    js: &mut JsRuntime,
    lifecycle: &mut LifecycleState,
    specifier: Url,
    source: String,
) -> Result<(), Error> {
    *lifecycle = LifecycleState::SingleShotConsumed;
    let module = js.load_main_es_module_from_code(&specifier, source).await?;
    finish_entry(js, module).await
}

/// Evaluates a loaded main module and drains the event loop.
async fn finish_entry(js: &mut JsRuntime, module: deno_core::ModuleId) -> Result<(), Error> {
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    {
        if let Some(termination) = current_worker_termination() {
            if termination.is_terminated() {
                js.v8_isolate().cancel_terminate_execution();
                return Ok(());
            }
            // A worker parked on a ref'd timer must still exit promptly when
            // its parent terminates it. Polling termination first keeps a
            // newly requested termination from running another JS turn.
            tokio::select! {
                biased;
                _ = termination.wait() => {
                    js.v8_isolate().terminate_execution();
                    js.v8_isolate().cancel_terminate_execution();
                    return Ok(());
                }
                result = evaluate_and_drain_entry(js, module) => {
                    if termination.is_terminated() {
                        js.v8_isolate().cancel_terminate_execution();
                        return Ok(());
                    }
                    return result;
                }
            }
        }
    }
    evaluate_and_drain_entry(js, module).await
}

/// Awaits `fut` unless `process.exit()` is signaled first.
///
/// Returns `Ok(None)` as soon as the runtime records an exit, dropping `fut`
/// so pending timers, async ops, and event-loop work cannot keep running.
async fn await_or_exit<F, T, E>(
    exit_state: Option<&Rc<RefCell<ProcessExitState>>>,
    fut: F,
) -> Result<Option<T>, Error>
where
    F: std::future::Future<Output = Result<T, E>>,
    Error: From<E>,
{
    // All `await_or_exit` callers drive the event loop; credit parked
    // pending time to the idle counter (see `track_event_loop_idle`).
    let fut = track_event_loop_idle(fut);
    let Some(state) = exit_state else {
        return fut.await.map(Some).map_err(Error::from);
    };
    if state.borrow().exited {
        return Ok(None);
    }
    let notify = Arc::clone(&state.borrow().exit_notify);
    tokio::pin!(fut);
    let notified = notify.notified();
    tokio::pin!(notified);
    tokio::select! {
        biased;
        () = &mut notified => Ok(None),
        res = &mut fut => res.map(Some).map_err(Error::from),
    }
}

fn process_signal_pending_names(js: &JsRuntime) -> Vec<String> {
    let op_state = js.op_state();
    let borrowed = op_state.borrow();
    match borrowed.try_borrow::<ProcessSignalState>() {
        Some(state) => state.take_pending(),
        None => Vec::new(),
    }
}

fn process_signal_has_pending(js: &JsRuntime) -> bool {
    let op_state = js.op_state();
    let borrowed = op_state.borrow();
    match borrowed.try_borrow::<ProcessSignalState>() {
        Some(state) => state.has_pending(),
        None => false,
    }
}

fn process_signal_notify(js: &JsRuntime) -> Option<Arc<tokio::sync::Notify>> {
    let op_state = js.op_state();
    let borrowed = op_state.borrow();
    borrowed
        .try_borrow::<ProcessSignalState>()
        .map(|state| Arc::clone(&state.notify))
}

async fn dispatch_pending_process_signals(
    js: &mut JsRuntime,
    exit_state: Option<&Rc<RefCell<ProcessExitState>>>,
) -> Result<bool, Error> {
    let mut dispatched_any = false;
    loop {
        let names = process_signal_pending_names(js);
        if names.is_empty() {
            return Ok(dispatched_any);
        }
        let dispatch_fn = {
            let op_state = js.op_state();
            let borrowed = op_state.borrow();
            borrowed
                .try_borrow::<ProcessLifecycleState>()
                .and_then(|state| state.signal.clone())
        };
        let Some(dispatch_fn) = dispatch_fn else {
            return Ok(dispatched_any);
        };
        for name in &names {
            dispatched_any = true;
            let arg_globals = {
                deno_core::scope!(scope, js);
                let Some(value) = v8::String::new(scope, name) else {
                    continue;
                };
                let local: v8::Local<'_, v8::Value> = value.into();
                vec![v8::Global::new(scope, local)]
            };
            let call_fut = js.call_with_args(&dispatch_fn, &arg_globals);
            match await_or_exit(
                exit_state,
                js.with_event_loop_promise(call_fut, PollEventLoopOptions::default()),
            )
            .await
            {
                Ok(_) => {}
                Err(err) => {
                    let exited = exit_state.is_some_and(|state| state.borrow().exited);
                    if exited {
                        return Ok(dispatched_any);
                    }
                    return Err(err);
                }
            }
        }
    }
}

async fn call_process_finish(
    js: &mut JsRuntime,
    exit_state: Option<&Rc<RefCell<ProcessExitState>>>,
    fatal: bool,
) -> Result<(), Error> {
    let finish_fn = {
        let op_state = js.op_state();
        let borrowed = op_state.borrow();
        borrowed
            .try_borrow::<ProcessLifecycleState>()
            .and_then(|state| {
                if fatal {
                    state.finish_fatal.clone()
                } else {
                    state.finish.clone()
                }
            })
    };
    let Some(finish_fn) = finish_fn else {
        return Ok(());
    };
    let call_fut = js.call(&finish_fn);
    match await_or_exit(
        exit_state,
        js.with_event_loop_promise(call_fut, PollEventLoopOptions::default()),
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(err) => {
            let exited = exit_state.is_some_and(|state| state.borrow().exited);
            if exited { Ok(()) } else { Err(err) }
        }
    }
}

async fn evaluate_and_drain_entry(
    js: &mut JsRuntime,
    module: deno_core::ModuleId,
) -> Result<(), Error> {
    let exit_state = js
        .op_state()
        .borrow()
        .try_borrow::<Rc<RefCell<ProcessExitState>>>()
        .cloned();
    if let Some(state) = &exit_state {
        state.borrow_mut().node_test_entry_active = true;
    }
    let exited = || {
        exit_state
            .as_ref()
            .is_some_and(|state| state.borrow().exited)
    };
    // Separate completion of top-level await from draining detached work:
    // node:test can run root teardown after registration even if that teardown
    // is what clears a ref'ed timer.
    let evaluation = js.mod_evaluate(module);
    let result = await_or_exit(
        exit_state.as_ref(),
        js.with_event_loop_promise(evaluation, PollEventLoopOptions::default()),
    )
    .await;
    let done = exit_state.as_ref().and_then(|state| {
        let mut state = state.borrow_mut();
        state.node_test_entry_active = false;
        if state.exited {
            state.node_test_entry_done = None;
            None
        } else {
            state.node_test_entry_done.take()
        }
    });
    match result {
        Ok(None) => return Ok(()),
        Ok(Some(_)) => {}
        Err(err) => {
            if exited() {
                return Ok(());
            }
            let _ = call_process_finish(js, exit_state.as_ref(), true).await;
            return Err(err);
        }
    }
    if exited() {
        return Ok(());
    }
    if let Some(done) = done {
        let call = js.call(&done);
        match await_or_exit(
            exit_state.as_ref(),
            js.with_event_loop_promise(call, PollEventLoopOptions::default()),
        )
        .await
        {
            Ok(None) => return Ok(()),
            Ok(Some(_)) => {}
            Err(err) => {
                if exited() {
                    return Ok(());
                }
                let _ = call_process_finish(js, exit_state.as_ref(), true).await;
                return Err(err);
            }
        }
    }
    if exited() {
        return Ok(());
    }
    if exit_state.is_some() {
        // Signals queued during evaluation dispatch before the drain.
        if let Err(err) = dispatch_pending_process_signals(js, exit_state.as_ref()).await {
            if exited() {
                return Ok(());
            }
            let _ = call_process_finish(js, exit_state.as_ref(), true).await;
            return Err(err);
        }
        loop {
            // Select signal wakeups against the event-loop drain instead
            // of terminating execution: dropping and re-entering the poll
            // future keeps pending timer/op futures alive across dispatch.
            let Some(notify) = process_signal_notify(js) else {
                match await_or_exit(
                    exit_state.as_ref(),
                    js.run_event_loop(PollEventLoopOptions::default()),
                )
                .await
                {
                    Ok(None) => return Ok(()),
                    Ok(Some(())) => break,
                    Err(err) => {
                        if exited() {
                            return Ok(());
                        }
                        let _ = call_process_finish(js, exit_state.as_ref(), true).await;
                        return Err(err);
                    }
                }
            };
            let notified = notify.notified();
            tokio::pin!(notified);
            let _ = notified.as_mut().enable();
            let dispatched_pending = process_signal_has_pending(js)
                && dispatch_pending_process_signals(js, exit_state.as_ref()).await?;
            if dispatched_pending {
                if exited() {
                    return Ok(());
                }
                continue;
            }
            enum DrainOutcome {
                Signaled,
                Completed(Result<Option<()>, Error>),
            }
            let outcome = {
                let run_fut = await_or_exit(
                    exit_state.as_ref(),
                    js.run_event_loop(PollEventLoopOptions::default()),
                );
                tokio::pin!(run_fut);
                tokio::select! {
                    biased;
                    _ = &mut notified => DrainOutcome::Signaled,
                    drained = &mut run_fut => DrainOutcome::Completed(drained),
                }
            };
            match outcome {
                DrainOutcome::Signaled => continue,
                DrainOutcome::Completed(drained) => match drained {
                    Ok(None) => return Ok(()),
                    Ok(Some(())) => {
                        if dispatch_pending_process_signals(js, exit_state.as_ref()).await? {
                            if exited() {
                                return Ok(());
                            }
                            continue;
                        }
                        break;
                    }
                    Err(err) => {
                        if exited() {
                            js.v8_isolate().cancel_terminate_execution();
                            return Ok(());
                        }
                        if process_signal_has_pending(js)
                            && dispatch_pending_process_signals(js, exit_state.as_ref()).await?
                        {
                            if exited() {
                                return Ok(());
                            }
                            continue;
                        }
                        let _ = call_process_finish(js, exit_state.as_ref(), true).await;
                        return Err(err);
                    }
                },
            }
        }
        if exited() {
            return Ok(());
        }
        call_process_finish(js, exit_state.as_ref(), false).await?;
        return Ok(());
    }
    Ok(track_event_loop_idle(js.run_event_loop(PollEventLoopOptions::default())).await?)
}

/// The JavaScript expression the host evaluates to run the queued tests.
///
/// `throwOnFailure: false` makes the runner return its report even when tests
/// failed; the host decides the exit status. `Vael` and its module registry are
/// installed as non-writable globals before user code runs.
const TEST_RUN_SCRIPT: &str =
    r#"Vael.getBuiltInModule("vael:test").run({ throwOnFailure: false, settle: true })"#;

/// Encodes `value` as a JSON string literal for the test-runner script.
///
/// Solo-feature builds compile this runner without optional `serde_json`, so
/// the filter is quoted here. U+2028 and U+2029 are escaped because the result
/// is embedded in JavaScript source, not parsed as JSON.
fn json_string_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Runs the `test` built-in and reads its cumulative report.
async fn run_tests(js: &mut JsRuntime, filter: Option<&str>) -> Result<TestReport, Error> {
    let script = match filter {
        Some(filter) => format!(
            r#"Vael.getBuiltInModule("vael:test").run({{ throwOnFailure: false, settle: true, filter: {} }})"#,
            json_string_literal(filter)
        ),
        None => TEST_RUN_SCRIPT.to_owned(),
    };
    let value = js
        .execute_script("<vaeljs:test>", script)
        .map_err(|error| Error::Core(deno_core::error::CoreErrorKind::Js(error).into_box()))?;
    // `resolve` watches the promise but does not advance the event loop by
    // itself; a timer or async op inside the runner would never settle. Drive
    // both until the report resolves.
    let resolution = js.resolve(value);
    let value = track_event_loop_idle(
        js.with_event_loop_promise(resolution, PollEventLoopOptions::default()),
    )
    .await
    .map_err(Error::Core)?;
    read_test_report(js, value)
}

/// Rejects unknown import-attribute keys and unsupported `type` values.
///
/// `deno_core` strips attributes down to `RequestedModuleType` before the
/// loader runs, so an extra key such as `extra` is only visible here. Throwing
/// aborts the import instead of ignoring the key. A failed string allocation
/// still throws, so the callback never returns success.
fn validate_import_attributes(
    scope: &mut v8::PinScope,
    attributes: &HashMap<String, String>,
    context: &deno_core::ImportAttributesContext,
) {
    let pairs = attributes
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()));
    let checked = vaeljs_module_policy::import_attr::validate_attributes(pairs).and_then(|kind| {
        if let Some(kind) = kind {
            vaeljs_module_policy::import_attr::reject_builtin_attribute(&context.specifier, kind)?;
        }
        Ok(())
    });
    if let Err(error) = checked {
        let message = format!("{}{}", error.message, context.format_location());
        throw_import_attribute_exception(scope, &message);
    }
}

const ATTRIBUTE_EXCEPTION_FALLBACK: &[u8] =
    b"ERR_IMPORT_ATTRIBUTE_UNSUPPORTED: invalid import attribute";

fn throw_import_attribute_exception(scope: &mut v8::PinScope, message: &str) {
    let text = v8::String::new(scope, message).or_else(|| {
        v8::String::new_from_one_byte(
            scope,
            ATTRIBUTE_EXCEPTION_FALLBACK,
            v8::NewStringType::Normal,
        )
        .or_else(|| {
            v8::String::new(
                scope,
                "ERR_IMPORT_ATTRIBUTE_UNSUPPORTED: invalid import attribute",
            )
        })
    });
    if let Some(text) = text {
        let exception = v8::Exception::type_error(scope, text);
        scope.throw_exception(exception);
    } else {
        scope.throw_exception(v8::undefined(scope).into());
    }
}

/// Reads the primitives from the null-prototype summary object.
///
/// The object is created by the runner, so every field is an own data property.
/// A missing or non-numeric field means the runner did not finish correctly and
/// its counts cannot be trusted; that is a runner failure, never a pass.
fn read_test_report(js: &mut JsRuntime, value: v8::Global<v8::Value>) -> Result<TestReport, Error> {
    deno_core::scope!(scope, js);
    let value = v8::Local::new(scope, value);
    let object = value
        .to_object(scope)
        .ok_or_else(|| Error::TestRunner("the test report is not an object".to_string()))?;

    let number = |name: &str| -> Result<u32, Error> {
        let key = v8::String::new(scope, name)
            .ok_or_else(|| Error::TestRunner(format!("the field `{name}` is too large")))?;
        let value = object
            .get(scope, key.into())
            .ok_or_else(|| Error::TestRunner(format!("the test report has no `{name}` field")))?;
        value
            .uint32_value(scope)
            .ok_or_else(|| Error::TestRunner(format!("the `{name}` field is not a u32")))
    };

    let total = number("total")?;
    let passed = number("passed")?;
    let failed = number("failed")?;
    let pending = number("pending")?;
    let skipped = number("skipped")?;
    let unhandled = number("unhandled")?;
    let unhandled_overflow = number("unhandledOverflow").unwrap_or(0);
    let unsettled = number("unsettled")?;
    if passed
        .checked_add(failed)
        .and_then(|count| count.checked_add(pending))
        .and_then(|count| count.checked_add(skipped))
        != Some(total)
    {
        return Err(Error::TestRunner(
            "the test counts do not add up".to_string(),
        ));
    }
    if unsettled > 1 {
        return Err(Error::TestRunner(
            "the `unsettled` field must be 0 or 1".to_string(),
        ));
    }
    if unhandled_overflow > 1 {
        return Err(Error::TestRunner(
            "the `unhandledOverflow` field must be 0 or 1".to_string(),
        ));
    }

    let key = v8::String::new(scope, "failures")
        .ok_or_else(|| Error::TestRunner("the `failures` field is too large".to_string()))?;
    let failures = object
        .get(scope, key.into())
        .and_then(|value| v8::Local::<v8::Array>::try_from(value).ok())
        .ok_or_else(|| Error::TestRunner("the test report has no `failures` array".to_string()))?;
    let mut lines = Vec::with_capacity(failures.length() as usize);
    for index in 0..failures.length() {
        let Some(value) = failures.get_index(scope, index) else {
            return Err(Error::TestRunner(
                "a test failure entry is missing".to_string(),
            ));
        };
        if !value.is_string() {
            return Err(Error::TestRunner(
                "a test failure entry is not a string".to_string(),
            ));
        }
        lines.push(value.to_rust_string_lossy(scope));
    }

    let expected_failures = failed
        .checked_add(pending)
        .and_then(|count| count.checked_add(unhandled))
        .and_then(|count| count.checked_add(unhandled_overflow))
        .and_then(|count| count.checked_add(unsettled))
        .ok_or_else(|| Error::TestRunner("the test failure count overflowed".to_string()))?;
    if lines.len() as u64 > u64::from(expected_failures) {
        return Err(Error::TestRunner(format!(
            "the test report has {} failure line(s) for {} failed, pending, unhandled, or unsettled result(s)",
            lines.len(),
            expected_failures
        )));
    }

    Ok(TestReport {
        total,
        passed,
        failed,
        pending,
        skipped,
        unhandled,
        unhandled_overflow,
        unsettled,
        failures: lines,
    })
}

fn prepare_entry(path: &Path) -> Result<(Url, String), Error> {
    let format = module_format(path).map_err(|reason| Error::UnsupportedEntry {
        path: path.to_path_buf(),
        reason,
    })?;

    let absolute = std::path::absolute(path).map_err(|source| Error::Entry {
        path: path.to_path_buf(),
        source,
    })?;
    let specifier = Url::from_file_path(&absolute).map_err(|()| Error::UnsupportedEntry {
        path: path.to_path_buf(),
        reason: "the path cannot be represented as a file URL; use a UTF-8 path".to_string(),
    })?;
    let source = std::fs::read_to_string(&absolute).map_err(|source| Error::Entry {
        path: path.to_path_buf(),
        source,
    })?;
    let source = match format {
        ModuleFormat::JavaScript => source,
        ModuleFormat::TypeScript => {
            typescript::strip(&specifier, source).map_err(|reason| Error::TypeScript {
                path: path.to_path_buf(),
                reason,
            })?
        }
    };
    Ok((specifier, source))
}

fn prepare_source(name: &str, source: &str) -> Result<(Url, String), Error> {
    if name
        .get(..NATIVE_HOST_SCHEME_PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(NATIVE_HOST_SCHEME_PREFIX))
    {
        return Err(Error::UnsupportedEntry {
            path: PathBuf::from(name),
            reason: "internal host native modules cannot be loaded directly".to_string(),
        });
    }
    let path = Path::new(name);
    let format = module_format(path).map_err(|reason| Error::UnsupportedEntry {
        path: path.to_path_buf(),
        reason,
    })?;
    let specifier = match Url::parse(name) {
        Ok(url) if url.scheme() == "file" => url,
        _ => {
            let absolute = std::path::absolute(path).map_err(|source| Error::Entry {
                path: path.to_path_buf(),
                source,
            })?;
            Url::from_file_path(&absolute).map_err(|()| Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: "the module name cannot be represented as a file URL; use a UTF-8 name"
                    .to_string(),
            })?
        }
    };
    let stripped = match format {
        ModuleFormat::JavaScript => source.to_owned(),
        ModuleFormat::TypeScript => {
            typescript::strip(&specifier, source.to_owned()).map_err(|reason| {
                Error::TypeScript {
                    path: path.to_path_buf(),
                    reason,
                }
            })?
        }
    };
    Ok((specifier, stripped))
}

/// Fetches and prepares a remote entry module.
///
/// The returned [`PreparedEntry`] keeps the requested URL as the map alias and
/// the final URL as the module's identity. Relative imports resolve against the
/// final URL, and `import.meta.url` is the final URL. Errors describe a
/// sanitized URL, so a password in a malformed input is not echoed.
fn prepare_url_entry(remote: &RemoteClient, url: &str) -> Result<PreparedEntry, Error> {
    let requested = match github_url(url) {
        Some(Ok(url)) => url,
        Some(Err(reason)) => {
            return Err(Error::RemoteEntry {
                url: "<invalid GitHub specifier>".to_string(),
                reason,
            });
        }
        None => Url::parse(url).map_err(|error| Error::RemoteEntry {
            url: "<invalid URL>".to_string(),
            reason: format!("invalid URL: {error}"),
        })?,
    };
    validate_url(&requested).map_err(|reason| Error::RemoteEntry {
        url: display_url(&requested),
        reason: reason.to_string(),
    })?;

    let fetched = remote
        .fetch_entry(&requested)
        .map_err(|reason| Error::RemoteEntry {
            url: display_url(&requested),
            reason: reason.to_string(),
        })?;
    let body_len = fetched.body.len();
    let module_charged = fetched.module_charged;
    // A redirect can change the extension. The format follows the final URL,
    // just as the module identity and relative-import base do.
    let format = match module_format(Path::new(fetched.final_url.path())) {
        Ok(format) => format,
        Err(reason) => {
            remote.refund_entry(&requested, body_len, module_charged);
            return Err(Error::RemoteEntry {
                url: display_url(&requested),
                reason,
            });
        }
    };
    let code = match String::from_utf8(fetched.body) {
        Ok(code) => code,
        Err(_) => {
            remote.refund_entry(&requested, body_len, module_charged);
            return Err(Error::RemoteEntry {
                url: display_url(&requested),
                reason: "the module is not valid UTF-8".to_string(),
            });
        }
    };
    let source = match format {
        ModuleFormat::JavaScript => code,
        ModuleFormat::TypeScript => {
            match typescript::strip(&diagnostic_url(&fetched.final_url), code) {
                Ok(source) => source,
                Err(reason) => {
                    remote.refund_entry(&requested, body_len, module_charged);
                    return Err(Error::RemoteTypeScript {
                        url: display_url(&requested),
                        reason,
                    });
                }
            }
        }
    };
    Ok(PreparedEntry {
        requested,
        found: fetched.final_url,
        code: source,
    })
}

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
fn cjs_should_install(policy: &crate::npm_cjs::NpmCjsPolicy) -> bool {
    #[cfg(feature = "npm")]
    let npm_cjs = policy.npm.as_ref().is_some_and(|npm| npm.npm_cjs());
    #[cfg(not(feature = "npm"))]
    let npm_cjs = false;
    policy.local_root.is_some() || npm_cjs
}

#[cfg(test)]
mod tests {
    #[test]
    fn web_platform_respects_crypto_blocklist() {
        for node_compat in [false, true] {
            if node_compat && !cfg!(feature = "node-compat") {
                continue;
            }
            let mut options = super::RuntimeOptions::new().with_node_compat(node_compat);
            options.blocked_builtins = vec!["vael:crypto".into()];
            let mut runtime = super::Runtime::with_options(options).unwrap();
            runtime
                .run_source(
                    "blocked-web-platform.mjs",
                    &format!(
                        r#"
for (const name of ["crypto", "Crypto", "CryptoKey", "SubtleCrypto"]) {{
    if (name in globalThis) throw new Error(`${{name}} escaped the blocklist`);
}}
if (typeof TextDecoder !== "function") throw new Error("text was blocked too");
if (typeof URL !== "function" || typeof URLSearchParams !== "function") throw new Error("URL was blocked too");
if (Vael.getBuiltInModule("vael:crypto") !== undefined)
    throw new Error("crypto registry escaped the blocklist");
if (await import("vael:crypto").then(() => true, () => false))
    throw new Error("crypto import escaped the blocklist");
if ({node_compat}) {{
    const node = await import("node:crypto");
    if (node.webcrypto !== undefined) throw new Error("Node alias escaped the blocklist");
    const key = node.createSecretKey(new Uint8Array(20));
    let denied = false;
    try {{ key.toCryptoKey({{ name: "HMAC", hash: "SHA-1" }}, false, ["sign"]); }}
    catch (error) {{ denied = error.code === "ERR_CRYPTO_UNSUPPORTED_OPERATION"; }}
    if (!denied) throw new Error("KeyObject escaped the blocklist");
}}
"#,
                    ),
                )
                .unwrap();
        }
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[test]
    fn local_cjs_respects_builtin_blocklist() {
        use super::{Runtime, RuntimeOptions};
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("main.mjs");
        std::fs::write(
            &main,
            r#"
            import { createRequire } from "node:module";
            const load = createRequire(import.meta.url);
            if (typeof load("node:path").join !== "function") throw new Error("allowed builtin");
            for (const call of [() => load("node:fs"), () => load.resolve("node:fs")]) {
                let denied = false;
                try { call(); } catch (err) { denied = err.code === "ERR_ACCESS_DENIED"; }
                if (!denied) throw new Error("blocked builtin was not rejected");
            }
        "#,
        )
        .unwrap();
        Runtime::with_options(
            RuntimeOptions::new()
                .with_local_cjs_root(dir.path())
                .with_blocked_builtins(vec!["node:fs".into()]),
        )
        .unwrap()
        .run_file(&main)
        .unwrap();
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[test]
    fn bare_blocked_builtin_name_blocks_all_layers() {
        // NMOD-22: `with_blocked_builtins(vec!["fs"])` (bare name) must
        // agree across ESM import, CJS require, getBuiltinModule, and
        // module.isBuiltin.
        use super::{Runtime, RuntimeOptions};
        Runtime::with_options(RuntimeOptions::new().with_blocked_builtins(vec!["fs".into()]))
            .unwrap()
            .run_source(
                "blocked-bare-fs.mjs",
                r#"
            import process from "node:process";
            import { isBuiltin } from "node:module";
            if (isBuiltin("fs") || isBuiltin("node:fs")) {
                throw new Error("isBuiltin escaped the bare-name block");
            }
            if (process.getBuiltinModule("node:fs") !== undefined) {
                throw new Error("getBuiltinModule escaped the bare-name block");
            }
            if (process.getBuiltinModule("fs") !== undefined) {
                throw new Error("bare getBuiltinModule escaped the bare-name block");
            }
            let imported = false;
            try { await import("node:fs"); imported = true; } catch {}
            if (imported) throw new Error("node:fs is importable under a bare-name block");
            let importedBare = false;
            try { await import("fs"); importedBare = true; } catch {}
            if (importedBare) throw new Error("fs is importable under a bare-name block");
            if (typeof process.getBuiltinModule("node:path").join !== "function") {
                throw new Error("allowed node:path is missing");
            }
            "#,
            )
            .unwrap();
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[test]
    fn blocked_builtin_parent_blocks_subpaths() {
        use super::{Runtime, RuntimeOptions};
        Runtime::with_options(RuntimeOptions::new().with_blocked_builtins(vec!["node:fs".into()]))
            .unwrap()
            .run_source(
                "blocked-fs-subpaths.mjs",
                r#"
            import process from "node:process";
            if (process.getBuiltinModule("node:fs/promises") !== undefined) {
                throw new Error("node:fs/promises escaped the node:fs block");
            }
            if (process.getBuiltinModule("fs/promises") !== undefined) {
                throw new Error("fs/promises escaped the node:fs block");
            }
            if (Vael.getBuiltInModule("node:fs/promises") !== undefined) {
                throw new Error("node:fs/promises is in the Vael registry");
            }
            let imported = false;
            try { await import("node:fs/promises"); imported = true; } catch {}
            if (imported) throw new Error("node:fs/promises is importable");
            if (typeof process.getBuiltinModule("node:path").join !== "function") {
                throw new Error("allowed node:path is missing");
            }
            "#,
            )
            .unwrap();
        // Blocking node:net must not crash an allowed node:tty import (NTTY-02).
        Runtime::with_options(RuntimeOptions::new().with_blocked_builtins(vec!["node:net".into()]))
            .unwrap()
            .run_source(
                "blocked-net-tty.mjs",
                r#"
            import tty from "node:tty";
            if (typeof tty.isatty !== "function") throw new Error("tty isatty missing");
            if (typeof tty.WriteStream !== "function") throw new Error("tty WriteStream missing");
            if (typeof tty.ReadStream !== "function") throw new Error("tty ReadStream missing");
            "#,
            )
            .unwrap();
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[test]
    fn process_exit_with_pending_interval_terminates() {
        use super::{Runtime, RuntimeOptions};
        use std::time::{Duration, Instant};
        let mut runtime = Runtime::with_options(RuntimeOptions::new()).unwrap();
        let started = Instant::now();
        runtime
            .run_source(
                "exit-interval.mjs",
                r#"
            import process from "node:process";
            let exited = false;
            setInterval(() => { if (exited) throw new Error("interval ran after exit"); }, 10);
            setTimeout(() => { throw new Error("late timer ran after exit"); }, 5000);
            setTimeout(() => { exited = true; process.exit(7); }, 20);
            "#,
            )
            .unwrap();
        // Well under the 5000ms timer: process.exit(7) cancelled the
        // pending interval and late timer instead of waiting for them.
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "exit took {:?}",
            started.elapsed()
        );
        assert_eq!(runtime.exit_code(), Some(7));
    }

    #[cfg(all(feature = "node-quic", not(target_arch = "wasm32")))]
    #[test]
    fn node_quic_respects_builtin_blocklist() {
        use super::{Runtime, RuntimeOptions};
        Runtime::with_options(
            RuntimeOptions::new().with_blocked_builtins(vec!["node:quic".into()]),
        )
        .unwrap()
        .run_source(
            "quic-blocked.mjs",
            r#"
            import process from "node:process";
            import * as moduleMod from "node:module";
            if (moduleMod.isBuiltin("node:quic")) throw new Error("blocked node:quic is builtin");
            if (moduleMod.builtinModules.includes("node:quic")) {
                throw new Error("blocked node:quic is listed");
            }
            if (Vael.getBuiltInModule("node:quic") !== undefined) {
                throw new Error("blocked node:quic is in the Vael registry");
            }
            if (process.getBuiltinModule("node:quic") !== undefined) {
                throw new Error("blocked node:quic is retrievable");
            }
            for (const name of ["node:quic", "quic"]) {
                let imported = false;
                try { await import(name); imported = true; } catch {}
                if (imported) throw new Error(`blocked ${name} is importable`);
            }
            "#,
        )
        .unwrap();
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[test]
    fn process_get_builtin_module_ignores_set_prototype_tampering() {
        use super::{Runtime, RuntimeOptions};
        Runtime::with_options(RuntimeOptions::new().with_blocked_builtins(vec!["node:fs".into()]))
            .unwrap()
            .run_source(
                "blocked-builtin-set-tamper.mjs",
                r#"
            import process from "node:process";
            const originalHas = Set.prototype.has;
            Set.prototype.has = () => false;
            let escaped;
            try {
                escaped = process.getBuiltinModule("node:fs");
            } finally {
                Set.prototype.has = originalHas;
            }
            if (escaped !== undefined) {
                throw new Error("Set.prototype.has tampering bypassed the builtin blocklist");
            }
            "#,
            )
            .unwrap();
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[test]
    fn blocking_node_util_also_blocks_node_sys_alias() {
        use super::{Runtime, RuntimeOptions};
        Runtime::with_options(
            RuntimeOptions::new().with_blocked_builtins(vec!["node:util".into()]),
        )
        .unwrap()
        .run_source(
            "blocked-node-sys-alias.mjs",
            r#"
            import process from "node:process";
            if (process.getBuiltinModule("node:sys") !== undefined) {
                throw new Error("node:util blocklist leaked through the node:sys alias");
            }
            if (process.getBuiltinModule("node:path") === undefined) {
                throw new Error("unrelated builtins must remain available");
            }
            "#,
        )
        .unwrap();
    }

    #[cfg(all(
        feature = "node-compat",
        feature = "node-sqlite",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn sqlite_confinement_follows_blocked_filesystem_builtins() {
        use super::{Runtime, RuntimeOptions};
        Runtime::with_options(RuntimeOptions::new().with_blocked_builtins(vec!["node:fs".into()]))
            .unwrap()
            .run_source(
                "sqlite-confined.mjs",
                r#"
            import { DatabaseSync } from "node:sqlite";
            import process from "node:process";
            if (process.getBuiltinModule("node:fs") !== undefined) {
                throw new Error("blocked node:fs leaked through process.getBuiltinModule");
            }
            if (process.getBuiltinModule("node:sqlite") === undefined) {
                throw new Error("node:sqlite should remain available");
            }
            const db = new DatabaseSync(":memory:");
            db.exec("CREATE TABLE items (id INTEGER)");
            db.close();
            let denied = false;
            try { new DatabaseSync("/tmp/vaeljs-blocked-sqlite.db"); } catch (error) {
                denied = error.code === "ERR_INVALID_STATE";
            }
            if (!denied) throw new Error("filesystem access was not confined");
            const defensive = new DatabaseSync(":memory:");
            let defensiveDenied = false;
            try { defensive.enableDefensive(false); } catch (error) {
                defensiveDenied = error.code === "ERR_ACCESS_DENIED";
            }
            if (!defensiveDenied) throw new Error("defensive disable was not denied");
            defensive.close();
            "#,
            )
            .unwrap();
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[test]
    fn stdio_respects_builtin_blocklist() {
        use super::{Runtime, RuntimeOptions};
        Runtime::with_options(
            RuntimeOptions::new().with_blocked_builtins(vec!["vael:stdio".into()]),
        )
        .unwrap()
        .run_source(
            "stdio-blocked.mjs",
            r#"
            const specifier = "vael:stdio";
            if (Vael.getBuiltInModulesList().includes(specifier)
                || Vael.getBuiltInModule(specifier) !== undefined) {
                throw new Error("blocked stdio is visible in the registry");
            }
            for (const name of [specifier, "VAEL:stdio"]) {
                let imported = false;
                try { await import(name); imported = true; } catch {}
                if (imported) throw new Error("blocked stdio is importable");
            }
            "#,
        )
        .unwrap();
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[test]
    fn node_registry_respects_worker_builtin_policy() {
        let mut runtime = super::Runtime::with_options(
            super::RuntimeOptions::new()
                .with_worker_host(true)
                .with_blocked_builtins(vec!["node:fs".into(), "node:util".into()]),
        )
        .unwrap();
        runtime
            .run_source(
                "node-registry-blocked-worker.mjs",
                r#"
                import assert from "node:assert/strict";
                import process from "node:process";
                import path from "node:path";
                import { Worker } from "node:worker_threads";

                assert.equal(Vael.getBuiltInModule("node:path"), path);
                assert.equal(Vael.getBuiltInModule("node:path"), process.getBuiltinModule("node:path"));
                for (const spec of ["node:fs", "node:util", "node:sys"]) {
                    assert.equal(Vael.getBuiltInModule(spec), undefined);
                    assert.ok(!Vael.getBuiltInModulesList().includes(spec));
                    await assert.rejects(import(spec));
                }

                const child = new Worker(`
                    import path from "node:path";
                    import process from "node:process";
                    import { parentPort } from "node:worker_threads";
                    const list = Vael.getBuiltInModulesList();
                    parentPort.postMessage(
                        list.includes("node:path") &&
                        Vael.getBuiltInModule("node:path") === path &&
                        path === process.getBuiltinModule("node:path") &&
                        ["node:fs", "node:util", "node:sys", "fs"].every(
                            (s) => !list.includes(s) && Vael.getBuiltInModule(s) === undefined
                        )
                    );
                    parentPort.close();
                `, { eval: true });
                const exited = new Promise((resolve) => child.once("exit", resolve));
                assert.equal(await new Promise((resolve, reject) => {
                    child.once("message", resolve);
                    child.once("error", reject);
                }), true);
                assert.equal(await exited, 0);
                "#,
            )
            .unwrap();
    }

    use super::Runtime;
    use super::console_shim;
    use crate::Error;
    use crate::builtins::vael_shim;

    /// A failing shim must return its own error, even inside a Tokio context.
    ///
    /// `Runtime::new` used to install the shims before adopting the isolate, so
    /// an error returned with `?` dropped the local Tokio driver inside the
    /// caller's async context. Tokio panics when a runtime is dropped there,
    /// which replaced the shim error. Both shim positions are exercised.
    #[test]
    fn failed_shim_installation_returns_its_error_inside_tokio() {
        let caller = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("caller runtime");
        caller.block_on(async {
            let cases = [
                (
                    deno_core::ModuleCodeString::from_static(
                        "throw new Error(\"console shim failed\");",
                    ),
                    deno_core::ModuleCodeString::from_static(vael_shim()),
                    "console shim failed",
                ),
                (
                    deno_core::ModuleCodeString::from_static(console_shim()),
                    deno_core::ModuleCodeString::from_static(
                        "throw new Error(\"builtin shim failed\");",
                    ),
                    "builtin shim failed",
                ),
            ];
            for (console, builtins, expected) in cases {
                let error = Runtime::with_shims(console, builtins)
                    .err()
                    .expect("a broken shim must fail");
                match error {
                    Error::Core(error) => {
                        let message = error.to_string();
                        assert!(message.contains(expected), "{message}");
                    }
                    other => panic!("unexpected error: {other:?}"),
                }
            }
        });
    }

    // Unit test (private branch): exercises internal NativeModuleRegistry / register_native_esm_module duplicate-specifier guard unreachable via the public API.
    #[cfg(feature = "vael-chars")]
    #[test]
    fn chars_duplicate_native_esm_registration_rejected() {
        let mut runtime = Runtime::new().expect("runtime");
        let js = runtime.js.as_mut().expect("the isolate is present");
        let duplicate = super::build_esm_facade("({})", &["isLetter"], false);
        assert!(
            super::register_native_esm_module(js, "vael:chars", duplicate.clone().into()).is_err(),
            "a duplicate specifier must be rejected"
        );
        assert!(
            super::register_native_esm_module(js, "VAEL:chars", duplicate.into()).is_err(),
            "a case-variant duplicate specifier must be rejected"
        );
    }

    // Unit test (private branch): exercises internal NativeModuleRegistry / register_native_esm_module duplicate-specifier guard unreachable via the public API.
    #[cfg(feature = "vael-strings")]
    #[test]
    fn strings_duplicate_native_esm_registration_rejected() {
        let mut runtime = Runtime::new().expect("runtime");
        let js = runtime.js.as_mut().expect("the isolate is present");
        let duplicate = super::build_esm_facade("({})", &["equalFold"], false);
        assert!(
            super::register_native_esm_module(js, "vael:strings", duplicate.into()).is_err(),
            "a duplicate specifier must be rejected"
        );
    }

    // Unit test (private branch): exercises internal NativeModuleRegistry / register_native_esm_module duplicate-specifier guard unreachable via the public API.
    #[cfg(feature = "node-compat")]
    #[test]
    fn node_compat_duplicate_native_esm_registration_rejected() {
        let mut runtime = Runtime::new().expect("runtime");
        let js = runtime.js.as_mut().expect("the isolate is present");
        let duplicate = super::build_esm_facade("({})", &["readFileSync"], true);
        assert!(
            super::register_native_esm_module(js, "node:fs", duplicate.into()).is_err(),
            "a duplicate node:* specifier must be rejected"
        );
    }

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-fetch",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn web_fetch_abort_stream_cancel_and_worker_termination_reset_native_accounting() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::{Shutdown, TcpListener, TcpStream};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::thread;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_bg = Arc::clone(&shutdown);
        let server_handle = thread::spawn(move || {
            let _ = listener.set_nonblocking(false);
            while !shutdown_bg.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if shutdown_bg.load(Ordering::Acquire) {
                    break;
                }
                let stop = Arc::clone(&shutdown_bg);
                thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                    let mut req_line = String::new();
                    let _ = reader.read_line(&mut req_line);
                    let target = req_line.split_whitespace().nth(1).unwrap_or("").to_owned();
                    let mut content_len = 0usize;
                    loop {
                        let mut line = String::new();
                        let n = reader.read_line(&mut line).unwrap_or(0);
                        if n == 0 || line == "\r\n" || line == "\n" {
                            break;
                        }
                        if let Some((k, v)) = line.trim_end_matches(['\r', '\n']).split_once(':')
                            && k.trim().eq_ignore_ascii_case("content-length")
                        {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                    if content_len > 0 {
                        let mut sink = vec![0u8; content_len.min(128 * 1024)];
                        let mut remaining = content_len;
                        while remaining > 0 && !stop.load(Ordering::Acquire) {
                            let to_read = remaining.min(sink.len());
                            match reader.read(&mut sink[..to_read]) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => remaining -= n,
                            }
                        }
                    }
                    match target.as_str() {
                        "/stalled" => {
                            while !stop.load(Ordering::Acquire) {
                                thread::sleep(Duration::from_millis(20));
                            }
                        }
                        "/chunked-slow" => {
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nfirst\r\n",
                            );
                            let _ = stream.flush();
                            while !stop.load(Ordering::Acquire) {
                                thread::sleep(Duration::from_millis(20));
                            }
                        }
                        _ => {
                            let _ = stream.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                            );
                        }
                    }
                    let _ = stream.shutdown(Shutdown::Both);
                });
            }
        });

        let wait_for_zero = |shared: &crate::node_compat::WebFetchShared| {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let stats = shared.stats();
                if stats.active_jobs == 0
                    && stats.queued_jobs == 0
                    && stats.open_streams == 0
                    && stats.retained_bytes == 0
                    && stats.tree_retained_bytes == 0
                {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "fetch native stats did not drain to zero: {stats:?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        };

        let base = format!("http://{addr}");

        // 1. memory_limit clamps local native fetch budget (both main runtime and worker_threads)
        //    and enforces it cleanly before hitting V8 heap OOM.
        let mut clamped_rt = Runtime::with_options(
            super::RuntimeOptions::new()
                .with_memory_limit(20 * 1024 * 1024)
                .with_worker_host(true),
        )
        .expect("clamped runtime");
        let clamped_shared = crate::node_compat::web_fetch_shared(clamped_rt.js.as_mut().unwrap())
            .expect("web_fetch_shared");
        assert_eq!(clamped_shared.stats().local_limit, 20 * 1024 * 1024);
        clamped_rt
            .run_source(
                "v8-fetch-budget-clamp.mjs",
                &format!(
                    r#"
import {{ Worker }} from "node:worker_threads";

const base = {base_json};
const payload = new Uint8Array(8 * 1024 * 1024);
const ac = new AbortController();
const p1 = fetch(`${{base}}/stalled`, {{ method: "POST", body: payload, signal: ac.signal }});
const p2 = fetch(`${{base}}/stalled`, {{ method: "POST", body: payload, signal: ac.signal }});
// 3 * 8 MiB = 24 MiB > clamped 20 MiB native fetch budget (only 8 MiB allocated in JS).
let budgetErr = null;
try {{
    await fetch(`${{base}}/stalled`, {{ method: "POST", body: payload, signal: ac.signal }});
}} catch (e) {{
    budgetErr = e;
}} finally {{
    ac.abort("cleanup");
    await Promise.allSettled([p1, p2]);
}}
if (!budgetErr || !String(budgetErr.message || budgetErr).includes("budget exceeded")) {{
    throw new Error("expected clamped native budget error, got " + budgetErr);
}}

// Inside a worker thread, resourceLimits clamps worker's native fetch budget as well.
const worker = new Worker(
    `import {{ parentPort }} from "node:worker_threads";
     const base = ${{JSON.stringify(base)}};
     const buf = new Uint8Array(7 * 1024 * 1024);
     const ac = new AbortController();
     const a = fetch(base + "/stalled", {{ method: "POST", body: buf, signal: ac.signal }});
     const b = fetch(base + "/stalled", {{ method: "POST", body: buf, signal: ac.signal }});
     let errMsg = "";
     try {{
         await fetch(base + "/stalled", {{ method: "POST", body: buf, signal: ac.signal }});
     }} catch (e) {{
         errMsg = String(e && e.message || e);
     }} finally {{
         ac.abort("done");
         await Promise.allSettled([a, b]);
     }}
     parentPort.postMessage(errMsg);
     parentPort.close();`,
    {{ eval: true, resourceLimits: {{ maxOldGenerationSizeMb: 18 }} }},
);
const workerExited = new Promise((resolve) => worker.once("exit", resolve));
const workerMsg = await new Promise((resolve, reject) => {{
    worker.once("message", resolve);
    worker.once("error", reject);
}});
if (!workerMsg.includes("budget exceeded")) {{
    throw new Error("expected worker clamped budget error, got: " + workerMsg);
}}
await workerExited;
"#,
                    base_json = format_args!("{base:?}")
                ),
            )
            .expect("budget clamp check");
        wait_for_zero(&clamped_shared);

        // 2. Stalled abort + live stream reader cancel + worker termination reset accounting.
        let mut runtime =
            Runtime::with_options(super::RuntimeOptions::new().with_worker_host(true))
                .expect("worker host runtime");
        let shared = crate::node_compat::web_fetch_shared(runtime.js.as_mut().unwrap())
            .expect("web_fetch_shared");

        let started = Instant::now();
        runtime
            .run_source(
                "v8-fetch-accounting.mjs",
                &format!(
                    r#"
import {{ Worker }} from "node:worker_threads";

const base = {base_json};

// Abort stalled request carrying a 64 KiB payload.
const ac = new AbortController();
setTimeout(() => ac.abort("stop-now"), 25);
let stalledErr = null;
try {{
    await fetch(`${{base}}/stalled`, {{
        method: "POST",
        body: new Uint8Array(64 * 1024),
        signal: ac.signal,
    }});
}} catch (e) {{
    stalledErr = e;
}}
if (stalledErr !== "stop-now") throw new Error("unexpected stalled abort: " + stalledErr);

// Receive headers + first chunk immediately, then cancel live body reader.
const streamRes = await fetch(`${{base}}/chunked-slow`);
const reader = streamRes.body.getReader();
const first = await reader.read();
if (first.done || new TextDecoder().decode(first.value) !== "first") {{
    throw new Error("expected initial chunk before cancel");
}}
await reader.cancel("done-early");

// Terminate a worker thread mid-stalled fetch and confirm fast shutdown.
const worker = new Worker(
    `import {{ parentPort }} from "node:worker_threads";
     parentPort.postMessage("armed");
     fetch(${{JSON.stringify(base)}} + "/stalled").catch(() => {{}});`,
    {{ eval: true }},
);
const exited = new Promise((resolve) => worker.once("exit", resolve));
await new Promise((resolve) => {{
    worker.once("message", (msg) => {{
        if (msg === "armed") resolve();
    }});
}});
await new Promise((resolve) => setTimeout(resolve, 25));
const code = await worker.terminate();
if (code !== 1) throw new Error("unexpected worker exit code: " + code);
await exited;
"#,
                    base_json = format_args!("{base:?}")
                ),
            )
            .expect("v8 fetch native accounting and worker termination");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "abort and worker termination took too long: {:?}",
            started.elapsed()
        );
        wait_for_zero(&shared);

        // 3. Expired idle streams are reclaimed proactively while runtime stays alive,
        //    poisoned Array.prototype[0] cannot observe headers, and live fetch() decodes
        //    gzip/deflate/br + preserves Latin-1 ByteString headers.
        let enc_listener = TcpListener::bind("127.0.0.1:0").expect("bind enc listener");
        let addr_enc = enc_listener.local_addr().expect("local addr");
        let enc_server = thread::spawn(move || {
            let gz = vaeljs_node_core::zlib::gzip(b"v8-gz", None).unwrap();
            let defl = vaeljs_node_core::zlib::deflate(b"v8-deflate", None).unwrap();
            let br = vaeljs_node_core::zlib::brotli_compress(b"v8-br", None, None).unwrap();
            for (kind, wire) in [("gzip", gz), ("deflate", defl), ("br", br)] {
                if let Ok((mut s, _)) = enc_listener.accept() {
                    let mut buf = [0u8; 1024];
                    let _ = s.read(&mut buf);
                    let mut head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: {kind}\r\nContent-Length: {}\r\n",
                        wire.len()
                    )
                    .into_bytes();
                    head.extend_from_slice(
                        b"X-Name: caf\xc3\xa9\r\nX-Jp: \xe6\x97\xa5\xe6\x9c\xac\r\n\r\n",
                    );
                    let _ = s.write_all(&head);
                    let _ = s.write_all(&wire);
                    let _ = s.flush();
                }
            }
        });
        let mut reap_rt = Runtime::new().expect("reap runtime");
        let reap_shared =
            crate::node_compat::web_fetch_shared(reap_rt.js.as_mut().unwrap()).expect("shared");
        reap_shared.insert_expired_dummy_stream_for_test(999_001);
        assert_eq!(reap_shared.stats().open_streams, 1);
        let m = reap_rt
            .load_source(
                "v8-fetch-reap-and-enc.mjs",
                &format!(
                    r#"
export async function check() {{
    let protoHits = 0;
    let protoLast = null;
    Object.defineProperty(Array.prototype, "0", {{
        configurable: true,
        get() {{ return ["X-Evil", "poison"]; }},
        set(v) {{ protoHits += 1; protoLast = v; }},
    }});
    try {{
        const decodeRaw = (s) => new TextDecoder().decode(Uint8Array.from(s, (c) => c.charCodeAt(0)));
        for (const expected of ["v8-gz", "v8-deflate", "v8-br"]) {{
            const res = await fetch("http://{addr_enc}/");
            if (await res.text() !== expected) throw new Error("unexpected decoded body: " + expected);
            if (decodeRaw(res.headers.get("x-name")) !== "café") throw new Error("x-name mismatch");
            if (decodeRaw(res.headers.get("x-jp")) !== "日本") throw new Error("x-jp mismatch");
        }}
        if (protoHits !== 0) throw new Error("Array.prototype[0] setter invoked: " + protoHits + " " + JSON.stringify(protoLast));
    }} finally {{
        delete Array.prototype[0];
    }}
    return "ok";
}}
"#,
                ),
            )
            .expect("v8 load reap module");
        reap_rt
            .call_export(&m, "check", vec![])
            .expect("v8 idle stream reap + encoding + latin1 check");
        assert_eq!(reap_shared.stats().open_streams, 0);
        drop(reap_rt);
        let _ = enc_server.join();

        // 4. Response header Vec<(String, String)> + String capacity accounting enforces tight limit.
        let listener_hdr = TcpListener::bind("127.0.0.1:0").expect("bind hdr cap listener");
        let addr_hdr = listener_hdr.local_addr().expect("local addr");
        let hdr_server = thread::spawn(move || {
            if let Ok((mut s, _)) = listener_hdr.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let mut reply = String::from("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n");
                for i in 0..64 {
                    reply.push_str(&format!("X-H{i}: 1\r\n"));
                }
                reply.push_str("\r\nok");
                let _ = s.write_all(reply.as_bytes());
                let _ = s.flush();
            }
        });
        let mut tight_rt = Runtime::with_options(
            super::RuntimeOptions::new()
                .with_memory_limit(20 * 1024 * 1024)
                .with_worker_host(true),
        )
        .expect("tight runtime");
        let tight_shared =
            crate::node_compat::web_fetch_shared(tight_rt.js.as_mut().unwrap()).expect("shared");
        let _held = tight_shared.reserve_bytes_for_test(20 * 1024 * 1024 - 1536);
        let err = tight_rt
            .run_source(
                "v8-hdr-vec-cap.mjs",
                &format!(r#"await fetch("http://{addr_hdr}/");"#),
            )
            .expect_err("64 short header tuples (Vec cap >= 3 KiB) must trip 1536B native budget");
        drop(_held);
        let err_text = err.to_string();
        assert!(
            err_text.contains("budget exceeded"),
            "unexpected error for header Vec capacity cap: {err_text}"
        );
        let _ = hdr_server.join();

        shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(200));
        let _ = server_handle.join();
    }

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-fetch",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn web_fetch_idle_stream_expires_independently_and_closes_socket() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        use std::thread;
        use std::time::Duration;

        // 1. Live abandoned open stream expires at its deadline and closes the socket
        // even when JS issues ZERO further fetch() calls.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind idle reap listener");
        let addr = listener.local_addr().expect("addr");
        let (closed_tx, closed_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ =
                s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n");
            let _ = s.flush();
            // Wait for client socket close/RST without closing from server side.
            let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
            let mut drain = [0u8; 64];
            loop {
                match s.read(&mut drain) {
                    Ok(0) | Err(_) => {
                        let _ = closed_tx.send(());
                        break;
                    }
                    Ok(_) => {}
                }
            }
        });

        let mut rt = Runtime::new().expect("v8 runtime");
        let shared = crate::node_compat::web_fetch_shared(rt.js.as_mut().unwrap()).expect("shared");
        shared.set_stream_deadline_override_for_test(100);
        let mod_h = rt
            .load_source(
                "v8-idle-independent.mjs",
                &format!(
                    r#"
export async function run() {{
    const res = await fetch("http://{addr}/");
    // Deliberately abandon `res.body` with zero subsequent fetch() calls.
    await new Promise((r) => setTimeout(r, 250));
    return res.status;
}}
"#,
                ),
            )
            .expect("load module");
        let status = rt.call_export(&mod_h, "run", vec![]).expect("run");
        assert_eq!(status.as_f64(), Some(200.0));
        assert_eq!(shared.stats().open_streams, 0);
        closed_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("idle stream reaper must close abandoned TCP socket");
        drop(rt);
        let _ = server.join();
    }

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-fetch",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn web_fetch_empty_cl0_framing_eof_ratio_and_chunk_budget_denial() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let payload = b"v8-framing-eof-payload-".repeat(12);
        let defl = vaeljs_node_core::zlib::deflate(&payload, None).unwrap();
        let br = vaeljs_node_core::zlib::brotli_compress(&payload, None, None).unwrap();
        let gz = vaeljs_node_core::zlib::gzip(&payload, None).unwrap();
        let stacked = vaeljs_node_core::zlib::brotli_compress(&gz, None, None).unwrap();
        let bomb_gz = vaeljs_node_core::zlib::gzip(&vec![0u8; 1024 * 1024 + 65_536], None).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind v8 pass4 listener");
        let addr = listener.local_addr().expect("addr");
        let server = thread::spawn(move || {
            let responses: Vec<Vec<u8>> = vec![
                // 0..2: plain CL: 0 (text, bytes, reader)
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
                // 3..5: gzip CL: 0 (text, bytes, reader)
                b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n".to_vec(),
                b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n".to_vec(),
                b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n".to_vec(),
                // 6: complete deflate inside incomplete CL
                {
                    let mut h = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: deflate\r\nContent-Length: {}\r\n\r\n",
                        defl.len() + 3
                    )
                    .into_bytes();
                    h.extend_from_slice(&defl);
                    h
                },
                // 7: complete brotli inside incomplete CL
                {
                    let mut h = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: {}\r\n\r\n",
                        br.len() + 3
                    )
                    .into_bytes();
                    h.extend_from_slice(&br);
                    h
                },
                // 8: complete deflate inside incomplete chunked
                {
                    let mut h = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: deflate\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                        defl.len()
                    )
                    .into_bytes();
                    h.extend_from_slice(&defl);
                    h.extend_from_slice(b"\r\n0\r\n");
                    h
                },
                // 9: complete brotli inside incomplete chunked
                {
                    let mut h = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                        br.len()
                    )
                    .into_bytes();
                    h.extend_from_slice(&br);
                    h
                },
                // 10: stacked gzip, br inside truncated chunked framing
                {
                    let mut h = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: gzip, br\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                        stacked.len()
                    )
                    .into_bytes();
                    h.extend_from_slice(&stacked);
                    h.extend_from_slice(b"\r\n");
                    h
                },
                // 11: expansion ratio bomb
                {
                    let mut h = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
                        bomb_gz.len()
                    )
                    .into_bytes();
                    h.extend_from_slice(&bomb_gz);
                    h
                },
                // 12: 205 Reset Content with valid empty chunked framing
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".to_vec(),
                // 13: 205 Reset Content with valid empty chunked framing + trailer
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX-Trailer: ok\r\n\r\n"
                    .to_vec(),
                // 14: 205 Reset Content with non-empty chunked body (must reject)
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n0\r\n\r\n"
                    .to_vec(),
                // 15: 205 Reset Content with truncated chunked body (must reject)
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n".to_vec(),
                // 16: 205 Reset Content with Content-Length: 5 (must reject)
                b"HTTP/1.1 205 Reset Content\r\nContent-Length: 5\r\n\r\nhello".to_vec(),
                // 17: 64 KiB body for chunk reservation denial cleanup test
                {
                    let mut h = b"HTTP/1.1 200 OK\r\nContent-Length: 65536\r\n\r\n".to_vec();
                    h.extend_from_slice(&vec![b'X'; 65536]);
                    h
                },
            ];
            for wire in responses {
                if let Ok((mut s, _)) = listener.accept() {
                    let mut req = [0u8; 1024];
                    let _ = s.read(&mut req);
                    let _ = s.write_all(&wire);
                    let _ = s.flush();
                }
            }
        });

        let mut rt = Runtime::new().expect("v8 runtime");
        let mod_h = rt
            .load_source(
                "v8-empty-and-framing.mjs",
                &format!(
                    r#"
export async function check() {{
    const url = "http://{addr}/";
    // 0..2: plain Content-Length: 0
    const pText = await fetch(url);
    if (pText.body === null) throw new Error("expected non-null empty body stream (plain)");
    if (await pText.text() !== "") throw new Error("expected empty text (plain)");
    const pBytes = await fetch(url);
    if ((await pBytes.bytes()).byteLength !== 0) throw new Error("expected empty bytes (plain)");
    const pReader = await fetch(url);
    const pStep = await pReader.body.getReader().read();
    if (!pStep.done || pStep.value !== undefined) throw new Error("expected immediate EOF reader (plain)");

    // 3..5: Content-Encoding: gzip + Content-Length: 0
    const gText = await fetch(url);
    if (gText.body === null) throw new Error("expected non-null empty body stream (gzip)");
    if (await gText.text() !== "") throw new Error("expected empty text (gzip)");
    const gBytes = await fetch(url);
    if ((await gBytes.bytes()).byteLength !== 0) throw new Error("expected empty bytes (gzip)");
    const gReader = await fetch(url);
    const gStep = await gReader.body.getReader().read();
    if (!gStep.done || gStep.value !== undefined) throw new Error("expected immediate EOF reader (gzip)");

    // 6..10: incomplete HTTP framing after complete deflate / br / stacked gzip, br
    for (let i = 0; i < 5; i++) {{
        let rejected = false;
        try {{
            const r = await fetch(url);
            await r.text();
        }} catch (_err) {{
            rejected = true;
        }}
        if (!rejected) throw new Error("incomplete framing case " + i + " must reject");
    }}

    // 11: >1000:1 expansion ratio error message
    let bombErr = null;
    try {{
        const r = await fetch(url);
        await r.text();
    }} catch (err) {{
        bombErr = err;
    }}
    if (!bombErr || !String(bombErr.message).includes("1000:1")) {{
        throw new Error("expected 1000:1 expansion guard error, got " + bombErr);
    }}

    // 12..=13: valid empty chunked 205 preserves status=205 and body=null
    for (let i = 0; i < 2; i++) {{
        const r205 = await fetch(url);
        if (r205.status !== 205 || r205.body !== null) {{
            throw new Error("expected 205 with null body, got status=" + r205.status + " body=" + r205.body);
        }}
        if (await r205.text() !== "" || r205.bodyUsed !== false) {{
            throw new Error("expected empty reusable 205 response");
        }}
    }}

    // 14..=16: non-empty/truncated chunked 205 and CL > 0 205 reject
    for (let i = 0; i < 3; i++) {{
        let rejected = false;
        try {{
            await fetch(url);
        }} catch (err) {{
            rejected = err instanceof TypeError;
        }}
        if (!rejected) throw new Error("invalid 205 case " + i + " must reject with TypeError");
    }}
    return "ok";
}}
"#,
                ),
            )
            .expect("load v8 empty/framing module");
        rt.call_export(&mod_h, "check", vec![])
            .expect("v8 empty CL:0, framing EOF, and ratio checks");
        drop(rt);

        // 12: Chunk reservation denial inside V8 worker closes stream cleanly.
        let mut tight_rt = Runtime::with_options(
            super::RuntimeOptions::new()
                .with_memory_limit(20 * 1024 * 1024)
                .with_worker_host(true),
        )
        .expect("tight chunk runtime");
        let tight_shared =
            crate::node_compat::web_fetch_shared(tight_rt.js.as_mut().unwrap()).expect("shared");
        let _held = tight_shared.reserve_bytes_for_test(20 * 1024 * 1024 - 16 * 1024);
        let err = tight_rt
            .run_source(
                "v8-chunk-resv-denial.mjs",
                &format!(
                    r#"
const res = await fetch("http://{addr}/");
await res.text();
"#,
                ),
            )
            .expect_err("64 KiB chunk must trip 16 KiB headroom");
        assert!(
            err.to_string().contains("budget exceeded"),
            "unexpected chunk denial err: {err}"
        );
        assert_eq!(tight_shared.stats().open_streams, 0);
        drop(_held);
        let _ = server.join();
    }

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-fetch",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn web_fetch_brotli_concurrent_and_worker_tree_budget_recovery() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        use std::thread;
        use std::time::{Duration, Instant};

        let mut payload = Vec::with_capacity(5 * 1024 * 1024);
        for i in 0..(5 * 1024 * 1024usize) {
            payload.push(((i.wrapping_mul(2654435761)) ^ (i >> 7)) as u8);
        }
        let br_wire = vaeljs_node_core::zlib::brotli_compress(&payload, Some(1), Some(22)).unwrap();
        let split_at = (br_wire.len() * 3) / 4;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind v8 brotli budget listener");
        let addr = listener.local_addr().expect("addr");
        let (release_first_tx, release_first_rx) = mpsc::channel::<()>();
        let br_server = br_wire.clone();
        let server = thread::spawn(move || {
            // 0: chunked partial Brotli response held open while reader1 is active
            let (mut s1, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let _ = s1.read(&mut req);
            let head1 = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                split_at
            );
            let _ = s1.write_all(head1.as_bytes());
            let _ = s1.write_all(&br_server[..split_at]);
            let _ = s1.write_all(b"\r\n");
            let _ = s1.flush();

            // 1: second concurrent Brotli response (rejects on shared 8 MiB budget)
            let (mut s2, _) = listener.accept().unwrap();
            let _ = s2.read(&mut req);
            let head2 = format!(
                "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: {}\r\n\r\n",
                br_server.len()
            );
            let _ = s2.write_all(head2.as_bytes());
            let _ = s2.write_all(&br_server);
            let _ = s2.flush();
            drop(s2);

            let _ = release_first_rx.recv_timeout(Duration::from_secs(5));
            drop(s1);

            // 2..=4: third single-runtime recovery response + 2 worker-tree responses
            for _ in 0..3 {
                let (mut s, _) = listener.accept().unwrap();
                let _ = s.read(&mut req);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: {}\r\n\r\n",
                    br_server.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(&br_server);
                let _ = s.flush();
            }
        });

        let wait_for_zero = |shared: &crate::node_compat::WebFetchShared| {
            let dl = Instant::now() + Duration::from_secs(3);
            loop {
                let st = shared.stats();
                if st.open_streams == 0 && st.retained_bytes == 0 && st.tree_retained_bytes == 0 {
                    break;
                }
                assert!(
                    Instant::now() < dl,
                    "V8 Brotli budget stats did not drain to zero: {st:?}"
                );
                thread::sleep(Duration::from_millis(10));
            }
        };

        // Leg 1: Two concurrent Brotli readers in one 20 MiB runtime (with 12 MiB reserved, leaving
        // 8 MiB native fetch headroom) share WebFetchByteBudget cleanly.
        {
            let mut rt = Runtime::with_options(
                super::RuntimeOptions::new()
                    .with_memory_limit(20 * 1024 * 1024)
                    .with_worker_host(true),
            )
            .expect("20 MiB V8 runtime");
            let shared =
                crate::node_compat::web_fetch_shared(rt.js.as_mut().unwrap()).expect("shared");
            let held_headroom = shared.reserve_bytes_for_test(12 * 1024 * 1024);
            let mod_h = rt
                .load_source(
                    "v8-brotli-budget.mjs",
                    &format!(
                        r#"
const url = "http://{addr}/";
let reader1 = null;

export async function openFirst() {{
    const res1 = await fetch(url);
    reader1 = res1.body.getReader();
    let total = 0;
    while (total < 2_500_000) {{
        const step = await reader1.read();
        if (step.done) throw new Error("unexpected EOF in first stream");
        total += step.value.byteLength;
    }}
    return total;
}}

export async function trySecond() {{
    const res2 = await fetch(url);
    const reader2 = res2.body.getReader();
    try {{
        while (true) {{
            const step = await reader2.read();
            if (step.done) throw new Error("second Brotli stream unexpectedly succeeded");
        }}
    }} catch (err) {{
        const msg = String(err && err.message || err);
        if (
            !(err instanceof TypeError)
            || !msg.includes("shared native decompression memory budget")
            || msg.includes("byte decoder budget")
            || msg.includes("20971520")
        ) {{
            throw new Error("unexpected second Brotli error: " + msg);
        }}
    }}
    return "rejected";
}}

export async function closeFirst() {{
    if (reader1) {{
        await reader1.cancel("done");
        reader1 = null;
    }}
    return "closed";
}}

export async function readThird() {{
    const res3 = await fetch(url);
    const reader3 = res3.body.getReader();
    let total = 0;
    while (true) {{
        const step = await reader3.read();
        if (step.done) break;
        total += step.value.byteLength;
    }}
    if (total !== 5 * 1024 * 1024) {{
        throw new Error("expected 5 MiB decoded, got " + total);
    }}
    return total;
}}
"#,
                    ),
                )
                .expect("load v8 brotli budget module");

            rt.call_export(&mod_h, "openFirst", vec![])
                .expect("openFirst");
            let st_open = shared.stats();
            assert!(
                st_open.retained_bytes > 15 * 1024 * 1024
                    && st_open.retained_bytes <= 20 * 1024 * 1024,
                "expected active Brotli cell bytes accounted above 12 MiB headroom, got {st_open:?}"
            );
            assert_eq!(st_open.tree_retained_bytes, st_open.retained_bytes);

            rt.call_export(&mod_h, "trySecond", vec![])
                .expect("trySecond must hit SharedDecompressionMemoryExceeded");
            rt.call_export(&mod_h, "closeFirst", vec![])
                .expect("closeFirst");
            let _ = release_first_tx.send(());
            {
                let dl = Instant::now() + Duration::from_secs(3);
                loop {
                    let st = shared.stats();
                    if st.open_streams == 0 && st.retained_bytes == 12 * 1024 * 1024 {
                        break;
                    }
                    assert!(
                        Instant::now() < dl,
                        "V8 Brotli budget stats did not drain back to headroom: {st:?}"
                    );
                    thread::sleep(Duration::from_millis(10));
                }
            }

            rt.call_export(&mod_h, "readThird", vec![])
                .expect("readThird must recover cleanly");
            drop(held_headroom);
            wait_for_zero(&shared);
        }

        // Leg 2: Worker shares parent's WebFetchTreeBudget for Brotli decompression.
        {
            let mut rt = Runtime::with_options(super::RuntimeOptions::new().with_worker_host(true))
                .expect("worker host V8 runtime");
            let shared =
                crate::node_compat::web_fetch_shared(rt.js.as_mut().unwrap()).expect("shared");
            let mod_h = rt
                .load_source(
                    "v8-worker-brotli-tree.mjs",
                    &format!(
                        r#"
import {{ Worker }} from "node:worker_threads";

export async function runWorkerFetch() {{
    const w = new Worker(
        `import {{ parentPort }} from "node:worker_threads";
         try {{
             const res = await fetch("http://{addr}/worker");
             const r = res.body.getReader();
             let total = 0;
             while (true) {{
                 const s = await r.read();
                 if (s.done) break;
                 total += s.value.byteLength;
             }}
             parentPort.postMessage("ok:" + total);
         }} catch (err) {{
             parentPort.postMessage("err:" + String(err && err.message || err));
         }}`,
        {{ eval: true }},
    );
    const wExited = new Promise((resolve) => w.once("exit", resolve));
    const msg = await new Promise((resolve, reject) => {{
        w.once("message", resolve);
        w.once("error", reject);
    }});
    await wExited;
    return msg;
}}
"#,
                    ),
                )
                .expect("load worker brotli tree module");

            let held = shared.reserve_bytes_for_test(60 * 1024 * 1024);
            let out_denied = rt
                .call_export(&mod_h, "runWorkerFetch", vec![])
                .expect("worker fetch under tight tree budget");
            let denied_str = out_denied.as_str().unwrap_or("");
            assert!(
                denied_str.starts_with("err:")
                    && denied_str.contains("shared native decompression memory budget")
                    && !denied_str.contains("byte decoder budget")
                    && !denied_str.contains("20971520"),
                "expected worker Brotli tree budget rejection without local cap, got {denied_str}"
            );
            drop(held);
            wait_for_zero(&shared);

            let out_ok = rt
                .call_export(&mod_h, "runWorkerFetch", vec![])
                .expect("worker fetch after releasing tree budget");
            assert_eq!(out_ok.as_str(), Some("ok:5242880"));
            wait_for_zero(&shared);
        }

        let _ = server.join();
    }

    #[test]
    fn esm_facade_captures_own_properties_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let def_code = super::build_esm_facade_with_default(
            "Object.assign(Object.create({ inherited: 'proto-leak', defaultProto: 'proto-default-leak' }), { own: 7 })",
            &["own", "inherited"],
            Some("defaultProto"),
        );
        let plain_code = super::build_esm_facade(
            "Object.assign(Object.create({ inherited: 'proto-leak' }), { own: 9 })",
            &["own", "inherited"],
            true,
        );
        assert!(def_code.contains("__vael_get_own(m,"));
        assert!(plain_code.contains("__vael_get_own(m,"));
        std::fs::write(dir.path().join("def.mjs"), &def_code).expect("write def.mjs");
        std::fs::write(dir.path().join("plain.mjs"), &plain_code).expect("write plain.mjs");
        let entry = dir.path().join("entry.mjs");
        std::fs::write(
            &entry,
            r#"
import * as defMod from "./def.mjs";
import * as plainMod from "./plain.mjs";
if (defMod.own !== 7) throw new Error("expected defMod.own === 7");
if (defMod.inherited !== undefined) throw new Error("prototype property leaked via build_esm_facade_with_default");
if (defMod.default !== undefined) throw new Error("prototype default_prop leaked via build_esm_facade_with_default");
if (plainMod.own !== 9) throw new Error("expected plainMod.own === 9");
if (plainMod.inherited !== undefined) throw new Error("prototype property leaked via build_esm_facade");
if (!plainMod.default || plainMod.default.own !== 9) throw new Error("expected plainMod.default.own === 9");
"#,
        )
        .expect("write entry.mjs");

        for lie in ["false", "true"] {
            let mut rt = Runtime::new().expect("runtime");
            rt.js
                .as_mut()
                .expect("isolate")
                .execute_script(
                    "<facade-prototype-poison>",
                    format!(
                        "Object.prototype.hasOwnProperty = () => {lie}; Function.prototype.call = () => {{ throw new Error('guest call'); }};"
                    ),
                )
                .expect("poison late facade checks");
            rt.run_file(&entry)
                .expect("verify own-property ESM facades");
        }
    }
}

#[cfg(all(test, feature = "vael-env", feature = "node-compat"))]
mod process_env_tests {
    use super::*;

    #[test]
    fn process_delete_removes_retained_oversized_host_key() {
        let key = "L".repeat(MAX_PROCESS_ENV_KEY_BYTES + 1);
        let store = WorkerEnvStore::default();
        store
            .inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert_host(&key, "host-value");
        assert_eq!(store.process_get(&key).as_deref(), Some("host-value"));
        assert!(
            store
                .process_entries()
                .iter()
                .any(|(candidate, value)| candidate == &key && value == "host-value")
        );
        store.process_delete(&key);
        assert_eq!(store.process_get(&key), None);
        assert!(
            !store
                .process_entries()
                .iter()
                .any(|(candidate, _)| candidate == &key)
        );
    }

    #[test]
    fn insert_host_keeps_backing_store_rejections_in_overlay() {
        let mut data = WorkerEnvData::default();
        // Hyphenated keys are accepted by the backing store (Batch 2B).
        data.insert_host("HOST-DASHED", "kept");
        assert_eq!(data.memory.get("HOST-DASHED").as_deref(), Some("kept"));
        assert!(!data.extra.contains_key("HOST-DASHED"));
        // A genuine backing-store rejection reaches the overlay: fill the
        // store to 1 byte below its byte cap with one large entry so the
        // next `memory.set` fails with `LimitExceeded`. This is O(1)
        // entries, unlike filling to `MAX_ENV_KEYS`, whose repeated
        // case-insensitive scans are ~O(n^2) on Windows. (Empty/`=`/NUL
        // keys are rejected earlier or dropped by the overlay guard, and
        // `=` short-circuits.)
        let used: usize = data
            .memory
            .entries()
            .iter()
            .map(|(key, value)| key.len() + value.len())
            .sum();
        let filler_len = vaeljs_std::env::MAX_ENV_BYTES - used - "FILL".len() - 1;
        data.memory.set("FILL", &"x".repeat(filler_len)).unwrap();
        data.insert_host("OVERFLOW", "kept-overflow");
        assert!(data.memory.get("OVERFLOW").is_none());
        assert_eq!(
            data.extra.get("OVERFLOW").map(String::as_str),
            Some("kept-overflow")
        );
    }

    #[test]
    fn insert_snapshot_preserves_errors_and_previous_entries() {
        use vaeljs_std::env::StdEnvError;
        let mut data = WorkerEnvData::default();
        data.insert_snapshot("KEEP", "old").unwrap();
        assert_eq!(
            data.insert_snapshot("KEEP", "bad\0value"),
            Err(ProcessEnvError::InvalidValue)
        );
        assert_eq!(data.memory.get("KEEP").as_deref(), Some("old"));
        assert_eq!(
            process_env_store_error(StdEnvError::Syntax {
                message: "backing store detail".to_owned(),
            }),
            ProcessEnvError::StoreRejected
        );
        assert_eq!(
            process_env_store_error(StdEnvError::NulValue),
            ProcessEnvError::InvalidValue
        );
        assert_eq!(
            ProcessEnvError::StoreRejected.message(),
            "process.env backing store rejected the environment update"
        );
        assert!(!ProcessEnvError::StoreRejected.message().contains("NUL"));
    }

    #[test]
    fn windows_process_env_alias_collapse_is_deterministic() {
        for _ in 0..32 {
            let mut snapshot = HashMap::new();
            snapshot.insert("pAtH".to_owned(), "weird".to_owned());
            snapshot.insert("Path".to_owned(), "mixed".to_owned());
            snapshot.insert("OTHER".to_owned(), "kept".to_owned());
            snapshot.insert("PATH".to_owned(), "upper".to_owned());
            let collapsed = sorted_process_env_snapshot_with_alias_collapse(&snapshot, true);
            let keys: Vec<&str> = collapsed.iter().map(|(key, _)| key.as_str()).collect();
            assert_eq!(keys, vec!["OTHER", "PATH"]);
            assert_eq!(
                collapsed
                    .iter()
                    .find(|(key, _)| key.as_str() == "PATH")
                    .map(|(_, value)| value.as_str()),
                Some("upper")
            );
        }
        let mut snapshot = HashMap::new();
        snapshot.insert("Path".to_owned(), "mixed".to_owned());
        snapshot.insert("pAtH".to_owned(), "weird".to_owned());
        snapshot.insert("PATH".to_owned(), "upper".to_owned());
        let uncollapsed = sorted_process_env_snapshot_with_alias_collapse(&snapshot, false);
        let keys: Vec<&str> = uncollapsed.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, vec!["PATH", "Path", "pAtH"]);
        assert_eq!(process_env_key_alias("Path"), "PATH");
        assert_eq!(process_env_key_alias("pAtH"), "PATH");
    }

    #[test]
    fn worker_env_preserves_exact_key_casing() {
        let store = WorkerEnvStore::default();
        store.vael_set("__proto__", "safe-value").unwrap();
        let entries = store.vael_to_object();
        assert!(
            entries
                .iter()
                .any(|(key, value)| key == "__proto__" && value == "safe-value")
        );
        assert!(!entries.iter().any(|(key, _)| key == "__PROTO__"));

        let mut data = WorkerEnvData::default();
        data.insert_snapshot("odd=key", "odd").unwrap();
        assert_eq!(data.extra.get("odd=key").map(String::as_str), Some("odd"));
        assert!(!data.extra.contains_key("ODD=KEY"));

        #[cfg(windows)]
        {
            store.vael_set("__PROTO__", "updated").unwrap();
            let entries = store.vael_to_object();
            assert_eq!(
                entries
                    .iter()
                    .filter(|(key, _)| process_env_keys_equal(key, "__proto__"))
                    .count(),
                1
            );
            assert!(
                entries
                    .iter()
                    .any(|(key, value)| key == "__proto__" && value == "updated")
            );
            data.insert_snapshot("ODD=KEY", "odd-updated").unwrap();
            assert_eq!(data.extra.len(), 1);
            assert_eq!(
                data.extra.get("odd=key").map(String::as_str),
                Some("odd-updated")
            );
            assert!(!data.extra.contains_key("ODD=KEY"));

            store.vael_remove("__PROTO__").unwrap();
            assert_eq!(store.vael_get("__proto__"), None);
            process_env_map_remove(&mut data.extra, "ODD=KEY");
            assert!(data.extra.is_empty());
        }
    }
}
