//! The embeddable runtime, its single-entry rule, and its error type.

use std::cell::RefCell;
use std::io;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[cfg(feature = "vael-console")]
use rquickjs::Object;
use rquickjs::function::Opt;
use rquickjs::{
    CatchResultExt, CaughtError, Context, Ctx, Function, Module, Persistent, Value, qjs,
};
use vaeljs_module_policy::{ModuleFormat, module_format};
#[cfg(feature = "remote")]
use vaeljs_remote::{Redactions, RemoteClient, RemoteOptions};

use crate::loader::{FileLoader, FileResolver, local_meta_url, set_import_meta_url};
#[cfg(feature = "npm")]
use crate::npm_loader::{NpmLoader, NpmOptions};
#[cfg(feature = "remote")]
use crate::remote_loader::{
    RemoteState, display_module_identity, is_generated_diagnostic, redact_known_urls,
};

/// The most QuickJS jobs one entry may execute.
///
/// QuickJS has no cancellation or fairness hook exposed by this binding. A
/// promise chain that keeps queueing work would otherwise spin forever inside
/// `run_file`. The budget covers the entry's top-level `await` and the drain
/// after the entry settles. It is deliberately generous for normal module
/// startup and still fails closed on a nonconverging loop.
const JOB_BUDGET: usize = 100_000;

/// Minimal fallback `console` shim used only when `vael-console` is disabled.
///
/// With `vael-console` enabled, [`Runtime::build`] installs the shared
/// `vaeljs-builtins` console formatter (`log`, `debug`, `info`, `warn`, `error`)
/// onto a mutable `globalThis.console` object. When `vael-console` is opted out
/// (`--no-default-features`), only basic `log`/`error` remain without pulling in
/// `vaeljs-builtins`.
#[cfg(not(feature = "vael-console"))]
const FALLBACK_CONSOLE_SHIM: &str = r#"
(function (print) {
    globalThis.console = Object.freeze({
        log: (...args) => print(`${args.map((value) => String(value)).join(" ")}\n`, false),
        error: (...args) => print(`${args.map((value) => String(value)).join(" ")}\n`, true),
    });
})
"#;

/// Shared writer handle for capturing or redirecting `Runtime` stdout.
#[derive(Clone)]
pub(super) struct StdoutSink(std::sync::Arc<std::sync::Mutex<dyn io::Write + Send>>);

impl std::fmt::Debug for StdoutSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StdoutSink(..)")
    }
}

/// Writes raw UTF-8 text to the configured stdout sink (or process stdout)
/// without appending a newline, and flushes.
pub(super) fn write_stdout_text(sink: Option<&StdoutSink>, text: &str) {
    use std::io::Write;

    if let Some(sink) = sink {
        let mut writer = sink.0.lock().unwrap_or_else(|poison| poison.into_inner());
        let _ = writer.write_all(text.as_bytes());
        let _ = writer.flush();
    } else {
        print!("{text}");
        let _ = std::io::stdout().flush();
    }
}

/// Returns whether stdout is an interactive terminal (`false` when redirected
/// to a custom sink unless overridden via [`RuntimeOptions::with_force_tty`]).
#[cfg(feature = "vael-ansi")]
pub(super) fn is_stdout_tty(
    sink: Option<&StdoutSink>,
    force_tty: Option<bool>,
    in_virtual_fs: bool,
) -> bool {
    use std::io::IsTerminal as _;

    if let Some(forced) = force_tty {
        return forced;
    }
    if in_virtual_fs {
        return false;
    }
    sink.is_none() && std::io::stdout().is_terminal()
}

/// Writes text to stdout or stderr without an added newline and flushes.
///
/// Decodes QuickJS string primitives lossily via `JS_ToCStringLen2` +
/// `String::from_utf8_lossy` so lone surrogates match V8's `Deno.core.print`
/// instead of failing UTF-8 conversion. Used by `vael:console`, `vael:test`, and
/// the `--no-default-features` fallback console.
pub(super) fn host_print(
    ctx: &Ctx<'_>,
    stdout_sink: Option<&StdoutSink>,
    stderr_sink: Option<&StdoutSink>,
    text: Opt<Value<'_>>,
    is_error: Opt<Value<'_>>,
) -> rquickjs::Result<()> {
    use std::io::Write;

    let Some(value) = text.0 else {
        return Ok(());
    };
    if !value.is_string() {
        return Ok(());
    }
    let Some(text) = string_primitive(ctx, value.as_raw()) else {
        return Ok(());
    };
    let is_error = is_error
        .0
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    if is_error {
        if let Some(err_sink) = stderr_sink {
            write_stdout_text(Some(err_sink), &text);
        } else {
            eprint!("{text}");
            let _ = std::io::stderr().flush();
        }
    } else {
        write_stdout_text(stdout_sink, &text);
    }
    Ok(())
}

/// Writes raw UTF-8 text from `vael:fmt` (`printf`, `print`, `echo`, `echof`)
/// to Lite's configured stdout sink without appending a newline.
#[cfg(feature = "vael-fmt")]
pub(super) fn write_stdout_arg(
    ctx: &Ctx<'_>,
    sink: Option<&StdoutSink>,
    text: Opt<Value<'_>>,
) -> rquickjs::Result<()> {
    let Some(value) = text.0 else {
        return Ok(());
    };
    if !value.is_string() {
        return Ok(());
    }
    let Some(text) = string_primitive(ctx, value.as_raw()) else {
        return Ok(());
    };
    write_stdout_text(sink, &text);
    Ok(())
}

/// Unhandled promise rejections recorded by QuickJS's host rejection tracker.
#[derive(Default)]
pub(super) struct RejectionState {
    /// Rejections not yet marked handled. The promise and reason are rooted, so
    /// a handled notification cannot be confused with a later promise that
    /// reuses a freed address.
    unhandled: Vec<RetainedRejection>,
}

/// A rejection whose promise and reason stay alive until it is handled or
/// reported.
struct RetainedRejection {
    /// The rooted promise's object address. It is stable while the promise is
    /// retained and is used only as an identity token.
    key: usize,
    /// Keeps the promise alive and gives it a stable address.
    #[cfg_attr(not(feature = "vael-test"), allow(dead_code))]
    promise: Persistent<Value<'static>>,
    /// Keeps the reason alive so formatting can be deferred without invoking
    /// user code in the tracker callback.
    reason: Persistent<Value<'static>>,
}

impl RejectionState {
    /// Records QuickJS's unhandled/handled notification.
    ///
    /// This runs inside the engine's reject/handle path, so it deliberately does
    /// not read properties, call `String`, or otherwise execute user code. It
    /// only roots the two values and records their identity. QuickJS calls the
    /// tracker with `handled == false` when a promise rejects without a handler
    /// and with `handled == true` if a handler is attached later.
    fn record<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        promise: Value<'js>,
        reason: Value<'js>,
        handled: bool,
    ) {
        let key = promise_identity(&promise);
        if handled {
            self.unhandled.retain(|entry| entry.key != key);
        } else if !self.unhandled.iter().any(|entry| entry.key == key) {
            self.unhandled.push(RetainedRejection {
                key,
                promise: Persistent::save(ctx, promise),
                reason: Persistent::save(ctx, reason),
            });
        }
    }

    fn take(&mut self) -> Vec<RetainedRejection> {
        std::mem::take(&mut self.unhandled)
    }

    /// Drops every root while the context is still alive.
    fn clear(&mut self) {
        self.unhandled.clear();
    }
}

/// Returns a pointer-shaped identity for a promise.
///
/// The value is retained by [`RejectionState`] for as long as the entry exists,
/// so the address cannot be reused by another promise before the handled
/// notification is processed. The value is never dereferenced.
fn promise_identity(promise: &Value<'_>) -> usize {
    debug_assert!(promise.is_object());
    // SAFETY: reading the pointer payload of an object-tagged `JSValue` via
    // QuickJS's inline helper works on both 64-bit and NaN-boxed 32-bit builds.
    // The pointer is kept only as a `usize` token.
    unsafe { qjs::JS_VALUE_GET_PTR(promise.as_raw()) as usize }
}

/// Clears a pending JavaScript exception, if any.
///
/// Property getters and `String` can throw while formatting. The exception must
/// not be left pending for later host work to mistake for a fresh failure.
fn clear_pending_exception(ctx: &Ctx<'_>) {
    if ctx.has_exception() {
        ctx.catch();
    }
}

/// Reads an own data property that is already a string primitive.
///
/// This uses `JS_GetOwnProperty`, which returns a descriptor without invoking a
/// getter. Only an ordinary Error object is inspected, so no proxy trap runs.
/// An accessor (including a user-defined `message` or `stack`) is ignored, and
/// any descriptor value or exception is freed/cleared before returning.
fn own_string_property(
    ctx: &Ctx<'_>,
    object: qjs::JSValue,
    name: &std::ffi::CStr,
) -> Option<String> {
    let raw = ctx.as_raw().as_ptr();
    let atom = unsafe { qjs::JS_NewAtom(raw, name.as_ptr()) };
    if atom == qjs::JS_ATOM_NULL {
        return None;
    }
    let mut descriptor = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
    let found = unsafe { qjs::JS_GetOwnProperty(raw, descriptor.as_mut_ptr(), object, atom) };
    unsafe { qjs::JS_FreeAtom(raw, atom) };
    if found < 0 {
        clear_pending_exception(ctx);
        return None;
    }
    if found == 0 {
        return None;
    }

    let descriptor = unsafe { descriptor.assume_init() };
    let is_data = (descriptor.flags as u32 & qjs::JS_PROP_GETSET) == 0;
    let text = if is_data && unsafe { qjs::JS_IsString(descriptor.value) } {
        string_primitive(ctx, descriptor.value)
    } else {
        None
    };
    unsafe {
        qjs::JS_FreeValue(raw, descriptor.value);
        qjs::JS_FreeValue(raw, descriptor.getter);
        qjs::JS_FreeValue(raw, descriptor.setter);
    }
    text
}

/// Converts a string primitive to Rust without invoking conversion hooks.
fn string_primitive(ctx: &Ctx<'_>, value: qjs::JSValue) -> Option<String> {
    let mut len = 0;
    let raw = ctx.as_raw().as_ptr();
    let ptr = unsafe { qjs::JS_ToCStringLen2(raw, &mut len, value, false) };
    if ptr.is_null() {
        clear_pending_exception(ctx);
        return None;
    }
    // SAFETY: QuickJS returns a NUL-terminated buffer of `len` bytes, valid
    // until JS_FreeCString. The bytes may contain arbitrary UTF-8 input.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let text = String::from_utf8_lossy(bytes).into_owned();
    unsafe { qjs::JS_FreeCString(raw, ptr) };
    Some(text)
}

/// Formats a primitive rejection reason using only intrinsic value access.
fn primitive_reason(ctx: &Ctx<'_>, reason: &Value<'_>) -> Option<String> {
    match reason.type_of() {
        rquickjs::Type::String => string_primitive(ctx, reason.as_raw()),
        rquickjs::Type::Int => reason.as_int().map(|value| value.to_string()),
        rquickjs::Type::Float => reason.as_float().map(|value| value.to_string()),
        rquickjs::Type::Bool => reason.as_bool().map(|value| value.to_string()),
        rquickjs::Type::Null => Some("null".to_string()),
        rquickjs::Type::Undefined => Some("undefined".to_string()),
        _ => None,
    }
}

/// Formats an Error object from own data properties only.
///
/// `JS_IsError` is a class-id check and does not call user code. Error objects
/// are ordinary objects in QuickJS, so the descriptor lookup cannot run a proxy
/// trap or getter. The result is `Error: <message>` plus stack when both are
/// plain string data.
fn error_reason(
    ctx: &Ctx<'_>,
    reason: &Value<'_>,
    #[cfg(feature = "remote")] redactions: Option<&Redactions>,
) -> Option<String> {
    if !reason.is_error() || reason.is_proxy() {
        return None;
    }
    let message = own_string_property(ctx, reason.as_raw(), c"message")?;
    let head = if message.is_empty() {
        "Error".to_string()
    } else {
        format!("Error: {message}")
    };
    #[cfg(feature = "remote")]
    let head = match redactions {
        Some(redactions) if is_generated_diagnostic(&message) => {
            redact_known_urls(&head, redactions)
        }
        _ => head,
    };
    match own_string_property(ctx, reason.as_raw(), c"stack") {
        Some(stack) => {
            #[cfg(feature = "remote")]
            let stack = match redactions {
                Some(redactions) => redact_known_urls(&stack, redactions),
                None => stack,
            };
            if message.is_empty() || stack.contains(&message) {
                Some(stack)
            } else {
                Some(format!("{head}\n{stack}"))
            }
        }
        None => Some(head),
    }
}

/// Formats a rejection reason after the run has finished.
///
/// This never invokes arbitrary JavaScript: no getters, proxy traps,
/// `toString`, or `String` conversion. Primitive values are read directly, an
/// ordinary Error's own data `message`/`stack` strings are used when present,
/// and everything else becomes a type-only description. Any exception raised
/// by QuickJS while inspecting a descriptor is cleared.
fn rejection_message(
    ctx: &Ctx<'_>,
    reason: &Value<'_>,
    #[cfg(feature = "remote")] redactions: Option<&Redactions>,
) -> String {
    if let Some(text) = primitive_reason(ctx, reason) {
        return text;
    }
    if let Some(text) = error_reason(
        ctx,
        reason,
        #[cfg(feature = "remote")]
        redactions,
    ) {
        return text;
    }
    if reason.is_error() {
        "<rejected Error with no readable message>".to_string()
    } else {
        format!("<rejected {:?}>", reason.type_of())
    }
}

/// A failure while constructing or running a QuickJS program.
///
/// The message text is for people and may change; match on the variants when a
/// caller needs to react differently.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// QuickJS could not create a runtime, context, or console/Vael binding.
    #[error("cannot initialize the QuickJS runtime: {message}")]
    Init {
        /// The binding's error message.
        message: String,
    },

    /// The entry file could not be canonicalized or read.
    #[error("cannot read `{}`: {source}", path.display())]
    Entry {
        /// The path the caller passed to [`Runtime::run_file`].
        path: PathBuf,
        /// The operating-system error.
        source: io::Error,
    },

    /// The entry file is not a format this runtime executes.
    #[error("cannot run `{}`: {reason}", path.display())]
    UnsupportedEntry {
        /// The path the caller passed to [`Runtime::run_file`].
        path: PathBuf,
        /// Why the entry file is not executed.
        reason: String,
    },

    /// The entry file is TypeScript that cannot be reduced to ECMAScript.
    ///
    /// The erasable subset is supported when the `typescript` feature is
    /// enabled. Invalid TypeScript, and valid TypeScript that needs a transform
    /// (for example an `enum`, a `namespace`, or a parameter property), is
    /// rejected with the stripper's reason. This is not a type error: type
    /// stripping does not type check.
    ///
    /// The failure happens before QuickJS loads the module, so the runtime
    /// remains unused and can run another entry module. An imported `.ts` file
    /// that fails to strip returns [`Error::Module`] instead, and that load
    /// consumes the runtime.
    #[error("cannot compile `{}`: {reason}", path.display())]
    TypeScript {
        /// The path the caller passed to [`Runtime::run_file`].
        path: PathBuf,
        /// Why the file could not be reduced to ECMAScript.
        reason: String,
    },

    /// The module could not be resolved, loaded, linked, or evaluated.
    ///
    /// This covers a failed import, a syntax error, an uncaught exception, a
    /// rejected top-level promise, and a top-level `await` that cannot settle.
    #[error("cannot evaluate `{module}`: {message}")]
    Module {
        /// The entry module identity.
        module: String,
        /// The QuickJS or loader message.
        message: String,
    },

    /// One or more promises rejected without a handler by the time the entry
    /// and its queued jobs settled.
    ///
    /// The details contain each remaining reason, in rejection order. A
    /// rejection that gains a handler later is removed and is not reported.
    #[error("cannot evaluate `{module}`: {count} unhandled promise rejection(s): {details}")]
    UnhandledRejection {
        /// The entry module identity.
        module: String,
        /// How many rejections remained unhandled.
        count: usize,
        /// Formatted reasons, one per line.
        details: String,
    },

    /// The entry and its queued jobs kept producing work at the job budget.
    ///
    /// The runtime is abandoned; create a new one. This is a fail-closed guard
    /// against a nonconverging promise loop, not a time or memory limit. The
    /// budget is checked before the next job, so no over-budget side effect is
    /// executed.
    #[error("cannot evaluate `{module}`: job queue did not settle after {jobs} jobs; aborting")]
    NonConvergingJobs {
        /// The entry module identity.
        module: String,
        /// Jobs executed when another job was still pending.
        jobs: usize,
    },

    /// [`Runtime::run_file`], [`Runtime::run_url`], or [`Runtime::run_source`]
    /// was called after an entry module had already started.
    #[error("the runtime has already run an entry module; create a new runtime")]
    RuntimeConsumed,

    /// A remote entry module was requested from a runtime without remote
    /// loading enabled.
    #[error(
        "remote module loading is disabled; create the Runtime with Runtime::with_remote to enable it"
    )]
    RemoteDisabled,

    /// A remote entry URL could not be parsed, fetched, or validated.
    #[error("cannot load `{url}`: {reason}")]
    RemoteEntry {
        /// The requested URL without credentials, query, or fragment.
        url: String,
        /// Why the remote entry module was not executed.
        reason: String,
    },

    /// A remote TypeScript entry could not be reduced to ECMAScript.
    #[error("cannot compile `{url}`: {reason}")]
    RemoteTypeScript {
        /// The requested URL without credentials, query, or fragment.
        url: String,
        /// Why the module could not be reduced to ECMAScript.
        reason: String,
    },

    /// The `test` runner returned an unusable report or failed unexpectedly.
    ///
    /// This is a runner fault, not a test failure. Test failures are reported in
    /// [`TestReport`] and make the command exit non-zero; this variant means
    /// the counts could not be trusted, so they are not returned.
    #[error("test runner failed: {0}")]
    TestRunner(String),
}

/// Cumulative counts from the `vael:test` built-in in one runtime.
///
/// `total` counts executed tests, including pending ones. `passed`, `failed`,
/// and `pending` partition it. `unhandled` is separate: it counts unhandled
/// Promise rejections observed while the test module was active. A run is
/// successful only when [`TestReport::all_passed`] is true, which requires no
/// failure, no pending test, no unhandled rejection, and no unsettled work.
///
/// The counts are cumulative across explicit `run()` calls and the host's
/// final call, so catching a failure from `run()` cannot hide it from the host.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TestReport {
    /// Tests executed so far, including pending tests.
    pub total: u32,
    /// Tests that returned without throwing or rejecting.
    pub passed: u32,
    /// Tests that threw, rejected, or returned an unsupported value.
    pub failed: u32,
    /// Tests registered without a callback.
    pub pending: u32,
    /// Unhandled Promise rejections observed while the test module was active.
    pub unhandled: u32,
    /// 1 when the job queue still reported pending work after the bounded
    /// settle rounds, otherwise 0. An unsettled verdict is a failure.
    pub unsettled: u32,
    /// One summary line per failure, in execution order.
    pub failures: Vec<String>,
}

impl TestReport {
    /// True when no test failed, none is pending, no rejection was unhandled,
    /// and no job-queue work was left unsettled.
    pub fn all_passed(&self) -> bool {
        self.failed == 0 && self.pending == 0 && self.unhandled == 0 && self.unsettled == 0
    }
}

/// Installs a test-only way to force QuickJS garbage collection.
///
/// Address-reuse regressions need GC at a deterministic point inside a script.
/// This global exists only when the crate's own unit tests are compiled; it is
/// absent from normal builds and from integration tests.
#[cfg(test)]
fn install_test_gc(ctx: &Ctx<'_>) -> rquickjs::Result<()> {
    let runtime = unsafe { qjs::JS_GetRuntime(ctx.as_raw().as_ptr()) } as usize;
    let collect = Function::new(ctx.clone(), move || {
        // SAFETY: the runtime stays alive while this test-only global is
        // reachable, and QuickJS allows collection from a host callback.
        unsafe { qjs::JS_RunGC(runtime as *mut qjs::JSRuntime) };
    })?;
    ctx.globals().set("__vaeljsLiteGc", collect)
}

/// An embeddable QuickJS runtime that executes one ECMAScript module entry.
///
/// Module identity is the entry file's canonical absolute path. Relative imports
/// resolve from the importing module, not from the process working directory.
/// One runtime evaluates one entry; create another for later work. The loader is
/// installed on a private QuickJS runtime, so multiple [`Runtime`] values do not
/// share modules or globals.
/// Shared state recording whether JS code called `node:process` `exit(code)` or
/// assigned `process.exitCode`.
#[derive(Debug, Default)]
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) struct ProcessExitState {
    pub(crate) exited: bool,
    pub(crate) exit_code: Option<i32>,
}

/// Configuration options for constructing a [`Runtime`].
#[derive(Debug, Clone)]
pub struct RuntimeOptions {
    #[cfg(feature = "remote")]
    remote: Option<RemoteOptions>,
    #[cfg(feature = "manifest")]
    import_resolver: Option<vaeljs_manifest::ImportResolver>,
    #[cfg(feature = "npm")]
    npm: NpmOptions,
    node_compat: bool,
    stdout: Option<StdoutSink>,
    stderr: Option<StdoutSink>,
    memory_limit: Option<usize>,
    max_stack_size: Option<usize>,
    interrupt_budget: Option<u64>,
    force_tty: Option<bool>,
    #[cfg_attr(not(feature = "typescript"), allow(dead_code))]
    max_ts_file_bytes: Option<usize>,
    #[cfg(feature = "virtual-fs")]
    virtual_fs: Option<std::collections::BTreeMap<String, Vec<u8>>>,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self::new()
    }
}

const MIN_MEMORY_LIMIT_BYTES: usize = 64 * 1024;
const MIN_STACK_SIZE_BYTES: usize = 16 * 1024;
#[cfg(target_arch = "wasm32")]
const MAX_WASM_STACK_SIZE_BYTES: usize = 256 * 1024;

impl RuntimeOptions {
    /// Creates default runtime options with `node:*` compatibility enabled
    /// (when compiled with the `node-compat` feature).
    pub fn new() -> Self {
        Self {
            #[cfg(feature = "remote")]
            remote: None,
            #[cfg(feature = "manifest")]
            import_resolver: None,
            #[cfg(feature = "npm")]
            npm: NpmOptions::default(),
            node_compat: true,
            stdout: None,
            stderr: None,
            memory_limit: None,
            max_stack_size: None,
            interrupt_budget: None,
            force_tty: None,
            max_ts_file_bytes: None,
            #[cfg(feature = "virtual-fs")]
            virtual_fs: None,
        }
    }

    /// Redirects stdout writes from `console`, `vael:test`, and `vael:fmt` to `writer`.
    ///
    /// By default stdout writes go to the process standard output.
    pub fn with_stdout<W: io::Write + Send + 'static>(
        mut self,
        writer: std::sync::Arc<std::sync::Mutex<W>>,
    ) -> Self {
        self.stdout = Some(StdoutSink(writer));
        self
    }

    /// Redirects stderr writes from `console`, `vael:test`, and fallback console
    /// error output to `writer`.
    ///
    /// By default stderr writes go to the process standard error.
    pub fn with_stderr<W: io::Write + Send + 'static>(
        mut self,
        writer: std::sync::Arc<std::sync::Mutex<W>>,
    ) -> Self {
        self.stderr = Some(StdoutSink(writer));
        self
    }

    /// Bounds the QuickJS heap memory allocation to `bytes`.
    ///
    /// Values smaller than 64 KiB (including `0`, which QuickJS would otherwise
    /// treat as unlimited) are clamped up to 64 KiB so calling this method
    /// never silently disables memory enforcement.
    pub fn with_memory_limit(mut self, bytes: usize) -> Self {
        self.memory_limit = Some(bytes.max(MIN_MEMORY_LIMIT_BYTES));
        self
    }

    /// Sets the QuickJS maximum native/VM stack size to `bytes`.
    ///
    /// Values smaller than 16 KiB (including `0`, which QuickJS would otherwise
    /// treat as unlimited) are clamped up to 16 KiB. On `wasm32`, values are
    /// additionally clamped to at most 256 KiB (which is also the `wasm32`
    /// default when unset) so deep recursion throws `RangeError` rather than
    /// overflowing the 1 MiB Wasm shadow stack.
    pub fn with_max_stack_size(mut self, bytes: usize) -> Self {
        #[cfg(target_arch = "wasm32")]
        let clamped = bytes.clamp(MIN_STACK_SIZE_BYTES, MAX_WASM_STACK_SIZE_BYTES);
        #[cfg(not(target_arch = "wasm32"))]
        let clamped = bytes.max(MIN_STACK_SIZE_BYTES);
        self.max_stack_size = Some(clamped);
        self
    }

    /// Sets an execution interrupt poll budget; exceeding `max_ticks` aborts
    /// execution cleanly.
    ///
    /// QuickJS polls the interrupt handler every ~10,000 VM operations. The
    /// tick counter arms only after built-in module installation completes so
    /// startup does not consume the guest's budget.
    pub fn with_interrupt_budget(mut self, max_ticks: u64) -> Self {
        self.interrupt_budget = Some(max_ticks);
        self
    }

    /// Overrides TTY detection (`isStdoutTty`) for `vael:ansi` color detection.
    ///
    /// When unset, `isStdoutTty()` returns `true` only if stdout is not
    /// redirected to a custom sink and `std::io::stdout().is_terminal()` is
    /// `true`.
    pub fn with_force_tty(mut self, is_tty: bool) -> Self {
        self.force_tty = Some(is_tty);
        self
    }

    /// Bounds the maximum TypeScript source size (`.ts`/`.mts` files) accepted
    /// by entry preflight and the module loader before invoking SWC type stripping.
    pub fn with_max_ts_file_bytes(mut self, bytes: usize) -> Self {
        self.max_ts_file_bytes = Some(bytes);
        self
    }

    /// Configures a bounded in-memory virtual filesystem rooted at `/` instead of
    /// reading host files via `std::fs`.
    ///
    /// When set, module resolution, `run_file` / `run_virtual_file`, `vael:fs`,
    /// `vael:path`, `vael:os`, and `vael:template` stay isolated from host
    /// filesystem and environment state.
    #[cfg(feature = "virtual-fs")]
    pub fn with_virtual_fs(mut self, files: std::collections::BTreeMap<String, Vec<u8>>) -> Self {
        self.virtual_fs = Some(files);
        self
    }

    /// Enables remote `https:`, `gh:`/`github:`, and `jsr:` module loading
    /// (and online `npm:` registry fetches) with the given limits and cache settings.
    #[cfg(feature = "remote")]
    pub fn with_remote(mut self, remote: RemoteOptions) -> Self {
        self.remote = Some(remote);
        self
    }

    /// Enables or disables runtime `node:*` built-in compatibility modules.
    ///
    /// When set to `false`, importing any `node:*` specifier fails even if
    /// the `node-compat` Cargo feature is compiled in.
    pub fn with_node_compat(mut self, enabled: bool) -> Self {
        self.node_compat = enabled;
        self
    }

    /// Attaches an explicit `vael.jsonc` [`vaeljs_manifest::ImportResolver`].
    #[cfg(feature = "manifest")]
    pub fn with_import_resolver(mut self, resolver: vaeljs_manifest::ImportResolver) -> Self {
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

    /// Refuses network fetches for npm packages, serving strictly from `CasStore`.
    #[cfg(feature = "npm")]
    pub fn with_offline(mut self, offline: bool) -> Self {
        self.npm = self.npm.with_offline(offline);
        self
    }

    /// Overrides the `CasStore` root directory used for npm packages.
    #[cfg(feature = "npm")]
    pub fn with_npm_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.npm = self.npm.with_cache_dir(dir);
        self
    }
}

pub struct Runtime {
    context: Context,
    _runtime: rquickjs::Runtime,
    rejections: Rc<RefCell<RejectionState>>,
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
    timers: Rc<RefCell<crate::timers::TimerQueue>>,
    exit_state: Rc<RefCell<ProcessExitState>>,
    #[cfg(feature = "remote")]
    remote: Option<Rc<RemoteState>>,
    #[cfg(feature = "remote")]
    redactions: Option<Redactions>,
    #[cfg(feature = "virtual-fs")]
    virtual_fs: Option<Rc<RefCell<crate::virtual_fs::VirtualFs>>>,
    #[cfg_attr(not(feature = "typescript"), allow(dead_code))]
    max_ts_file_bytes: Option<usize>,
    consumed: bool,
}

impl Runtime {
    /// Creates a QuickJS runtime, installs the file loader, and installs
    /// `console` and the native `Vael` introspection global.
    ///
    /// `Vael.engine` is `"vael-lite"`. With the default `vael-ansi`,
    /// `vael-archive`, `vael-assert`, `vael-chars`, `vael-concurrency`,
    /// `vael-console`, `vael-crypto`, `vael-error`, `vael-exec`, `vael-fetch`,
    /// `vael-fmt`, `vael-fs`, `vael-os`, `vael-path`, `vael-resilience`,
    /// `vael-results`, `vael-slices`, `vael-ssh`, `vael-strings`,
    /// `vael-template`, `vael-test`, and `vael-uuid` features the registry
    /// contains the canonical modules `vael:ansi`, `vael:archive`,
    /// `vael:assert`, `vael:chars`, `vael:concurrency`, `vael:console`,
    /// `vael:crypto`, `vael:error`, `vael:exec`, `vael:fetch`, `vael:fmt`,
    /// `vael:fmt/bytes`, `vael:fmt/duration`, `vael:fmt/inspect`,
    /// `vael:fmt/printf`, `vael:fmt/strip-ansi-code`, `vael:fs`, `vael:fs/acl`,
    /// `vael:os`, `vael:os/dirs`, `vael:path`, `vael:resilience`,
    /// `vael:resilience/http`, `vael:results`, `vael:slices`, `vael:ssh`,
    /// `vael:strings`, `vael:template`, `vael:test`, `vael:uuid`,
    /// `vael:uuid/v4`, and `vael:uuid/v7`. `Vael.getBuiltInModulesList()` returns
    /// one frozen array of canonical specifiers, and
    /// `Vael.getBuiltInModule(specifier)` returns the cached registry object
    /// (frozen for every module except `vael:console`, which is the live mutable
    /// `globalThis.console` object) whose named exports share identity with the
    /// module namespace. The namespace itself is a distinct object. A bare name,
    /// another
    /// scheme, or a non-string argument does not return a module; a non-string
    /// name throws `TypeError`. With default features off the registry and list
    /// are empty. It does not claim the V8 runtime's full built-in surface.
    /// This performs no filesystem access. An error means QuickJS could not
    /// allocate its runtime or context, or the native surface could not be
    /// installed.
    pub fn new() -> Result<Self, Error> {
        Self::with_options(RuntimeOptions::new())
    }

    /// Creates a QuickJS runtime with remote (`https:`, `gh:`/`github:`, `jsr:`)
    /// module loading enabled.
    #[cfg(feature = "remote")]
    pub fn with_remote(options: RemoteOptions) -> Result<Self, Error> {
        Self::with_options(RuntimeOptions::new().with_remote(options))
    }

    /// Creates a QuickJS runtime with an explicit `vael.jsonc`
    /// [`vaeljs_manifest::ImportResolver`].
    ///
    /// [`Runtime::new`] performs zero implicit manifest discovery. Embedders
    /// opt in by enabling the `manifest` feature, depending on
    /// `vaeljs-manifest`, calling `vaeljs_manifest::discover_manifest` (and
    /// `Workspace::load` when `workspaces` is non-empty), and passing
    /// `ImportResolver::from_manifest` or `ImportResolver::from_workspace`
    /// here. Local `imports` and workspace `@scope/pkg` references resolve to
    /// local `.js`/`.mjs`/`.ts`/`.mts` modules (with `.ts`/`.mts` stripped when
    /// the `typescript` feature is enabled); remote targets (`https:`, `gh:`,
    /// `jsr:`) require [`Runtime::with_remote`] or [`RuntimeOptions::with_remote`].
    ///
    /// # Example
    ///
    /// ```no_run
    /// use vaeljs_lite_core::{ImportResolver, Runtime};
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
    ///     Runtime::with_import_resolver(resolver)?.run_file("main.js")?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "manifest")]
    pub fn with_import_resolver(resolver: vaeljs_manifest::ImportResolver) -> Result<Self, Error> {
        Self::with_options(RuntimeOptions::new().with_import_resolver(resolver))
    }

    /// Creates a QuickJS runtime configured with explicit [`RuntimeOptions`].
    pub fn with_options(options: RuntimeOptions) -> Result<Self, Error> {
        #[cfg(feature = "remote")]
        let (remote_state, remote_cache_dir) = {
            let cache_dir = options
                .remote
                .as_ref()
                .and_then(|r| r.cache_dir().map(Path::to_path_buf));
            let state = options.remote.map(|opts| {
                Rc::new(RemoteState::new(
                    RemoteClient::new(opts),
                    options.max_ts_file_bytes,
                ))
            });
            (state, cache_dir)
        };
        Self::build_with_remote(
            #[cfg(feature = "manifest")]
            options.import_resolver,
            #[cfg(feature = "remote")]
            remote_state,
            #[cfg(feature = "remote")]
            remote_cache_dir,
            #[cfg(feature = "npm")]
            options.npm,
            options.node_compat,
            options.stdout,
            options.stderr,
            options.memory_limit,
            options.max_stack_size,
            options.interrupt_budget,
            options.force_tty,
            options.max_ts_file_bytes,
            #[cfg(feature = "virtual-fs")]
            options.virtual_fs,
        )
    }

    /// Creates a QuickJS runtime over an injected remote transport (for `test-support` only).
    #[cfg(all(feature = "test-support", feature = "remote"))]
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

    /// Creates a QuickJS runtime over an injected remote transport and an
    /// [`vaeljs_manifest::ImportResolver`] (for `test-support` only).
    #[cfg(all(feature = "test-support", feature = "remote", feature = "manifest"))]
    #[doc(hidden)]
    pub fn with_remote_transport_and_resolver<F>(
        options: RemoteOptions,
        resolver: vaeljs_manifest::ImportResolver,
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

    /// Creates a QuickJS runtime configured by [`RuntimeOptions`] over an
    /// injected remote transport (for `test-support` only).
    #[cfg(all(feature = "test-support", feature = "remote"))]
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

    /// Creates a QuickJS runtime configured by [`RuntimeOptions`] over an
    /// injected remote transport that also inspects `Authorization` headers
    /// (for `test-support` only).
    #[cfg(all(feature = "test-support", feature = "remote"))]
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

    #[cfg(all(feature = "test-support", feature = "remote"))]
    fn with_options_and_transport_impl(
        options: RuntimeOptions,
        transport: std::sync::Arc<dyn vaeljs_remote::RemoteTransport>,
    ) -> Result<Self, Error> {
        let remote_cache_dir = options
            .remote
            .as_ref()
            .and_then(|r| r.cache_dir().map(Path::to_path_buf));
        let remote_state = options.remote.map(|opts| {
            Rc::new(RemoteState::new(
                RemoteClient::with_transport(opts, transport),
                options.max_ts_file_bytes,
            ))
        });
        Self::build_with_remote(
            #[cfg(feature = "manifest")]
            options.import_resolver,
            remote_state,
            remote_cache_dir,
            #[cfg(feature = "npm")]
            options.npm,
            options.node_compat,
            options.stdout,
            options.stderr,
            options.memory_limit,
            options.max_stack_size,
            options.interrupt_budget,
            options.force_tty,
            options.max_ts_file_bytes,
            #[cfg(feature = "virtual-fs")]
            options.virtual_fs,
        )
    }

    /// Returns the requested process exit code set via `node:process`
    /// (`process.exit(code)` or `process.exitCode`), if any.
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_state.borrow().exit_code
    }

    /// Returns a cloned snapshot of all files in the configured virtual filesystem,
    /// or `None` if this runtime was not configured with [`RuntimeOptions::with_virtual_fs`].
    #[cfg(feature = "virtual-fs")]
    pub fn virtual_fs_snapshot(&self) -> Option<std::collections::BTreeMap<String, Vec<u8>>> {
        self.virtual_fs.as_ref().map(|vfs| vfs.borrow().snapshot())
    }

    #[allow(clippy::too_many_arguments)]
    fn build_with_remote(
        #[cfg(feature = "manifest")] import_resolver: Option<vaeljs_manifest::ImportResolver>,
        #[cfg(feature = "remote")] remote: Option<Rc<RemoteState>>,
        #[cfg(feature = "remote")] remote_cache_dir: Option<PathBuf>,
        #[cfg(feature = "npm")] npm_options: NpmOptions,
        node_compat: bool,
        stdout: Option<StdoutSink>,
        stderr: Option<StdoutSink>,
        memory_limit: Option<usize>,
        max_stack_size: Option<usize>,
        interrupt_budget: Option<u64>,
        force_tty: Option<bool>,
        max_ts_file_bytes: Option<usize>,
        #[cfg(feature = "virtual-fs")] virtual_fs_files: Option<
            std::collections::BTreeMap<String, Vec<u8>>,
        >,
    ) -> Result<Self, Error> {
        #[cfg(feature = "virtual-fs")]
        let virtual_fs = match virtual_fs_files {
            Some(files) => {
                let vfs = crate::virtual_fs::VirtualFs::new(files).map_err(|err| Error::Init {
                    message: err.to_string(),
                })?;
                Some(Rc::new(RefCell::new(vfs)))
            }
            None => None,
        };
        #[cfg(feature = "virtual-fs")]
        let in_virtual_fs = virtual_fs.is_some();
        #[cfg(not(feature = "virtual-fs"))]
        let in_virtual_fs = false;
        let node_compat = node_compat && !in_virtual_fs;
        #[cfg(feature = "npm")]
        let npm = {
            let remote_client = remote.as_ref().map(|state| state.client().clone());
            #[cfg(feature = "manifest")]
            let manifest_root = import_resolver
                .as_ref()
                .map(|resolver| resolver.root_dir().to_path_buf());
            #[cfg(not(feature = "manifest"))]
            let manifest_root = None;
            Rc::new(NpmLoader::new(
                npm_options,
                remote_client,
                remote_cache_dir,
                manifest_root,
            ))
        };
        #[cfg(all(feature = "remote", not(feature = "npm")))]
        let _ = remote_cache_dir;

        let resolver = FileResolver::new(
            #[cfg(feature = "manifest")]
            import_resolver,
            #[cfg(feature = "remote")]
            remote.as_ref().map(Rc::clone),
            #[cfg(feature = "npm")]
            Rc::clone(&npm),
            #[cfg(feature = "virtual-fs")]
            virtual_fs.as_ref().map(Rc::clone),
            node_compat,
        );
        let loader = FileLoader::new(
            #[cfg(feature = "remote")]
            remote.as_ref().map(Rc::clone),
            #[cfg(feature = "npm")]
            npm,
            #[cfg(feature = "virtual-fs")]
            virtual_fs.as_ref().map(Rc::clone),
            node_compat,
            max_ts_file_bytes,
        );

        let runtime = rquickjs::Runtime::new().map_err(|error| Error::Init {
            message: error.to_string(),
        })?;
        if let Some(bytes) = memory_limit {
            runtime.set_memory_limit(bytes.max(MIN_MEMORY_LIMIT_BYTES));
        }
        #[cfg(target_arch = "wasm32")]
        let effective_max_stack_size = Some(
            max_stack_size
                .unwrap_or(MAX_WASM_STACK_SIZE_BYTES)
                .clamp(MIN_STACK_SIZE_BYTES, MAX_WASM_STACK_SIZE_BYTES),
        );
        #[cfg(not(target_arch = "wasm32"))]
        let effective_max_stack_size = max_stack_size.map(|bytes| bytes.max(MIN_STACK_SIZE_BYTES));
        if let Some(bytes) = effective_max_stack_size {
            runtime.set_max_stack_size(bytes);
        }
        let rejections = Rc::new(RefCell::new(RejectionState::default()));
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        let timers = Rc::new(RefCell::new(crate::timers::TimerQueue::new()));
        let tracker_rejections = Rc::clone(&rejections);
        runtime.set_host_promise_rejection_tracker(Some(Box::new(
            move |ctx: Ctx<'_>, promise: Value<'_>, reason: Value<'_>, handled: bool| {
                tracker_rejections
                    .borrow_mut()
                    .record(&ctx, promise, reason, handled);
            },
        )));
        let exit_state = Rc::new(RefCell::new(ProcessExitState::default()));
        let interrupt_exit = Rc::clone(&exit_state);
        let interrupt_armed = Rc::new(std::cell::Cell::new(false));
        let interrupt_armed_cb = Rc::clone(&interrupt_armed);
        let mut interrupt_ticks = 0u64;
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if interrupt_exit.borrow().exited {
                return true;
            }
            if interrupt_armed_cb.get()
                && let Some(budget) = interrupt_budget
            {
                interrupt_ticks = interrupt_ticks.saturating_add(1);
                if interrupt_ticks > budget {
                    return true;
                }
            }
            false
        })));
        runtime.set_loader(resolver, loader);
        let context = Context::full(&runtime).map_err(|error| Error::Init {
            message: error.to_string(),
        })?;
        context
            .with(|ctx| -> rquickjs::Result<()> {
                // QuickJS-NG's `Context::full` installs `globalThis.performance`,
                // which must remain absent on `globalThis` (use `node:perf_hooks`).
                let _ = ctx.globals().remove("performance");
                #[cfg(feature = "vael-console")]
                {
                    let console_obj = Object::new(ctx.clone())?;
                    ctx.globals().set("console", console_obj.clone())?;
                    let installer: Function<'_> =
                        ctx.eval(vaeljs_builtins::console::INSTALLER_SOURCE)?;
                    let host = Object::new(ctx.clone())?;
                    let print_sink = stdout.clone();
                    let err_sink = stderr.clone();
                    host.set(
                        "print",
                        Function::new(ctx.clone(), move |ctx, text, is_error| {
                            host_print(&ctx, print_sink.as_ref(), err_sink.as_ref(), text, is_error)
                        })?,
                    )?;
                    host.set("target", console_obj)?;
                    let _: Value<'_> = installer.call((host,))?;
                }
                #[cfg(not(feature = "vael-console"))]
                {
                    let print_sink = stdout.clone();
                    let err_sink = stderr.clone();
                    let print = Function::new(ctx.clone(), move |ctx, text, is_error| {
                        host_print(&ctx, print_sink.as_ref(), err_sink.as_ref(), text, is_error)
                    })?;
                    let installer: Function<'_> = ctx.eval(FALLBACK_CONSOLE_SHIM)?;
                    let _: Value<'_> = installer.call((print,))?;
                }
                crate::vael::install(
                    &ctx,
                    stdout.as_ref(),
                    stderr.as_ref(),
                    force_tty,
                    #[cfg(feature = "virtual-fs")]
                    virtual_fs.as_ref(),
                    #[cfg(feature = "vael-test")]
                    &rejections,
                    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
                    &timers,
                )?;
                #[cfg(feature = "node-compat")]
                if node_compat {
                    crate::node_compat::install(&ctx, Rc::clone(&exit_state))?;
                }
                #[cfg(not(feature = "node-compat"))]
                let _ = node_compat;
                #[cfg(test)]
                install_test_gc(&ctx)?;
                Ok(())
            })
            .map_err(|error| Error::Init {
                message: error.to_string(),
            })?;
        interrupt_armed.set(true);
        #[cfg(feature = "remote")]
        let redactions = remote.as_ref().map(|state| state.redactions());
        Ok(Self {
            context,
            _runtime: runtime,
            rejections,
            #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
            timers,
            exit_state,
            #[cfg(feature = "remote")]
            remote,
            #[cfg(feature = "remote")]
            redactions,
            #[cfg(feature = "virtual-fs")]
            virtual_fs,
            max_ts_file_bytes,
            consumed: false,
        })
    }

    /// Runs one entry module file to completion.
    ///
    /// The runtime checks the name against the shared module policy before
    /// reading anything. `.js`, `.mjs`, and extensionless names run; `.ts` and
    /// `.mts` also run when the `typescript` feature is enabled (and are
    /// rejected with [`Error::UnsupportedEntry`] when it is disabled), with the
    /// same extension policy the V8 runtime uses. The path is canonicalized
    /// before use so imports and error messages refer to one identity.
    ///
    /// This method blocks while it drives QuickJS's job queue. It writes nothing
    /// itself, but the module's `console` calls write to the process streams.
    /// After the entry promise settles it keeps running queued jobs until the
    /// queue is empty, so a trailing `.then`, an unawaited dynamic import, or a
    /// module side effect is not silently lost. At most 100,000 jobs are
    /// executed; a chain that keeps queueing work fails with
    /// [`Error::NonConvergingJobs`] instead of spinning forever.
    ///
    /// A promise that rejects without a handler by the time the queue is empty
    /// fails with [`Error::UnhandledRejection`]. The report formats primitive
    /// values directly and an Error's own `message`/`stack` data properties when
    /// present; it never invokes getters, proxy traps, `toString`, or `String`.
    /// A rejection that gains a handler before the drain finishes is not
    /// reported. An entry or queued job that throws uses the same formatter;
    /// native loader and engine errors keep their own messages.
    ///
    /// A failure before evaluation (unsupported format, unreadable file, or
    /// TypeScript strip failure) leaves the runtime unused. Once evaluation
    /// starts the runtime is consumed even if the module throws. A top-level
    /// `await` that needs an external event fails with [`Error::Module`]
    /// because this runtime has no host asynchrony.
    pub fn run_file(&mut self, path: impl AsRef<Path>) -> Result<(), Error> {
        if self.consumed {
            return Err(Error::RuntimeConsumed);
        }
        #[cfg(feature = "virtual-fs")]
        if self.virtual_fs.is_some() {
            let Some(path_str) = path.as_ref().to_str() else {
                return Err(Error::UnsupportedEntry {
                    path: path.as_ref().to_path_buf(),
                    reason: "virtual filesystem path is not valid UTF-8".to_string(),
                });
            };
            return self.run_virtual_file(path_str);
        }
        let path = path.as_ref();
        let format = module_format(path).map_err(|reason| Error::UnsupportedEntry {
            path: path.to_path_buf(),
            reason,
        })?;
        #[cfg(not(feature = "typescript"))]
        if format == ModuleFormat::TypeScript {
            return Err(Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js or .mjs file"
                    .to_string(),
            });
        }
        let canonical = std::fs::canonicalize(path).map_err(|source| Error::Entry {
            path: path.to_path_buf(),
            source,
        })?;
        let module = canonical
            .to_str()
            .ok_or_else(|| Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: "the canonical path is not valid UTF-8".to_string(),
            })?
            .to_owned();
        let bytes = std::fs::read(&canonical).map_err(|source| Error::Entry {
            path: path.to_path_buf(),
            source,
        })?;
        #[cfg(feature = "typescript")]
        let specifier = if format == ModuleFormat::TypeScript {
            Some(crate::loader::path_to_file_url(&canonical).map_err(|()| {
                Error::UnsupportedEntry {
                    path: path.to_path_buf(),
                    reason: "the path cannot be represented as a file URL; use a UTF-8 path"
                        .to_string(),
                }
            })?)
        } else {
            None
        };
        let source = prepare_entry_source(
            path,
            format,
            bytes,
            #[cfg(feature = "typescript")]
            specifier.as_ref(),
            #[cfg(feature = "typescript")]
            self.max_ts_file_bytes,
        )?;

        self.consumed = true;
        self.evaluate(module, source)
    }

    /// Runs one entry module from the configured in-memory virtual filesystem to
    /// completion without touching host `std::fs`.
    ///
    /// Accepts a POSIX virtual path rooted at `/`, validates it against the
    /// shared module format policy, strips erasable TypeScript when enabled,
    /// and evaluates it inside the virtual filesystem.
    #[cfg(feature = "virtual-fs")]
    pub fn run_virtual_file(&mut self, virtual_path: &str) -> Result<(), Error> {
        if self.consumed {
            return Err(Error::RuntimeConsumed);
        }
        let Some(vfs) = self.virtual_fs.as_ref() else {
            return Err(Error::Entry {
                path: PathBuf::from(virtual_path),
                source: io::Error::new(
                    io::ErrorKind::NotFound,
                    "virtual filesystem is not configured on this runtime",
                ),
            });
        };
        let normalized =
            crate::virtual_fs::VirtualFs::normalize_path(virtual_path).map_err(|err| {
                Error::UnsupportedEntry {
                    path: PathBuf::from(virtual_path),
                    reason: err.to_string(),
                }
            })?;
        let path_ref = Path::new(&normalized);
        let format = module_format(path_ref).map_err(|reason| Error::UnsupportedEntry {
            path: PathBuf::from(&normalized),
            reason,
        })?;
        #[cfg(not(feature = "typescript"))]
        if format == ModuleFormat::TypeScript {
            return Err(Error::UnsupportedEntry {
                path: PathBuf::from(&normalized),
                reason: "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js or .mjs file"
                    .to_string(),
            });
        }
        let bytes = vfs
            .borrow()
            .read_file(&normalized, None)
            .map_err(|err| Error::Entry {
                path: PathBuf::from(&normalized),
                source: err.into_io_error(),
            })?;
        #[cfg(feature = "typescript")]
        let specifier = if format == ModuleFormat::TypeScript {
            Some(crate::loader::virtual_file_url(&normalized).ok_or_else(|| {
                Error::UnsupportedEntry {
                    path: PathBuf::from(&normalized),
                    reason: "virtual path cannot be represented as a file URL".to_string(),
                }
            })?)
        } else {
            None
        };
        let source = prepare_entry_source(
            path_ref,
            format,
            bytes,
            #[cfg(feature = "typescript")]
            specifier.as_ref(),
            #[cfg(feature = "typescript")]
            self.max_ts_file_bytes,
        )?;

        self.consumed = true;
        self.evaluate(normalized, source)
    }

    /// Runs one remote entry module (`https://...`, `gh:...`, `github:...`,
    /// or `jsr:...`) to completion.
    ///
    /// Remote loading must be enabled with [`Runtime::with_remote`] or
    /// [`RuntimeOptions::with_remote`]; otherwise this returns
    /// [`Error::RemoteDisabled`] without performing network I/O. Plaintext
    /// `http://` and credentialed URLs are rejected. Preflight failures
    /// (invalid URL, fetch failure, unsupported extension, invalid UTF-8, or
    /// TypeScript stripping failure) leave the runtime unused.
    #[cfg(feature = "remote")]
    pub fn run_url(&mut self, url: &str) -> Result<(), Error> {
        if self.consumed {
            return Err(Error::RuntimeConsumed);
        }
        let Some(remote) = self.remote.as_ref() else {
            return Err(Error::RemoteDisabled);
        };
        let entry = remote.prepare_url_entry(url)?;
        self.consumed = true;
        self.evaluate(entry.module_name, entry.source)
    }

    /// Runs one ECMAScript module from memory.
    ///
    /// `name` is the module identity and the base for relative imports. The
    /// entry source is not read from disk and its own extension is not checked.
    /// If `name` is an absolute path, imports resolve from its parent directory
    /// even when the process working directory changes. A relative `name` has
    /// no filesystem identity: relative imports are joined to its parent and
    /// therefore depend on the process working directory at load time. Pass an
    /// absolute path when the source may import another file; a name with no
    /// directory (for example `"memory.js"`) resolves imports from the process
    /// working directory.
    ///
    /// Imported files still go through the loader and the shared extension
    /// policy. Preflight does not apply to the in-memory entry because there is
    /// no file to check. Once this method begins evaluation the runtime is
    /// consumed, including when evaluation, the job drain, or an unhandled
    /// rejection fails. The top-level `await`, job-drain, and rejection rules
    /// described on [`Runtime::run_file`] apply here too.
    pub fn run_source(&mut self, name: &str, source: &str) -> Result<(), Error> {
        if self.consumed {
            return Err(Error::RuntimeConsumed);
        }
        self.consumed = true;
        self.evaluate(name.to_owned(), source.as_bytes().to_vec())
    }

    /// Declares and evaluates one module, drives its top-level `await`, drains
    /// the remaining job queue, and reports unhandled rejections.
    fn evaluate(&self, name: String, source: Vec<u8>) -> Result<(), Error> {
        #[cfg(feature = "remote")]
        let display_name = display_module_identity(&name);
        #[cfg(not(feature = "remote"))]
        let display_name = name.clone();
        #[cfg(feature = "remote")]
        let redactions = self.redactions.as_ref();

        let result = self.context.with(|ctx| {
            let module =
                Module::declare(ctx.clone(), name.as_str(), source).map_err(|error| {
                    Error::Module {
                        module: display_name.clone(),
                        message: caught_message(
                            &ctx,
                            error,
                            #[cfg(feature = "remote")]
                            redactions,
                        ),
                    }
                })?;
            let meta_url = entry_meta_url(&name);
            set_import_meta_url(&module, &meta_url).map_err(|error| Error::Module {
                module: display_name.clone(),
                message: caught_message(
                    &ctx,
                    error,
                    #[cfg(feature = "remote")]
                    redactions,
                ),
            })?;
            let (_evaluated, promise) = module.eval().map_err(|error| Error::Module {
                module: display_name.clone(),
                message: caught_message(
                    &ctx,
                    error,
                    #[cfg(feature = "remote")]
                    redactions,
                ),
            })?;
            drive_promise::<()>(
                &ctx,
                &display_name,
                &promise,
                "top-level await could not settle; host asynchronous work is not implemented in vaeljs-lite yet",
                true,
                &self.exit_state,
                #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
                &self.timers,
                #[cfg(feature = "remote")]
                redactions,
            )?;
            #[cfg(feature = "vael-test")]
            flush_unhandled_rejections(&ctx, &self.rejections).map_err(|error| Error::Module {
                module: display_name.clone(),
                message: caught_message(
                    &ctx,
                    error,
                    #[cfg(feature = "remote")]
                    redactions,
                ),
            })?;
            Ok(())
        });
        if self.exit_state.borrow().exited {
            self.clear_timer_roots();
            self.clear_rejection_roots();
            return Ok(());
        }
        match result {
            Ok(()) => {
                self.clear_timer_roots();
                self.report_unhandled_rejections(display_name)
            }
            Err(error) => {
                self.clear_timer_roots();
                self.clear_rejection_roots();
                Err(error)
            }
        }
    }

    /// Runs the tests registered with `vael:test` and returns their cumulative report.
    ///
    /// Tests may be registered at top level or after a top-level await. A failing
    /// test, a pending test, an unhandled rejection, or remaining unsettled job
    /// queue work is recorded in the returned [`TestReport`], not as an `Err`.
    /// `Err` means the runner itself failed, could not settle a test Promise, or
    /// returned an inconsistent report.
    pub fn run_tests(&mut self) -> Result<TestReport, Error> {
        #[cfg(not(feature = "vael-test"))]
        {
            Err(Error::TestRunner(
                "the `vael-test` feature is not enabled in this build".to_string(),
            ))
        }
        #[cfg(feature = "vael-test")]
        {
            const TEST_RUN_SCRIPT: &str = r#"Vael.getBuiltInModule("vael:test").run({ throwOnFailure: false, settle: true })"#;

            #[cfg(feature = "remote")]
            let redactions = self.redactions.as_ref();
            let result = self.context.with(|ctx| {
                let value: Value<'_> = ctx.eval(TEST_RUN_SCRIPT).map_err(|error| {
                    Error::TestRunner(caught_message(
                        &ctx,
                        error,
                        #[cfg(feature = "remote")]
                        redactions,
                    ))
                })?;
                let promise = value.into_promise().ok_or_else(|| {
                    Error::TestRunner("the test runner did not return a Promise".to_string())
                })?;
                // Stop driving as soon as `run()` settles so a bounded-unsettled
                // verdict (`unsettled: 1` after 100 rounds) is returned in
                // `TestReport` rather than turned into `NonConvergingJobs`.
                let report_value = drive_promise::<Value<'_>>(
                    &ctx,
                    "<vaeljs:test>",
                    &promise,
                    "test runner did not settle; a test returned a Promise that never resolved",
                    false,
                    &self.exit_state,
                    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
                    &self.timers,
                    #[cfg(feature = "remote")]
                    redactions,
                )
                .map_err(|error| match error {
                    Error::Module { message, .. } => Error::TestRunner(message),
                    other => other,
                })?;
                if let Err(error) = flush_unhandled_rejections(&ctx, &self.rejections) {
                    return Err(Error::TestRunner(caught_message(
                        &ctx,
                        error,
                        #[cfg(feature = "remote")]
                        redactions,
                    )));
                }
                read_test_report(&ctx, report_value)
            });
            self.clear_timer_roots();
            self.clear_rejection_roots();
            result
        }
    }

    /// Releases every retained promise and reason while the context is alive.
    fn clear_rejection_roots(&self) {
        self.context
            .with(|_ctx| self.rejections.borrow_mut().clear());
    }

    /// Releases every retained timer callback root while the context is alive.
    fn clear_timer_roots(&self) {
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        self.context.with(|_ctx| self.timers.borrow_mut().clear());
    }

    /// Turns rejections still unhandled after the drain into one error.
    fn report_unhandled_rejections(&self, module: String) -> Result<(), Error> {
        let unhandled = self.rejections.borrow_mut().take();
        if unhandled.is_empty() {
            return Ok(());
        }
        let count = unhandled.len();
        #[cfg(feature = "remote")]
        let redactions = self.redactions.as_ref();
        let details = self.context.with(move |ctx| {
            clear_pending_exception(&ctx);
            let details = unhandled
                .iter()
                .enumerate()
                .map(|(index, rejection)| {
                    let reason = match rejection.reason.clone().restore(&ctx) {
                        Ok(reason) => rejection_message(
                            &ctx,
                            &reason,
                            #[cfg(feature = "remote")]
                            redactions,
                        ),
                        Err(_) => "<reason unavailable>".to_string(),
                    };
                    clear_pending_exception(&ctx);
                    format!("{}) {}", index + 1, reason.trim())
                })
                .collect::<Vec<_>>()
                .join("\n");
            // Drop the roots while the context and runtime are alive.
            drop(unhandled);
            details
        });
        Err(Error::UnhandledRejection {
            module,
            count,
            details,
        })
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // The tracker and timer closures hold other `Rc`s to these states, so
        // clearing them here releases all `Persistent` roots while the context
        // is still alive. Dropping them later with the runtime would call into
        // a freed context.
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        self.timers.borrow_mut().clear();
        self.rejections.borrow_mut().clear();
    }
}

/// One step of the QuickJS job queue.
enum JobStep {
    /// No job was queued.
    Empty,
    /// One job ran successfully.
    Ran,
    /// One job threw; the message is already retrieved and cleared.
    Threw(String),
}

/// Returns the runtime pointer for operations that need the raw C API.
fn runtime_ptr(ctx: &Ctx<'_>) -> *mut qjs::JSRuntime {
    // SAFETY: `ctx` is valid for the duration of the call.
    unsafe { qjs::JS_GetRuntime(ctx.as_raw().as_ptr()) }
}

/// Delivers any remaining unhandled rejections to the `vael:test` handler, if
/// installed.
///
/// The pending vector is taken before invoking the JS callback so a re-entrant
/// rejection inside the callback cannot conflict with a `RefCell` borrow.
#[cfg(feature = "vael-test")]
pub(super) fn flush_unhandled_rejections<'js>(
    ctx: &Ctx<'js>,
    rejections: &Rc<RefCell<RejectionState>>,
) -> rquickjs::Result<()> {
    let handler = {
        let Some(state) = ctx.userdata::<crate::vael::VaelState>() else {
            return Ok(());
        };
        state.rejection_handler.borrow().clone()
    };
    let Some(handler) = handler else {
        return Ok(());
    };
    let handler = handler.restore(ctx)?;
    let pending = rejections.borrow_mut().take();
    for rejection in pending {
        let promise = rejection.promise.clone().restore(ctx)?;
        let reason = rejection.reason.clone().restore(ctx)?;
        let _ = handler.call::<_, Value<'js>>((promise, reason));
        clear_pending_exception(ctx);
    }
    Ok(())
}

/// Validates and reads the summary object returned by `vael:test`'s `run()`.
#[cfg(feature = "vael-test")]
fn read_test_report(ctx: &Ctx<'_>, value: Value<'_>) -> Result<TestReport, Error> {
    let Some(object) = value.into_object() else {
        return Err(Error::TestRunner(
            "the test report is not an object".to_string(),
        ));
    };

    let read_u32 = |name: &str| -> Result<u32, Error> {
        let field: Value<'_> = object
            .get(name)
            .map_err(|_| Error::TestRunner(format!("the test report has no `{name}` field")))?;
        if let Some(int) = field.as_int() {
            return u32::try_from(int)
                .map_err(|_| Error::TestRunner(format!("the `{name}` field is not a u32")));
        }
        if let Some(float) = field.as_float()
            && float.is_finite()
            && float >= 0.0
            && float <= f64::from(u32::MAX)
            && float.fract() == 0.0
        {
            return Ok(float as u32);
        }
        Err(Error::TestRunner(format!(
            "the `{name}` field is not a u32"
        )))
    };

    let total = read_u32("total")?;
    let passed = read_u32("passed")?;
    let failed = read_u32("failed")?;
    let pending = read_u32("pending")?;
    let unhandled = read_u32("unhandled")?;
    let unsettled = read_u32("unsettled")?;
    if passed
        .checked_add(failed)
        .and_then(|count| count.checked_add(pending))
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

    let failures_value: Value<'_> = object
        .get("failures")
        .map_err(|_| Error::TestRunner("the test report has no `failures` array".to_string()))?;
    let Some(failures) = failures_value.into_array() else {
        return Err(Error::TestRunner(
            "the test report has no `failures` array".to_string(),
        ));
    };
    let mut lines = Vec::with_capacity(failures.len());
    for index in 0..failures.len() {
        let entry: Value<'_> = failures
            .get(index)
            .map_err(|_| Error::TestRunner("a test failure entry is missing".to_string()))?;
        if !entry.is_string() {
            return Err(Error::TestRunner(
                "a test failure entry is not a string".to_string(),
            ));
        }
        let text = string_primitive(ctx, entry.as_raw()).ok_or_else(|| {
            Error::TestRunner("a test failure entry could not be read".to_string())
        })?;
        lines.push(text);
    }

    let expected_failures = failed
        .checked_add(pending)
        .and_then(|count| count.checked_add(unhandled))
        .and_then(|count| count.checked_add(unsettled))
        .ok_or_else(|| Error::TestRunner("the test failure count overflowed".to_string()))?;
    if lines.len() as u64 != u64::from(expected_failures) {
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
        unhandled,
        unsettled,
        failures: lines,
    })
}

/// Returns whether QuickJS has at least one queued job.
///
/// Checking before execution is what lets an entry that uses exactly the job
/// budget succeed: the budget is only enforced when another job is known to be
/// waiting, so no extra job runs merely to discover the queue is empty.
pub(super) fn is_job_pending(ctx: &Ctx<'_>) -> bool {
    // SAFETY: the runtime pointer comes from a live context.
    unsafe { qjs::JS_IsJobPending(runtime_ptr(ctx)) }
}

/// Executes one QuickJS job and reports whether it ran or threw.
///
/// `Ctx::execute_pending_job` clears a thrown job's exception before returning,
/// so it cannot distinguish a successful job from a failed one. That would make
/// `queueMicrotask(() => { throw ... })` exit successfully. This calls the same
/// QuickJS function directly and retrieves the exception itself.
///
/// # Safety
///
/// The raw call is safe here because the caller holds the runtime lock through
/// `Context::with` and this runtime has exactly one context, so the context
/// QuickJS reports for the job is the context that owns `ctx`.
fn prepare_entry_source(
    path: &Path,
    format: ModuleFormat,
    bytes: Vec<u8>,
    #[cfg(feature = "typescript")] specifier: Option<&url::Url>,
    #[cfg(feature = "typescript")] max_ts_file_bytes: Option<usize>,
) -> Result<Vec<u8>, Error> {
    match format {
        ModuleFormat::JavaScript => Ok(bytes),
        ModuleFormat::TypeScript => {
            #[cfg(feature = "typescript")]
            {
                if let Some(limit) = max_ts_file_bytes
                    && bytes.len() > limit
                {
                    return Err(Error::TypeScript {
                        path: path.to_path_buf(),
                        reason: format!(
                            "TypeScript file exceeds maximum size of {limit} bytes ({} bytes)",
                            bytes.len()
                        ),
                    });
                }
                let specifier = specifier.ok_or_else(|| Error::UnsupportedEntry {
                    path: path.to_path_buf(),
                    reason: "TypeScript entry requires a file URL specifier".to_string(),
                })?;
                let text = String::from_utf8(bytes).map_err(|_| Error::Entry {
                    path: path.to_path_buf(),
                    source: io::Error::new(
                        io::ErrorKind::InvalidData,
                        "TypeScript entry is not valid UTF-8",
                    ),
                })?;
                vaeljs_module_policy::typescript::strip(specifier, text)
                    .map_err(|reason| Error::TypeScript {
                        path: path.to_path_buf(),
                        reason,
                    })
                    .map(String::into_bytes)
            }
            #[cfg(not(feature = "typescript"))]
            {
                let _ = (path, bytes);
                unreachable!("rejected before reading when typescript is disabled")
            }
        }
    }
}

fn entry_meta_url(name: &str) -> String {
    if name.starts_with("https://")
        || name.starts_with("http://")
        || name.starts_with("npm://")
        || name.starts_with("file://")
    {
        return name.to_owned();
    }
    local_meta_url(name)
}

fn execute_job(
    ctx: &Ctx<'_>,
    #[cfg(feature = "remote")] redactions: Option<&Redactions>,
) -> JobStep {
    let runtime = runtime_ptr(ctx);
    let mut job_context = MaybeUninit::uninit();
    // SAFETY: the runtime is locked and valid for the duration of the call.
    let result = unsafe { qjs::JS_ExecutePendingJob(runtime, job_context.as_mut_ptr()) };
    if result == 0 {
        return JobStep::Empty;
    }
    if result > 0 {
        return JobStep::Ran;
    }

    // SAFETY: QuickJS writes the job's context when it returns a nonzero
    // result. The debug assertion documents the single-context invariant.
    let job_context = unsafe { job_context.assume_init() };
    debug_assert_eq!(
        job_context,
        ctx.as_raw().as_ptr(),
        "the runtime must have exactly one context"
    );
    let reason = ctx.catch();
    JobStep::Threw(rejection_message(
        ctx,
        &reason,
        #[cfg(feature = "remote")]
        redactions,
    ))
}

fn step_job(
    ctx: &Ctx<'_>,
    module: &str,
    jobs: &mut usize,
    #[cfg(feature = "remote")] redactions: Option<&Redactions>,
) -> Result<(), Error> {
    if *jobs >= JOB_BUDGET {
        return Err(Error::NonConvergingJobs {
            module: module.to_owned(),
            jobs: *jobs,
        });
    }
    match execute_job(
        ctx,
        #[cfg(feature = "remote")]
        redactions,
    ) {
        JobStep::Ran => {
            *jobs += 1;
            Ok(())
        }
        JobStep::Threw(message) => Err(Error::Module {
            module: module.to_owned(),
            message: format!("uncaught exception in queued job: {message}"),
        }),
        JobStep::Empty => Err(Error::Module {
            module: module.to_owned(),
            message: "job queue reported pending work but no job ran".to_string(),
        }),
    }
}

/// Drives `promise` to settlement, optionally draining trailing queued jobs
/// and native timers.
///
/// QuickJS's `Promise::finish` stops as soon as the entry promise settles. For
/// module entries (`drain_trailing == true`), a `.then` callback, dynamic import,
/// timer, or module side effect queued just before settlement would then be
/// dropped, so the loop continues until both the microtask queue and the
/// native timer queue (when enabled) are empty. For `run_tests`
/// (`drain_trailing == false`), the test runner has its own bounded settle
/// window (`TEST_SETTLE_ROUNDS`), so driving stops once the runner promise
/// resolves with its `TestReport`.
///
/// The same budget bounds both phases so a nonconverging queue or timer loop
/// fails closed.
#[allow(clippy::too_many_arguments)]
fn drive_promise<'js, T: rquickjs::FromJs<'js>>(
    ctx: &Ctx<'js>,
    module: &str,
    promise: &rquickjs::Promise<'js>,
    unsettled_message: &str,
    drain_trailing: bool,
    exit_state: &Rc<RefCell<ProcessExitState>>,
    #[cfg(all(feature = "timers", not(target_arch = "wasm32")))] timers: &Rc<
        RefCell<crate::timers::TimerQueue>,
    >,
    #[cfg(feature = "remote")] redactions: Option<&Redactions>,
) -> Result<T, Error> {
    let mut jobs = 0usize;
    let mut settled_output: Option<T> = None;

    loop {
        if settled_output.is_none()
            && let Some(result) = promise.result::<T>()
        {
            let output = result.map_err(|error| Error::Module {
                module: module.to_owned(),
                message: caught_message(
                    ctx,
                    error,
                    #[cfg(feature = "remote")]
                    redactions,
                ),
            })?;
            if !drain_trailing {
                return Ok(output);
            }
            settled_output = Some(output);
        }

        if exit_state.borrow().exited {
            if let Some(output) = settled_output {
                return Ok(output);
            }
            return Err(Error::Module {
                module: module.to_owned(),
                message: "process exited".to_string(),
            });
        }

        if is_job_pending(ctx) {
            step_job(
                ctx,
                module,
                &mut jobs,
                #[cfg(feature = "remote")]
                redactions,
            )?;
            continue;
        }

        if let Some(output) = settled_output.take() {
            #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
            if timers.borrow().has_active_refed() {
                settled_output = Some(output);
            } else {
                return Ok(output);
            }
            #[cfg(not(all(feature = "timers", not(target_arch = "wasm32"))))]
            return Ok(output);
        }

        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        {
            let next_deadline = timers.borrow_mut().next_deadline();
            if let Some(deadline) = next_deadline {
                let now = std::time::Instant::now();
                if deadline > now {
                    std::thread::sleep(deadline.saturating_duration_since(now));
                }
                let next_callback = timers.borrow_mut().pop_next_due(std::time::Instant::now());
                if let Some(callback) = next_callback {
                    if jobs >= JOB_BUDGET {
                        return Err(Error::NonConvergingJobs {
                            module: module.to_owned(),
                            jobs,
                        });
                    }
                    jobs += 1;
                    let func = callback.restore(ctx).map_err(|error| Error::Module {
                        module: module.to_owned(),
                        message: caught_message(
                            ctx,
                            error,
                            #[cfg(feature = "remote")]
                            redactions,
                        ),
                    })?;
                    let call_result = func.call::<_, Value<'js>>(());
                    if let Err(error) = call_result
                        && !exit_state.borrow().exited
                    {
                        return Err(Error::Module {
                            module: module.to_owned(),
                            message: format!(
                                "uncaught exception in timer callback: {}",
                                caught_message(
                                    ctx,
                                    error,
                                    #[cfg(feature = "remote")]
                                    redactions,
                                )
                            ),
                        });
                    }
                }
                continue;
            }
        }

        if let Some(output) = settled_output {
            return Ok(output);
        }
        return Err(Error::Module {
            module: module.to_owned(),
            message: unsettled_message.to_owned(),
        });
    }
}

/// Formats a QuickJS error, retrieving and clearing any pending exception.
///
/// Native binding, loader, and engine errors keep their own message. A caught
/// JavaScript exception goes through the same non-executing formatter as an
/// unhandled rejection: no getters, proxy traps, `toString`, or `String`
/// conversion run while an entry error is being reported.
fn caught_message(
    ctx: &Ctx<'_>,
    error: rquickjs::Error,
    #[cfg(feature = "remote")] redactions: Option<&Redactions>,
) -> String {
    let message = match Err::<(), _>(error).catch(ctx) {
        Ok(()) => "unknown QuickJS error".to_string(),
        Err(CaughtError::Error(error)) => {
            let text = error.to_string();
            #[cfg(feature = "remote")]
            let text = match redactions {
                Some(redactions) => redact_known_urls(&text, redactions),
                None => text,
            };
            text
        }
        Err(CaughtError::Exception(exception)) => rejection_message(
            ctx,
            &exception.into_value(),
            #[cfg(feature = "remote")]
            redactions,
        ),
        Err(CaughtError::Value(value)) => rejection_message(
            ctx,
            &value,
            #[cfg(feature = "remote")]
            redactions,
        ),
    };
    clear_pending_exception(ctx);
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freed_promise_address_reuse_does_not_remove_a_retained_rejection() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source(
                "memory.js",
                r#"
const count = 32;
for (let i = 0; i < count; i++) {
    Promise.reject(new Error(`unhandled ${i}`));
}
__vaeljsLiteGc();
for (let i = 0; i < count; i++) {
    Promise.reject(new Error(`handled ${i}`)).catch(() => {});
}
"#,
            )
            .expect_err("unhandled rejections");
        let Error::UnhandledRejection { count, details, .. } = error else {
            panic!("expected an unhandled rejection, got {error:?}");
        };
        assert_eq!(count, 32);
        assert!(details.contains("unhandled 0"), "{details}");
        assert!(details.contains("unhandled 31"), "{details}");
        assert!(!details.contains("Error: handled"), "{details}");
    }

    #[test]
    fn formatting_never_invokes_reason_getters_or_string() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source(
                "memory.js",
                r#"
globalThis.__calls = { getters: 0, strings: 0, jobs: 0, rejections: 0 };
const reason = {};
Object.defineProperty(reason, "name", {
    get() {
        __calls.getters++;
        Promise.resolve().then(() => { __calls.jobs++; });
        return "getter name";
    },
});
Object.defineProperty(reason, "message", {
    get() {
        __calls.getters++;
        Promise.reject(new Error("getter rejection"));
        __calls.rejections++;
        return "getter message";
    },
});
Object.defineProperty(reason, "stack", {
    get() {
        __calls.getters++;
        for (let i = 0; i < 10000; i++) { __calls.loop = i; }
        return "getter stack";
    },
});
Object.defineProperty(reason, "toString", {
    get() {
        __calls.getters++;
        return () => "getter string";
    },
});
globalThis.String = () => {
    __calls.strings++;
    return "String called";
};
Promise.reject(reason);
"#,
            )
            .expect_err("unhandled rejection");
        let Error::UnhandledRejection { details, .. } = error else {
            panic!("expected an unhandled rejection, got {error:?}");
        };
        assert!(details.contains("<rejected Object>"), "{details}");
        assert!(!details.contains("getter"), "{details}");
        let calls = runtime
            .context
            .with(|ctx| {
                let getters = ctx.eval::<i32, _>("__calls.getters")?;
                let strings = ctx.eval::<i32, _>("__calls.strings")?;
                let jobs = ctx.eval::<i32, _>("__calls.jobs")?;
                let rejections = ctx.eval::<i32, _>("__calls.rejections")?;
                rquickjs::Result::Ok((getters, strings, jobs, rejections))
            })
            .expect("inspect getter counters");
        assert_eq!(calls, (0, 0, 0, 0), "formatting invoked user code");
        assert!(!runtime.context.with(|ctx| ctx.has_exception()));
    }

    #[test]
    fn error_reasons_use_only_own_data_message() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source(
                "memory.js",
                r#"
globalThis.__calls = 0;
const error = new Error("safe message");
Object.defineProperty(error, "message", {
    get() {
        __calls++;
        throw new Error("getter must not run");
    },
});
Promise.reject(error);
"#,
            )
            .expect_err("unhandled rejection");
        let Error::UnhandledRejection { details, .. } = error else {
            panic!("expected an unhandled rejection, got {error:?}");
        };
        assert!(
            details.contains("<rejected Error with no readable message>"),
            "{details}"
        );
        let calls = runtime
            .context
            .with(|ctx| ctx.eval::<i32, _>("__calls"))
            .expect("inspect getter counter");
        assert_eq!(calls, 0, "the message getter ran");
        assert!(!runtime.context.with(|ctx| ctx.has_exception()));
    }

    #[test]
    fn error_reasons_are_useful_without_user_code() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source("memory.js", "Promise.reject(new Error('safe message'));")
            .expect_err("unhandled rejection");
        let Error::UnhandledRejection { details, .. } = error else {
            panic!("expected an unhandled rejection, got {error:?}");
        };
        assert!(details.contains("Error: safe message"), "{details}");
        assert!(!runtime.context.with(|ctx| ctx.has_exception()));
    }

    #[test]
    fn exactly_the_job_budget_succeeds_when_the_queue_is_empty() {
        let mut runtime = Runtime::new().expect("runtime");
        let source = format!(
            "for (let i = 0; i < {JOB_BUDGET}; i++) {{ Promise.resolve().then(() => {{}}); }}"
        );
        runtime
            .run_source("memory.js", &source)
            .expect("exactly the budget");
    }

    #[test]
    fn the_job_budget_fails_before_an_extra_job_runs() {
        let mut runtime = Runtime::new().expect("runtime");
        let source = format!(
            r#"
for (let i = 0; i < {JOB_BUDGET}; i++) {{
    Promise.resolve().then(() => {{}});
}}
Promise.resolve().then(() => {{ globalThis.__extra = 1; }});
"#
        );
        let error = runtime
            .run_source("memory.js", &source)
            .expect_err("over budget");
        assert!(
            matches!(error, Error::NonConvergingJobs { jobs, .. } if jobs == JOB_BUDGET),
            "{error:?}"
        );
        let extra_ran = runtime
            .context
            .with(|ctx| ctx.eval::<bool, _>("globalThis.__extra !== undefined"))
            .expect("inspect marker");
        assert!(!extra_ran, "the over-budget job ran before failing");
    }

    #[test]
    fn entry_error_never_invokes_error_accessors() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source(
                "memory.js",
                r#"
globalThis.__calls = 0;
const error = new Error("original");
Object.defineProperty(error, "message", {
    get() {
        __calls++;
        Promise.resolve().then(() => { __calls++; });
        Promise.reject(new Error("getter rejection"));
        throw new Error("getter threw");
    },
});
Object.defineProperty(error, "stack", {
    get() {
        __calls++;
        for (let i = 0; i < 10000; i++) {}
        return "getter stack";
    },
});
throw error;
"#,
            )
            .expect_err("entry error");
        let Error::Module { message, .. } = error else {
            panic!("expected a module error, got {error:?}");
        };
        assert!(
            message.contains("<rejected Error with no readable message>"),
            "{message}"
        );
        assert!(!message.contains("getter threw"), "{message}");
        let calls = runtime
            .context
            .with(|ctx| ctx.eval::<i32, _>("__calls"))
            .expect("inspect getter counter");
        assert_eq!(calls, 0, "entry diagnostics invoked a getter");
        assert!(!runtime.context.with(|ctx| ctx.has_exception()));
    }

    #[test]
    fn unhandled_proxy_rejection_does_not_run_traps() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source(
                "memory.js",
                r#"
globalThis.__traps = 0;
const reason = new Proxy({}, {
    get() {
        __traps++;
        throw new Error("get trap");
    },
    getOwnPropertyDescriptor() {
        __traps++;
        throw new Error("descriptor trap");
    },
    has() {
        __traps++;
        return false;
    },
    ownKeys() {
        __traps++;
        return [];
    },
});
Promise.reject(reason);
"#,
            )
            .expect_err("unhandled rejection");
        let Error::UnhandledRejection { details, .. } = error else {
            panic!("expected an unhandled rejection, got {error:?}");
        };
        assert!(details.contains("<rejected Proxy>"), "{details}");
        let traps = runtime
            .context
            .with(|ctx| ctx.eval::<i32, _>("__traps"))
            .expect("inspect proxy trap counter");
        assert_eq!(traps, 0, "diagnostics invoked a proxy trap");
        assert!(!runtime.context.with(|ctx| ctx.has_exception()));
    }

    fn assert_roots_cleared(runtime: &Runtime) {
        assert_eq!(runtime.rejections.borrow().unhandled.len(), 0);
        runtime
            .context
            .with(|ctx| ctx.eval::<(), _>("__vaeljsLiteGc()"))
            .expect("collect after terminal error");
    }

    #[test]
    fn terminal_entry_error_clears_retained_rejections() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source(
                "memory.js",
                "Promise.reject(new Error('pending')); throw new Error('terminal');",
            )
            .expect_err("entry error");
        assert!(matches!(error, Error::Module { .. }), "{error:?}");
        assert_roots_cleared(&runtime);
    }

    #[test]
    fn terminal_job_error_clears_retained_rejections() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source(
                "memory.js",
                "Promise.reject(new Error('pending')); queueMicrotask(() => { throw new Error('job terminal'); });",
            )
            .expect_err("job error");
        assert!(matches!(error, Error::Module { .. }), "{error:?}");
        assert_roots_cleared(&runtime);
    }

    #[test]
    fn terminal_budget_error_clears_retained_rejections() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source(
                "memory.js",
                "Promise.reject(new Error('pending')); function again() { Promise.resolve().then(again); } again();",
            )
            .expect_err("budget error");
        assert!(
            matches!(error, Error::NonConvergingJobs { jobs, .. } if jobs == JOB_BUDGET),
            "{error:?}"
        );
        assert_roots_cleared(&runtime);
    }
}
