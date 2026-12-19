//! The embeddable runtime, its single-entry rule, and its error type.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::ptr;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rquickjs::allocator::{Allocator, RustAllocator};
use rquickjs::function::{Args, Opt};
use rquickjs::promise::PromiseState;
use rquickjs::{
    CatchResultExt, CaughtError, Context, Ctx, Function, Module, Object, Persistent, Promise,
    Value, qjs,
};
use vaeljs_module_policy::host::{
    HostMarshalLimits, HostModule, HostModuleValidationError, HostValue, JsFunctionHandle,
    validate_host_modules,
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
#[cfg(all(feature = "repl", not(target_arch = "wasm32")))]
mod repl;
#[cfg(all(feature = "repl", not(target_arch = "wasm32")))]
pub use repl::ReplSession;

const JOB_BUDGET: usize = 100_000;
/// Larger job budget for the `vael:test` runner, whose per-test observation and
/// settle machinery uses several microtasks per registered test.
const TEST_JOB_BUDGET: usize = 1_000_000;
/// Maximum number of strictly zero-work `process.nextTick` checkpoint jobs
/// exempted from [`JOB_BUDGET`] per `drain_jobs` call / drive turn (see
/// `NextTickCheckpointEmptyRuns`). A checkpoint that ran any user callback
/// is never exempted; beyond this cap, even empty checkpoints are charged,
/// so repeated empty checkpoints can never bypass the job budget.
const MAX_EXEMPT_EMPTY_CHECKPOINTS: usize = 64;

/// Minimal fallback `console` installer used only when `vael-console` is
/// opted out (`--no-default-features`). `vaeljs-lite-core` intentionally
/// provides a minimal primordial-safe, non-coercing, control-escaped,
/// bounded five-method fallback (`log`/`debug`/`info`/`warn`/`error`)
/// without embedding `vaeljs-builtins/src/console.js`. It keeps the five
/// global logging methods available for user scripts and for
/// `node:console`'s bootstrap snapshot. Formatting is non-coercing and
/// bounded: primitives are rendered from captured primordials only,
/// terminal controls in formatted strings and symbol descriptions are
/// escaped, while objects and functions become fixed labels with no
/// property reads, and the joined line is capped before the host writer
/// is called.
#[cfg(not(feature = "vael-console"))]
const FALLBACK_CONSOLE_INSTALLER: &str = r#"
(function (host) {
    "use strict";
    const print = host.print;
    const target = host.target;
    // Capture primordials up front so later guest mutation of `globalThis`
    // or prototype properties cannot steer formatting. Deliberately no
    // `Object.prototype.toString` or `Reflect.getPrototypeOf`, and the sole
    // `getOwnPropertyDescriptor` call reads only trusted `Symbol.prototype`
    // at install time: calling them on untrusted objects can run getters or
    // proxy traps. Objects and functions are never inspected.
    const uncurry = (fn) => Function.prototype.call.bind(fn);
    const numberToString = uncurry(Number.prototype.toString);
    const bigIntToString = uncurry(BigInt.prototype.toString);
    const symbolDescription = uncurry(
        Object.getOwnPropertyDescriptor(Symbol.prototype, "description").get,
    );
    const stringSlice = uncurry(String.prototype.slice);
    const stringCharCodeAt = uncurry(String.prototype.charCodeAt);
    // Matches the shared console's total-char cap and stays well under the
    // host print cap, so the joined line is bounded in JS before the host
    // writer is called. Appending stops, and any partial argument is
    // sliced, once `MAX_LEN` is reached.
    const MAX_LEN = 65536;
    const MAX_BIGINT = 1n << 4096n;
    const HEX_DIGITS = "0123456789ABCDEF";
    const hexEscape = (code) => {
        if (code <= 0xff) {
            return "\\x" +
                stringSlice(HEX_DIGITS, (code >> 4) & 15, ((code >> 4) & 15) + 1) +
                stringSlice(HEX_DIGITS, code & 15, (code & 15) + 1);
        }
        return "\\u" +
            stringSlice(HEX_DIGITS, (code >> 12) & 15, ((code >> 12) & 15) + 1) +
            stringSlice(HEX_DIGITS, (code >> 8) & 15, ((code >> 8) & 15) + 1) +
            stringSlice(HEX_DIGITS, (code >> 4) & 15, ((code >> 4) & 15) + 1) +
            stringSlice(HEX_DIGITS, code & 15, (code & 15) + 1);
    };
    const isBidiControl = (code) =>
        code === 0x061c ||
        code === 0x200e ||
        code === 0x200f ||
        (code >= 0x202a && code <= 0x202e) ||
        (code >= 0x2066 && code <= 0x2069);
    const isDangerousControl = (code) =>
        code < 0x20 ||
        code === 0x7f ||
        (code >= 0x80 && code <= 0x9f) ||
        code === 0x2028 ||
        code === 0x2029 ||
        isBidiControl(code);
    // Escape terminal controls using captured primordials only. Top-level
    // strings keep `\n`/`\t`; `\r` and every other C0/C1, DEL, line/paragraph
    // separator, and bidi control is hex-escaped. Bounded by `MAX_LEN`.
    // Top-level `\n`/`\t` match `console.js`; all other controls are escaped, and symbol descriptions escape `\n`/`\t` too.
    const escapeText = (text, keepNewlineTab, limit) => {
        let out = "";
        for (let index = 0; index < text.length; index += 1) {
            if (out.length >= limit) break;
            const code = stringCharCodeAt(text, index);
            if (!keepNewlineTab && code === 92) out += "\\\\";
            else if (!keepNewlineTab && code === 39) out += "\\'";
            else if (code === 10) out += keepNewlineTab ? "\n" : "\\n";
            else if (code === 13) out += "\\r";
            else if (code === 9) out += keepNewlineTab ? "\t" : "\\t";
            else if (isDangerousControl(code)) out += hexEscape(code);
            else out += stringSlice(text, index, index + 1);
        }
        return stringSlice(out, 0, limit);
    };
    const safeFormat = (arg, limit) => {
        try {
            if (arg === null) return "null";
            const kind = typeof arg;
            if (kind === "undefined") return "undefined";
            if (kind === "string") return escapeText(arg, true, limit);
            if (kind === "boolean") return arg ? "true" : "false";
            if (kind === "number") {
                return arg === 0 && 1 / arg < 0 ? "-0" : numberToString(arg);
            }
            if (kind === "bigint") {
                if (arg >= MAX_BIGINT || arg <= -MAX_BIGINT) return "[BigInt]";
                return bigIntToString(arg) + "n";
            }
            if (kind === "symbol") {
                const desc = symbolDescription(arg);
                if (desc === undefined) return "Symbol()";
                const sliced = stringSlice(desc, 0, limit);
                return "Symbol(" + escapeText(sliced, false, limit) + ")";
            }
            if (kind === "function") return "[Function]";
            return "[Object]";
        } catch {
            return "[Unprintable]";
        }
    };
    const writer = (isError) => (...args) => {
        let out = "";
        for (let i = 0; i < args.length && out.length < MAX_LEN; i += 1) {
            if (out.length >= MAX_LEN) break;
            if (i > 0) out += " ";
            if (out.length >= MAX_LEN) break;
            const remaining = MAX_LEN - out.length;
            let formatted;
            try {
                formatted = safeFormat(args[i], remaining);
            } catch {
                formatted = "[Unprintable]";
            }
            if (typeof formatted !== "string") formatted = "[Unprintable]";
            if (formatted.length > remaining) {
                out += stringSlice(formatted, 0, remaining);
                break;
            }
            out += formatted;
        }
        print(out + "\n", isError);
    };
    target.log = writer(false);
    target.debug = writer(false);
    target.info = writer(false);
    target.warn = writer(true);
    target.error = writer(true);
})
"#;

/// Shared writer handle for capturing or redirecting `Runtime` stdout.
#[derive(Clone)]
pub(super) struct StdoutSink(std::sync::Arc<std::sync::Mutex<dyn io::Write + Send>>);

impl StdoutSink {
    #[cfg(any(
        feature = "node-compat",
        all(feature = "vael-stdio", not(target_arch = "wasm32"))
    ))]
    pub(super) fn write_bytes(&self, bytes: &[u8]) -> io::Result<usize> {
        let mut writer = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        write_all_retrying(&mut *writer, bytes)?;
        writer.flush()?;
        Ok(bytes.len())
    }
}

/// Writes every byte, retrying `WouldBlock` and `Interrupted`, and then
/// flushes. Shared by the console/test printer and the stdio no-sink path so
/// both have identical write semantics.
pub(super) fn write_all_retrying(
    writer: &mut (impl io::Write + ?Sized),
    bytes: &[u8],
) -> io::Result<()> {
    let mut pending = bytes;
    while !pending.is_empty() {
        match writer.write(pending) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "the stream accepted no bytes",
                ));
            }
            Ok(written) => pending = &pending[written..],
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => std::thread::yield_now(),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

impl std::fmt::Debug for StdoutSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StdoutSink(..)")
    }
}

/// Maps an I/O error to a stable short error code.
#[cfg(feature = "vael-fmt")]
fn io_error_code(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::BrokenPipe => "EPIPE".to_string(),
        io::ErrorKind::WouldBlock => "EWOULDBLOCK".to_string(),
        io::ErrorKind::StorageFull => "ENOSPC".to_string(),
        _ => match error.raw_os_error() {
            Some(28) => "ENOSPC".to_string(),
            Some(32) => "EPIPE".to_string(),
            _ => "EIO".to_string(),
        },
    }
}

/// Writes bytes to a stream with bounded `WouldBlock` retries.
#[cfg(feature = "vael-fmt")]
fn write_stream_checked<W: io::Write + ?Sized>(
    writer: &mut W,
    bytes: &[u8],
) -> std::result::Result<(), String> {
    let mut pending = bytes;
    let mut would_block_retries = 0usize;
    while !pending.is_empty() {
        match writer.write(pending) {
            Ok(0) => return Err("EIO".to_string()),
            Ok(written) => pending = &pending[written..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                would_block_retries += 1;
                if would_block_retries > 1024 {
                    return Err("EWOULDBLOCK".to_string());
                }
                std::thread::yield_now();
            }
            Err(error) => return Err(io_error_code(&error)),
        }
    }
    writer.flush().map_err(|error| io_error_code(&error))
}

/// Writes raw UTF-8 text to the configured stdout sink (or process stdout)
/// without appending a newline, and flushes. Write failures are ignored: a
/// closed pipe or full descriptor must never panic a JS logging call.
pub(super) fn write_stdout_text(sink: Option<&StdoutSink>, text: &str) {
    use std::io::Write;

    if let Some(sink) = sink {
        let mut writer = sink.0.lock().unwrap_or_else(|poison| poison.into_inner());
        let _ = write_all_retrying(&mut *writer, text.as_bytes());
        let _ = writer.flush();
    } else {
        let mut writer = std::io::stdout().lock();
        let _ = write_all_retrying(&mut writer, text.as_bytes());
        let _ = writer.flush();
    }
}

/// Writes raw UTF-8 text to process stderr, ignoring write failures.
fn write_stderr_text(text: &str) {
    use std::io::Write;

    let mut writer = std::io::stderr().lock();
    let _ = write_all_retrying(&mut writer, text.as_bytes());
    let _ = writer.flush();
}

/// Returns whether stdout is an interactive terminal (`false` when redirected
/// to a custom sink unless overridden via [`RuntimeOptions::with_force_tty`]).
#[cfg(any(
    feature = "vael-ansi",
    feature = "vael-fmt",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace",
    feature = "node-compat"
))]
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

/// Returns whether stderr is an interactive terminal (`false` when redirected
/// to a custom sink unless overridden via [`RuntimeOptions::with_force_tty`]).
#[cfg(feature = "node-compat")]
pub(super) fn is_stderr_tty(sink: Option<&StdoutSink>, force_tty: Option<bool>) -> bool {
    use std::io::IsTerminal as _;

    if let Some(forced) = force_tty {
        return forced;
    }
    sink.is_none() && std::io::stderr().is_terminal()
}

/// Maximum bytes materialized for one console/test print call.
const MAX_HOST_PRINT_BYTES: usize = 1024 * 1024;

/// Writes text to stdout or stderr without an added newline and flushes.
///
/// Decodes QuickJS strings through their UTF-16 code units with
/// `char::decode_utf16`, so one unpaired surrogate becomes exactly one U+FFFD
/// matching V8's `Deno.core.print`. Write failures are ignored so a closed pipe
/// or full descriptor never panics a logging call. Used by `vael:console`,
/// `vael:test`, and the `--no-default-features` fallback console.
pub(super) fn host_print(
    ctx: &Ctx<'_>,
    stdout_sink: Option<&StdoutSink>,
    stderr_sink: Option<&StdoutSink>,
    text: Opt<Value<'_>>,
    is_error: Opt<Value<'_>>,
) -> rquickjs::Result<()> {
    let Some(value) = text.0 else {
        return Ok(());
    };
    if !value.is_string() {
        return Ok(());
    }
    let Some(text) = string_primitive_bounded(ctx, value.as_raw(), MAX_HOST_PRINT_BYTES) else {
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
            write_stderr_text(&text);
        }
    } else {
        write_stdout_text(stdout_sink, &text);
    }
    Ok(())
}

/// Converts a QuickJS string primitive to Rust UTF-8, normalizing lone
/// surrogates to one U+FFFD each (matching V8's WTF-16 to UTF-8 conversion).
/// Propagates a failed conversion instead of swallowing its pending exception.
#[cfg(feature = "vael-fmt")]
fn string_primitive_well_formed(ctx: &Ctx<'_>, value: qjs::JSValue) -> rquickjs::Result<String> {
    let mut len: qjs::size_t = 0;
    let raw = ctx.as_raw().as_ptr();
    let ptr = unsafe { qjs::JS_ToCStringLenUTF16(raw, &mut len, value) };
    if ptr.is_null() {
        return Err(if ctx.has_exception() {
            rquickjs::Error::Exception
        } else {
            rquickjs::Error::Unknown
        });
    }
    let units = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    let text: String = char::decode_utf16(units.iter().copied())
        .map(|result| result.unwrap_or('\u{FFFD}'))
        .collect();
    unsafe { qjs::JS_FreeCStringUTF16(raw, ptr) };
    Ok(text)
}

/// Writes raw text from `vael:fmt` to the configured stdout or stderr sink.
/// Returns an empty string on success or an error code for the installer.
#[cfg(feature = "vael-fmt")]
pub(super) fn write_stream_arg(
    ctx: &Ctx<'_>,
    sink: Option<&StdoutSink>,
    text: Opt<Value<'_>>,
    to_stderr: bool,
) -> rquickjs::Result<String> {
    let Some(value) = text.0 else {
        return Ok(String::new());
    };
    if !value.is_string() {
        return Ok(String::new());
    }
    let text = string_primitive_well_formed(ctx, value.as_raw())?;
    if text.is_empty() {
        return Ok(String::new());
    }
    if let Some(sink) = sink {
        let mut writer = sink.0.lock().unwrap_or_else(|poison| poison.into_inner());
        return Ok(write_stream_checked(&mut *writer, text.as_bytes())
            .err()
            .unwrap_or_default());
    }
    if to_stderr {
        let stderr = io::stderr();
        let mut handle = stderr.lock();
        return Ok(write_stream_checked(&mut handle, text.as_bytes())
            .err()
            .unwrap_or_default());
    }
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    Ok(write_stream_checked(&mut handle, text.as_bytes())
        .err()
        .unwrap_or_default())
}

/// Unhandled promise rejections recorded by QuickJS's host rejection tracker.
#[derive(Default)]
pub(super) struct RejectionState {
    /// Rejections not yet marked handled, keyed by promise identity for O(1)
    /// insert and removal. The promise and reason are rooted, so a handled
    /// notification cannot be confused with a later promise that reuses a
    /// freed address. The map never grows past [`MAX_RETAINED_REJECTIONS`].
    unhandled: HashMap<usize, RetainedRejection>,
    /// Set when a rejection arrived after the retained map was full. Extra
    /// promises are not rooted, and the exact unhandled count is not increased.
    unhandled_overflow: bool,
    /// How many rejections were refused because the retained map was full.
    overflow_events: usize,
}

/// Maximum unhandled rejections whose promise and reason are rooted at once.
const MAX_RETAINED_REJECTIONS: usize = 512;

struct RetainedRejection {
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
            self.unhandled.remove(&key);
        } else if self.unhandled.contains_key(&key) {
        } else if self.unhandled.len() < MAX_RETAINED_REJECTIONS {
            self.unhandled.insert(
                key,
                RetainedRejection {
                    promise: Persistent::save(ctx, promise),
                    reason: Persistent::save(ctx, reason),
                },
            );
        } else {
            self.unhandled_overflow = true;
            self.overflow_events = self.overflow_events.saturating_add(1);
        }
    }

    fn take(&mut self) -> (Vec<RetainedRejection>, bool, usize) {
        let pending = std::mem::take(&mut self.unhandled).into_values().collect();
        let overflow = std::mem::take(&mut self.unhandled_overflow);
        let events = std::mem::take(&mut self.overflow_events);
        (pending, overflow, events)
    }

    /// Drops every root while the context is still alive.
    fn clear(&mut self) {
        self.unhandled.clear();
        self.unhandled_overflow = false;
        self.overflow_events = 0;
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

/// Bootstrap promise-hook carrier. The object is not published on `globalThis`.
pub(crate) struct PromiseHooksCarrier {
    /// Read by [`promise_hooks_carrier`]. Solo features that never install a
    /// consumer still store the carrier, so the field is unread unless
    /// `node-compat`, concurrency, or a telemetry module is enabled.
    #[cfg_attr(
        not(any(
            feature = "node-compat",
            feature = "vael-concurrency",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-trace"
        )),
        allow(dead_code)
    )]
    carrier: Persistent<Object<'static>>,
}

// SAFETY: `Persistent` is runtime-rooted and carries no `'js` lifetime.
unsafe impl<'js> rquickjs::JsLifetime<'js> for PromiseHooksCarrier {
    type Changed<'to> = PromiseHooksCarrier;
}

/// Evaluates the shared carrier and stores it in context userdata.
pub(crate) fn install_promise_hooks_carrier(ctx: &Ctx<'_>) -> rquickjs::Result<()> {
    let carrier: Object<'_> = ctx.eval(vaeljs_builtins::PROMISE_HOOKS_CARRIER_SOURCE)?;
    ctx.store_userdata(PromiseHooksCarrier {
        carrier: Persistent::save(ctx, carrier),
    })
    .map_err(|_| rquickjs::Error::Unknown)?;
    Ok(())
}

/// Restores the bootstrap carrier, if this context installed one.
///
/// Callers are `node:async_hooks`, `vael:concurrency`, and the telemetry
/// promise-hook dispatcher. Other solo features install the carrier but never
/// read it back.
#[cfg_attr(
    not(any(
        feature = "node-compat",
        feature = "vael-concurrency",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-trace"
    )),
    allow(dead_code)
)]
pub(crate) fn promise_hooks_carrier<'js>(ctx: &Ctx<'js>) -> Option<Object<'js>> {
    let slot = ctx.userdata::<PromiseHooksCarrier>()?;
    slot.carrier.clone().restore(ctx).ok()
}

/// Dispatches a native promise-hook event to the trusted registry only.
#[cfg(any(
    feature = "vael-concurrency",
    feature = "vael-log",
    feature = "vael-metrics",
    feature = "vael-trace"
))]
fn dispatch_promise_hook<'js>(ctx: &Ctx<'js>, method: &str, promise: Value<'js>) {
    let Some(carrier) = promise_hooks_carrier(ctx) else {
        return;
    };
    let get_fn = match carrier.get::<_, Function<'_>>("get") {
        Ok(func) => func,
        Err(_) => {
            clear_pending_exception(ctx);
            return;
        }
    };
    let registry_val = match get_fn.call::<_, Value<'_>>(()) {
        Ok(value) => value,
        Err(_) => {
            clear_pending_exception(ctx);
            return;
        }
    };
    let Some(registry) = registry_val.into_object() else {
        return;
    };
    let is_trusted = match carrier.get::<_, Function<'_>>("isTrusted") {
        Ok(func) => func,
        Err(_) => {
            clear_pending_exception(ctx);
            return;
        }
    };
    let trusted = match is_trusted.call::<_, Value<'_>>((registry.clone(),)) {
        Ok(value) => value.as_bool() == Some(true),
        Err(_) => {
            clear_pending_exception(ctx);
            return;
        }
    };
    if !trusted {
        return;
    }
    let method_fn = match registry.get::<_, Function<'_>>(method) {
        Ok(func) => func,
        Err(_) => {
            clear_pending_exception(ctx);
            return;
        }
    };
    if method_fn.call::<_, Value<'_>>((promise,)).is_err() {
        clear_pending_exception(ctx);
    }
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
const MAX_DIAGNOSTIC_MESSAGE_BYTES: usize = 8 * 1024;
const MAX_DIAGNOSTIC_STACK_BYTES: usize = 16 * 1024;

fn own_string_property(
    ctx: &Ctx<'_>,
    object: qjs::JSValue,
    name: &std::ffi::CStr,
    max_bytes: usize,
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
        string_primitive_bounded(ctx, descriptor.value, max_bytes)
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
///
/// Reads UTF-16 code units so lone surrogates become one U+FFFD each, matching
/// V8 instead of `String::from_utf8_lossy` turning each surrogate byte into a
/// separate replacement character.
#[cfg(any(feature = "vael-test", feature = "vael-fmt"))]
fn string_primitive(ctx: &Ctx<'_>, value: qjs::JSValue) -> Option<String> {
    let mut len: qjs::size_t = 0;
    let raw = ctx.as_raw().as_ptr();
    let ptr = unsafe { qjs::JS_ToCStringLenUTF16(raw, &mut len, value) };
    if ptr.is_null() {
        clear_pending_exception(ctx);
        return None;
    }
    let unit_len = usize::try_from(len).ok()?;
    // SAFETY: QuickJS returns `len` initialized UTF-16 code units valid until
    // JS_FreeCStringUTF16.
    let units = unsafe { std::slice::from_raw_parts(ptr, unit_len) };
    let mut out = String::with_capacity(unit_len.saturating_mul(3));
    for decoded in std::char::decode_utf16(units.iter().copied()) {
        out.push(decoded.unwrap_or('\u{FFFD}'));
    }
    unsafe { qjs::JS_FreeCStringUTF16(raw, ptr) };
    Some(out)
}

/// Converts a string primitive to Rust with an explicit UTF-8 byte cap before
/// materializing multi-megabyte buffers.
fn string_primitive_bounded(
    ctx: &Ctx<'_>,
    value: qjs::JSValue,
    max_bytes: usize,
) -> Option<String> {
    crate::native::js_string_truncated_utf8(ctx, value, max_bytes, "...")
}

/// Formats a primitive rejection reason using only intrinsic value access.
fn primitive_reason(ctx: &Ctx<'_>, reason: &Value<'_>) -> Option<String> {
    match reason.type_of() {
        rquickjs::Type::String => {
            string_primitive_bounded(ctx, reason.as_raw(), MAX_DIAGNOSTIC_MESSAGE_BYTES)
        }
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
    let message = own_string_property(
        ctx,
        reason.as_raw(),
        c"message",
        MAX_DIAGNOSTIC_MESSAGE_BYTES,
    )?;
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
    match own_string_property(ctx, reason.as_raw(), c"stack", MAX_DIAGNOSTIC_STACK_BYTES) {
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

    /// The runtime was consumed by a single-shot run, `process.exit()`, or
    /// an aborted session module evaluation; or a single-shot run was
    /// attempted after starting a multi-turn session.
    ///
    /// Single-shot execution ([`Runtime::run_file`], [`Runtime::run_url`],
    /// [`Runtime::run_source`], and their `*_async` counterparts) runs at most
    /// one entry module. Multi-turn sessions ([`Runtime::load_file`],
    /// [`Runtime::load_source`], [`Runtime::call_function`],
    /// [`Runtime::call_export`], and their `*_async` counterparts) remain
    /// reusable until `process.exit()` or a terminal evaluation failure, but
    /// cannot transition back to single-shot `run_*`. Create a new runtime
    /// instead.
    #[error("this Runtime has already been consumed or exited; create a new Runtime")]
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

    /// An embedder [`HostModule`] configuration was rejected by shared
    /// policy validation.
    #[error("invalid host module configuration: {0}")]
    HostModule(#[from] HostModuleValidationError),

    /// QuickJS exceeded its configured [`RuntimeOptions::with_memory_limit`].
    #[error("runtime memory limit exceeded")]
    MemoryLimitExceeded,

    /// An unknown or already-released [`JsFunctionHandle`] was passed to
    /// [`Runtime::call_function`].
    #[error("invalid or released JS function handle {0}")]
    InvalidFunctionHandle(u64),

    /// A requested export was not found on a loaded module, or the handle came
    /// from another runtime instance.
    #[error("export `{export}` not found on module `{module}`")]
    ExportNotFound {
        /// Canonical module specifier.
        module: String,
        /// Missing export name.
        export: String,
    },

    /// A value could not be converted across the JS <-> Rust host boundary.
    #[error("host value marshal error: {0}")]
    HostMarshal(String),

    /// A blocking [`Runtime`] method was called from inside an active Tokio
    /// runtime; use its `*_async` counterpart instead.
    #[error(
        "cannot call blocking Runtime method inside an active Tokio runtime; use the `*_async` counterpart instead"
    )]
    BlockingInAsyncContext,
}

/// Cumulative counts from the `vael:test` built-in in one runtime.
///
/// `total` counts executed tests, including pending ones. `passed`, `failed`,
/// `pending`, and `skipped` partition it. `unhandled` is separate: it counts unhandled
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
    /// Managed Node tests that were skipped, filtered, or marked todo.
    pub skipped: u32,
    /// Unhandled Promise rejections observed while the test module was active.
    pub unhandled: u32,
    /// 1 when unhandled-rejection tracking overflowed and the exact count is
    /// unavailable. This is a failure and is not added to [`Self::unhandled`].
    pub unhandled_overflow: u32,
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
        self.failed == 0
            && self.pending == 0
            && self.unhandled == 0
            && self.unhandled_overflow == 0
            && self.unsettled == 0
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

/// Shared state recording whether JS code called `node:process` `exit(code)` or
/// assigned `process.exitCode`.
#[derive(Debug, Default)]
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) struct ProcessExitState {
    pub(crate) exited: bool,
    pub(crate) exit_code: Option<i32>,
    pub(crate) node_test_managed: bool,
    #[cfg(feature = "node-compat")]
    pub(crate) node_test_entry_active: bool,
    #[cfg(feature = "node-compat")]
    pub(crate) node_test_entry_done: Option<Persistent<Function<'static>>>,
}

type TelemetrySinkFn = dyn Fn(&str, &str, &str) + Send + Sync;

/// Host-owned telemetry event sink invoked with `(level, target, message)`.
#[derive(Clone)]
pub(crate) struct TelemetrySink(
    #[cfg_attr(
        not(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace")),
        allow(dead_code)
    )]
    Arc<TelemetrySinkFn>,
);

impl TelemetrySink {
    pub(crate) fn new<F>(sink: F) -> Self
    where
        F: Fn(&str, &str, &str) + Send + Sync + 'static,
    {
        Self(Arc::new(sink))
    }

    #[cfg(any(feature = "vael-log", feature = "vael-metrics", feature = "vael-trace"))]
    pub(crate) fn emit(&self, level: &str, target: &str, message: &str) {
        (self.0)(level, target, message);
    }
}

impl std::fmt::Debug for TelemetrySink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TelemetrySink(..)")
    }
}

/// Configuration options for constructing a [`Runtime`].
#[derive(Debug, Clone)]
pub struct RuntimeOptions {
    script_argv: Option<Vec<String>>,
    exec_argv: Option<Vec<String>>,
    #[cfg(feature = "remote")]
    remote: Option<RemoteOptions>,
    #[cfg(feature = "manifest")]
    import_resolver: Option<vaeljs_manifest::ImportResolver>,
    #[cfg(feature = "npm")]
    npm: NpmOptions,
    node_compat: bool,
    allow_ffi: Option<bool>,
    #[cfg(feature = "node-compat")]
    sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
    node_globals: bool,
    #[cfg(feature = "npm")]
    npm_cjs: bool,
    bare_node_specifiers: bool,
    #[cfg(not(target_arch = "wasm32"))]
    local_cjs_root: Option<PathBuf>,
    stdout: Option<StdoutSink>,
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    stdin: Option<vaeljs_builtins::stdio::Stdin>,
    stderr: Option<StdoutSink>,
    memory_limit: Option<usize>,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_host: bool,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_role: Option<Arc<crate::worker_threads::WorkerRuntimeRole>>,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_termination: Option<Arc<crate::worker_threads::WorkerWakeSignal>>,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_entry_policy: vaeljs_node_core::worker_threads::WorkerEntryPolicy,
    blocked_builtins: Vec<String>,
    max_stack_size: Option<usize>,
    interrupt_budget: Option<u64>,
    force_tty: Option<bool>,
    #[cfg_attr(not(feature = "typescript"), allow(dead_code))]
    max_ts_file_bytes: Option<usize>,
    telemetry_provider_lock: bool,
    telemetry_sink: Option<TelemetrySink>,
    #[cfg(feature = "virtual-fs")]
    virtual_fs: Option<std::collections::BTreeMap<String, Vec<u8>>>,
    host_modules: Vec<HostModule>,
    marshal_limits: HostMarshalLimits,
    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    tokio_handle: Option<tokio::runtime::Handle>,
    test_filter: Option<String>,
    permissions: std::sync::Arc<vaeljs_module_policy::permissions::PermissionEngine>,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self::new()
    }
}

const MIN_MEMORY_LIMIT_BYTES: usize = 64 * 1024;
#[cfg_attr(
    not(all(feature = "node-compat", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
pub(crate) const MIN_LITE_HEAP_LIMIT_BYTES: usize = MIN_MEMORY_LIMIT_BYTES;
#[cfg_attr(
    not(all(feature = "node-compat", not(target_arch = "wasm32"))),
    allow(dead_code)
)]
pub(crate) fn effective_lite_memory_limit(limit: usize) -> usize {
    limit.max(MIN_LITE_HEAP_LIMIT_BYTES)
}
const MIN_STACK_SIZE_BYTES: usize = 16 * 1024;
#[cfg(target_arch = "wasm32")]
const MAX_WASM_STACK_SIZE_BYTES: usize = 256 * 1024;

#[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
fn default_worker_entry_policy() -> vaeljs_node_core::worker_threads::WorkerEntryPolicy {
    vaeljs_node_core::worker_threads::WorkerEntryPolicy {
        allow_eval: true,
        allow_file: true,
        allow_file_url: true,
        allow_data_url: true,
        allow_remote: false,
        allow_npm: false,
    }
}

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
            allow_ffi: None,
            #[cfg(feature = "node-compat")]
            sea_assets: None,
            node_globals: false,
            script_argv: None,
            exec_argv: None,
            #[cfg(feature = "npm")]
            npm_cjs: true,
            bare_node_specifiers: false,
            #[cfg(not(target_arch = "wasm32"))]
            local_cjs_root: None,
            stdout: None,
            #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
            stdin: None,
            stderr: None,
            memory_limit: None,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_host: false,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_role: None,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_termination: None,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_entry_policy: default_worker_entry_policy(),
            blocked_builtins: Vec::new(),
            telemetry_provider_lock: false,
            telemetry_sink: None,
            max_stack_size: None,
            interrupt_budget: None,
            force_tty: None,
            max_ts_file_bytes: None,
            #[cfg(feature = "virtual-fs")]
            virtual_fs: None,
            host_modules: Vec::new(),
            marshal_limits: HostMarshalLimits::default(),
            #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
            tokio_handle: None,
            test_filter: None,
            permissions: std::sync::Arc::new(
                vaeljs_module_policy::permissions::PermissionEngine::allow_all(),
            ),
        }
    }

    /// Sets the runtime permission engine checked by the Rust `env`/`fs`
    /// adapters on both the `vael:*` and `node:*` surfaces and exposed to
    /// guests as the frozen `Vael.permissions` facade.
    ///
    /// The default is a sealed `allow_all` engine (the zero-overhead
    /// unrestricted fast path). The same `Arc` is propagated to
    /// `node:worker_threads` children, so a child can never widen rights
    /// beyond its parent and a parent revocation narrows live children
    /// immediately.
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

    /// Restricts `run_tests` to tests whose name contains `filter`.
    #[must_use = "RuntimeOptions is a builder; use the returned value"]
    pub fn with_test_filter(mut self, filter: impl Into<String>) -> Self {
        self.test_filter = Some(filter.into());
        self
    }

    /// Redirects stdout writes from `console`, `vael:test`, `vael:fmt`,
    /// `vael:stdio`, and `node:process` to `writer`.
    ///
    /// By default stdout writes go to the process standard output. When a
    /// custom sink is configured, `node:process` (`process.stdout.isTTY`) and
    /// `node:tty` (`isatty(1)`) report `false` unless overridden via
    /// [`RuntimeOptions::with_force_tty`].
    pub fn with_stdout<W: io::Write + Send + 'static>(
        mut self,
        writer: std::sync::Arc<std::sync::Mutex<W>>,
    ) -> Self {
        self.stdout = Some(StdoutSink(writer));
        self
    }

    /// Redirects stderr writes from `console`, `vael:test`, `vael:stdio`,
    /// and `node:process` to `writer`.
    ///
    /// By default stderr writes go to the process standard error. When a
    /// custom sink is configured, `node:process` (`process.stderr.isTTY`) and
    /// `node:tty` (`isatty(2)`) report `false` unless overridden via
    /// [`RuntimeOptions::with_force_tty`].
    pub fn with_stderr<W: io::Write + Send + 'static>(
        mut self,
        writer: std::sync::Arc<std::sync::Mutex<W>>,
    ) -> Self {
        self.stderr = Some(StdoutSink(writer));
        self
    }

    /// Installs already-cloned host output sinks (used to propagate a parent
    /// runtime's `vael:stdio`/console sinks into a worker runtime).
    #[cfg_attr(
        not(all(feature = "node-compat", not(target_arch = "wasm32"))),
        allow(dead_code)
    )]
    pub(crate) fn with_output_sinks(
        mut self,
        stdout: Option<StdoutSink>,
        stderr: Option<StdoutSink>,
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
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn with_stdin<R: io::Read + Send + 'static>(
        mut self,
        reader: std::sync::Arc<std::sync::Mutex<R>>,
    ) -> Self {
        self.stdin = Some(vaeljs_builtins::stdio::Stdin::new(reader));
        self
    }

    /// Supplies the real process stdin as the `vael:stdio` reader,
    /// preserving terminal detection for `node:tty` / `process.stdin`.
    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn with_stdin_from_stdin(mut self) -> Self {
        self.stdin = Some(vaeljs_builtins::stdio::Stdin::from_stdin());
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
    /// changes the injected bundle. Works on `wasm32`; `node:repl` stays
    /// excluded together with `node:vm`.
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

    /// Bounds the QuickJS heap memory allocation to `bytes`.
    ///
    /// Values smaller than 64 KiB (including `0`, which QuickJS would otherwise
    /// treat as unlimited) are clamped up to 64 KiB so calling this method
    /// never silently disables memory enforcement.
    pub fn with_memory_limit(mut self, bytes: usize) -> Self {
        self.memory_limit = Some(bytes.max(MIN_MEMORY_LIMIT_BYTES));
        self
    }

    /// Enables the QuickJS `node:worker_threads` worker host bridge.
    ///
    /// When enabled, `node:worker_threads` exposes a `Worker` that starts a
    /// fresh [`Runtime`] on its own OS thread, and a runtime running inside such
    /// a worker exposes `isMainThread === false`, its own `threadId`, the
    /// spawn-time `workerData`, and a host-backed `parentPort`. Message ports
    /// created by `MessageChannel` are also host-backed while the bridge is
    /// enabled so they can cross the worker boundary.
    ///
    /// The default is `false`, which keeps the shared Phase 1A in-isolate
    /// transport and its `ERR_NOT_IMPLEMENTED` `Worker` unchanged. A runtime
    /// created inside a worker always inherits the host.
    ///
    /// This is a runtime capability, not a sandbox: an enabled host starts
    /// threads with the process's authority. Worker entrypoints are classified
    /// with [`vaeljs_node_core::worker_threads::resolve_worker_entry`] under the
    /// local-only policy, and `SHARE_ENV` is rejected.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn with_worker_host(mut self, enabled: bool) -> Self {
        self.worker_host = enabled;
        self
    }

    /// Returns whether the QuickJS worker host bridge is enabled.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn worker_host_enabled(&self) -> bool {
        self.worker_host
    }

    /// Selects the worker-isolate role for a runtime built by the bridge.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[must_use]
    pub(crate) fn with_worker_role(
        mut self,
        role: Arc<crate::worker_threads::WorkerRuntimeRole>,
    ) -> Self {
        self.worker_role = Some(role);
        self
    }

    /// Configures the `node:worker_threads` entrypoint policy enforced for worker
    /// spawns on this runtime (inherited and intersected down nested worker trees).
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn with_worker_entry_policy(
        mut self,
        policy: vaeljs_node_core::worker_threads::WorkerEntryPolicy,
    ) -> Self {
        self.worker_entry_policy = policy;
        self
    }

    /// Returns the effective `node:worker_threads` entrypoint policy configured on
    /// these options.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[must_use]
    pub fn worker_entry_policy(&self) -> vaeljs_node_core::worker_threads::WorkerEntryPolicy {
        self.worker_entry_policy
    }

    /// Locks the `vael:log`/`vael:trace`/`vael:metrics` default providers
    /// against replacement from JavaScript (`setDefaultProvider` and kin then
    /// throw `TelemetryError` with code `VAEL_TELEMETRY_PROVIDER_LOCKED`).
    /// Embedders use this when the host owns the telemetry pipeline. The
    /// library itself never installs a global Rust `tracing` subscriber.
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
        self.telemetry_sink = Some(TelemetrySink::new(sink));
        self
    }

    /// Blocks the given built-in specifiers for ESM import, CommonJS
    /// `require`, `process.getBuiltinModule`, and `Vael.getBuiltInModule`.
    ///
    /// This replaces any previously configured blocked list rather than
    /// extending it; pass an empty vector to clear the list. Blocking
    /// `node:util` also blocks its legacy `node:sys` alias.
    #[must_use]
    pub fn with_blocked_builtins(mut self, blocked: Vec<String>) -> Self {
        self.blocked_builtins = blocked;
        self
    }

    /// Shares a cooperative termination signal (and reactor wake hook) with the worker bridge.
    ///
    /// The flag aborts running JavaScript and wakes the drive loop so
    /// `Worker.terminate()` cannot be blocked by an isolate that is parked on a
    /// timer or an outstanding host Promise.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[must_use]
    pub(crate) fn with_worker_termination(
        mut self,
        signal: Arc<crate::worker_threads::WorkerWakeSignal>,
    ) -> Self {
        self.worker_termination = Some(signal);
        self
    }

    /// Sets the QuickJS maximum native/VM stack size to `bytes`.
    ///
    /// Values smaller than 16 KiB (including `0`, which QuickJS would otherwise
    /// treat as unlimited) are clamped up to 16 KiB. On `wasm32`, values are
    /// additionally clamped to at most 256 KiB (which is also the `wasm32`
    /// default when unset) so deep recursion throws `RangeError` rather than
    /// overflowing the 1 MiB Wasm shadow stack.
    /// Guest stack enforcement arms after built-in installation completes, with
    /// the 256 KiB cap active throughout on `wasm32`.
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

    /// Bounds the maximum TypeScript source size (`.ts`/`.mts`/`.vts` files) accepted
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

    /// Authorizes native `node:ffi` calls.
    ///
    /// Native FFI is enabled by default for local-only runtimes and denied when
    /// remote module loading is configured. Passing `false` makes every
    /// `node:ffi` entry point throw `ERR_ACCESS_DENIED`. This is a runtime
    /// capability decision, not a sandbox.
    #[must_use = "RuntimeOptions is a builder; use the returned value"]
    pub fn with_allow_ffi(mut self, allowed: bool) -> Self {
        self.allow_ffi = Some(allowed);
        self
    }

    /// Enables or disables opt-in Node.js globals on `globalThis`.
    ///
    /// Defaults to `false`. When `false`, the shared installer is not evaluated
    /// and `globalThis` is left untouched.
    ///
    /// When `true` and `node-compat` is enabled, `installNodeGlobals` runs after
    /// `node:*` modules are constructed and before user code, `npm:` CommonJS,
    /// or the entry module is evaluated. The flag is a no-op — it does not crash
    /// and does not leak helpers — when `node-compat` is disabled, when this
    /// crate was compiled without the `node-compat` feature, inside a
    /// `virtual-fs` runtime, or on `wasm32`.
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
    /// Defaults to `true` when the `npm` feature is enabled. This does not allow
    /// user-script CommonJS.
    #[cfg(feature = "npm")]
    #[must_use]
    pub fn with_npm_cjs(mut self, enabled: bool) -> Self {
        self.npm_cjs = enabled;
        self
    }

    /// When `true` and `node-compat` is enabled, local modules may resolve bare
    /// shipped Node builtin names such as `"fs"` to `node:fs`.
    ///
    /// Defaults to `false`. This is the Phase 2b embedder hook.
    #[must_use]
    pub fn with_bare_node_specifiers(mut self, enabled: bool) -> Self {
        self.bare_node_specifiers = enabled;
        self
    }

    /// Opts in to confined local CommonJS execution strictly inside `dir`.
    #[cfg(not(target_arch = "wasm32"))]
    #[must_use]
    pub fn with_local_cjs_root(mut self, dir: impl Into<PathBuf>) -> Self {
        self.local_cjs_root = Some(dir.into());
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
    pub fn with_npm_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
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

    /// Registers one embedder-defined [`HostModule`] for ESM `import` (and
    /// `Vael.getBuiltInModule` when its specifier uses the `vael:` scheme).
    pub fn with_host_module(mut self, module: HostModule) -> Self {
        self.host_modules.push(module);
        self
    }

    /// Registers multiple embedder-defined [`HostModule`]s at once.
    pub fn with_host_modules(mut self, modules: impl IntoIterator<Item = HostModule>) -> Self {
        self.host_modules.extend(modules);
        self
    }

    /// Overrides the structural marshaling bounds ([`HostMarshalLimits`])
    /// enforced across JS <-> Rust [`HostValue`] conversions.
    pub fn with_marshal_limits(mut self, limits: HostMarshalLimits) -> Self {
        self.marshal_limits = limits;
        self
    }

    /// Shares an existing Tokio runtime handle with async `HostModule` ops and
    /// `vael:db` futures on this runtime instead of lazily spawning a private
    /// internal Tokio runtime.
    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
    pub fn with_tokio_handle(mut self, handle: tokio::runtime::Handle) -> Self {
        self.tokio_handle = Some(handle);
        self
    }
}

/// Handle to a module loaded via [`Runtime::load_file`] or
/// [`Runtime::load_source`] for invoking exported JS functions via
/// [`Runtime::call_export`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedModule {
    runtime_id: usize,
    module_id: usize,
    specifier: String,
}

impl LoadedModule {
    /// Returns the canonical specifier (for example a file path, virtual path,
    /// or caller-supplied name) under which this module was loaded.
    pub fn specifier(&self) -> &str {
        &self.specifier
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LifecycleState {
    Fresh,
    SingleShotConsumed,
    SessionActive,
    // Remains set if evaluation is aborted while the engine may still have a
    // pending module, including when an async load future is dropped.
    SessionLoadIncomplete,
}

struct ModuleEvaluation<Namespace> {
    promise: Persistent<Promise<'static>>,
    namespace: Namespace,
}

type DeferredNamespace = Persistent<Function<'static>>;

fn defer_namespace<'js>(
    ctx: &Ctx<'js>,
    module: &Module<'js>,
) -> rquickjs::Result<DeferredNamespace> {
    // rquickjs supports persistent functions, but its module markers do not
    // implement JsLifetime. Keep the module in a private native callable,
    // never exposed to guest code and invoked only after evaluation settles.
    let module = module.clone();
    let get = Function::new(ctx.clone(), move || module.namespace())?;
    Ok(Persistent::save(ctx, get))
}

static NEXT_RUNTIME_ID: AtomicUsize = AtomicUsize::new(1);

/// QuickJS heap allocator wrapper enforcing an exact byte ceiling and
/// recording OOM deterministically across all platforms and error fallbacks.
struct MemoryLimitedAllocator {
    inner: RustAllocator,
    used: usize,
    limit: usize,
    oom_flag: Arc<AtomicBool>,
}

impl MemoryLimitedAllocator {
    fn new(limit: usize, oom_flag: Arc<AtomicBool>) -> Self {
        Self {
            inner: RustAllocator,
            used: 0,
            limit,
            oom_flag,
        }
    }

    fn record_oom(&self) -> *mut u8 {
        self.oom_flag.store(true, Ordering::Release);
        ptr::null_mut()
    }
}

// SAFETY: Every allocation delegates to `rquickjs::allocator::RustAllocator`,
// tracks usable byte counts against `limit`, preserves the C `realloc`
// contract on failure (leaving the old pointer valid), and uses
// `RustAllocator::usable_size` for all allocated pointers.
unsafe impl Allocator for MemoryLimitedAllocator {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        if size > isize::MAX as usize || self.used.checked_add(size).is_none_or(|n| n > self.limit)
        {
            return self.record_oom();
        }
        let ptr = self.inner.alloc(size);
        if ptr.is_null() {
            return self.record_oom();
        }
        // SAFETY: `ptr` was just allocated by `self.inner`.
        let actual = unsafe { RustAllocator::usable_size(ptr) };
        if self.used.checked_add(actual).is_none_or(|n| n > self.limit) {
            // SAFETY: `ptr` was allocated by `self.inner` and has not been freed.
            unsafe { self.inner.dealloc(ptr) };
            return self.record_oom();
        }
        self.used += actual;
        ptr
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        if count == 0 || size == 0 {
            return ptr::null_mut();
        }
        let Some(total) = count.checked_mul(size) else {
            return self.record_oom();
        };
        if total > isize::MAX as usize
            || self.used.checked_add(total).is_none_or(|n| n > self.limit)
        {
            return self.record_oom();
        }
        let ptr = self.inner.calloc(count, size);
        if ptr.is_null() {
            return self.record_oom();
        }
        // SAFETY: `ptr` was just allocated by `self.inner`.
        let actual = unsafe { RustAllocator::usable_size(ptr) };
        if self.used.checked_add(actual).is_none_or(|n| n > self.limit) {
            // SAFETY: `ptr` was allocated by `self.inner` and has not been freed.
            unsafe { self.inner.dealloc(ptr) };
            return self.record_oom();
        }
        self.used += actual;
        ptr
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8) {
        if !ptr.is_null() {
            // SAFETY: caller guarantees `ptr` was allocated by `self.inner`.
            let actual = unsafe { RustAllocator::usable_size(ptr) };
            self.used = self.used.saturating_sub(actual);
            // SAFETY: caller guarantees `ptr` is valid for deallocation once.
            unsafe { self.inner.dealloc(ptr) };
        }
    }

    unsafe fn realloc(&mut self, ptr: *mut u8, new_size: usize) -> *mut u8 {
        if ptr.is_null() {
            return self.alloc(new_size);
        }
        // SAFETY: caller guarantees `ptr` was allocated by `self.inner`.
        let old_actual = unsafe { RustAllocator::usable_size(ptr) };
        let base_used = self.used.saturating_sub(old_actual);
        if new_size > isize::MAX as usize
            || base_used
                .checked_add(new_size)
                .is_none_or(|n| n > self.limit)
        {
            return self.record_oom();
        }
        // SAFETY: caller guarantees `ptr` was allocated by `self.inner`.
        let new_ptr = unsafe { self.inner.realloc(ptr, new_size) };
        if new_ptr.is_null() {
            return self.record_oom();
        }
        // SAFETY: `new_ptr` was just returned by `self.inner.realloc`.
        let new_actual = unsafe { RustAllocator::usable_size(new_ptr) };
        self.used = base_used.saturating_add(new_actual);
        new_ptr
    }

    unsafe fn usable_size(ptr: *mut u8) -> usize {
        // SAFETY: caller guarantees `ptr` was allocated by `RustAllocator`.
        unsafe { RustAllocator::usable_size(ptr) }
    }
}

/// An embeddable QuickJS runtime supporting single-shot ECMAScript/TypeScript
/// entry execution and multi-turn module sessions.
///
/// Module identity is the entry file's canonical absolute path. Relative imports
/// resolve from the importing module, not from the process working directory.
/// Single-shot runs (`run_*`) evaluate one entry and consume the runtime;
/// multi-turn sessions (`load_*`, `call_export`, `call_function`) keep the
/// context alive across turns until dropped, exited, or quarantined after an
/// aborted module evaluation. Each runtime has a private loader, modules, and
/// globals.
pub struct Runtime {
    context: Option<Context>,
    _runtime: Option<rquickjs::Runtime>,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    vm: Option<Rc<crate::node_vm::VmState>>,
    runtime_id: usize,
    next_module_id: usize,
    loaded_namespaces: HashMap<usize, Persistent<Object<'static>>>,
    loaded_specifiers: HashSet<String>,
    host_table: crate::loader::HostModuleTable,
    callbacks: crate::host_bridge::SharedHostCallbackRegistry,
    marshal_limits: HostMarshalLimits,
    memory_limit: Option<usize>,
    oom_flag: Arc<AtomicBool>,
    interrupted: Rc<Cell<bool>>,
    rejections: Rc<RefCell<RejectionState>>,
    reactor: Rc<RefCell<crate::reactor::HostReactor>>,
    exit_state: Rc<RefCell<ProcessExitState>>,
    #[cfg(feature = "remote")]
    remote: Option<Rc<RemoteState>>,
    #[cfg(feature = "remote")]
    redactions: Option<Redactions>,
    #[cfg(feature = "virtual-fs")]
    virtual_fs: Option<Rc<RefCell<crate::virtual_fs::VirtualFs>>>,
    #[cfg_attr(not(feature = "typescript"), allow(dead_code))]
    max_ts_file_bytes: Option<usize>,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_host: Option<Arc<crate::worker_threads::WorkerHost>>,
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    worker_termination:
        Rc<std::cell::RefCell<Option<Arc<crate::worker_threads::WorkerWakeSignal>>>>,
    // Read by the repl module when compiled in; kept for node-compat
    // native builds because the VM SIGINT flag is wired from the same
    // Arc in every node-compat build, and for `repl`-only builds so
    // `into_repl` can share the interrupt flag with the VM handler.
    #[cfg(any(
        all(feature = "node-compat", not(target_arch = "wasm32")),
        feature = "repl"
    ))]
    #[allow(dead_code)]
    repl_interrupt: Arc<AtomicBool>,
    lifecycle: LifecycleState,
    #[cfg_attr(not(feature = "vael-test"), allow(dead_code))]
    test_filter: Option<String>,
}

#[cfg(any(
    feature = "node-compat",
    all(feature = "vael-os", not(target_arch = "wasm32"))
))]
pub(crate) struct ScriptArgv(pub Vec<String>);

// SAFETY: This owns only Rust strings, with no references to the JS context.
#[cfg(any(
    feature = "node-compat",
    all(feature = "vael-os", not(target_arch = "wasm32"))
))]
unsafe impl<'js> rquickjs::JsLifetime<'js> for ScriptArgv {
    type Changed<'to> = Self;
}

#[cfg(any(
    feature = "node-compat",
    all(feature = "vael-os", not(target_arch = "wasm32"))
))]
#[cfg_attr(not(feature = "node-compat"), allow(dead_code))]
pub(crate) struct ScriptExecArgv(pub Vec<String>);

// SAFETY: This owns only Rust strings, with no references to the JS context.
#[cfg(any(
    feature = "node-compat",
    all(feature = "vael-os", not(target_arch = "wasm32"))
))]
unsafe impl<'js> rquickjs::JsLifetime<'js> for ScriptExecArgv {
    type Changed<'to> = Self;
}

/// Counts internal `process.nextTick` checkpoint jobs that ran ZERO user
/// callbacks. The `node_compat.js` factory enqueues one checkpoint job
/// ahead of the first promise reaction (or wrapped `queueMicrotask`) in a
/// turn so queued ticks drain before reactions; when such a checkpoint has
/// no queued ticks it is empty infrastructure, not guest work, so
/// [`step_job`] may exempt it from the guest job budget (bounded by
/// [`MAX_EXEMPT_EMPTY_CHECKPOINTS`] per drain). A checkpoint that executes
/// any user `nextTick` callback never bumps this counter and is always
/// charged, so an infinite `process.nextTick` loop still hits the budget.
/// Bumped only by the Rust-native `host.nextTickCheckpointEmpty` callback
/// installed with the factory, never reachable from guest JS.
#[cfg(feature = "node-compat")]
pub(super) struct NextTickCheckpointEmptyRuns(pub Rc<Cell<usize>>);

// SAFETY: This owns only a Rust counter, with no references to the JS context.
#[cfg(feature = "node-compat")]
unsafe impl<'js> rquickjs::JsLifetime<'js> for NextTickCheckpointEmptyRuns {
    type Changed<'to> = Self;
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
    /// local `.js`/`.mjs`/`.vjs`/`.ts`/`.mts`/`.vts` modules (with `.ts`/`.mts`/`.vts`
    /// stripped when the `typescript` feature is enabled); remote targets (`https:`, `gh:`,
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
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let worker_termination =
            Rc::new(std::cell::RefCell::new(options.worker_termination.clone()));
        let ffi_allowed = {
            #[cfg(feature = "remote")]
            {
                options.allow_ffi.unwrap_or(options.remote.is_none())
            }
            #[cfg(not(feature = "remote"))]
            {
                options.allow_ffi.unwrap_or(true)
            }
        };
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
        let host_modules = options.host_modules;
        let marshal_limits = options.marshal_limits;
        #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
        let tokio_handle = options.tokio_handle;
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
            ffi_allowed,
            #[cfg(feature = "node-compat")]
            options.sea_assets,
            options.node_globals,
            options.script_argv,
            options.exec_argv,
            #[cfg(feature = "npm")]
            options.npm_cjs,
            options.bare_node_specifiers,
            #[cfg(not(target_arch = "wasm32"))]
            options.local_cjs_root,
            #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
            options.stdin,
            options.stdout,
            options.stderr,
            options.memory_limit,
            options.max_stack_size,
            options.interrupt_budget,
            options.force_tty,
            options.max_ts_file_bytes,
            #[cfg(feature = "virtual-fs")]
            options.virtual_fs,
            host_modules,
            marshal_limits,
            #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
            tokio_handle,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            options.worker_host,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            options.worker_role,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            options.worker_entry_policy,
            options.blocked_builtins,
            options.telemetry_provider_lock,
            options.telemetry_sink,
            options.test_filter,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_termination,
            options.permissions,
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
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let worker_termination =
            Rc::new(std::cell::RefCell::new(options.worker_termination.clone()));
        let ffi_allowed = {
            #[cfg(feature = "remote")]
            {
                options.allow_ffi.unwrap_or(options.remote.is_none())
            }
            #[cfg(not(feature = "remote"))]
            {
                options.allow_ffi.unwrap_or(true)
            }
        };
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
        let host_modules = options.host_modules;
        let marshal_limits = options.marshal_limits;
        #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
        let tokio_handle = options.tokio_handle;
        Self::build_with_remote(
            #[cfg(feature = "manifest")]
            options.import_resolver,
            remote_state,
            remote_cache_dir,
            #[cfg(feature = "npm")]
            options.npm,
            options.node_compat,
            ffi_allowed,
            #[cfg(feature = "node-compat")]
            options.sea_assets,
            options.node_globals,
            options.script_argv,
            options.exec_argv,
            #[cfg(feature = "npm")]
            options.npm_cjs,
            options.bare_node_specifiers,
            #[cfg(not(target_arch = "wasm32"))]
            options.local_cjs_root,
            #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
            options.stdin,
            options.stdout,
            options.stderr,
            options.memory_limit,
            options.max_stack_size,
            options.interrupt_budget,
            options.force_tty,
            options.max_ts_file_bytes,
            #[cfg(feature = "virtual-fs")]
            options.virtual_fs,
            host_modules,
            marshal_limits,
            #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
            tokio_handle,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            options.worker_host,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            options.worker_role,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            options.worker_entry_policy,
            options.blocked_builtins,
            options.telemetry_provider_lock,
            options.telemetry_sink,
            options.test_filter,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_termination,
            options.permissions,
        )
    }

    /// Returns the requested process exit code set via `node:process`
    /// (`process.exit(code)` or `process.exitCode`), if any.
    pub fn exit_code(&self) -> Option<i32> {
        self.exit_state.borrow().exit_code
    }

    /// Report `node:test` through `run_tests()` instead of standalone TAP.
    /// Call before evaluating the test entry module.
    pub fn use_node_test_harness(&mut self) {
        self.exit_state.borrow_mut().node_test_managed = true;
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
        ffi_allowed: bool,
        #[cfg(feature = "node-compat")] sea_assets: Option<Arc<vaeljs_node_core::sea::SeaAssets>>,
        node_globals: bool,
        script_argv: Option<Vec<String>>,
        exec_argv: Option<Vec<String>>,
        #[cfg(feature = "npm")] npm_cjs: bool,
        bare_node_specifiers: bool,
        #[cfg(not(target_arch = "wasm32"))] local_cjs_root: Option<PathBuf>,
        #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))] stdin: Option<
            vaeljs_builtins::stdio::Stdin,
        >,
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
        host_modules: Vec<HostModule>,
        marshal_limits: HostMarshalLimits,
        #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))] tokio_handle: Option<
            tokio::runtime::Handle,
        >,
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))] worker_host_enabled: bool,
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))] worker_role: Option<
            Arc<crate::worker_threads::WorkerRuntimeRole>,
        >,
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        worker_entry_policy: vaeljs_node_core::worker_threads::WorkerEntryPolicy,
        blocked_builtins: Vec<String>,
        telemetry_provider_lock: bool,
        telemetry_sink: Option<TelemetrySink>,
        #[cfg_attr(not(feature = "vael-test"), allow(dead_code))] test_filter: Option<String>,
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))] worker_termination: Rc<
            std::cell::RefCell<Option<Arc<crate::worker_threads::WorkerWakeSignal>>>,
        >,
        permissions: Arc<vaeljs_module_policy::permissions::PermissionEngine>,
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
        validate_host_modules(&host_modules, crate::vael::active_specifiers(in_virtual_fs))?;
        let host_table = crate::loader::HostModuleTable::from_modules(&host_modules);
        let overridden_builtins = host_table.overridden_builtins();
        #[cfg_attr(
            not(all(feature = "vael-otel", not(target_arch = "wasm32"))),
            allow(unused_mut)
        )]
        let mut blocked_builtins = blocked_builtins;
        #[cfg(not(all(feature = "vael-otel", not(target_arch = "wasm32"))))]
        let _ = &overridden_builtins;
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        {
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
            let blocked_dep = blocked_builtins.iter().any(|name| is_dep(name))
                || overridden_builtins.iter().any(|name| is_dep(name));
            if blocked_dep && !blocked_builtins.iter().any(|n| n == "vael:otel") {
                blocked_builtins.push("vael:otel".to_owned());
            }
        }
        #[cfg_attr(
            not(all(feature = "vael-otel", not(target_arch = "wasm32"))),
            allow(dead_code)
        )]
        let otel_allowed = {
            #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
            {
                let denied = in_virtual_fs
                    || blocked_builtins.iter().any(|name| {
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
                    })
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
                !denied
            }
            #[cfg(not(all(feature = "vael-otel", not(target_arch = "wasm32"))))]
            {
                false
            }
        };
        let log_file_allowed = !in_virtual_fs
            && !vaeljs_module_policy::is_builtin_blocked(
                "vael:log/file",
                blocked_builtins.iter().map(String::as_str),
            )
            && !vaeljs_module_policy::is_builtin_blocked(
                "vael:fs",
                blocked_builtins.iter().map(String::as_str),
            )
            && !overridden_builtins
                .iter()
                .any(|name| name == "vael:log/file" || name == "vael:fs");
        let node_compat = node_compat && !in_virtual_fs;
        #[cfg(not(all(feature = "node-ffi", not(target_arch = "wasm32"))))]
        let _ = ffi_allowed;
        let allow_web_crypto = !["vael:crypto", "node:crypto"].iter().any(|name| {
            vaeljs_module_policy::is_builtin_blocked(
                name,
                blocked_builtins.iter().map(String::as_str),
            )
        });
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let sqlite_memory_only = ["node:fs", "node:fs/promises", "vael:fs"]
            .iter()
            .any(|name| {
                vaeljs_module_policy::is_builtin_blocked(
                    name,
                    blocked_builtins.iter().map(String::as_str),
                )
            });
        #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
        let sqlite_memory_only = false;
        #[cfg(not(feature = "node-compat"))]
        let _ = sqlite_memory_only;
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let worker_blocked_builtins = {
            let mut blocked = blocked_builtins.clone();
            for overridden in host_table.overridden_builtins() {
                if !blocked.contains(&overridden) {
                    blocked.push(overridden);
                }
            }
            #[cfg(feature = "vael-otel")]
            {
                let blocked_dep = blocked.iter().any(|name| {
                    matches!(
                        name.as_str(),
                        "vael:fetch"
                            | "vael:log"
                            | "vael:log/json"
                            | "vael:log/file"
                            | "vael:trace"
                            | "vael:metrics"
                    )
                });
                if (blocked_dep || telemetry_provider_lock)
                    && !blocked.iter().any(|name| name == "vael:otel")
                {
                    blocked.push("vael:otel".to_owned());
                }
            }
            blocked
        };
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let worker_install = if let Some(role) = worker_role {
            Some(crate::worker_threads::WorkerInstall::Worker(role))
        } else if worker_host_enabled && node_compat {
            Some(crate::worker_threads::WorkerInstall::Main(Arc::new(
                crate::worker_threads::WorkerHost::new(
                    crate::worker_threads::WorkerPolicy::root(
                        memory_limit,
                        max_stack_size,
                        interrupt_budget,
                        max_ts_file_bytes,
                        node_compat,
                        node_globals,
                        worker_entry_policy,
                        worker_blocked_builtins.clone(),
                    )
                    .with_ffi_allowed(ffi_allowed)
                    .with_force_tty(force_tty)
                    .with_parent_exec_argv(exec_argv.clone().unwrap_or_default())
                    .with_sea_assets(sea_assets.clone())
                    .with_permissions_arc(Arc::clone(&permissions))
                    .with_output_sinks(stdout.clone(), stderr.clone()),
                ),
            )))
        } else {
            None
        };
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let worker_host = match &worker_install {
            Some(crate::worker_threads::WorkerInstall::Main(host)) => Some(Arc::clone(host)),
            _ => None,
        };
        // `virtual-fs` and `wasm32` never install Node globals. The flag is also
        // ignored when `node-compat` is compiled out; reading it here keeps those
        // builds free of unused-variable warnings.
        #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
        let _ = node_globals;
        #[cfg(feature = "npm")]
        let npm = {
            let remote_client = remote.as_ref().map(|state| state.client().clone());
            #[cfg(feature = "manifest")]
            let manifest_root = import_resolver
                .as_ref()
                .map(|resolver| resolver.root_dir().to_path_buf());
            #[cfg(not(feature = "manifest"))]
            let manifest_root = None;
            let mut loader =
                NpmLoader::new(npm_options, remote_client, remote_cache_dir, manifest_root);
            loader.set_npm_cjs(npm_cjs && node_compat);
            Rc::new(loader)
        };
        #[cfg(all(feature = "remote", not(feature = "npm")))]
        let _ = remote_cache_dir;

        #[cfg(all(feature = "npm", feature = "node-compat"))]
        let npm_for_node = Rc::clone(&npm);
        // `local_cjs_root` does not exist on wasm32. When `node-compat` is on
        // and the target is not wasm32, the closure below reads it.
        #[cfg(all(not(feature = "node-compat"), not(target_arch = "wasm32")))]
        let _ = local_cjs_root;

        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let cjs_runtime_referrer = Rc::new(RefCell::new(None));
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
            host_table.clone(),
        )
        .with_bare_node_specifiers(bare_node_specifiers && node_compat);
        #[cfg_attr(
            not(all(feature = "node-compat", not(target_arch = "wasm32"))),
            allow(unused_mut)
        )]
        let mut resolver = resolver.with_blocked_builtins(blocked_builtins.clone());
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        resolver.set_cjs_runtime_referrer(Rc::clone(&cjs_runtime_referrer));
        #[cfg_attr(
            not(all(feature = "node-compat", not(target_arch = "wasm32"))),
            allow(unused_mut)
        )]
        let loader = FileLoader::new(
            #[cfg(feature = "remote")]
            remote.as_ref().map(Rc::clone),
            #[cfg(feature = "npm")]
            npm,
            #[cfg(feature = "virtual-fs")]
            virtual_fs.as_ref().map(Rc::clone),
            node_compat,
            max_ts_file_bytes,
            host_table.clone(),
        );
        #[cfg_attr(
            not(all(feature = "node-compat", not(target_arch = "wasm32"))),
            allow(unused_mut)
        )]
        let mut loader = loader.with_blocked_builtins(blocked_builtins.clone());
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        loader.set_cjs_runtime_referrer(cjs_runtime_referrer);

        let oom_flag = Arc::new(AtomicBool::new(false));
        let runtime = if let Some(limit) = memory_limit {
            rquickjs::Runtime::new_with_alloc(MemoryLimitedAllocator::new(
                limit.max(MIN_MEMORY_LIMIT_BYTES),
                Arc::clone(&oom_flag),
            ))
        } else {
            rquickjs::Runtime::new()
        }
        .map_err(|error| {
            if oom_flag.load(Ordering::Acquire) {
                Error::MemoryLimitExceeded
            } else {
                Error::Init {
                    message: error.to_string(),
                }
            }
        })?;
        #[cfg(target_arch = "wasm32")]
        let effective_max_stack_size = Some(
            max_stack_size
                .unwrap_or(MAX_WASM_STACK_SIZE_BYTES)
                .clamp(MIN_STACK_SIZE_BYTES, MAX_WASM_STACK_SIZE_BYTES),
        );
        #[cfg(not(target_arch = "wasm32"))]
        let effective_max_stack_size = max_stack_size.map(|bytes| bytes.max(MIN_STACK_SIZE_BYTES));
        #[cfg(target_arch = "wasm32")]
        runtime.set_max_stack_size(MAX_WASM_STACK_SIZE_BYTES);
        let rejections = Rc::new(RefCell::new(RejectionState::default()));
        #[cfg(feature = "virtual-fs")]
        let allow_host_workers = virtual_fs.is_none();
        #[cfg(not(feature = "virtual-fs"))]
        let allow_host_workers = true;
        #[cfg(any(
            feature = "vael-env",
            feature = "node-compat",
            feature = "vael-ansi",
            feature = "vael-fmt",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-trace"
        ))]
        let shared_env_store = Rc::new(RefCell::new(if in_virtual_fs {
            // Virtual-fs runtimes are isolated from the host process: never
            // seed their environment overlay from `std::env`, which may hold
            // host secrets. The store starts empty and only contains values
            // set inside the sandbox.
            crate::vael::SharedEnvStore::default()
        } else {
            crate::vael::SharedEnvStore::from_host_env()
        }));
        let reactor = {
            #[cfg(not(target_arch = "wasm32"))]
            let r = {
                #[cfg(feature = "node-compat")]
                let tree_budget = match worker_install.as_ref() {
                    Some(crate::worker_threads::WorkerInstall::Main(host)) => {
                        Some(host.fetch_tree_budget())
                    }
                    Some(crate::worker_threads::WorkerInstall::Worker(role)) => {
                        Some(role.host.fetch_tree_budget())
                    }
                    None => None,
                };
                #[cfg(not(feature = "node-compat"))]
                let tree_budget = None;
                crate::reactor::HostReactor::new_with_tree_budget(allow_host_workers, tree_budget)
            };
            #[cfg(target_arch = "wasm32")]
            let r = crate::reactor::HostReactor::new(allow_host_workers);
            Rc::new(RefCell::new(r))
        };
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if let Some(signal) = worker_termination.borrow().as_ref() {
            reactor
                .borrow()
                .set_termination_flag(Arc::clone(signal.flag()));
            signal.attach_reactor_wake(reactor.borrow().wake_handle());
        }
        #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
        if let Some(handle) = tokio_handle {
            reactor.borrow_mut().set_tokio_handle(handle);
        }
        let callbacks = crate::host_bridge::SharedHostCallbackRegistry::new(marshal_limits);
        let host_plugins =
            crate::host_bridge::HostPluginRegistry::new(&host_modules, marshal_limits);
        let tracker_rejections = Rc::clone(&rejections);
        runtime.set_host_promise_rejection_tracker(Some(Box::new(
            move |ctx: Ctx<'_>, promise: Value<'_>, reason: Value<'_>, handled: bool| {
                tracker_rejections
                    .borrow_mut()
                    .record(&ctx, promise, reason, handled);
            },
        )));
        #[cfg(any(
            feature = "vael-concurrency",
            feature = "vael-log",
            feature = "vael-metrics",
            feature = "vael-trace"
        ))]
        {
            // Native QuickJS promise hooks drive the shared async-context
            // registry. `vael:concurrency` installs it so Scope task identity
            // survives `await` even when no telemetry feature is enabled;
            // `vael:trace` reuses the same registry for span context. A
            // Promise.prototype.then patch cannot observe native await
            // continuations on Lite/wasm32. The carrier lives in userdata and
            // is looked up per event (never rooted in this closure) so
            // runtimes drop cleanly. Guest `Symbol.for` values are ignored.
            runtime.set_promise_hook(Some(Box::new(
                move |ctx: Ctx<'_>,
                      ty: rquickjs::promise::PromiseHookType,
                      promise: Value<'_>,
                      _parent: Value<'_>| {
                    let method = match ty {
                        rquickjs::promise::PromiseHookType::Init => "__init",
                        rquickjs::promise::PromiseHookType::Before => "__before",
                        rquickjs::promise::PromiseHookType::After => "__after",
                        rquickjs::promise::PromiseHookType::Resolve => return,
                    };
                    dispatch_promise_hook(&ctx, method, promise);
                },
            )));
        }
        let exit_state = Rc::new(RefCell::new(ProcessExitState::default()));
        let interrupt_exit = Rc::clone(&exit_state);
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let interrupt_termination = Rc::clone(&worker_termination);
        let interrupt_armed = Rc::new(Cell::new(false));
        let interrupt_armed_cb = Rc::clone(&interrupt_armed);
        let interrupted = Rc::new(Cell::new(false));
        let interrupted_cb = Rc::clone(&interrupted);
        #[cfg(any(
            all(feature = "node-compat", not(target_arch = "wasm32")),
            feature = "repl"
        ))]
        let repl_interrupt = Arc::new(AtomicBool::new(false));
        #[cfg(any(
            all(feature = "node-compat", not(target_arch = "wasm32")),
            feature = "repl"
        ))]
        let repl_interrupt_cb = Arc::clone(&repl_interrupt);
        let mut interrupt_ticks = 0u64;
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let vm_deadlines = Rc::new(RefCell::new(vaeljs_node_core::vm::Deadlines::default()));
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let interrupt_vm = Rc::clone(&vm_deadlines);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if interrupt_exit.borrow().exited {
                return true;
            }
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            if interrupt_termination
                .borrow()
                .as_ref()
                .is_some_and(|signal| signal.is_terminated())
            {
                return true;
            }
            #[cfg(any(
                all(feature = "node-compat", not(target_arch = "wasm32")),
                feature = "repl"
            ))]
            if repl_interrupt_cb.load(Ordering::Acquire) {
                return true;
            }
            if interrupt_armed_cb.get()
                && let Some(budget) = interrupt_budget
            {
                interrupt_ticks = interrupt_ticks.saturating_add(1);
                if interrupt_ticks > budget {
                    interrupted_cb.set(true);
                    return true;
                }
            }
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            {
                interrupt_vm.borrow_mut().interrupt()
            }
            #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
            false
        })));
        runtime.set_loader(resolver, loader);
        let context = Context::full(&runtime).map_err(|error| {
            if oom_flag.load(Ordering::Acquire) {
                Error::MemoryLimitExceeded
            } else {
                Error::Init {
                    message: error.to_string(),
                }
            }
        })?;
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let vm = node_compat.then(|| {
            let oom = Arc::clone(&oom_flag);
            let exit = Rc::clone(&exit_state);
            let budget = Rc::clone(&interrupted);
            let worker = Rc::clone(&worker_termination);
            let vm_state = Rc::new(crate::node_vm::VmState::new(
                &runtime,
                &context,
                vm_deadlines,
                Box::new(move || {
                    oom.load(Ordering::Acquire)
                        || exit.borrow().exited
                        || budget.get()
                        || worker
                            .borrow()
                            .as_ref()
                            .is_some_and(|signal| signal.is_terminated())
                }),
            ));
            // Wire the shared SIGINT interrupt flag used by the QuickJS
            // interrupt handler (node:vm breakOnSigint, NREPL-21). The
            // flag is part of node-compat VM plumbing, not the repl
            // module feature: breaks must work (or fail closed) the
            // same way in embedder runtimes built without `repl`.
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            vm_state.set_sigint_flag(Arc::clone(&repl_interrupt));
            vm_state
        });
        context
            .with(|ctx| -> rquickjs::Result<()> {
                install_promise_hooks_carrier(&ctx)?;
                // QuickJS-NG's `Context::full` installs `globalThis.performance`
                // plus `atob`, `btoa`, and `DOMException`. Always remove `performance`
                // so `node:perf_hooks` provides it when `node_compat` is active; when
                // `node_compat` is off, scrub `atob`, `btoa`, and `DOMException` too.
                let _ = ctx.globals().remove("performance");
                #[cfg(feature = "node-compat")]
                let scrub_web_builtins = !node_compat;
                #[cfg(not(feature = "node-compat"))]
                let scrub_web_builtins = true;
                if scrub_web_builtins {
                    for name in ["atob", "btoa", "DOMException", "queueMicrotask"] {
                        let _ = ctx.globals().remove(name);
                    }
                }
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
                    if let Ok(is_proxy) = crate::vael::console_is_proxy_fn(&ctx) {
                        host.set("isProxy", is_proxy)?;
                    }
                    if let Ok(is_error) = crate::vael::console_is_error_fn(&ctx) {
                        host.set("isError", is_error)?;
                    }
                    if let Ok(parts) = crate::vael::console_regexp_parts_fn(&ctx) {
                        host.set("getRegExpParts", parts)?;
                    }
                    if let Ok(own_keys) = crate::vael::console_own_keys_fn(&ctx) {
                        host.set("ownKeysBounded", own_keys)?;
                    }
                    let call: Function<'_> =
                        ctx.eval("(function (fn) { return Function.prototype.call.bind(fn); })")?;
                    let bind_method = |name: &str, path: &str| -> rquickjs::Result<()> {
                        let method: Function<'_> = ctx.eval(path)?;
                        let bound: Function<'_> = call.call((method,))?;
                        host.set(name, bound)
                    };
                    bind_method("stringCharCodeAt", "String.prototype.charCodeAt")?;
                    bind_method("stringSlice", "String.prototype.slice")?;
                    bind_method("stringIndexOf", "String.prototype.indexOf")?;
                    bind_method("stringToUpperCase", "String.prototype.toUpperCase")?;
                    bind_method("arrayJoin", "Array.prototype.join")?;
                    let _: Value<'_> = installer.call((host,))?;
                }
                #[cfg(not(feature = "vael-console"))]
                {
                    let console_obj = Object::new(ctx.clone())?;
                    ctx.globals().set("console", console_obj.clone())?;
                    let installer: Function<'_> = ctx.eval(FALLBACK_CONSOLE_INSTALLER)?;
                    let host = crate::native::new_null_proto_object(&ctx)?;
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
                #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
                let worker_env = match worker_install.as_ref() {
                    Some(crate::worker_threads::WorkerInstall::Worker(role)) => {
                        Some(&role.process_env)
                    }
                    _ => None,
                };
                #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
                let worker_env: Option<&std::collections::HashMap<String, String>> = None;
                #[cfg(any(
                    feature = "node-compat",
                    all(feature = "vael-os", not(target_arch = "wasm32"))
                ))]
                if let Some(argv) = script_argv {
                    ctx.store_userdata(ScriptArgv(argv))
                        .map_err(|_| rquickjs::Error::Unknown)?;
                }
                #[cfg(any(
                    feature = "node-compat",
                    all(feature = "vael-os", not(target_arch = "wasm32"))
                ))]
                if let Some(argv) = exec_argv {
                    ctx.store_userdata(ScriptExecArgv(argv))
                        .map_err(|_| rquickjs::Error::Unknown)?;
                }
                #[cfg(not(any(
                    feature = "node-compat",
                    all(feature = "vael-os", not(target_arch = "wasm32"))
                )))]
                {
                    let _ = script_argv;
                    let _ = exec_argv;
                }
                #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
                let node_stdin_sink = stdin.clone();
                crate::vael::install(
                    &ctx,
                    stdout.as_ref(),
                    stderr.as_ref(),
                    #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
                    stdin,
                    force_tty,
                    telemetry_provider_lock,
                    telemetry_sink,
                    otel_allowed,
                    log_file_allowed,
                    #[cfg(feature = "virtual-fs")]
                    virtual_fs.as_ref(),
                    #[cfg(feature = "vael-test")]
                    &rejections,
                    &reactor,
                    worker_env,
                    #[cfg(any(
                        feature = "vael-env",
                        feature = "node-compat",
                        feature = "vael-ansi",
                        feature = "vael-fmt",
                        feature = "vael-log",
                        feature = "vael-metrics",
                        feature = "vael-trace"
                    ))]
                    Some(&shared_env_store),
                    #[cfg(not(any(
                        feature = "vael-env",
                        feature = "node-compat",
                        feature = "vael-ansi",
                        feature = "vael-fmt",
                        feature = "vael-log",
                        feature = "vael-metrics",
                        feature = "vael-trace"
                    )))]
                    None,
                    permissions,
                )?;
                if !cfg!(feature = "node-compat") || !node_compat {
                    crate::web_platform::install_native(&ctx, allow_web_crypto)?;
                }
                #[cfg(feature = "node-compat")]
                if node_compat {
                    let install_blocked: &[String] = {
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            &worker_blocked_builtins
                        }
                        #[cfg(target_arch = "wasm32")]
                        {
                            &blocked_builtins
                        }
                    };
                    #[cfg(feature = "npm")]
                    ctx.store_userdata(crate::node_compat::NpmFsLoader(Rc::clone(&npm_for_node)))
                        .map_err(|_| rquickjs::Error::Unknown)?;
                    crate::node_compat::install(
                        &ctx,
                        Rc::clone(&exit_state),
                        &reactor,
                        stdout.clone(),
                        stderr.clone(),
                        force_tty,
                        memory_limit,
                        allow_web_crypto,
                        install_blocked,
                        sea_assets.clone(),
                        ffi_allowed,
                        sqlite_memory_only,
                        {
                            #[cfg(not(target_arch = "wasm32"))]
                            {
                                local_cjs_root.is_some() || {
                                    #[cfg(feature = "npm")]
                                    {
                                        npm_for_node.npm_cjs()
                                    }
                                    #[cfg(not(feature = "npm"))]
                                    {
                                        false
                                    }
                                }
                            }
                            #[cfg(target_arch = "wasm32")]
                            {
                                false
                            }
                        },
                        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
                        worker_install.as_ref(),
                        #[cfg(not(target_arch = "wasm32"))]
                        vm.as_ref().expect("node compatibility is enabled"),
                        #[cfg(all(feature = "vael-stdio", not(target_arch = "wasm32")))]
                        node_stdin_sink,
                    )?;
                    crate::vael::register_node_builtins(&ctx)?;
                }
                Ok(())
            })
            .map_err(|error| {
                if oom_flag.load(Ordering::Acquire) {
                    Error::MemoryLimitExceeded
                } else {
                    Error::Init {
                        message: error.to_string(),
                    }
                }
            })?;
        // Collect temporary AST/bytecode allocations from `NODE_COMPAT_CORE_FACTORY_SOURCE`
        // only when an explicit memory cap is configured so unbounded runtimes
        // skip an eager GC sweep during startup.
        if memory_limit.is_some() {
            runtime.run_gc();
        }
        context
            .with(|ctx| -> rquickjs::Result<()> {
                let prepare_stack_trace = prepare_stack_trace_descriptor(&ctx)?;
                #[cfg(feature = "node-compat")]
                if node_compat {
                    #[cfg(feature = "node-compat")]
                    crate::node_compat::install_web_globals(&ctx)?;
                    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
                    if node_globals {
                        crate::node_compat::install_globals(&ctx)?;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        #[cfg(feature = "npm")]
                        let npm_handle = Some(Rc::clone(&npm_for_node));
                        #[cfg(not(feature = "npm"))]
                        let npm_handle: Option<Rc<()>> = None;
                        let _ = &npm_handle;
                        let policy = Rc::new(crate::npm_cjs::NpmCjsPolicy::new(
                            #[cfg(feature = "npm")]
                            npm_handle.clone(),
                            local_cjs_root.clone(),
                        ));
                        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
                        policy.set_blocked_builtins(blocked_builtins.clone());
                        #[cfg(feature = "npm")]
                        let enable_cjs = local_cjs_root.is_some() || npm_for_node.npm_cjs();
                        #[cfg(not(feature = "npm"))]
                        let enable_cjs = local_cjs_root.is_some();
                        if enable_cjs {
                            let get_builtin: Function =
                                crate::node_compat::process_get_builtin(&ctx)?;
                            let runtime =
                                crate::npm_cjs::instantiate(&ctx, Rc::clone(&policy), get_builtin)?;
                            ctx.store_userdata(crate::npm_cjs::NpmCjsRuntime {
                                object: Persistent::save(&ctx, runtime),
                                policy: Rc::clone(&policy),
                            })
                            .map_err(|_| rquickjs::Error::Unknown)?;
                            let _ = policy;
                        }
                    }
                }
                #[cfg(not(feature = "node-compat"))]
                let _ = node_compat;
                #[cfg(feature = "intl-segmenter")]
                crate::intl_segmenter::install(&ctx)?;
                install_prepare_stack_trace(&ctx, prepare_stack_trace)?;
                callbacks.init_intrinsics(&ctx)?;
                #[cfg(feature = "virtual-fs")]
                {
                    let state = ctx
                        .userdata::<crate::vael::VaelState>()
                        .ok_or(rquickjs::Error::Unknown)?;
                    if state.in_virtual_fs {
                        let module = crate::virtual_fs::object(&ctx)?;
                        *state.virtual_fs_obj.borrow_mut() = Some(Persistent::save(&ctx, module));
                    }
                }
                #[cfg(feature = "vael-fs")]
                {
                    let state = ctx
                        .userdata::<crate::vael::VaelState>()
                        .ok_or(rquickjs::Error::Unknown)?;
                    if !state.in_virtual_fs {
                        let module = crate::fs::object(&ctx)?;
                        *state.fs.borrow_mut() = Some(Persistent::save(&ctx, module));
                    }
                }
                ctx.store_userdata(crate::host_bridge::HostBridgeUserdata {
                    plugins: host_plugins,
                    shared: callbacks.clone(),
                    limits: marshal_limits,
                    reactor: Rc::clone(&reactor),
                })
                .map_err(|_| rquickjs::Error::Unknown)?;
                #[cfg(test)]
                install_test_gc(&ctx)?;
                Ok(())
            })
            .map_err(|error| {
                if oom_flag.load(Ordering::Acquire) {
                    Error::MemoryLimitExceeded
                } else {
                    Error::Init {
                        message: error.to_string(),
                    }
                }
            })?;
        interrupt_armed.set(true);
        #[cfg(feature = "remote")]
        let redactions = remote.as_ref().map(|state| state.redactions());
        let runtime_id = NEXT_RUNTIME_ID.fetch_add(1, Ordering::Relaxed);
        let built = Self {
            context: Some(context),
            _runtime: Some(runtime),
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            vm,
            runtime_id,
            next_module_id: 1,
            loaded_namespaces: HashMap::new(),
            loaded_specifiers: HashSet::new(),
            host_table: host_table.clone(),
            callbacks,
            marshal_limits,
            memory_limit,
            oom_flag,
            interrupted,
            rejections,
            reactor,
            exit_state,
            #[cfg(feature = "remote")]
            remote,
            #[cfg(feature = "remote")]
            redactions,
            #[cfg(feature = "virtual-fs")]
            virtual_fs,
            max_ts_file_bytes,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_termination,
            #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
            worker_host,
            #[cfg(any(
                all(feature = "node-compat", not(target_arch = "wasm32")),
                feature = "repl"
            ))]
            repl_interrupt,
            lifecycle: LifecycleState::Fresh,
            test_filter,
        };
        built.install_vael_host_modules(&host_table)?;
        if !blocked_builtins.is_empty() {
            built
                .ctx()
                .with(|ctx| crate::vael::disable_builtins(&ctx, &blocked_builtins))
                .map_err(|err| Error::Init {
                    message: err.to_string(),
                })?;
        }
        if let Some(bytes) = effective_max_stack_size {
            built
                ._runtime
                .as_ref()
                .expect("QuickJS runtime")
                .set_max_stack_size(bytes);
        }
        Ok(built)
    }

    fn ctx(&self) -> &Context {
        self.context
            .as_ref()
            .expect("QuickJS context present until Drop")
    }

    fn check_not_in_tokio(&self) -> Result<(), Error> {
        #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
        if tokio::runtime::Handle::try_current().is_ok() {
            return Err(Error::BlockingInAsyncContext);
        }
        Ok(())
    }

    fn install_vael_host_modules(
        &self,
        host_table: &crate::loader::HostModuleTable,
    ) -> Result<(), Error> {
        for entry in host_table.entries() {
            if !entry.specifier.starts_with("vael:") {
                continue;
            }
            let spec = entry.specifier.as_str();
            let evaluated = self.declare_and_eval(
                spec,
                spec,
                entry.wrapper_source.as_str(),
                None,
                defer_namespace,
            )?;
            let _ = self.drive_promise_root_sync(
                spec,
                evaluated.promise,
                "host module top-level await did not settle",
                true,
                &mut 0,
            )?;
            self.ctx().with(|ctx| {
                let map_error = |error| self.map_entry_error(&ctx, spec, error);
                let ns = evaluated
                    .namespace
                    .restore(&ctx)
                    .and_then(|get| get.call(()))
                    .map_err(map_error)?;
                crate::vael::register_host_module(&ctx, spec, &ns).map_err(map_error)
            })?;
        }
        Ok(())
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
        if !matches!(
            self.lifecycle,
            LifecycleState::Fresh | LifecycleState::SessionActive
        ) || self.exit_state.borrow().exited
        {
            return Err(Error::RuntimeConsumed);
        }
        Ok(())
    }

    fn check_ready_for_tests(&self) -> Result<(), Error> {
        if self.oom_flag.load(Ordering::Acquire) {
            return Err(Error::MemoryLimitExceeded);
        }
        if self.lifecycle == LifecycleState::SessionLoadIncomplete
            || self.exit_state.borrow().exited
        {
            return Err(Error::RuntimeConsumed);
        }
        Ok(())
    }

    fn latch_oom<T>(&mut self, result: Result<T, Error>) -> Result<T, Error> {
        if self.oom_flag.load(Ordering::Acquire)
            || matches!(result, Err(Error::MemoryLimitExceeded))
        {
            self.oom_flag.store(true, Ordering::Release);
            return Err(Error::MemoryLimitExceeded);
        }
        result
    }

    fn prepare_file_entry(&self, path: &Path) -> Result<(String, Vec<u8>), Error> {
        #[cfg(feature = "virtual-fs")]
        if self.virtual_fs.is_some() {
            let Some(path_str) = path.to_str() else {
                return Err(Error::UnsupportedEntry {
                    path: path.to_path_buf(),
                    reason: "virtual filesystem path is not valid UTF-8".to_string(),
                });
            };
            return self.prepare_virtual_file_entry(path_str);
        }
        let format = module_format(path).map_err(|reason| Error::UnsupportedEntry {
            path: path.to_path_buf(),
            reason,
        })?;
        #[cfg(not(feature = "typescript"))]
        if format == ModuleFormat::TypeScript {
            return Err(Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js, .mjs, or .vjs file"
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
        Ok((module, source))
    }

    #[cfg(feature = "virtual-fs")]
    fn prepare_virtual_file_entry(&self, virtual_path: &str) -> Result<(String, Vec<u8>), Error> {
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
                reason: "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js, .mjs, or .vjs file"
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
        Ok((normalized, source))
    }

    fn prepare_source_for_load(&self, name: &str, source: &str) -> Result<Vec<u8>, Error> {
        let path = Path::new(name);
        if name
            .split_once(':')
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("vael-host-native"))
            || self.host_table.has_specifier(name)
        {
            return Err(Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: format!(
                    "entry name `{name}` cannot shadow an internal or registered host module"
                ),
            });
        }
        let format = module_format(path).map_err(|reason| Error::UnsupportedEntry {
            path: path.to_path_buf(),
            reason,
        })?;
        if format != ModuleFormat::TypeScript {
            return Ok(source.as_bytes().to_vec());
        }
        #[cfg(not(feature = "typescript"))]
        {
            Err(Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js, .mjs, or .vjs file"
                    .to_string(),
            })
        }
        #[cfg(feature = "typescript")]
        {
            let meta = entry_meta_url(name);
            let spec_url = url::Url::parse(&meta)
                .unwrap_or_else(|_| url::Url::parse("file:///memory.ts").expect("valid URL"));
            prepare_entry_source(
                path,
                ModuleFormat::TypeScript,
                source.as_bytes().to_vec(),
                Some(&spec_url),
                self.max_ts_file_bytes,
            )
        }
    }

    /// Runs one entry module file to completion.
    ///
    /// Calling inside an active Tokio runtime (when `tokio-reactor` is enabled)
    /// returns [`Error::BlockingInAsyncContext`]; use [`Runtime::run_file_async`]
    /// there.
    /// Executes a local CommonJS file inside the opted-in `local_cjs_root`.
    ///
    /// The file must canonicalize strictly inside that root. This does not wrap
    /// user ESM entrypoints and does not install `Buffer` or `process` on
    /// `globalThis`.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub fn run_cjs_file(&mut self, path: &Path) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        self.check_not_in_tokio()?;
        let path = path.to_path_buf();
        let (id, dirname) = self.authorize_local_cjs_entry(&path)?;
        self.lifecycle = LifecycleState::SingleShotConsumed;
        let context = self.context.as_ref().expect("the context is present");
        let result = context.with(|ctx| -> rquickjs::Result<()> {
            let state = ctx
                .userdata::<crate::npm_cjs::NpmCjsRuntime>()
                .ok_or(rquickjs::Error::Unknown)?;
            let runtime = state.object.clone().restore(&ctx)?;
            let func: Function = runtime.get("runLocalCjsFile")?;
            let _: Value = func.call((id, dirname))?;
            Ok(())
        });
        result.map_err(|error| Error::UnsupportedEntry {
            path,
            reason: error.to_string(),
        })
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    fn authorize_local_cjs_entry(&self, path: &Path) -> Result<(String, String), Error> {
        let context = self.context.as_ref().expect("the context is present");
        let gate = context.with(|ctx| -> Result<(String, String), String> {
            let state = ctx
                .userdata::<crate::npm_cjs::NpmCjsRuntime>()
                .ok_or_else(|| "local CommonJS is not enabled".to_owned())?;
            let Some(root) = state.policy.local_root.as_ref() else {
                return Err("local CommonJS is not enabled".to_owned());
            };
            let open =
                vaeljs_node_core::cjs_local::LocalCjsRoot::open(root).map_err(|err| err.message)?;
            match open.gate(&path.to_string_lossy()) {
                Ok(Some((id, dirname))) => {
                    state.policy.authorize(&id);
                    Ok((id, dirname))
                }
                Ok(None) => {
                    Err("require() path escaped the confined local CommonJS root".to_owned())
                }
                Err(err) => Err(err.message),
            }
        });
        gate.map_err(|reason| Error::UnsupportedEntry {
            path: path.to_path_buf(),
            reason,
        })
    }

    /// Runs one file, awaiting module evaluation and draining ref'd host work
    /// before returning. Use [`Runtime::load_file`] for a multi-turn session.
    pub fn run_file(&mut self, path: impl AsRef<Path>) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        self.check_not_in_tokio()?;
        let (module, source) = self.prepare_file_entry(path.as_ref())?;
        self.lifecycle = LifecycleState::SingleShotConsumed;
        let res = self.evaluate(module, source);
        self.latch_oom(res)
    }

    /// Runs a regular local worker entrypoint file with a strict byte ceiling
    /// (`vaeljs_node_core::fs::read_file`) before compilation/execution.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) fn run_bounded_file(
        &mut self,
        path: impl AsRef<Path>,
        max_bytes: usize,
    ) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        self.check_not_in_tokio()?;
        let path = path.as_ref();
        #[cfg(feature = "virtual-fs")]
        if self.virtual_fs.is_some() {
            return Err(Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: "worker file entrypoints are unavailable in virtual-fs mode".to_owned(),
            });
        }
        let format = module_format(path).map_err(|reason| Error::UnsupportedEntry {
            path: path.to_path_buf(),
            reason,
        })?;
        #[cfg(not(feature = "typescript"))]
        if format == ModuleFormat::TypeScript {
            return Err(Error::UnsupportedEntry {
                path: path.to_path_buf(),
                reason: "TypeScript is not enabled in this build; enable the `typescript` feature or use a .js, .mjs, or .vjs file"
                    .to_string(),
            });
        }
        let absolute = std::path::absolute(path).map_err(|source| Error::Entry {
            path: path.to_path_buf(),
            source,
        })?;
        let canonical = std::fs::canonicalize(&absolute).map_err(|source| Error::Entry {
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
        let bytes = vaeljs_node_core::fs::read_regular_file(&canonical, max_bytes).map_err(
            |err| match err {
                vaeljs_node_core::fs::FsError::NotFound { source }
                | vaeljs_node_core::fs::FsError::PermissionDenied { source }
                | vaeljs_node_core::fs::FsError::Io {
                    source: Some(source),
                    ..
                } => Error::Entry {
                    path: path.to_path_buf(),
                    source,
                },
                vaeljs_node_core::fs::FsError::IsADirectory { .. }
                | vaeljs_node_core::fs::FsError::InvalidArgument { .. } => {
                    Error::UnsupportedEntry {
                        path: path.to_path_buf(),
                        reason: "worker entrypoint must be a regular file".to_string(),
                    }
                }
                other => Error::UnsupportedEntry {
                    path: path.to_path_buf(),
                    reason: other.to_string(),
                },
            },
        )?;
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
        self.lifecycle = LifecycleState::SingleShotConsumed;
        let res = self.evaluate(module, source);
        self.latch_oom(res)
    }

    /// Asynchronous counterpart of [`Runtime::run_file`].
    pub async fn run_file_async(&mut self, path: impl AsRef<Path>) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        let (module, source) = self.prepare_file_entry(path.as_ref())?;
        self.lifecycle = LifecycleState::SingleShotConsumed;
        let res = self.evaluate_async(module, source).await;
        self.latch_oom(res)
    }

    /// Runs one entry module from the configured in-memory virtual filesystem to
    /// completion without touching host `std::fs`.
    #[cfg(feature = "virtual-fs")]
    pub fn run_virtual_file(&mut self, virtual_path: &str) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        self.check_not_in_tokio()?;
        let (normalized, source) = self.prepare_virtual_file_entry(virtual_path)?;
        self.lifecycle = LifecycleState::SingleShotConsumed;
        let res = self.evaluate(normalized, source);
        self.latch_oom(res)
    }

    /// Runs one remote entry module (`https://...`, `gh:...`, `github:...`,
    /// or `jsr:...`) to completion.
    #[cfg(feature = "remote")]
    pub fn run_url(&mut self, url: &str) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        self.check_not_in_tokio()?;
        let Some(remote) = self.remote.as_ref() else {
            return Err(Error::RemoteDisabled);
        };
        let entry = remote.prepare_url_entry(url)?;
        self.lifecycle = LifecycleState::SingleShotConsumed;
        let res = self.evaluate(entry.module_name, entry.source);
        self.latch_oom(res)
    }

    /// Asynchronous counterpart of [`Runtime::run_url`].
    #[cfg(feature = "remote")]
    pub async fn run_url_async(&mut self, url: &str) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        let Some(remote) = self.remote.as_ref() else {
            return Err(Error::RemoteDisabled);
        };
        let entry = remote.prepare_url_entry(url)?;
        self.lifecycle = LifecycleState::SingleShotConsumed;
        let res = self.evaluate_async(entry.module_name, entry.source).await;
        self.latch_oom(res)
    }

    /// Runs one ECMAScript or erasable TypeScript module from memory, awaiting
    /// module evaluation and draining ref'd host work before returning.
    ///
    /// Calling inside an active Tokio runtime (when `tokio-reactor` is enabled)
    /// returns [`Error::BlockingInAsyncContext`]; use
    /// [`Runtime::run_source_async`] there.
    pub fn run_source(&mut self, name: &str, source: &str) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        self.check_not_in_tokio()?;
        let bytes = self.prepare_source_for_load(name, source)?;
        self.lifecycle = LifecycleState::SingleShotConsumed;
        let res = self.evaluate(name.to_owned(), bytes);
        self.latch_oom(res)
    }

    /// Asynchronous counterpart of [`Runtime::run_source`].
    pub async fn run_source_async(&mut self, name: &str, source: &str) -> Result<(), Error> {
        self.check_ready_for_single_shot()?;
        let bytes = self.prepare_source_for_load(name, source)?;
        self.lifecycle = LifecycleState::SingleShotConsumed;
        let res = self.evaluate_async(name.to_owned(), bytes).await;
        self.latch_oom(res)
    }

    /// Loads and evaluates a local ECMAScript or erasable TypeScript file in
    /// multi-turn session mode, keeping the runtime reusable for subsequent
    /// [`Runtime::load_file`], [`Runtime::load_source`],
    /// [`Runtime::call_function`], and [`Runtime::call_export`] calls.
    ///
    /// Awaits module evaluation and drains queued microtasks, but leaves
    /// background timers and other host work alive for later turns. Evaluation
    /// and the trailing drain share one job budget. If evaluation is abandoned
    /// while pending or the job budget is exhausted, the session cannot be reused.
    ///
    /// Calling inside an active Tokio runtime (when `tokio-reactor` is enabled)
    /// returns [`Error::BlockingInAsyncContext`]; use
    /// [`Runtime::load_file_async`] there.
    pub fn load_file(&mut self, path: impl AsRef<Path>) -> Result<LoadedModule, Error> {
        self.check_ready_for_session()?;
        self.check_not_in_tokio()?;
        let (module, source) = self.prepare_file_entry(path.as_ref())?;
        let res = self.load_prepared_module_sync(module, source);
        self.latch_oom(res)
    }

    /// Asynchronous counterpart of [`Runtime::load_file`].
    /// Dropping the future while it is evaluating the module consumes the session.
    pub async fn load_file_async(&mut self, path: impl AsRef<Path>) -> Result<LoadedModule, Error> {
        self.check_ready_for_session()?;
        let (module, source) = self.prepare_file_entry(path.as_ref())?;
        let res = self.load_prepared_module_async(module, source).await;
        self.latch_oom(res)
    }

    /// Loads and evaluates an in-memory ECMAScript or erasable TypeScript
    /// module in multi-turn session mode, keeping the runtime reusable.
    ///
    /// Like [`Runtime::load_file`], awaits module evaluation and drains queued
    /// microtasks without waiting for unrelated background host work.
    ///
    /// Calling inside an active Tokio runtime (when `tokio-reactor` is enabled)
    /// returns [`Error::BlockingInAsyncContext`]; use
    /// [`Runtime::load_source_async`] there.
    pub fn load_source(&mut self, name: &str, source: &str) -> Result<LoadedModule, Error> {
        self.check_ready_for_session()?;
        self.check_not_in_tokio()?;
        let bytes = self.prepare_source_for_load(name, source)?;
        let res = self.load_prepared_module_sync(name.to_owned(), bytes);
        self.latch_oom(res)
    }

    /// Asynchronous counterpart of [`Runtime::load_source`].
    /// Dropping the future while it is evaluating the module consumes the session.
    pub async fn load_source_async(
        &mut self,
        name: &str,
        source: &str,
    ) -> Result<LoadedModule, Error> {
        self.check_ready_for_session()?;
        let bytes = self.prepare_source_for_load(name, source)?;
        let res = self
            .load_prepared_module_async(name.to_owned(), bytes)
            .await;
        self.latch_oom(res)
    }

    /// Invokes a previously captured [`JsFunctionHandle`] with `args`, driving
    /// any returned Promise and async host ops until settlement.
    ///
    /// Calling inside an active Tokio runtime (when `tokio-reactor` is enabled)
    /// returns [`Error::BlockingInAsyncContext`]; use
    /// [`Runtime::call_function_async`] there.
    pub fn call_function(
        &mut self,
        handle: JsFunctionHandle,
        args: Vec<HostValue>,
    ) -> Result<HostValue, Error> {
        self.check_ready_for_session()?;
        self.check_not_in_tokio()?;
        self.lifecycle = LifecycleState::SessionActive;
        let func_root = self
            .callbacks
            .callbacks
            .borrow()
            .get(handle)
            .ok_or_else(|| Error::InvalidFunctionHandle(handle.as_raw()))?;
        let label = format!("<function:{}>", handle.as_raw());
        let res = self.call_persistent_function_sync(&label, &func_root, args);
        self.latch_oom(res)
    }

    /// Asynchronous counterpart of [`Runtime::call_function`].
    pub async fn call_function_async(
        &mut self,
        handle: JsFunctionHandle,
        args: Vec<HostValue>,
    ) -> Result<HostValue, Error> {
        self.check_ready_for_session()?;
        self.lifecycle = LifecycleState::SessionActive;
        let func_root = self
            .callbacks
            .callbacks
            .borrow()
            .get(handle)
            .ok_or_else(|| Error::InvalidFunctionHandle(handle.as_raw()))?;
        let label = format!("<function:{}>", handle.as_raw());
        let res = self
            .call_persistent_function_async(&label, &func_root, args)
            .await;
        self.latch_oom(res)
    }

    /// Looks up an exported function `export_name` on a loaded module and calls
    /// it with `args`, driving any returned Promise to settlement.
    ///
    /// Calling inside an active Tokio runtime (when `tokio-reactor` is enabled)
    /// returns [`Error::BlockingInAsyncContext`]; use
    /// [`Runtime::call_export_async`] there.
    pub fn call_export(
        &mut self,
        module: &LoadedModule,
        export_name: &str,
        args: Vec<HostValue>,
    ) -> Result<HostValue, Error> {
        self.check_ready_for_session()?;
        self.check_not_in_tokio()?;
        self.lifecycle = LifecycleState::SessionActive;
        let func_root = self.resolve_export_function(module, export_name)?;
        let res = self.call_persistent_function_sync(&module.specifier, &func_root, args);
        self.latch_oom(res)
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
        let func_root = self.resolve_export_function(module, export_name)?;
        let res = self
            .call_persistent_function_async(&module.specifier, &func_root, args)
            .await;
        self.latch_oom(res)
    }

    /// Releases a captured [`JsFunctionHandle`] back to QuickJS's garbage
    /// collector.
    ///
    /// Returns `true` if the handle was active and removed, or `false` if it
    /// was already released or did not belong to this runtime.
    pub fn release_function(&mut self, handle: JsFunctionHandle) -> bool {
        self.callbacks.callbacks.borrow_mut().release(handle)
    }

    fn resolve_export_function(
        &self,
        module: &LoadedModule,
        export_name: &str,
    ) -> Result<Persistent<Function<'static>>, Error> {
        if module.runtime_id != self.runtime_id {
            return Err(Error::ExportNotFound {
                module: module.specifier.clone(),
                export: export_name.to_string(),
            });
        }
        let ns_root = self
            .loaded_namespaces
            .get(&module.module_id)
            .cloned()
            .ok_or_else(|| Error::ExportNotFound {
                module: module.specifier.clone(),
                export: export_name.to_string(),
            })?;
        #[cfg(feature = "remote")]
        let redactions = self.redactions.as_ref();
        let memory_limited = self.memory_limit.is_some();
        let oom_flag = &self.oom_flag;
        self.ctx().with(|ctx| {
            let ns = ns_root.restore(&ctx).map_err(|error| {
                map_module_error(
                    &ctx,
                    &module.specifier,
                    error,
                    memory_limited,
                    oom_flag,
                    #[cfg(feature = "remote")]
                    redactions,
                )
            })?;
            let exists = ns.contains_key(export_name).map_err(|error| {
                map_module_error(
                    &ctx,
                    &module.specifier,
                    error,
                    memory_limited,
                    oom_flag,
                    #[cfg(feature = "remote")]
                    redactions,
                )
            })?;
            if !exists {
                return Err(Error::ExportNotFound {
                    module: module.specifier.clone(),
                    export: export_name.to_string(),
                });
            }
            let val: Value<'_> = ns.get(export_name).map_err(|error| {
                map_module_error(
                    &ctx,
                    &module.specifier,
                    error,
                    memory_limited,
                    oom_flag,
                    #[cfg(feature = "remote")]
                    redactions,
                )
            })?;
            let Some(func) = val.into_function() else {
                return Err(Error::HostMarshal(format!(
                    "export `{export_name}` on `{}` is not a function",
                    module.specifier
                )));
            };
            Ok(Persistent::save(&ctx, func))
        })
    }

    fn map_entry_error(&self, ctx: &Ctx<'_>, label: &str, error: rquickjs::Error) -> Error {
        map_module_error(
            ctx,
            label,
            error,
            self.memory_limit.is_some(),
            &self.oom_flag,
            #[cfg(feature = "remote")]
            self.redactions.as_ref(),
        )
    }

    fn declare_and_eval<Namespace>(
        &self,
        name: &str,
        label: &str,
        source: impl Into<Vec<u8>>,
        meta_url: Option<&str>,
        retain_module: impl for<'js> FnOnce(&Ctx<'js>, &Module<'js>) -> rquickjs::Result<Namespace>,
    ) -> Result<ModuleEvaluation<Namespace>, Error> {
        self.ctx().with(|ctx| {
            let map_error = |error| self.map_entry_error(&ctx, label, error);
            let module = Module::declare(ctx.clone(), name, source).map_err(map_error)?;
            if let Some(meta_url) = meta_url {
                set_import_meta_url(&module, meta_url).map_err(map_error)?;
            }
            // Do all fallible setup before starting evaluation.
            let namespace = retain_module(&ctx, &module).map_err(map_error)?;
            let (_, promise) = module.eval().map_err(map_error)?;
            Ok(ModuleEvaluation {
                promise: Persistent::save(&ctx, promise),
                namespace,
            })
        })
    }

    fn finish_evaluation(
        &self,
        display_name: String,
        result: Result<(), Error>,
    ) -> Result<(), Error> {
        #[cfg(feature = "node-compat")]
        {
            let mut state = self.exit_state.borrow_mut();
            state.node_test_entry_active = false;
            state.node_test_entry_done = None;
        }
        #[cfg(feature = "remote")]
        let redactions = self.redactions.as_ref();
        #[cfg(feature = "vael-test")]
        let memory_limited = self.memory_limit.is_some();
        #[cfg(feature = "vael-test")]
        let oom_flag = &self.oom_flag;
        #[cfg(feature = "node-compat")]
        let single_shot = self.lifecycle == LifecycleState::SingleShotConsumed;
        let result = match result {
            Ok(()) => {
                #[cfg(feature = "node-compat")]
                if single_shot {
                    let rejections = self.rejections.clone();
                    self.ctx().with(|ctx| {
                        crate::node_compat::dispatch_pending_process_signals(&ctx);
                        lite_dispatch_unhandled_pending(&ctx, &rejections);
                    });
                }
                #[cfg(feature = "vael-test")]
                {
                    self.ctx().with(|ctx| {
                        flush_unhandled_rejections(&ctx, &self.rejections).map_err(|error| {
                            map_module_error(
                                &ctx,
                                &display_name,
                                error,
                                memory_limited,
                                oom_flag,
                                #[cfg(feature = "remote")]
                                redactions,
                            )
                        })
                    })
                }
                #[cfg(not(feature = "vael-test"))]
                Ok(())
            }
            Err(err) => Err(err),
        };
        if self.exit_state.borrow().exited {
            self.clear_timer_roots();
            self.clear_rejection_roots();
            return Ok(());
        }
        match result {
            Ok(()) => {
                #[cfg(feature = "node-compat")]
                if single_shot {
                    self.ctx().with(|ctx| {
                        crate::node_compat::dispatch_pending_process_signals(&ctx);
                        crate::node_compat::dispatch_process_finish(&ctx, false);
                    });
                }
                self.report_unhandled_rejections(display_name)
            }
            Err(error) => {
                #[cfg(feature = "node-compat")]
                if single_shot && !self.exit_state.borrow().exited {
                    self.ctx().with(|ctx| {
                        crate::node_compat::dispatch_process_finish(&ctx, true);
                    });
                }
                self.cleanup_after_error();
                Err(error)
            }
        }
    }

    /// Cleans up retained roots after an evaluation or call failure.
    ///
    /// Live session timers, streams, and reactor ops are preserved across turns
    /// on routine errors when `SessionActive`; other failures clear those
    /// roots as well as rejection roots.
    fn cleanup_after_error(&self) {
        if self.exit_state.borrow().exited || self.lifecycle != LifecycleState::SessionActive {
            self.clear_timer_roots();
        }
        self.clear_rejection_roots();
    }

    /// Declares and evaluates one module, drives its top-level `await`, drains
    /// the remaining job queue, and reports unhandled rejections.
    fn evaluate(&self, name: String, source: Vec<u8>) -> Result<(), Error> {
        #[cfg(feature = "node-compat")]
        {
            self.exit_state.borrow_mut().node_test_entry_active = true;
        }
        let display_name = entry_display_name(&name);
        let drive_res = self
            .declare_and_eval(
                &name,
                &display_name,
                source,
                Some(&entry_meta_url(&name)),
                |_, _| Ok(()),
            )
            .and_then(|evaluated| {
                self.drive_promise_root_sync(
                    &display_name,
                    evaluated.promise,
                    UNSETTLED_MODULE,
                    true,
                    &mut 0,
                )
            })
            .map(|_| ());
        self.finish_evaluation(display_name, drive_res)
    }

    async fn evaluate_async(&self, name: String, source: Vec<u8>) -> Result<(), Error> {
        #[cfg(feature = "node-compat")]
        {
            self.exit_state.borrow_mut().node_test_entry_active = true;
        }
        let display_name = entry_display_name(&name);
        let drive_res = match self.declare_and_eval(
            &name,
            &display_name,
            source,
            Some(&entry_meta_url(&name)),
            |_, _| Ok(()),
        ) {
            Ok(evaluated) => self
                .drive_promise_root_async(
                    &display_name,
                    evaluated.promise,
                    UNSETTLED_MODULE,
                    true,
                    &mut 0,
                )
                .await
                .map(|_| ()),
            Err(error) => Err(error),
        };
        self.finish_evaluation(display_name, drive_res)
    }

    fn load_prepared_module_sync(
        &mut self,
        name: String,
        source: Vec<u8>,
    ) -> Result<LoadedModule, Error> {
        let display_name = entry_display_name(&name);
        let evaluated = self.begin_session_load(&name, &display_name, source)?;
        let mut jobs = 0;
        let drive_res = self
            .drive_promise_root_sync(
                &display_name,
                evaluated.promise.clone(),
                UNSETTLED_MODULE,
                false,
                &mut jobs,
            )
            .map(|_| ());
        self.finalize_session_load(name, display_name, evaluated, drive_res, &mut jobs)
    }

    async fn load_prepared_module_async(
        &mut self,
        name: String,
        source: Vec<u8>,
    ) -> Result<LoadedModule, Error> {
        let display_name = entry_display_name(&name);
        let evaluated = self.begin_session_load(&name, &display_name, source)?;
        let mut jobs = 0;
        let drive_res = self
            .drive_promise_root_async(
                &display_name,
                evaluated.promise.clone(),
                UNSETTLED_MODULE,
                false,
                &mut jobs,
            )
            .await
            .map(|_| ());
        self.finalize_session_load(name, display_name, evaluated, drive_res, &mut jobs)
    }

    fn begin_session_load(
        &mut self,
        name: &str,
        label: &str,
        source: Vec<u8>,
    ) -> Result<ModuleEvaluation<DeferredNamespace>, Error> {
        if self.loaded_specifiers.contains(name) {
            return Err(Error::HostMarshal(format!(
                "module `{name}` is already loaded in this session"
            )));
        }
        self.lifecycle = LifecycleState::SessionLoadIncomplete;
        match self.declare_and_eval(
            name,
            label,
            source,
            Some(&entry_meta_url(name)),
            defer_namespace,
        ) {
            Ok(evaluated) => Ok(evaluated),
            Err(error) => {
                self.complete_session_turn(&error, false);
                self.cleanup_after_error();
                Err(error)
            }
        }
    }

    fn complete_session_turn(&mut self, error: &Error, evaluation_pending: bool) {
        // QuickJS can keep a permanently pending evaluation promise in its
        // module cache. Don't let a subsequent turn observe that graph.
        // QuickJS exposes stack exhaustion as a RangeError, not a distinct
        // host status. Treat its diagnostic conservatively even if the root
        // promise rejected: another module in the graph may still be pending.
        let stack_exhausted = matches!(error, Error::Module { message, .. }
        if matches!(message.lines().next(), Some(
            "Error: Maximum call stack size exceeded"
            | "uncaught exception in queued job: Error: Maximum call stack size exceeded"
        )));
        if !evaluation_pending
            && !self.interrupted.get()
            && !self.oom_flag.load(Ordering::Acquire)
            && !stack_exhausted
            && !matches!(
                error,
                Error::NonConvergingJobs { .. } | Error::MemoryLimitExceeded
            )
        {
            self.lifecycle = LifecycleState::SessionActive;
        }
    }

    fn finalize_session_load(
        &mut self,
        name: String,
        display_name: String,
        evaluated: ModuleEvaluation<DeferredNamespace>,
        drive_result: Result<(), Error>,
        jobs: &mut usize,
    ) -> Result<LoadedModule, Error> {
        // Drain only queued jobs, not unrelated host work, using the load's
        // existing budget: settlement does not start a new turn.
        let result = drive_result.and_then(|()| {
            self.ctx()
                .with(|ctx| self.drain_jobs(&ctx, &display_name, jobs))
        });
        if let Err(error) = &result {
            let evaluation_pending = !self.oom_flag.load(Ordering::Acquire)
                && self.ctx().with(|ctx| {
                    evaluated
                        .promise
                        .restore(&ctx)
                        .is_ok_and(|promise| promise.state() == PromiseState::Pending)
                });
            self.complete_session_turn(error, evaluation_pending);
        } else {
            self.lifecycle = LifecycleState::SessionActive;
        }
        self.finish_evaluation(display_name.clone(), result)?;
        if self.exit_state.borrow().exited {
            return Err(Error::Module {
                module: display_name,
                message: "process exited".to_string(),
            });
        }
        let ns_root = self.ctx().with(|ctx| {
            let namespace: Object = evaluated
                .namespace
                .restore(&ctx)
                .and_then(|get| get.call(()))
                .map_err(|error| self.map_entry_error(&ctx, &display_name, error))?;
            Ok::<_, Error>(Persistent::save(&ctx, namespace))
        })?;
        let module_id = self.next_module_id;
        self.next_module_id += 1;
        self.loaded_namespaces.insert(module_id, ns_root);
        self.loaded_specifiers.insert(name.clone());
        Ok(LoadedModule {
            runtime_id: self.runtime_id,
            module_id,
            specifier: name,
        })
    }

    fn invoke_persistent_function(
        &self,
        label: &str,
        func_root: &Persistent<Function<'static>>,
        args: Vec<HostValue>,
    ) -> Result<Result<HostValue, Persistent<Promise<'static>>>, Error> {
        #[cfg(feature = "remote")]
        let redactions = self.redactions.as_ref();
        let memory_limited = self.memory_limit.is_some();
        let oom_flag = &self.oom_flag;
        self.ctx().with(|ctx| {
            let func = func_root.clone().restore(&ctx).map_err(|error| {
                map_module_error(
                    &ctx,
                    label,
                    error,
                    memory_limited,
                    oom_flag,
                    #[cfg(feature = "remote")]
                    redactions,
                )
            })?;
            let mut qjs_args = Args::new(ctx.clone(), args.len());
            for arg in &args {
                let js_val = crate::host_bridge::host_value_to_js(
                    &ctx,
                    arg,
                    &self.callbacks,
                    self.marshal_limits,
                )
                .map_err(|err| err.into_crate_error())?;
                qjs_args.push_arg(js_val).map_err(|error| {
                    map_module_error(
                        &ctx,
                        label,
                        error,
                        memory_limited,
                        oom_flag,
                        #[cfg(feature = "remote")]
                        redactions,
                    )
                })?;
            }
            let result_val: Value<'_> = func.call_arg(qjs_args).map_err(|error| {
                map_module_error(
                    &ctx,
                    label,
                    error,
                    memory_limited,
                    oom_flag,
                    #[cfg(feature = "remote")]
                    redactions,
                )
            })?;
            if let Some(promise) = result_val.clone().into_promise() {
                return Ok(Err(Persistent::save(&ctx, promise)));
            }
            self.drain_jobs(&ctx, label, &mut 0)?;
            let host_val = crate::host_bridge::js_to_host_value(&ctx, &result_val, &self.callbacks)
                .map_err(|err| err.into_crate_error())?;
            Ok(Ok(host_val))
        })
    }

    fn drain_jobs(&self, ctx: &Ctx<'_>, label: &str, jobs: &mut usize) -> Result<(), Error> {
        let mut exempt_empty_checkpoints = 0usize;
        while is_job_pending(ctx) {
            step_job(
                ctx,
                label,
                jobs,
                &mut exempt_empty_checkpoints,
                self.memory_limit.is_some(),
                &self.oom_flag,
                #[cfg(feature = "remote")]
                self.redactions.as_ref(),
            )?;
        }
        Ok(())
    }

    fn finalize_call_value(
        &self,
        label: &str,
        val_root: Persistent<Value<'static>>,
        jobs: &mut usize,
    ) -> Result<HostValue, Error> {
        let val_res = self.ctx().with(|ctx| {
            let map_error = |error| self.map_entry_error(&ctx, label, error);
            self.drain_jobs(&ctx, label, jobs)?;
            #[cfg(feature = "vael-test")]
            flush_unhandled_rejections(&ctx, &self.rejections).map_err(map_error)?;
            let val = val_root.restore(&ctx).map_err(map_error)?;
            crate::host_bridge::js_to_host_value(&ctx, &val, &self.callbacks)
                .map_err(|err| err.into_crate_error())
        });
        if self.exit_state.borrow().exited {
            self.clear_timer_roots();
            self.clear_rejection_roots();
            return Ok(HostValue::Undefined);
        }
        match val_res {
            Ok(host_val) => {
                self.report_unhandled_rejections(label.to_owned())?;
                Ok(host_val)
            }
            Err(err) => {
                self.cleanup_after_error();
                Err(err)
            }
        }
    }

    fn call_persistent_function_sync(
        &self,
        label: &str,
        func_root: &Persistent<Function<'static>>,
        args: Vec<HostValue>,
    ) -> Result<HostValue, Error> {
        let step = match self.invoke_persistent_function(label, func_root, args) {
            Ok(step) => step,
            Err(err) => {
                if self.exit_state.borrow().exited {
                    self.clear_timer_roots();
                    self.clear_rejection_roots();
                    return Ok(HostValue::Undefined);
                }
                self.cleanup_after_error();
                return Err(err);
            }
        };
        if self.exit_state.borrow().exited {
            self.clear_timer_roots();
            self.clear_rejection_roots();
            return Ok(HostValue::Undefined);
        }
        match step {
            Ok(host_val) => {
                self.finish_evaluation(label.to_owned(), Ok(()))?;
                Ok(host_val)
            }
            Err(promise_root) => {
                let mut jobs = 0;
                let val_root = match self.drive_promise_root_sync(
                    label,
                    promise_root,
                    "exported or callback Promise could not settle",
                    false,
                    &mut jobs,
                ) {
                    Ok(root) => root,
                    Err(err) => {
                        if self.exit_state.borrow().exited {
                            self.clear_timer_roots();
                            self.clear_rejection_roots();
                            return Ok(HostValue::Undefined);
                        }
                        self.cleanup_after_error();
                        return Err(err);
                    }
                };
                self.finalize_call_value(label, val_root, &mut jobs)
            }
        }
    }

    async fn call_persistent_function_async(
        &self,
        label: &str,
        func_root: &Persistent<Function<'static>>,
        args: Vec<HostValue>,
    ) -> Result<HostValue, Error> {
        let step = match self.invoke_persistent_function(label, func_root, args) {
            Ok(step) => step,
            Err(err) => {
                if self.exit_state.borrow().exited {
                    self.clear_timer_roots();
                    self.clear_rejection_roots();
                    return Ok(HostValue::Undefined);
                }
                self.cleanup_after_error();
                return Err(err);
            }
        };
        if self.exit_state.borrow().exited {
            self.clear_timer_roots();
            self.clear_rejection_roots();
            return Ok(HostValue::Undefined);
        }
        match step {
            Ok(host_val) => {
                self.finish_evaluation(label.to_owned(), Ok(()))?;
                Ok(host_val)
            }
            Err(promise_root) => {
                let mut jobs = 0;
                let val_root = match self
                    .drive_promise_root_async(
                        label,
                        promise_root,
                        "exported or callback Promise could not settle",
                        false,
                        &mut jobs,
                    )
                    .await
                {
                    Ok(root) => root,
                    Err(err) => {
                        if self.exit_state.borrow().exited {
                            self.clear_timer_roots();
                            self.clear_rejection_roots();
                            return Ok(HostValue::Undefined);
                        }
                        self.cleanup_after_error();
                        return Err(err);
                    }
                };
                self.finalize_call_value(label, val_root, &mut jobs)
            }
        }
    }

    /// Runs the tests registered with `vael:test` and returns their cumulative report.
    ///
    /// Calling inside an active Tokio runtime (when `tokio-reactor` is enabled)
    /// returns [`Error::BlockingInAsyncContext`]; use
    /// [`Runtime::run_tests_async`] there.
    pub fn run_tests(&mut self) -> Result<TestReport, Error> {
        self.check_ready_for_tests()?;
        self.check_not_in_tokio()?;
        #[cfg(not(feature = "vael-test"))]
        {
            Err(Error::TestRunner(
                "the `vael-test` feature is not enabled in this build".to_string(),
            ))
        }
        #[cfg(feature = "vael-test")]
        {
            let promise_root = self.start_test_runner()?;
            let result = match self.drive_promise_root_sync(
                "<vaeljs:test>",
                promise_root,
                "test runner did not settle; a test returned a Promise that never resolved",
                false,
                &mut 0,
            ) {
                Ok(val_root) => self.finish_test_runner(val_root),
                Err(error) => Err(match error {
                    Error::Module { message, .. } => Error::TestRunner(message),
                    Error::NonConvergingJobs { jobs, .. } => Error::TestRunner(format!(
                        "test runner did not settle after {jobs} queued jobs (budget {TEST_JOB_BUDGET}); a test may be queuing work without settling"
                    )),
                    other => other,
                }),
            };
            self.clear_timer_roots();
            self.clear_rejection_roots();
            self.latch_oom(result)
        }
    }

    /// Asynchronous counterpart of [`Runtime::run_tests`].
    pub async fn run_tests_async(&mut self) -> Result<TestReport, Error> {
        self.check_ready_for_tests()?;
        #[cfg(not(feature = "vael-test"))]
        {
            Err(Error::TestRunner(
                "the `vael-test` feature is not enabled in this build".to_string(),
            ))
        }
        #[cfg(feature = "vael-test")]
        {
            let promise_root = self.start_test_runner()?;
            let result = match self
                .drive_promise_root_async(
                    "<vaeljs:test>",
                    promise_root,
                    "test runner did not settle; a test returned a Promise that never resolved",
                    false,
                    &mut 0,
                )
                .await
            {
                Ok(val_root) => self.finish_test_runner(val_root),
                Err(error) => Err(match error {
                    Error::Module { message, .. } => Error::TestRunner(message),
                    Error::NonConvergingJobs { jobs, .. } => Error::TestRunner(format!(
                        "test runner did not settle after {jobs} queued jobs (budget {TEST_JOB_BUDGET}); a test may be queuing work without settling"
                    )),
                    other => other,
                }),
            };
            self.clear_timer_roots();
            self.clear_rejection_roots();
            self.latch_oom(result)
        }
    }

    #[cfg(feature = "vael-test")]
    fn start_test_runner(&self) -> Result<Persistent<Promise<'static>>, Error> {
        const TEST_RUN_SCRIPT: &str =
            r#"Vael.getBuiltInModule("vael:test").run({ throwOnFailure: false, settle: true })"#;
        let filtered = self
            .test_filter
            .as_deref()
            .map(|filter| {
                format!(
                    r#"Vael.getBuiltInModule("vael:test").run({{ throwOnFailure: false, settle: true, filter: {} }})"#,
                    js_string_literal(filter)
                )
            });
        let script = filtered.as_deref().unwrap_or(TEST_RUN_SCRIPT);
        #[cfg(feature = "remote")]
        let redactions = self.redactions.as_ref();
        self.ctx().with(|ctx| {
            let value: Value<'_> = ctx.eval(script).map_err(|error| {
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
            Ok(Persistent::save(&ctx, promise))
        })
    }

    #[cfg(feature = "vael-test")]
    fn finish_test_runner(
        &self,
        val_root: Persistent<Value<'static>>,
    ) -> Result<TestReport, Error> {
        #[cfg(feature = "remote")]
        let redactions = self.redactions.as_ref();
        self.ctx().with(|ctx| {
            if let Err(error) = flush_unhandled_rejections(&ctx, &self.rejections) {
                return Err(Error::TestRunner(caught_message(
                    &ctx,
                    error,
                    #[cfg(feature = "remote")]
                    redactions,
                )));
            }
            let report_value = val_root.restore(&ctx).map_err(|error| {
                Error::TestRunner(caught_message(
                    &ctx,
                    error,
                    #[cfg(feature = "remote")]
                    redactions,
                ))
            })?;
            read_test_report(&ctx, report_value)
        })
    }

    /// Binds the worker's cooperative interrupt token after construction.
    ///
    /// The lower-level [`crate::worker_threads::spawn_runtime`] builder lets an
    /// embedder construct the runtime, so it cannot pass the token through
    /// [`RuntimeOptions`]; this installs it into the same slot the interrupt
    /// handler already reads.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    pub(crate) fn bind_worker_termination(
        &mut self,
        signal: Arc<crate::worker_threads::WorkerWakeSignal>,
    ) {
        self.reactor
            .borrow()
            .set_termination_flag(Arc::clone(signal.flag()));
        signal.attach_reactor_wake(self.reactor.borrow().wake_handle());
        *self.worker_termination.borrow_mut() = Some(signal);
    }

    fn drive_promise_root_sync(
        &self,
        module: &str,
        promise_root: Persistent<Promise<'static>>,
        unsettled_message: &str,
        drain_trailing: bool,
        jobs: &mut usize,
    ) -> Result<Persistent<Value<'static>>, Error> {
        #[cfg(feature = "remote")]
        let redactions = self.redactions.as_ref();
        let memory_limited = self.memory_limit.is_some();
        let mut settled_output: Option<Persistent<Value<'static>>> = None;
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let termination_flag = self
            .worker_termination
            .borrow()
            .as_ref()
            .map(|signal| Arc::clone(signal.flag()));
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let termination = termination_flag.as_deref();
        #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
        let termination = None;
        self.ctx().with(|ctx| {
            match step_drive_promise(
                &ctx,
                module,
                &promise_root,
                unsettled_message,
                drain_trailing,
                true,
                jobs,
                &mut settled_output,
                &self.exit_state,
                termination,
                &self.reactor,
                memory_limited,
                &self.oom_flag,
                &self.interrupted,
                #[cfg(feature = "vael-test")]
                &self.rejections,
                #[cfg(feature = "remote")]
                redactions,
                None,
                false,
                None,
            )? {
                DriveStep::Ready(val) => Ok(val),
                DriveStep::Wait => {
                    unreachable!("wait_in_place=true handles all parks synchronously")
                }
            }
        })
    }

    async fn drive_promise_root_async(
        &self,
        module: &str,
        promise_root: Persistent<Promise<'static>>,
        unsettled_message: &str,
        drain_trailing: bool,
        jobs: &mut usize,
    ) -> Result<Persistent<Value<'static>>, Error> {
        #[cfg(feature = "remote")]
        let redactions = self.redactions.as_ref();
        let memory_limited = self.memory_limit.is_some();
        let mut settled_output: Option<Persistent<Value<'static>>> = None;
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let termination_flag = self
            .worker_termination
            .borrow()
            .as_ref()
            .map(|signal| Arc::clone(signal.flag()));
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        let termination = termination_flag.as_deref();
        #[cfg(not(all(feature = "node-compat", not(target_arch = "wasm32"))))]
        let termination = None;
        let wait_in_place = !cfg!(all(feature = "tokio-reactor", not(target_arch = "wasm32")));
        loop {
            let step = self.ctx().with(|ctx| {
                step_drive_promise(
                    &ctx,
                    module,
                    &promise_root,
                    unsettled_message,
                    drain_trailing,
                    wait_in_place,
                    jobs,
                    &mut settled_output,
                    &self.exit_state,
                    termination,
                    &self.reactor,
                    memory_limited,
                    &self.oom_flag,
                    &self.interrupted,
                    #[cfg(feature = "vael-test")]
                    &self.rejections,
                    #[cfg(feature = "remote")]
                    redactions,
                    None,
                    false,
                    None,
                )
            })?;
            match step {
                DriveStep::Ready(val) => return Ok(val),
                DriveStep::Wait => {
                    #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
                    {
                        let notify = self.reactor.borrow().tokio_notify();
                        let notified = notify.notified();
                        if !self.reactor.borrow().completions_is_empty()
                            || termination.is_some_and(|flag| flag.load(Ordering::Acquire))
                            || self.reactor.borrow().completions_is_cancelled()
                        {
                            continue;
                        }
                        let wait_dur = self
                            .reactor
                            .borrow_mut()
                            .next_wait_duration(std::time::Duration::from_millis(50));
                        if wait_dur.is_zero() {
                            tokio::task::yield_now().await;
                        } else {
                            let _ = tokio::time::timeout(wait_dur, notified).await;
                        }
                    }
                }
            }
        }
    }

    /// Releases every retained promise and reason while the context is alive.
    fn clear_rejection_roots(&self) {
        self.ctx().with(|_ctx| self.rejections.borrow_mut().clear());
    }

    /// Releases every retained timer, promise, stream, and worker root while
    /// the context is alive.
    fn clear_timer_roots(&self) {
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        self.stop_node_network();
        self.ctx().with(|_ctx| {
            // Drain live FreeBSD abort subscriptions BEFORE the
            // reactor roots are cleared: reset must invoke every
            // parked JS unsubscribe, not just drop the handles.
            #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
            crate::platform_os::freebsd::drain_freebsd_unsubscribes(&_ctx);
            self.reactor.borrow_mut().clear_roots_between_runs();
        });
    }

    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    fn stop_node_network(&self) {
        let network = self.reactor.borrow_mut().net.take();
        if let Some(network) = network {
            network.shutdown();
        }
        #[cfg(feature = "node-quic")]
        self.reactor.borrow_mut().quic.clear();
    }

    /// Turns rejections still unhandled after the drain into one error.
    fn report_unhandled_rejections(&self, module: String) -> Result<(), Error> {
        #[cfg(feature = "node-compat")]
        {
            let rejections = self.rejections.clone();
            self.ctx().with(|ctx| {
                lite_dispatch_unhandled_pending(&ctx, &rejections);
            });
        }
        let (unhandled, overflow, _events) = self.rejections.borrow_mut().take();
        if unhandled.is_empty() && !overflow {
            return Ok(());
        }
        // Overflow is a structured failure, not an extra exact rejection.
        let count = unhandled.len();
        #[cfg(feature = "remote")]
        let redactions = self.redactions.as_ref();
        let details = self.ctx().with(move |ctx| {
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
            let mut details = details;
            if overflow {
                if !details.is_empty() {
                    details.push('\n');
                }
                details
                    .push_str("unhandled rejection tracking overflowed; exact count unavailable");
            }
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
        // Terminate and join every worker in this runtime's tree before the
        // QuickJS context and host state go away.
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        if let Some(host) = &self.worker_host {
            host.shutdown();
        }
        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        self.stop_node_network();
        #[cfg(all(feature = "vael-otel", not(target_arch = "wasm32")))]
        if let Some(context) = &self.context {
            context.with(|ctx| crate::otel::shutdown_runtime(&ctx));
        }
        // Clear all Persistent roots and cancel/abort background work while the
        // QuickJS Context and Runtime are still alive.
        #[cfg(all(feature = "vael-freebsd", not(target_arch = "wasm32")))]
        if let Some(context) = &self.context {
            context.with(|ctx| {
                crate::platform_os::freebsd::drain_freebsd_unsubscribes(&ctx);
            });
        }
        self.reactor.borrow_mut().shutdown_and_clear();
        #[cfg(feature = "vael-fs")]
        if let Some(context) = &self.context {
            context.with(|ctx| {
                if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
                    state.fs_state.close_all();
                }
            });
        }
        self.callbacks.clear();
        self.loaded_namespaces.clear();
        self.rejections.borrow_mut().clear();
        #[cfg(feature = "node-compat")]
        {
            self.exit_state.borrow_mut().node_test_entry_done = None;
        }

        #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
        let _tokio_handle = self.reactor.borrow().existing_tokio_handle();
        #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
        let _tokio_guard = _tokio_handle.as_ref().map(|handle| handle.enter());

        // Keep the per-runtime budget table alive until QuickJS has finished
        // finalizing all ArrayBuffers, then release any orphaned entries.
        #[cfg(feature = "vael-exec")]
        let exec_buffers = self.context.as_ref().and_then(|context| {
            context.with(|ctx| {
                ctx.userdata::<crate::vael::VaelState>()
                    .map(|state| Arc::clone(&state.exec_buffers))
            })
        });

        if let Some(ctx) = &self.context {
            ctx.with(|ctx| {
                #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
                if let Some(vm) = self.vm.as_ref() {
                    vm.clear();
                }
                #[cfg(all(feature = "vael-os", not(target_arch = "wasm32")))]
                if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
                    state.os_signal_listeners.borrow_mut().clear();
                }
                #[cfg(all(feature = "vael-db", not(target_arch = "wasm32")))]
                if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
                    state.db_state.borrow_mut().clear();
                }
                #[cfg(all(feature = "vael-win32", not(target_arch = "wasm32")))]
                if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
                    state.win32_reg_keys.borrow_mut().clear();
                }
                #[cfg(feature = "vael-html")]
                if let Some(state) = ctx.userdata::<crate::vael::VaelState>() {
                    *state.html_store.borrow_mut() = vaeljs_std::html::HtmlStore::new();
                }
                let _ = ctx.remove_userdata::<crate::host_bridge::HostBridgeUserdata>();
                let _ = ctx.remove_userdata::<crate::vael::VaelState>();
            });
        }

        #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
        drop(self.vm.take());
        drop(self.context.take());
        drop(self._runtime.take());

        #[cfg(feature = "vael-exec")]
        if let Some(table) = exec_buffers {
            table
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clear();
        }

        #[cfg(all(feature = "tokio-reactor", not(target_arch = "wasm32")))]
        if let Some(rt) = self.reactor.borrow_mut().take_lazy_tokio() {
            rt.shutdown_background();
        }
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

/// Quotes `value` as a JavaScript string literal for host-generated scripts.
#[cfg(feature = "vael-test")]
fn js_string_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' || c == '\u{2028}' || c == '\u{2029}' => {
                out.push_str(&format!("\\u{:04X}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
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
    let (pending, overflow, _events) = rejections.borrow_mut().take();
    for rejection in pending {
        let promise = rejection.promise.clone().restore(ctx)?;
        let reason = rejection.reason.clone().restore(ctx)?;
        let _ = handler.call::<_, Value<'js>>((promise, reason, 1, false));
        clear_pending_exception(ctx);
    }
    if overflow {
        let reason = rquickjs::String::from_str(
            ctx.clone(),
            "unhandled rejection tracking overflowed; exact count unavailable",
        )?
        .into_value();
        let _ = handler.call::<_, Value<'js>>((Value::new_undefined(ctx.clone()), reason, 0, true));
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
    let skipped = read_u32("skipped")?;
    let unhandled = read_u32("unhandled")?;
    let unhandled_overflow = object
        .get::<_, Value<'_>>("unhandledOverflow")
        .ok()
        .map(|field| {
            if let Some(int) = field.as_int() {
                u32::try_from(int).unwrap_or(2)
            } else if let Some(float) = field.as_float()
                && float.is_finite()
                && float >= 0.0
                && float.fract() == 0.0
            {
                float as u32
            } else {
                2
            }
        })
        .unwrap_or(0);
    let unsettled = read_u32("unsettled")?;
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

/// Installs a V8-compatible `Error.prepareStackTrace` / `CallSite` shim.
///
/// QuickJS formats stacks eagerly, but packages such as `depd` install a hook
/// only for the duration of a stack read. Keep the hook lazy and leave the
/// intrinsic getter available to the confined `createRequire` caller walk,
/// which takes its own reference before this replacement.
fn install_prepare_stack_trace<'js>(
    ctx: &Ctx<'js>,
    native_prepare: Value<'js>,
) -> rquickjs::Result<()> {
    let install: Function = ctx.eval(PREPARE_STACK_TRACE_SHIM)?;
    install.call((native_prepare,))
}

fn prepare_stack_trace_descriptor<'js>(ctx: &Ctx<'js>) -> rquickjs::Result<Value<'js>> {
    // Confined CommonJS removes the native accessors so guest assignment
    // cannot write the engine's hidden formatting slot after bootstrap.
    ctx.eval(r#"Object.getOwnPropertyDescriptor(Error, "prepareStackTrace")"#)
}

const PREPARE_STACK_TRACE_SHIM: &str = r#"(function (prepDesc) {
  var currentPrep = Object.getOwnPropertyDescriptor(Error, "prepareStackTrace");
  var desc = Object.getOwnPropertyDescriptor(Error.prototype, "stack");
  var capture = Object.getOwnPropertyDescriptor(Error, "captureStackTrace");
  // Only adapt the pinned QuickJS intrinsics, not custom descriptors.
  if (!desc || typeof desc.get !== "function" || !prepDesc || !prepDesc.configurable ||
      typeof prepDesc.get !== "function" || typeof prepDesc.set !== "function" ||
      (currentPrep && (!currentPrep.configurable || currentPrep.get !== prepDesc.get ||
        currentPrep.set !== prepDesc.set)) ||
      !capture || !capture.configurable || typeof capture.value !== "function" ||
      !/^function captureStackTrace\(\)\s*\{\s*\[native code\]\s*\}$/.test(
        Function.prototype.toString.call(capture.value)) ||
      Reflect.apply(prepDesc.get, Error, []) !== undefined) return;
  delete Error.prepareStackTrace;
  var original = desc.get;
  var preparing = false;
  function isDigits(text) {
    if (!text || text.length === 0) return false;
    for (var i = 0; i < text.length; i++) {
      var code = text.charCodeAt(i);
      if (code < 48 || code > 57) return false;
    }
    return true;
  }
  function splitLineCol(location) {
    var file = location;
    var line = 0;
    var column = 0;
    var colSep = file.lastIndexOf(":");
    if (colSep > 0 && isDigits(file.slice(colSep + 1))) {
      column = +file.slice(colSep + 1);
      file = file.slice(0, colSep);
      var lineSep = file.lastIndexOf(":");
      if (lineSep > 1 && file.charAt(lineSep - 1) !== "/" && isDigits(file.slice(lineSep + 1))) {
        line = +file.slice(lineSep + 1);
        file = file.slice(0, lineSep);
      }
    }
    return { file: file, line: line, column: column, location: location };
  }
  function makeSite(rest) {
    var fn = "";
    var loc = rest;
    var open = rest.lastIndexOf("(");
    var close = rest.lastIndexOf(")");
    if (open !== -1 && close > open) {
      fn = rest.slice(0, open).trim();
      loc = rest.slice(open + 1, close).trim();
    }
    var parts = splitLineCol(loc);
    var file = parts.file;
    var evalFrame = file === "<input>" || file === "<eval>" || file === "eval" || file === "<anonymous>";
    var native = file === "native" || file === "<native>" || fn === "native";
    return {
      getFileName: function () { return file || null; },
      getScriptNameOrSourceURL: function () { return file || null; },
      getLineNumber: function () { return parts.line || null; },
      getColumnNumber: function () { return parts.column || null; },
      getFunctionName: function () { return fn || null; },
      getTypeName: function () { return null; },
      getMethodName: function () { return null; },
      getThis: function () { return undefined; },
      getFunction: function () { return undefined; },
      getEvalOrigin: function () { return evalFrame ? file : undefined; },
      isToplevel: function () { return !fn; },
      isEval: function () { return evalFrame; },
      isNative: function () { return native; },
      isConstructor: function () { return false; },
      isAsync: function () { return false; },
      isPromiseAll: function () { return false; },
      getPromiseIndex: function () { return null; },
      toString: function () { return "at " + (fn ? fn + " (" + loc + ")" : loc); }
    };
  }
  function parseSites(stack) {
    if (typeof stack !== "string") return [];
    var lines = stack.split("\n");
    var sites = [];
    for (var i = 0; i < lines.length; i++) {
      var line = lines[i].replace(/^\s+/, "");
      if (line.indexOf("at ") !== 0) continue;
      sites.push(makeSite(line.slice(3).replace(/^\s+/, "")));
    }
    return sites;
  }
  function stackGet() {
    if (preparing) return original.call(this);
    preparing = true;
    var raw;
    try {
      raw = original.call(this);
      var hook = Error.prepareStackTrace;
      if (typeof hook !== "function") return raw;
      return hook.call(Error, this, parseSites(typeof raw === "string" ? raw : ""));
    } catch (err) {
      return raw === undefined ? original.call(this) : raw;
    } finally {
      preparing = false;
    }
  }
  Object.defineProperty(Error.prototype, "stack", { get: stackGet });

  var nativeCapture = capture.value;
  var getOwnPropertyDescriptor = Object.getOwnPropertyDescriptor;
  var hasOwn = Object.hasOwn;
  var defineProperty = Object.defineProperty;
  var create = Object.create;
  var apply = Reflect.apply;
  var floor = Math.floor;
  var min = Math.min;
  var errorToString = Error.prototype.toString;
  var errorConstructor = Error;

  // Native capture resolves constructorOpt by identity and gives us structured
  // frames. Collect only their formatted locations: the guest hook runs later
  // and gets the target and the same CallSite interface as ordinary errors.
  function captureFrames(frames, limit) {
    // QuickJS falls back to the untrimmed stack when the filter isn't found.
    // In that case our wrapper is still the first frame; V8 returns no frames.
    if (frames.length && frames[0].getFunction() === captureStackTrace) return "";
    var count = typeof limit === "number" ? min(frames.length, floor(limit)) : frames.length;
    var raw = "";
    for (var i = 0; i < count; i++) {
      var frame = frames[i];
      var name = frame.getFunctionName() || "<anonymous>";
      var file = frame.getFileName() || "native";
      var line = frame.getLineNumber();
      var column = frame.getColumnNumber();
      raw += "\n    at " + name + " (" + file +
        (line === null ? "" : ":" + line + ":" + column) + ")";
    }
    return raw;
  }
  function captureStackTrace(target, constructorOpt) {
    if (target === null || (typeof target !== "object" && typeof target !== "function")) {
      throw new TypeError("The target object must be an object or function");
    }
    // QuickJS already consumes its native accessor's limit. Confined CommonJS
    // replaces the accessor with a data property to protect the private caller
    // walk. Honor that public limit here without writing the private slot.
    var limitDesc = getOwnPropertyDescriptor(errorConstructor, "stackTraceLimit");
    var limit = limitDesc && hasOwn(limitDesc, "value") ? limitDesc.value : undefined;
    var helper = create(null);
    var previous = apply(prepDesc.get, errorConstructor, []);
    apply(prepDesc.set, errorConstructor, [function (_helper, frames) {
      return captureFrames(frames, limit);
    }]);
    try {
      nativeCapture(helper, typeof constructorOpt === "function" ? constructorOpt : captureStackTrace);
    } finally {
      apply(prepDesc.set, errorConstructor, [previous]);
    }
    var raw = typeof helper.stack === "string" ? helper.stack : "";
    var computed;
    var hasComputed = false;
    function compute() {
      if (hasComputed) return computed;
      if (preparing) return raw;
      preparing = true;
      try {
        var hook = errorConstructor.prepareStackTrace;
        computed = typeof hook === "function"
          ? apply(hook, errorConstructor, [target, parseSites(raw)])
          : apply(errorToString, target, []) + raw;
        hasComputed = true;
      } finally {
        preparing = false;
      }
      return computed;
    }
    defineProperty(target, "stack", {
      configurable: true,
      enumerable: false,
      get: compute,
      set: function (value) {
        computed = value;
        hasComputed = true;
      }
    });
  }
  defineProperty(errorConstructor, "captureStackTrace", { value: captureStackTrace });
})"#;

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

const UNSETTLED_MODULE: &str =
    "top-level await could not settle; pending work remains without an active async driver";

fn entry_display_name(name: &str) -> String {
    #[cfg(feature = "remote")]
    {
        display_module_identity(name)
    }
    #[cfg(not(feature = "remote"))]
    {
        name.to_owned()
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

fn is_oom_message(message: &str) -> bool {
    matches!(
        message.lines().next(),
        Some("InternalError: out of memory" | "Error: out of memory" | "out of memory")
    )
}

fn map_module_error(
    ctx: &Ctx<'_>,
    module: &str,
    error: rquickjs::Error,
    memory_limited: bool,
    oom_flag: &AtomicBool,
    #[cfg(feature = "remote")] redactions: Option<&Redactions>,
) -> Error {
    if oom_flag.load(Ordering::Acquire)
        || (memory_limited && matches!(error, rquickjs::Error::Allocation))
    {
        clear_pending_exception(ctx);
        return Error::MemoryLimitExceeded;
    }
    let message = caught_message(
        ctx,
        error,
        #[cfg(feature = "remote")]
        redactions,
    );
    if memory_limited && is_oom_message(&message) {
        return Error::MemoryLimitExceeded;
    }
    Error::Module {
        module: module.to_owned(),
        message,
    }
}

fn step_job(
    ctx: &Ctx<'_>,
    module: &str,
    jobs: &mut usize,
    exempt_empty_checkpoints: &mut usize,
    memory_limited: bool,
    oom_flag: &AtomicBool,
    #[cfg(feature = "remote")] redactions: Option<&Redactions>,
) -> Result<(), Error> {
    let budget = if module == "<vaeljs:test>" {
        TEST_JOB_BUDGET
    } else {
        JOB_BUDGET
    };
    if *jobs >= budget {
        return Err(Error::NonConvergingJobs {
            module: module.to_owned(),
            jobs: *jobs,
        });
    }
    #[cfg(feature = "node-compat")]
    let checkpoints_before = ctx
        .userdata::<NextTickCheckpointEmptyRuns>()
        .map_or(0, |counter| counter.0.get());
    match execute_job(
        ctx,
        #[cfg(feature = "remote")]
        redactions,
    ) {
        JobStep::Ran => {
            // A strictly zero-work nextTick checkpoint job (see
            // `NextTickCheckpointEmptyRuns`) ran no user callbacks and is
            // infrastructure, not guest work: exempt it, but only up to
            // `MAX_EXEMPT_EMPTY_CHECKPOINTS` per drain/turn. A checkpoint
            // that ran any user callback never bumps the empty counter, so
            // it is always charged; once the exemption cap is spent, even
            // empty checkpoints are charged too.
            #[cfg(feature = "node-compat")]
            let is_empty_checkpoint = ctx
                .userdata::<NextTickCheckpointEmptyRuns>()
                .is_some_and(|counter| counter.0.get() > checkpoints_before);
            #[cfg(not(feature = "node-compat"))]
            let is_empty_checkpoint = false;
            let exempt =
                is_empty_checkpoint && *exempt_empty_checkpoints < MAX_EXEMPT_EMPTY_CHECKPOINTS;
            if exempt {
                *exempt_empty_checkpoints += 1;
            } else {
                *jobs += 1;
            }
            if oom_flag.load(Ordering::Acquire) {
                return Err(Error::MemoryLimitExceeded);
            }
            Ok(())
        }
        JobStep::Threw(message) => {
            // A throwing job is guest work and is always charged, exactly
            // like a successful one: it is never an exempt empty checkpoint
            // (that counter only bumps on a zero-work `Ran` job). Without
            // this charge, a throwing `queueMicrotask`/`process.nextTick`
            // loop whose throws are swallowed by an `uncaughtException`
            // listener would run forever with `*jobs` stuck below budget.
            *jobs += 1;
            if oom_flag.load(Ordering::Acquire) || (memory_limited && is_oom_message(&message)) {
                return Err(Error::MemoryLimitExceeded);
            }
            if *jobs > budget {
                // Over budget: `NonConvergingJobs` is not a
                // `Module` "uncaught exception in queued job" error, so
                // `lite_try_uncaught_job_error` cannot swallow it into an
                // `uncaughtException` listener. At exactly `budget` the
                // throw below still surfaces as the JS error, and if the
                // handler swallows it with more work pending, the guard at
                // the top of the next `step_job` fires before another job
                // runs — preserving "exactly the budget succeeds when the
                // queue empties" while keeping the loop bounded.
                return Err(Error::NonConvergingJobs {
                    module: module.to_owned(),
                    jobs: *jobs,
                });
            }
            Err(Error::Module {
                module: module.to_owned(),
                message: format!("uncaught exception in queued job: {message}"),
            })
        }
        JobStep::Empty => Err(Error::Module {
            module: module.to_owned(),
            message: "job queue reported pending work but no job ran".to_string(),
        }),
    }
}

enum DriveStep {
    Ready(Persistent<Value<'static>>),
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Wait,
}

/// Dispatches a pending QuickJS exception (if any) to the JS
/// `uncaughtException` listeners. Returns `true` when handled.
#[cfg(feature = "node-compat")]
fn lite_try_uncaught_pending(ctx: &Ctx<'_>) -> bool {
    if !ctx.has_exception() {
        return false;
    }
    let exc = ctx.catch();
    if crate::node_compat::dispatch_process_uncaught(ctx, exc.clone()) {
        true
    } else {
        // Restore the pending exception so fatal-path formatting is
        // unchanged, preserving non-Error thrown values (strings, numbers,
        // plain objects) that `into_exception()` would silently discard.
        let _ = ctx.throw(exc);
        false
    }
}

/// Reconstructs an `Error` from a formatted job-throw message and
/// dispatches it to the JS `uncaughtException` listeners.
#[cfg(feature = "node-compat")]
fn lite_try_uncaught_message(ctx: &Ctx<'_>, message: &str) -> bool {
    let thrown = Err::<(), rquickjs::Error>(rquickjs::Exception::throw_message(ctx, message));
    let value = match thrown.catch(ctx) {
        Err(CaughtError::Exception(exc)) => exc.into_value(),
        Err(CaughtError::Value(value)) => value,
        _ => return false,
    };
    crate::node_compat::dispatch_process_uncaught(ctx, value)
}

/// Intercepts `uncaught exception in queued job: ...` errors from
/// `step_job` and offers them to `uncaughtException` listeners.
#[cfg(feature = "node-compat")]
fn lite_try_uncaught_job_error(ctx: &Ctx<'_>, err: &Error) -> bool {
    if let Error::Module { message, .. } = err
        && let Some(rest) = message.strip_prefix("uncaught exception in queued job: ")
    {
        return lite_try_uncaught_message(ctx, rest);
    }
    false
}

/// Offers every retained unhandled rejection to the JS
/// `unhandledRejection` listeners, keeping unhandled entries (and the
/// overflow flag) for the existing test-handler/report paths.
#[cfg(feature = "node-compat")]
fn lite_dispatch_unhandled_pending(
    ctx: &Ctx<'_>,
    rejections: &Rc<RefCell<RejectionState>>,
) -> bool {
    let (pending, overflow, events) = rejections.borrow_mut().take();
    if pending.is_empty() {
        let mut state = rejections.borrow_mut();
        state.unhandled_overflow = overflow;
        state.overflow_events = events;
        return false;
    }
    let mut handled_any = false;
    let mut remaining: Vec<(usize, RetainedRejection)> = Vec::new();
    for entry in pending {
        let promise_value = entry.promise.clone().restore(ctx);
        let reason_value = entry.reason.clone().restore(ctx);
        let handled = match (&promise_value, &reason_value) {
            (Ok(promise), Ok(reason)) => {
                crate::node_compat::dispatch_process_unhandled(ctx, reason.clone(), promise.clone())
            }
            _ => false,
        };
        clear_pending_exception(ctx);
        if handled {
            handled_any = true;
        } else if let Ok(promise) = &promise_value {
            remaining.push((promise_identity(promise), entry));
        }
    }
    {
        let mut state = rejections.borrow_mut();
        for (key, entry) in remaining {
            state.unhandled.entry(key).or_insert(entry);
        }
        state.unhandled_overflow = overflow;
        state.overflow_events = events;
    }
    handled_any
}

#[allow(clippy::too_many_arguments)]
fn step_drive_promise<'js>(
    ctx: &Ctx<'js>,
    module: &str,
    promise_root: &Persistent<Promise<'static>>,
    unsettled_message: &str,
    drain_trailing: bool,
    wait_in_place: bool,
    jobs: &mut usize,
    settled_output: &mut Option<Persistent<Value<'static>>>,
    exit_state: &Rc<RefCell<ProcessExitState>>,
    termination: Option<&AtomicBool>,
    reactor: &Rc<RefCell<crate::reactor::HostReactor>>,
    memory_limited: bool,
    oom_flag: &AtomicBool,
    interrupted: &Cell<bool>,
    #[cfg(feature = "vael-test")] rejections: &Rc<RefCell<RejectionState>>,
    #[cfg(feature = "remote")] redactions: Option<&Redactions>,
    repl_cancel: Option<&AtomicBool>,
    repl_interactive_idle: bool,
    repl_trailing_budget: Option<std::time::Duration>,
) -> Result<DriveStep, Error> {
    #[cfg(target_arch = "wasm32")]
    let _ = (reactor, wait_in_place);
    #[cfg(target_arch = "wasm32")]
    let _ = (repl_cancel, repl_interactive_idle, repl_trailing_budget);
    // Bounded count of exempted zero-work nextTick checkpoints for the
    // current turn; reset wherever `jobs` resets for a fresh async turn.
    let mut exempt_empty_checkpoints = 0usize;
    #[cfg(not(target_arch = "wasm32"))]
    let mut repl_trailing_deadline: Option<std::time::Instant> = None;
    let promise = promise_root.clone().restore(ctx).map_err(|error| {
        map_module_error(
            ctx,
            module,
            error,
            memory_limited,
            oom_flag,
            #[cfg(feature = "remote")]
            redactions,
        )
    })?;

    loop {
        if oom_flag.load(Ordering::Acquire) {
            clear_pending_exception(ctx);
            return Err(Error::MemoryLimitExceeded);
        }
        if interrupted.get() || repl_cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            clear_pending_exception(ctx);
            return Err(Error::Module {
                module: module.to_owned(),
                message: "InternalError: interrupted".to_owned(),
            });
        }
        // QuickJS can leave an exception on the context instead of rejecting
        // the module's promise when starting an async module fails.
        if ctx.has_exception() {
            return Err(map_module_error(
                ctx,
                module,
                rquickjs::Error::Exception,
                memory_limited,
                oom_flag,
                #[cfg(feature = "remote")]
                redactions,
            ));
        }
        if settled_output.is_none()
            && let Some(result) = promise.result::<Value<'js>>()
        {
            let output = match result {
                Ok(value) => value,
                Err(error) => {
                    #[cfg(feature = "node-compat")]
                    let handled_error = lite_try_uncaught_pending(ctx);
                    #[cfg(not(feature = "node-compat"))]
                    let handled_error = false;
                    if handled_error {
                        Value::new_undefined(ctx.clone())
                    } else {
                        return Err(map_module_error(
                            ctx,
                            module,
                            error,
                            memory_limited,
                            oom_flag,
                            #[cfg(feature = "remote")]
                            redactions,
                        ));
                    }
                }
            };
            let saved = Persistent::save(ctx, output);
            if !drain_trailing {
                return Ok(DriveStep::Ready(saved));
            }
            #[cfg(feature = "node-compat")]
            {
                let done = {
                    let mut state = exit_state.borrow_mut();
                    state.node_test_entry_active = false;
                    state.node_test_entry_done.take().filter(|_| !state.exited)
                };
                if let Some(done) = done {
                    done.restore(ctx)
                        .and_then(|done| done.call::<_, ()>(()))
                        .map_err(|error| {
                            map_module_error(
                                ctx,
                                module,
                                error,
                                memory_limited,
                                oom_flag,
                                #[cfg(feature = "remote")]
                                redactions,
                            )
                        })?;
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            if repl_trailing_deadline.is_none()
                && let Some(budget) = repl_trailing_budget
            {
                repl_trailing_deadline = Some(std::time::Instant::now() + budget);
            }
            *settled_output = Some(saved);
        }

        if termination.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            #[cfg(not(target_arch = "wasm32"))]
            reactor.borrow_mut().cancel_all();
            return Err(Error::Module {
                module: module.to_owned(),
                message: "worker terminated".to_string(),
            });
        }

        if exit_state.borrow().exited {
            #[cfg(not(target_arch = "wasm32"))]
            reactor.borrow_mut().cancel_all();
            if let Some(output) = settled_output.take() {
                return Ok(DriveStep::Ready(output));
            }
            return Err(Error::Module {
                module: module.to_owned(),
                message: "process exited".to_string(),
            });
        }

        #[cfg(feature = "node-compat")]
        {
            crate::node_compat::dispatch_pending_process_signals(ctx);
        }
        if is_job_pending(ctx) {
            let job_result = step_job(
                ctx,
                module,
                jobs,
                &mut exempt_empty_checkpoints,
                memory_limited,
                oom_flag,
                #[cfg(feature = "remote")]
                redactions,
            );
            #[cfg(feature = "node-compat")]
            if let Err(err) = &job_result
                && lite_try_uncaught_job_error(ctx, err)
            {
                continue;
            }
            job_result?;
            continue;
        }

        #[cfg(feature = "vael-test")]
        {
            #[cfg(feature = "node-compat")]
            lite_dispatch_unhandled_pending(ctx, rejections);
            flush_unhandled_rejections(ctx, rejections).map_err(|error| {
                map_module_error(
                    ctx,
                    module,
                    error,
                    memory_limited,
                    oom_flag,
                    #[cfg(feature = "remote")]
                    redactions,
                )
            })?;
            if is_job_pending(ctx) {
                continue;
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = reactor.borrow().fire_due_deadline_callbacks();
            let events = reactor.borrow().pop_all_completions();
            if !events.is_empty() {
                for event in events {
                    if exit_state.borrow().exited
                        || repl_cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
                    {
                        if repl_cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                            clear_pending_exception(ctx);
                            return Err(Error::Module {
                                module: module.to_owned(),
                                message: "InternalError: interrupted".to_owned(),
                            });
                        }
                        break;
                    }
                    // Each reactor completion is a fresh asynchronous turn,
                    // so the synchronous job budget resets here and its
                    // microtasks are drained before the next completion is
                    // settled, rather than all completions sharing one turn.
                    *jobs = 0;
                    exempt_empty_checkpoints = 0;
                    match event.kind {
                        crate::reactor::CompletionKind::Resolve(converter) => {
                            let Some(pending) =
                                reactor.borrow_mut().take_pending_promise(event.op_id)
                            else {
                                continue;
                            };
                            *jobs += 1;
                            let outcome = converter(ctx).map_err(|error| {
                                map_module_error(
                                    ctx,
                                    module,
                                    error,
                                    memory_limited,
                                    oom_flag,
                                    #[cfg(feature = "remote")]
                                    redactions,
                                )
                            })?;
                            let (func_root, arg) = match outcome {
                                crate::reactor::JsOutcome::Resolve(val) => (pending.resolve, val),
                                crate::reactor::JsOutcome::Reject(err) => (pending.reject, err),
                            };
                            let func = func_root.restore(ctx).map_err(|error| {
                                map_module_error(
                                    ctx,
                                    module,
                                    error,
                                    memory_limited,
                                    oom_flag,
                                    #[cfg(feature = "remote")]
                                    redactions,
                                )
                            })?;
                            if let Err(error) = func.call::<_, Value<'js>>((arg,))
                                && !exit_state.borrow().exited
                            {
                                #[cfg(feature = "node-compat")]
                                let uncaught_handled = lite_try_uncaught_pending(ctx);
                                #[cfg(not(feature = "node-compat"))]
                                let uncaught_handled = false;
                                if uncaught_handled {
                                    // handled by uncaughtException listeners
                                } else {
                                    let mapped = map_module_error(
                                        ctx,
                                        module,
                                        error,
                                        memory_limited,
                                        oom_flag,
                                        #[cfg(feature = "remote")]
                                        redactions,
                                    );
                                    return Err(match mapped {
                                        Error::Module { module, message } => Error::Module {
                                            module,
                                            message: format!(
                                                "uncaught exception in async completion: {message}"
                                            ),
                                        },
                                        other => other,
                                    });
                                }
                            }
                        }
                        crate::reactor::CompletionKind::Stream(handler) => {
                            let Some(cb_root) = reactor.borrow().get_stream_callback(event.op_id)
                            else {
                                continue;
                            };
                            *jobs += 1;
                            let cb = cb_root.restore(ctx).map_err(|error| {
                                map_module_error(
                                    ctx,
                                    module,
                                    error,
                                    memory_limited,
                                    oom_flag,
                                    #[cfg(feature = "remote")]
                                    redactions,
                                )
                            })?;
                            match handler(ctx, &cb) {
                                Ok(true) => {}
                                Ok(false) => {
                                    let _ = reactor.borrow_mut().cancel_op(event.op_id);
                                }
                                Err(rquickjs::Error::Exception) if ctx.has_exception() => {
                                    let exc = ctx.catch();
                                    #[cfg(feature = "node-compat")]
                                    let stream_handled =
                                        crate::node_compat::dispatch_process_uncaught(
                                            ctx,
                                            exc.clone(),
                                        );
                                    #[cfg(not(feature = "node-compat"))]
                                    let stream_handled = false;
                                    if stream_handled {
                                        // handled by uncaughtException listeners
                                    } else if let Some(pending) =
                                        reactor.borrow_mut().cancel_op(event.op_id)
                                    {
                                        let reject =
                                            pending.reject.restore(ctx).map_err(|error| {
                                                map_module_error(
                                                    ctx,
                                                    module,
                                                    error,
                                                    memory_limited,
                                                    oom_flag,
                                                    #[cfg(feature = "remote")]
                                                    redactions,
                                                )
                                            })?;
                                        let _ = reject.call::<_, Value<'js>>((exc,));
                                    } else if !exit_state.borrow().exited {
                                        let message = rejection_message(
                                            ctx,
                                            &exc,
                                            #[cfg(feature = "remote")]
                                            redactions,
                                        );
                                        return Err(Error::Module {
                                            module: module.to_owned(),
                                            message: format!(
                                                "uncaught exception in stream callback: {message}"
                                            ),
                                        });
                                    }
                                }
                                Err(error) => {
                                    #[cfg(feature = "node-compat")]
                                    let handled_error = lite_try_uncaught_pending(ctx);
                                    #[cfg(not(feature = "node-compat"))]
                                    let handled_error = false;
                                    if !handled_error {
                                        let _ = reactor.borrow_mut().cancel_op(event.op_id);
                                        if !exit_state.borrow().exited {
                                            let mapped = map_module_error(
                                                ctx,
                                                module,
                                                error,
                                                memory_limited,
                                                oom_flag,
                                                #[cfg(feature = "remote")]
                                                redactions,
                                            );
                                            return Err(match mapped {
                                                Error::Module { module, message } => {
                                                    Error::Module {
                                                        module,
                                                        message: format!(
                                                            "uncaught exception in stream callback: {message}"
                                                        ),
                                                    }
                                                }
                                                other => other,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                    while is_job_pending(ctx) {
                        let job_result = step_job(
                            ctx,
                            module,
                            jobs,
                            &mut exempt_empty_checkpoints,
                            memory_limited,
                            oom_flag,
                            #[cfg(feature = "remote")]
                            redactions,
                        );
                        #[cfg(feature = "node-compat")]
                        if let Err(err) = &job_result
                            && lite_try_uncaught_job_error(ctx, err)
                        {
                            break;
                        }
                        job_result?;
                        if exit_state.borrow().exited {
                            break;
                        }
                    }
                }
                continue;
            }
        }

        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        let mut ran_immediate_batch = false;
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        {
            // Snapshot the boundary of the immediates queued at the start of
            // this check phase, then pop one at a time so a callback can cancel
            // later siblings with clearImmediate. Immediates scheduled from
            // inside a callback get larger IDs and wait for the next turn, so
            // the timer phase below still runs.
            let boundary = reactor.borrow().immediate_turn_boundary();
            if let Some(boundary) = boundary {
                loop {
                    let next_immediate = reactor.borrow_mut().pop_next_immediate_up_to(boundary);
                    let Some(callback) = next_immediate else {
                        break;
                    };
                    if exit_state.borrow().exited {
                        break;
                    }
                    ran_immediate_batch = true;
                    // Each immediate callback is a fresh asynchronous turn.
                    *jobs = 1;
                    exempt_empty_checkpoints = 0;
                    let func = callback.restore(ctx).map_err(|error| {
                        map_module_error(
                            ctx,
                            module,
                            error,
                            memory_limited,
                            oom_flag,
                            #[cfg(feature = "remote")]
                            redactions,
                        )
                    })?;
                    if let Err(error) = func.call::<_, Value<'js>>(())
                        && !exit_state.borrow().exited
                    {
                        #[cfg(feature = "node-compat")]
                        let uncaught_handled = lite_try_uncaught_pending(ctx);
                        #[cfg(not(feature = "node-compat"))]
                        let uncaught_handled = false;
                        if !uncaught_handled {
                            let mapped = map_module_error(
                                ctx,
                                module,
                                error,
                                memory_limited,
                                oom_flag,
                                #[cfg(feature = "remote")]
                                redactions,
                            );
                            return Err(match mapped {
                                Error::Module { module, message } => Error::Module {
                                    module,
                                    message: format!(
                                        "uncaught exception in immediate callback: {message}"
                                    ),
                                },
                                other => other,
                            });
                        }
                    }
                    while is_job_pending(ctx) {
                        let job_result = step_job(
                            ctx,
                            module,
                            jobs,
                            &mut exempt_empty_checkpoints,
                            memory_limited,
                            oom_flag,
                            #[cfg(feature = "remote")]
                            redactions,
                        );
                        #[cfg(feature = "node-compat")]
                        if let Err(err) = &job_result
                            && lite_try_uncaught_job_error(ctx, err)
                        {
                            break;
                        }
                        job_result?;
                        if exit_state.borrow().exited {
                            break;
                        }
                    }
                }
            }
        }

        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        {
            let next_callback = reactor
                .borrow_mut()
                .pop_next_due_timer(std::time::Instant::now());
            if let Some(callback) = next_callback {
                // Each due timer callback is a fresh asynchronous turn.
                *jobs = 1;
                exempt_empty_checkpoints = 0;
                let func = callback.restore(ctx).map_err(|error| {
                    map_module_error(
                        ctx,
                        module,
                        error,
                        memory_limited,
                        oom_flag,
                        #[cfg(feature = "remote")]
                        redactions,
                    )
                })?;
                if let Err(error) = func.call::<_, Value<'js>>(())
                    && !exit_state.borrow().exited
                {
                    #[cfg(feature = "node-compat")]
                    let uncaught_handled = lite_try_uncaught_pending(ctx);
                    #[cfg(not(feature = "node-compat"))]
                    let uncaught_handled = false;
                    if !uncaught_handled {
                        let mapped = map_module_error(
                            ctx,
                            module,
                            error,
                            memory_limited,
                            oom_flag,
                            #[cfg(feature = "remote")]
                            redactions,
                        );
                        return Err(match mapped {
                            Error::Module { module, message } => Error::Module {
                                module,
                                message: format!("uncaught exception in timer callback: {message}"),
                            },
                            other => other,
                        });
                    }
                }
                continue;
            }
        }
        #[cfg(all(feature = "timers", not(target_arch = "wasm32")))]
        if ran_immediate_batch {
            // Loop back so queued promise jobs and settlement are observed on
            // the next turn after both check and timer phases ran once.
            continue;
        }

        if let Some(output) = settled_output.take() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let trailing_expired = repl_trailing_deadline
                    .is_some_and(|deadline| std::time::Instant::now() >= deadline);
                if reactor.borrow().has_active_refed_work() && !trailing_expired {
                    *settled_output = Some(output);
                } else {
                    return Ok(DriveStep::Ready(output));
                }
            }
            #[cfg(target_arch = "wasm32")]
            return Ok(DriveStep::Ready(output));
        }

        #[cfg(not(target_arch = "wasm32"))]
        if reactor.borrow().has_active_work() {
            if wait_in_place {
                let mut slice = std::time::Duration::from_millis(50);
                if let Some(deadline) = repl_trailing_deadline {
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining < slice {
                        slice = remaining;
                    }
                }
                // Yielding to the event loop is a fresh turn boundary for the
                // synchronous job budget.
                *jobs = 0;
                exempt_empty_checkpoints = 0;
                reactor.borrow_mut().park_until_next_event(slice);
                continue;
            }
            *jobs = 0;
            return Ok(DriveStep::Wait);
        }

        if repl_interactive_idle {
            #[cfg(not(target_arch = "wasm32"))]
            if wait_in_place {
                let mut slice = std::time::Duration::from_millis(50);
                if let Some(deadline) = repl_trailing_deadline {
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining < slice {
                        slice = remaining;
                    }
                }
                *jobs = 0;
                exempt_empty_checkpoints = 0;
                reactor.borrow_mut().park_until_next_event(slice);
                continue;
            }
            *jobs = 0;
            return Ok(DriveStep::Wait);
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
        // NMOD-22 (Lite mirror of the V8 test).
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
            let imported = false;
            try { await import("node:fs/promises"); imported = true; } catch {}
            if (imported) throw new Error("node:fs/promises is importable");
            if (typeof process.getBuiltinModule("node:path").join !== "function") {
                throw new Error("allowed node:path is missing");
            }
            "#,
            )
            .unwrap();
        // Blocking node:stream must not crash an allowed node:tty import (NTTY-02).
        Runtime::with_options(
            RuntimeOptions::new().with_blocked_builtins(vec!["node:stream".into()]),
        )
        .unwrap()
        .run_source(
            "blocked-stream-tty.mjs",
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
            if (process.getBuiltinModule("node:quic") !== undefined) {
                throw new Error("blocked node:quic is retrievable");
            }
            if (Vael.getBuiltInModule("node:quic") !== undefined) {
                throw new Error("blocked node:quic is in the Vael registry");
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

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-stdio",
        not(target_arch = "wasm32")
    ))]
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
    fn web_platform_respects_crypto_blocklist() {
        for node_compat in [false, true] {
            let mut runtime = super::Runtime::with_options(
                super::RuntimeOptions::new()
                    .with_node_compat(node_compat)
                    .with_blocked_builtins(vec!["vael:crypto".into()]),
            )
            .unwrap();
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

    use super::*;

    #[test]
    fn stack_shim_does_not_replace_a_custom_capture_descriptor() {
        // Only the private initializer can see a context before installation.
        let runtime = rquickjs::Runtime::new().unwrap();
        let context = Context::full(&runtime).unwrap();
        context.with(|ctx| {
            ctx.eval::<(), _>(
                r#"
globalThis.customCapture = function captureStackTrace(target) { target.stack = "custom"; };
Object.defineProperty(Error, "captureStackTrace", {
  configurable: true, enumerable: true, writable: false, value: customCapture
});
"#,
            )
            .unwrap();
            let prepare = prepare_stack_trace_descriptor(&ctx).unwrap();
            install_prepare_stack_trace(&ctx, prepare).unwrap();
            assert!(
                ctx.eval::<bool, _>(
                    r#"
const desc = Object.getOwnPropertyDescriptor(Error, "captureStackTrace");
const captured = {};
Error.captureStackTrace(captured);
desc.value === customCapture && desc.configurable && desc.enumerable &&
  !desc.writable && captured.stack === "custom";
"#
                )
                .unwrap()
            );
        });
    }

    #[cfg(feature = "virtual-fs")]
    #[test]
    fn virtual_fs_cancels_writes_with_host_supplied_signals() {
        // VFS disables node-compat even when opted in. Supply the private
        // constructor lexically, without publishing it to the test realm.
        let runtime =
            Runtime::with_options(RuntimeOptions::new().with_virtual_fs(Default::default()))
                .expect("VFS runtime");
        runtime.ctx().with(|ctx| {
            let fixture = crate::fs_hooks::virtual_fs_abort_fixture(&ctx).unwrap();
            let test: Function = ctx
                .eval(
                    r#"(async (fs, AbortController) => {
function check(ok, message) { if (!ok) throw new Error(message); }
check(globalThis.AbortController === undefined, "controller leaked");
async function expectAbort(writing, reason) {
    let error;
    try { await writing; } catch (e) { error = e; }
    check(error?.code === "VAEL_FS_ABORTED" && error.cause === reason, "wrong abort error");
}
const pre = new AbortController();
pre.abort("pre");
await expectAbort(fs.writeTextFile("/pre", "bad", {signal: pre.signal}), "pre");
check(!fs.isFileSync("/pre"), "pre-abort mutated");
fs.createSync("/seed").close();
const seed = fs.openSync("/seed");
const ReadableStream = seed.readable.constructor;
seed.close();
const controller = new AbortController();
let cancelled = false;
const pending = new ReadableStream({
    start(c) { c.enqueue(new Uint8Array([67])); },
    pull() { return new Promise(() => {}); },
    cancel() { cancelled = true; },
});
const writing = fs.writeFile("/partial", pending, {signal: controller.signal});
for (let i = 0; i < 100 && (!fs.isFileSync("/partial") || fs.statSync("/partial").size === 0); i++) await Promise.resolve();
check(fs.statSync("/partial").size === 1, "first chunk never committed");
controller.abort("mid");
await expectAbort(writing, "mid");
check(cancelled && fs.readTextFileSync("/partial") === "C", "mid-stream abort");
})"#,
                )
                .catch(&ctx)
                .unwrap();
            test.call::<_, Promise>(fixture)
                .unwrap()
                .finish::<()>()
                .catch(&ctx)
                .unwrap();
        });
    }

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
            .ctx()
            .with(|ctx| {
                let getters = ctx.eval::<i32, _>("__calls.getters")?;
                let strings = ctx.eval::<i32, _>("__calls.strings")?;
                let jobs = ctx.eval::<i32, _>("__calls.jobs")?;
                let rejections = ctx.eval::<i32, _>("__calls.rejections")?;
                rquickjs::Result::Ok((getters, strings, jobs, rejections))
            })
            .expect("inspect getter counters");
        assert_eq!(calls, (0, 0, 0, 0), "formatting invoked user code");
        assert!(!runtime.ctx().with(|ctx| ctx.has_exception()));
    }

    #[cfg(not(feature = "vael-console"))]
    #[test]
    fn fallback_console_never_coerces_and_bounds_output() {
        use std::sync::{Arc, Mutex};

        let stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
        let mut runtime =
            Runtime::with_options(RuntimeOptions::new().with_stdout(Arc::clone(&stdout)))
                .expect("runtime");
        runtime
            .run_source(
                "fallback-console.js",
                r#"
let traps = 0;
const evil = {};
Object.defineProperties(evil, {
    toString: { configurable: true, get() { traps++; throw new Error("toString getter"); } },
    valueOf: { configurable: true, get() { traps++; throw new Error("valueOf getter"); } },
});
Object.defineProperty(evil, Symbol.toPrimitive, {
    configurable: true,
    get() { traps++; throw new Error("toPrimitive getter"); },
});
Object.defineProperty(evil, Symbol.toStringTag, {
    configurable: true,
    get() { traps++; throw new Error("toStringTag getter"); },
});
const proxy = new Proxy({}, {
    get() { traps++; throw new Error("get trap"); },
    getPrototypeOf() { traps++; throw new Error("getPrototypeOf trap"); },
    has() { traps++; throw new Error("has trap"); },
    ownKeys() { traps++; throw new Error("ownKeys trap"); },
    getOwnPropertyDescriptor() { traps++; throw new Error("descriptor trap"); },
});
const revoked = Proxy.revocable({}, {
    get() { traps++; throw new Error("revoked get trap"); },
});
revoked.revoke();
console.log("proxy-case", proxy, evil, revoked.proxy, function () {}, 42n, Symbol("sym"), -0, 1.5, true, null, undefined);
if (traps !== 0) throw new Error("fallback console invoked traps: " + traps);
console.log("controls", "\x1b[31mred\x1b[0m", "a\rb", "a\x00b", "a\x7fb", "a\u009bb", "a\u2028b", "a\u200eb", "tab\tnewline\nend");
console.log(Symbol("sym\x1b[31m"), Symbol("a\rb\x00c\x7fd\u009be"));
const savedString = globalThis.String;
const savedSlice = savedString.prototype.slice;
const savedNumberToString = Number.prototype.toString;
savedString.prototype.slice = () => { throw new Error("boom"); };
Number.prototype.toString = () => { throw new Error("boom"); };
globalThis.String = () => { throw new Error("boom"); };
console.log("after-mutation", 123, 45n, -0);
const huge = "x".repeat(200000);
console.log(huge);
const many = Array.from({ length: 60000 }, () => "yyyy");
console.log(...many);
if (traps !== 0) throw new Error("fallback console invoked traps: " + traps);
savedString.prototype.slice = savedSlice;
Number.prototype.toString = savedNumberToString;
globalThis.String = savedString;
console.log(1n << 10000n, Symbol("x".repeat(200_000)));
console.log("done-marker");
"#,
            )
            .expect("fallback console must not invoke guest coercion");
        let captured = String::from_utf8(stdout.lock().expect("stdout lock").clone())
            .expect("captured stdout is UTF-8");
        assert!(
            captured.contains("proxy-case [Object] [Object] "),
            "missing proxy-case object labels"
        );
        assert!(
            captured.contains("[Function] 42n Symbol(sym) -0 1.5 true null undefined"),
            "missing proxy-case primitive labels"
        );
        assert!(
            captured.contains("after-mutation 123 45n -0"),
            "missing after-mutation line"
        );
        assert!(
            !captured.contains('\u{1b}'),
            "raw ESC reached fallback output"
        );
        assert!(!captured.contains('\r'), "raw CR reached fallback output");
        assert!(!captured.contains('\0'), "raw NUL reached fallback output");
        assert!(
            !captured.contains('\u{7f}'),
            "raw DEL reached fallback output"
        );
        assert!(
            !captured.contains('\u{9b}'),
            "raw C1 control reached fallback output"
        );
        assert!(
            !captured.contains('\u{2028}'),
            "raw line separator reached fallback output"
        );
        assert!(
            !captured.contains('\u{200e}'),
            "raw bidi control reached fallback output"
        );
        assert!(
            captured.contains("\\x1B[31mred\\x1B[0m"),
            "ESC in a string was not hex-escaped"
        );
        assert!(captured.contains("a\\rb"), "CR in a string was not escaped");
        assert!(
            captured.contains("a\\x00b"),
            "NUL in a string was not hex-escaped"
        );
        assert!(
            captured.contains("a\\x7Fb"),
            "DEL in a string was not hex-escaped"
        );
        assert!(
            captured.contains("a\\x9Bb"),
            "C1 control in a string was not hex-escaped"
        );
        assert!(
            captured.contains("Symbol(sym\\x1B[31m)"),
            "ESC in a symbol description was not hex-escaped"
        );
        assert!(
            captured.contains("Symbol(a\\rb\\x00c\\x7Fd\\x9Be)"),
            "controls in a symbol description were not escaped"
        );
        assert!(
            captured.contains("tab\tnewline\nend"),
            "harmless tab/newline in a string were not kept"
        );
        assert!(
            captured.contains("[BigInt]"),
            "giant BigInt was not bounded to [BigInt]"
        );
        assert!(
            captured.contains("Symbol(xxxxxxxxxx"),
            "giant Symbol description was not bounded"
        );
        assert!(captured.contains("done-marker"), "missing done-marker line");
        for line in captured.split('\n') {
            assert!(
                line.len() <= 65537,
                "fallback console line exceeded the JS cap: {} chars",
                line.len()
            );
        }
        assert!(
            captured.len() < 200_000,
            "fallback console output was not bounded before host write: {} bytes",
            captured.len()
        );
        drop(captured);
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
            .ctx()
            .with(|ctx| ctx.eval::<i32, _>("__calls"))
            .expect("inspect getter counter");
        assert_eq!(calls, 0, "the message getter ran");
        assert!(!runtime.ctx().with(|ctx| ctx.has_exception()));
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
        assert!(!runtime.ctx().with(|ctx| ctx.has_exception()));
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
            .ctx()
            .with(|ctx| ctx.eval::<bool, _>("globalThis.__extra !== undefined"))
            .expect("inspect marker");
        assert!(!extra_ran, "the over-budget job ran before failing");
    }

    #[test]
    fn session_load_shares_job_budget_across_settlement() {
        use std::task::{Context, Poll, Waker};

        let source = r#"
for (let i = 0; i < 60000; i++) await 0;
let n = 0;
function step() {
    if (++n < 60000) Promise.resolve().then(step);
    else globalThis.extra = true;
}
step();
"#;
        for asynchronous in [false, true] {
            let mut runtime = Runtime::new().expect("runtime");
            let result = if asynchronous {
                let mut cx = Context::from_waker(Waker::noop());
                let Poll::Ready(result) =
                    std::pin::pin!(runtime.load_source_async("split-budget.js", source))
                        .poll(&mut cx)
                else {
                    panic!("a microtask-only load should not park");
                };
                result
            } else {
                runtime.load_source("split-budget.js", source)
            };
            assert!(
                matches!(result, Err(Error::NonConvergingJobs { jobs, .. }) if jobs == JOB_BUDGET),
                "async={asynchronous}: {result:?}"
            );
            // Inspect directly because the public API must reject the next turn.
            let extra_ran = runtime
                .ctx()
                .with(|ctx| ctx.eval::<bool, _>("globalThis.extra === true"))
                .expect("inspect marker");
            assert!(!extra_ran, "the over-budget job ran before failing");
            assert!(matches!(
                runtime.load_source("next.js", ""),
                Err(Error::RuntimeConsumed)
            ));
        }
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
            .ctx()
            .with(|ctx| ctx.eval::<i32, _>("__calls"))
            .expect("inspect getter counter");
        assert_eq!(calls, 0, "entry diagnostics invoked a getter");
        assert!(!runtime.ctx().with(|ctx| ctx.has_exception()));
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
            .ctx()
            .with(|ctx| ctx.eval::<i32, _>("__traps"))
            .expect("inspect proxy trap counter");
        assert_eq!(traps, 0, "diagnostics invoked a proxy trap");
        assert!(!runtime.ctx().with(|ctx| ctx.has_exception()));
    }

    fn assert_roots_cleared(runtime: &Runtime) {
        assert_eq!(runtime.rejections.borrow().unhandled.len(), 0);
        runtime
            .ctx()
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

    #[cfg(feature = "node-compat")]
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

    /// Security invariant: a `drainNextTickQueue` checkpoint job that
    /// actually executes user `process.nextTick` callbacks must never be
    /// exempted from `JOB_BUDGET`. The loop reschedules itself through a
    /// promise reaction each turn so every checkpoint returns to the
    /// QuickJS job queue (a purely in-drain reschedule never leaves the
    /// drain); each non-empty checkpoint is charged, so the loop still
    /// terminates at the budget instead of spinning exempt forever.
    #[cfg(feature = "node-compat")]
    #[test]
    fn infinite_next_tick_loop_still_hits_job_budget() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source(
                "next-tick-loop.mjs",
                r#"
            import process from "node:process";
            function again() {
                process.nextTick(() => { Promise.resolve().then(again); });
            }
            again();
            "#,
            )
            .expect_err("infinite nextTick loop must be bounded by the job budget");
        assert!(
            matches!(error, Error::NonConvergingJobs { jobs, .. } if jobs == JOB_BUDGET),
            "{error:?}"
        );
    }

    /// Boundary proof for the fixed empty-checkpoint exemption cap: drives
    /// `step_job` directly over a promise chain whose every reaction is
    /// preceded by a strictly zero-work nextTick checkpoint (the wrapped
    /// `Promise.prototype.then` enqueues a checkpoint job before each
    /// reaction, and no ticks are ever queued, so every checkpoint bumps
    /// `NextTickCheckpointEmptyRuns`). Asserts, against the literal
    /// boundary (not `MAX_EXEMPT_EMPTY_CHECKPOINTS`, so changing the
    /// constant from 64 fails here), that the first 64 empty checkpoints
    /// are exempt (`jobs` unchanged) and the 65th is charged
    /// (`jobs += 1`). The fresh-turn reset is proven end-to-end by
    /// `exempt_empty_checkpoint_cap_resets_on_fresh_timer_turn` below,
    /// not by resetting these counters by hand.
    #[cfg(feature = "node-compat")]
    #[test]
    fn exempt_empty_checkpoint_cap_charges_65th() {
        use std::sync::atomic::AtomicBool;

        use super::{NextTickCheckpointEmptyRuns, Runtime, is_job_pending, step_job};

        let runtime = Runtime::new().expect("runtime");
        runtime.ctx().with(|ctx| {
            ctx.eval::<(), _>(
                r#"
                globalThis.__emptyCheckpointSteps = 0;
                globalThis.__again = function () {
                    globalThis.__emptyCheckpointSteps += 1;
                    if (globalThis.__emptyCheckpointSteps < 200) {
                        Promise.resolve().then(globalThis.__again);
                    }
                };
                Promise.resolve().then(globalThis.__again);
                "#,
            )
            .expect("enqueue checkpoint/reaction chain");
            let empty_total = |ctx: &rquickjs::Ctx<'_>| {
                ctx.userdata::<NextTickCheckpointEmptyRuns>()
                    .map_or(0, |counter| counter.0.get())
            };
            let oom_flag = AtomicBool::new(false);
            let mut jobs = 0usize;
            let mut exempt_empty_checkpoints = 0usize;
            let mut empty_seen = 0usize;
            let mut saw_charged_65th = false;
            let mut steps = 0usize;
            while is_job_pending(&ctx) && !saw_charged_65th && steps < 10_000 {
                steps += 1;
                let checkpoints_before = empty_total(&ctx);
                let jobs_before = jobs;
                step_job(
                    &ctx,
                    "empty-checkpoint-boundary.mjs",
                    &mut jobs,
                    &mut exempt_empty_checkpoints,
                    false,
                    &oom_flag,
                    #[cfg(feature = "remote")]
                    None,
                )
                .expect("step_job");
                if empty_total(&ctx) <= checkpoints_before {
                    continue;
                }
                // This step was a strictly zero-work empty checkpoint.
                // Literal 64/65 boundary: deliberately not
                // `MAX_EXEMPT_EMPTY_CHECKPOINTS`, so retuning the
                // constant away from 64 breaks this test.
                empty_seen += 1;
                if empty_seen <= 64usize {
                    assert_eq!(
                        jobs, jobs_before,
                        "empty checkpoint {empty_seen} within the cap of 64 must be exempt"
                    );
                    assert_eq!(exempt_empty_checkpoints, empty_seen);
                } else {
                    assert_eq!(empty_seen, 65usize);
                    assert_eq!(
                        jobs,
                        jobs_before + 1,
                        "the 65th empty checkpoint must be charged against jobs"
                    );
                    assert_eq!(exempt_empty_checkpoints, 64usize);
                    saw_charged_65th = true;
                }
            }
            assert!(
                saw_charged_65th,
                "never observed the charged 65th empty checkpoint; saw {empty_seen} empty checkpoints in {steps} steps"
            );
            assert_eq!(empty_seen, 65usize);
        });
    }

    /// Fresh-turn reset proof, end-to-end through `Runtime::run_source`
    /// (hence the production `step_drive_promise` loop), with no
    /// test-side resetting of `jobs`/`exempt_empty_checkpoints`:
    /// Turn 1's promise chain runs 200 strictly empty checkpoints, which
    /// saturates the 64-exemption cap (`exempt_empty_checkpoints == 64`).
    /// A real `setTimeout(..., 0)` callback is the next turn: when its
    /// callback is popped as a due timer, `step_drive_promise` resets
    /// `*jobs = 1; exempt_empty_checkpoints = 0;` before invoking it.
    /// Turn 2 then runs `chain` chained reactions (each preceded by one
    /// empty checkpoint, plus one checkpoint before the batch filler)
    /// followed by `filler` batch reactions, for a charged total of
    /// exactly `1 + chain + filler + (chain + 1 - 64) == JOB_BUDGET - 32`
    /// (the 1 is the timer turn's own charge; empties beyond the first
    /// 64 are charged). Deleting the timer path's
    /// `exempt_empty_checkpoints = 0` reset leaves the counter saturated
    /// at 64 from Turn 1, so Turn 2 charges all `chain + 1` (>= 64)
    /// empty checkpoints instead of exempting the first 64: the total
    /// becomes `JOB_BUDGET - 32 + 64 == JOB_BUDGET + 32` and `step_job`
    /// fails with `NonConvergingJobs` before the queue empties, so this
    /// test fails. (Targeting the midpoint `JOB_BUDGET - 32` keeps the
    /// proof insensitive to off-by-a-few in the count above.)
    ///
    /// The 5ms spin after registering the timer (clamped to a 1ms
    /// deadline) guarantees the timer is already due when Turn 1's queue
    /// drains, so the crossing reset is the due-timer one in
    /// `step_drive_promise`, not the park-until-next-event reset that
    /// would otherwise run while waiting for the deadline.
    #[cfg(all(feature = "node-compat", not(target_arch = "wasm32")))]
    #[test]
    fn exempt_empty_checkpoint_cap_resets_on_fresh_timer_turn() {
        // Turn 2 chain length: > 64, so Turn 2 has more empty
        // checkpoints (`chain + 1`) than the exemption cap and losing
        // the reset costs the full 64 exemptions (see doc comment).
        const TURN2_CHAIN: usize = 100;
        // Charged Turn-2 jobs with the reset:
        //   1 (timer turn) + TURN2_CHAIN (chain reactions)
        //   + filler (batch reactions)
        //   + (TURN2_CHAIN + 1 - 64) (empty checkpoints past the cap)
        // == JOB_BUDGET - 32.
        let filler = JOB_BUDGET - 32 - 1 - TURN2_CHAIN - (TURN2_CHAIN + 1 - 64);

        let mut runtime = Runtime::new().expect("runtime");
        runtime
            .run_source(
                "empty-checkpoint-fresh-timer-turn.mjs",
                &format!(
                    r#"
                    globalThis.__turn1 = 0;
                    globalThis.__turn2Chain = 0;
                    globalThis.__turn2Filler = 0;
                    setTimeout(() => {{
                        function again2() {{
                            globalThis.__turn2Chain += 1;
                            if (globalThis.__turn2Chain < {TURN2_CHAIN}) {{
                                Promise.resolve().then(again2);
                            }} else {{
                                for (let i = 0; i < {filler}; i++) {{
                                    Promise.resolve().then(() => {{
                                        globalThis.__turn2Filler += 1;
                                    }});
                                }}
                            }}
                        }}
                        Promise.resolve().then(again2);
                    }}, 0);
                    // Spin past the clamped 1ms timer deadline so the
                    // timer is already due when Turn 1 drains (see the
                    // doc comment on this test).
                    const spinStart = Date.now();
                    while (Date.now() - spinStart < 5) {{}}
                    function again1() {{
                        globalThis.__turn1 += 1;
                        if (globalThis.__turn1 < 200) {{
                            Promise.resolve().then(again1);
                        }}
                    }}
                    Promise.resolve().then(again1);
                    "#
                ),
            )
            .expect(
                "Turn 2 at JOB_BUDGET - 32 charged jobs must succeed only if the \
                 fresh timer turn resets the empty-checkpoint exemption counter",
            );
        let counts = runtime.ctx().with(|ctx| {
            (
                ctx.eval::<usize, _>("globalThis.__turn1")
                    .expect("read Turn 1 counter"),
                ctx.eval::<usize, _>("globalThis.__turn2Chain")
                    .expect("read Turn 2 chain counter"),
                ctx.eval::<usize, _>("globalThis.__turn2Filler")
                    .expect("read Turn 2 filler counter"),
            )
        });
        assert_eq!(
            counts,
            (200usize, TURN2_CHAIN, filler),
            "every Turn 1, Turn 2 chain, and Turn 2 filler job must have run"
        );
    }

    /// A throwing job is charged against the budget in `step_job`: starting
    /// one below `JOB_BUDGET`, the first throw still surfaces as the JS
    /// `Module` error (and consumes the last budget unit), while the next
    /// `step_job` refuses with `NonConvergingJobs` before running the
    /// second throwing job.
    #[cfg(feature = "node-compat")]
    #[test]
    fn throwing_job_is_charged_and_budget_fires_before_next_job() {
        use std::sync::atomic::AtomicBool;

        use super::{Error, JOB_BUDGET, Runtime, is_job_pending, step_job};

        let runtime = Runtime::new().expect("runtime");
        runtime.ctx().with(|ctx| {
            ctx.eval::<(), _>(
                r#"
                globalThis.__threw = 0;
                queueMicrotask(() => { globalThis.__threw += 1; throw new Error("boom-1"); });
                queueMicrotask(() => { globalThis.__threw += 1; throw new Error("boom-2"); });
                "#,
            )
            .expect("enqueue throwing microtasks");
            let oom_flag = AtomicBool::new(false);
            let mut jobs = JOB_BUDGET - 1;
            let mut exempt_empty_checkpoints = 0usize;
            // The wrapped queueMicrotask enqueues an exempt empty
            // checkpoint first; step until the throwing job reports.
            let mut first_error = None;
            for _ in 0..16 {
                assert!(is_job_pending(&ctx), "throwing job never ran");
                match step_job(
                    &ctx,
                    "throwing-job-boundary.mjs",
                    &mut jobs,
                    &mut exempt_empty_checkpoints,
                    false,
                    &oom_flag,
                    #[cfg(feature = "remote")]
                    None,
                ) {
                    Ok(()) => continue,
                    Err(error) => {
                        first_error = Some(error);
                        break;
                    }
                }
            }
            let first_error = first_error.expect("throwing job must report an error");
            assert!(
                matches!(&first_error, Error::Module { message, .. } if message.contains("boom-1")),
                "first throw at the budget boundary must still surface its JS error, got {first_error:?}"
            );
            assert_eq!(jobs, JOB_BUDGET, "the throwing job must be charged");
            assert_eq!(
                ctx.eval::<i32, _>("globalThis.__threw").expect("read counter"),
                1
            );
            let error = step_job(
                &ctx,
                "throwing-job-boundary.mjs",
                &mut jobs,
                &mut exempt_empty_checkpoints,
                false,
                &oom_flag,
                #[cfg(feature = "remote")]
                None,
            )
            .expect_err("over-budget step must fail closed");
            assert!(
                matches!(error, Error::NonConvergingJobs { jobs, .. } if jobs == JOB_BUDGET),
                "{error:?}"
            );
            assert_eq!(
                ctx.eval::<i32, _>("globalThis.__threw").expect("read counter"),
                1,
                "the over-budget throwing job must not run"
            );
        });
    }

    /// Security invariant: a `process.nextTick` loop that reschedules
    /// itself and then throws, with every throw swallowed by an
    /// `uncaughtException` listener, must still terminate at
    /// `JOB_BUDGET`. Each iteration is one throwing checkpoint job (no
    /// empty checkpoint is ever involved, so only charging `Threw` in
    /// `step_job` can bound it); once the budget is spent the
    /// `NonConvergingJobs` error is not swallowable by the listener.
    #[cfg(feature = "node-compat")]
    #[test]
    fn throwing_next_tick_loop_under_uncaught_exception_hits_job_budget() {
        let mut runtime = Runtime::new().expect("runtime");
        let error = runtime
            .run_source(
                "throwing-next-tick-loop.mjs",
                r#"
                import process from "node:process";
                process.on("uncaughtException", () => {});
                function again() {
                    process.nextTick(again);
                    throw new Error("boom");
                }
                process.nextTick(again);
                "#,
            )
            .expect_err("throwing nextTick loop must be bounded by the job budget");
        assert!(
            matches!(error, Error::NonConvergingJobs { jobs, .. } if jobs == JOB_BUDGET),
            "{error:?}"
        );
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

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-fetch",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn lite_web_fetch_completion_budget_cancellation_and_worker_termination_reset_accounting() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::{Shutdown, TcpListener, TcpStream};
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
                        let mut sink = vec![0u8; content_len.min(64 * 1024)];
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
                        "/big-hdrs" => {
                            let pad = "a".repeat(512);
                            let reply = format!(
                                "HTTP/1.1 200 OK\r\nX-Pad: {pad}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                            );
                            let _ = stream.write_all(reply.as_bytes());
                            let _ = stream.flush();
                        }
                        "/big-body" => {
                            let body = "b".repeat(1024);
                            let reply = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(reply.as_bytes());
                            let _ = stream.flush();
                        }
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

        let base = format!("http://{addr}");

        // 1. Slow completion consumer 64 MiB capacity enforcement on headers and body chunks.
        {
            let mut runtime = Runtime::new().expect("lite runtime");
            let completions = runtime.reactor.borrow().completions_handle();
            let held = completions
                .reserve_bytes(64 * 1024 * 1024 - 256)
                .expect("reserve 64 MiB completion headroom");
            runtime
                .run_source(
                    "lite-fetch-completion-budget.js",
                    &format!(
                        r#"
const base = {base_json};

// Oversized headers relative to remaining 256B completion queue budget reject cleanly.
let hdrErr = null;
try {{
    await fetch(`${{base}}/big-hdrs`);
}} catch (e) {{
    hdrErr = e;
}}
if (!(hdrErr instanceof RangeError) || !String(hdrErr.message).includes("budget exceeded")) {{
    throw new Error("expected RangeError capacity failure for headers, got " + hdrErr);
}}

// Small headers succeed, then 1 KiB body chunk trips completion-queue byte budget cleanly.
const bodyRes = await fetch(`${{base}}/big-body`);
let bodyErr = null;
try {{
    await bodyRes.text();
}} catch (e) {{
    bodyErr = e;
}}
if (!(bodyErr instanceof RangeError) || !String(bodyErr.message).includes("budget exceeded")) {{
    throw new Error("expected RangeError capacity failure for chunk, got " + bodyErr);
}}
"#,
                        base_json = format_args!("{base:?}")
                    ),
                )
                .expect("completion budget rejection test");
            drop(held);
            assert_eq!(completions.accounted_bytes(), 0);
            assert_eq!(completions.tree_accounted_bytes(), 0);
        }

        // 2. Stalled abort + stream cancel + worker termination drain jobs, streams, and bytes to 0.
        {
            let mut runtime = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
                .expect("worker host lite runtime");
            let completions = runtime.reactor.borrow().completions_handle();
            let wf_state = runtime
                .ctx()
                .with(|ctx| {
                    ctx.userdata::<crate::node_compat::LiteWebFetchTracker>()
                        .map(|t| Arc::clone(&t.state))
                })
                .expect("LiteWebFetchTracker");

            let started = Instant::now();
            runtime
                .run_source(
                    "lite-fetch-accounting.js",
                    &format!(
                        r#"
import {{ Worker }} from "node:worker_threads";

const base = {base_json};

const ac = new AbortController();
setTimeout(() => ac.abort("abort-stalled"), 25);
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
if (stalledErr !== "abort-stalled") throw new Error("unexpected stalled abort: " + stalledErr);

const streamRes = await fetch(`${{base}}/chunked-slow`);
const reader = streamRes.body.getReader();
const c1 = await reader.read();
if (c1.done || new TextDecoder().decode(c1.value) !== "first") {{
    throw new Error("expected first chunk before cancel");
}}
await reader.cancel("done-early");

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
                .expect("lite fetch native accounting and worker termination");
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "abort/worker terminate took too long: {:?}",
                started.elapsed()
            );

            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let stats = wf_state.stats();
                let acct = completions.accounted_bytes();
                let tree_acct = completions.tree_accounted_bytes();
                if stats.active_jobs == 0
                    && stats.queued_jobs == 0
                    && stats.open_streams == 0
                    && acct == 0
                    && tree_acct == 0
                {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "lite fetch stats/bytes did not drain to zero: stats={stats:?} acct={acct} tree_acct={tree_acct}"
                );
                thread::sleep(Duration::from_millis(10));
            }

            // 3. Proactive idle stream reaping + immediate EOF slot cleanup + prototype-safe response header marshalling.
            let mut reap_rt = Runtime::new().expect("reap lite runtime");
            let reap_wf = reap_rt
                .ctx()
                .with(|ctx| {
                    ctx.userdata::<crate::node_compat::LiteWebFetchTracker>()
                        .map(|t| Arc::clone(&t.state))
                })
                .expect("LiteWebFetchTracker");
            reap_wf.insert_expired_dummy_stream_for_test(999_001);
            assert_eq!(reap_wf.stats().open_streams, 1);
            let m = reap_rt
                .load_source(
                    "lite-fetch-reap-and-proto.js",
                    &format!(
                        r#"
export async function check() {{
    let protoSetCalls = 0;
    Object.defineProperty(Array.prototype, "0", {{
        configurable: true,
        get() {{ return ["X-Evil", "poison"]; }},
        set(_v) {{ protoSetCalls += 1; }},
    }});
    try {{
        const res = await fetch({base_json} + "/big-hdrs");
        if (res.headers.get("x-pad")?.length !== 512) {{
            throw new Error("expected clean x-pad header despite poisoned Array.prototype[0]");
        }}
        if (protoSetCalls !== 0) {{
            throw new Error("Array.prototype[0] setter was invoked during response marshalling: " + protoSetCalls);
        }}
        if (await res.text() !== "ok") throw new Error("expected ok body");
    }} finally {{
        delete Array.prototype[0];
    }}
    return "ok";
}}
"#,
                        base_json = format_args!("{base:?}")
                    ),
                )
                .expect("load lite idle reap module");
            reap_rt
                .call_export(&m, "check", vec![])
                .expect("lite idle reap & prototype-safe response marshalling");
            assert_eq!(reap_wf.stats().open_streams, 0);
        }

        // 4. Response header Vec<(String, String)> + String capacity accounting enforces tight headroom.
        {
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
            let mut runtime = Runtime::new().expect("lite runtime");
            let completions = runtime.reactor.borrow().completions_handle();
            let held = completions
                .reserve_bytes(64 * 1024 * 1024 - 1536)
                .expect("reserve 64 MiB completion headroom");
            runtime
                .run_source(
                    "lite-fetch-hdr-vec-cap.js",
                    &format!(
                        r#"
let vecCapErr = null;
try {{
    await fetch("http://{addr_hdr}/");
}} catch (e) {{
    vecCapErr = e;
}}
if (!(vecCapErr instanceof RangeError) || !String(vecCapErr.message).includes("budget exceeded")) {{
    throw new Error("expected RangeError for response header Vec capacity, got " + vecCapErr);
}}
"#,
                    ),
                )
                .expect("lite header Vec capacity enforcement");
            drop(held);
            let _ = hdr_server.join();
        }

        // 5. Live Content-Encoding (gzip, deflate, br) + ByteString Latin-1 response headers on Lite.
        {
            let enc_listener = TcpListener::bind("127.0.0.1:0").expect("bind enc listener");
            let addr_enc = enc_listener.local_addr().expect("local addr");
            let enc_server = thread::spawn(move || {
                let gz = vaeljs_node_core::zlib::gzip(b"lite-gz", None).unwrap();
                let defl = vaeljs_node_core::zlib::deflate(b"lite-deflate", None).unwrap();
                let br = vaeljs_node_core::zlib::brotli_compress(b"lite-br", None, None).unwrap();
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
            let mut runtime = Runtime::new().expect("lite runtime");
            runtime
                .run_source(
                    "lite-fetch-enc-latin1.js",
                    &format!(
                        r#"
const decodeRaw = (s) => new TextDecoder().decode(Uint8Array.from(s, (c) => c.charCodeAt(0)));
for (const expected of ["lite-gz", "lite-deflate", "lite-br"]) {{
    const res = await fetch("http://{addr_enc}/");
    if (await res.text() !== expected) throw new Error("unexpected decoded body: " + expected);
    if (decodeRaw(res.headers.get("x-name")) !== "café") throw new Error("x-name mismatch");
    if (decodeRaw(res.headers.get("x-jp")) !== "日本") throw new Error("x-jp mismatch");
}}
"#,
                    ),
                )
                .expect("lite live content-encoding + latin1 headers");
            let _ = enc_server.join();
        }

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
    fn lite_first_pool_termination_does_not_deadlock() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;
        use std::thread;
        use std::time::Duration;

        // Case 1: Termination flag flipped BEFORE first `submit_job` pool init registers
        // its cancel hook (synchronous hook runs on calling thread inside `register_cancel_hook`).
        for _ in 0..4 {
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let completions = Arc::new(crate::reactor::CompletionQueue::new());
                let term = Arc::new(AtomicBool::new(false));
                completions.set_termination_flag(Arc::clone(&term));
                term.store(true, Ordering::Release);

                let wf = crate::node_compat::WebFetchLiteState::new_for_test(None);
                let res = wf.submit_noop_for_test(&completions);
                let _ = tx.send((res, wf.stats()));
            });
            let (res, stats) = rx
                .recv_timeout(Duration::from_secs(3))
                .expect("submit_job deadlocked on first-pool termination flag");
            assert_eq!(res, Err(crate::reactor::WorkerDispatchError::Closed));
            assert_eq!(stats.queued_jobs, 0);
        }

        // Case 2: Concurrent race between first-pool lazy initialization and `wake_cancel`.
        for _ in 0..8 {
            let completions = Arc::new(crate::reactor::CompletionQueue::new());
            let wf = crate::node_compat::WebFetchLiteState::new_for_test(None);
            let wf_bg = Arc::clone(&wf);
            let comp_bg = Arc::clone(&completions);
            let (tx, rx) = mpsc::channel();

            let submitter = thread::spawn(move || {
                let res = wf_bg.submit_noop_for_test(&comp_bg);
                let _ = tx.send(res);
            });
            completions.wake_cancel();
            let res = rx
                .recv_timeout(Duration::from_secs(3))
                .expect("concurrent submit_job + wake_cancel deadlocked");
            let _ = submitter.join();
            assert!(
                matches!(
                    res,
                    Ok(()) | Err(crate::reactor::WorkerDispatchError::Closed)
                ),
                "unexpected submit result: {res:?}"
            );
        }
    }

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-fetch",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn lite_idle_stream_expires_independently_and_closes_socket() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::mpsc;
        use std::thread;
        use std::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind lite idle reap listener");
        let addr = listener.local_addr().expect("addr");
        let (closed_tx, closed_rx) = mpsc::channel();
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let mut req = [0u8; 1024];
            let _ = s.read(&mut req);
            let _ =
                s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n");
            let _ = s.flush();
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

        let mut rt = Runtime::new().expect("lite runtime");
        let wf = rt
            .ctx()
            .with(|ctx| {
                ctx.userdata::<crate::node_compat::LiteWebFetchTracker>()
                    .map(|t| Arc::clone(&t.state))
            })
            .expect("LiteWebFetchTracker");
        wf.set_stream_deadline_override_for_test(100);
        rt.run_source(
            "lite-idle-independent.js",
            &format!(
                r#"
const res = await fetch("http://{addr}/");
if (res.status !== 200) throw new Error("unexpected status " + res.status);
await new Promise((r) => setTimeout(r, 250));
"#,
            ),
        )
        .expect("lite idle reap run");
        assert_eq!(wf.stats().open_streams, 0);
        closed_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("lite idle reaper must close abandoned TCP socket");
        let _ = server.join();
    }

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-fetch",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn lite_contested_first_pool_init_with_cancel_barrier_does_not_deadlock() {
        use std::sync::{Arc, Barrier, mpsc};
        use std::thread;
        use std::time::Duration;

        let completions = Arc::new(crate::reactor::CompletionQueue::new());
        let wf = crate::node_compat::WebFetchLiteState::new_for_test(None);

        let entered = Arc::new(Barrier::new(2));
        let proceed = Arc::new(Barrier::new(2));
        let (tx_a, rx_a) = mpsc::channel();
        let (tx_b, rx_b) = mpsc::channel();

        let wf_a = Arc::clone(&wf);
        let comp_a = Arc::clone(&completions);
        let entered_a = Arc::clone(&entered);
        let proceed_a = Arc::clone(&proceed);
        let thread_a = thread::spawn(move || {
            let res = wf_a.submit_noop_with_pre_register_hook_for_test(
                &comp_a,
                Box::new(move || {
                    entered_a.wait();
                    proceed_a.wait();
                }),
            );
            let _ = tx_a.send(res);
        });

        // Wait until thread A owns `pool_init`, created `pool`, released `self.pool`,
        // and paused right before `register_cancel_hook`.
        entered.wait();

        // Spawn thread B contending on `pool_init` while A holds it; wait on explicit
        // pre-lock barrier before triggering cancellation so B is deterministically inside `submit_job`.
        let b_entered = Arc::new(Barrier::new(2));
        let b_entered_worker = Arc::clone(&b_entered);
        let wf_b = Arc::clone(&wf);
        let comp_b = Arc::clone(&completions);
        let thread_b = thread::spawn(move || {
            let res = wf_b.submit_noop_with_pre_lock_hook_for_test(
                &comp_b,
                Box::new(move || {
                    b_entered_worker.wait();
                }),
            );
            let _ = tx_b.send(res);
        });
        b_entered.wait();

        // Trigger teardown cancellation BEFORE A calls `register_cancel_hook`, then release A.
        completions.wake_cancel();
        proceed.wait();

        let res_a = rx_a
            .recv_timeout(Duration::from_secs(3))
            .expect("thread A deadlocked on register_cancel_hook");
        let res_b = rx_b
            .recv_timeout(Duration::from_secs(3))
            .expect("thread B deadlocked contending on pool_init");
        let _ = thread_a.join();
        let _ = thread_b.join();
        assert_eq!(res_a, Err(crate::reactor::WorkerDispatchError::Closed));
        assert_eq!(res_b, Err(crate::reactor::WorkerDispatchError::Closed));
    }

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-fetch",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn lite_read_worker_cancel_races_and_handoff_reap_always_settle_pending_ops() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Barrier};
        use std::thread;

        let make_single_chunk_server = || {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind race listener");
            let addr = listener.local_addr().expect("addr");
            let handle = thread::spawn(move || {
                if let Ok((mut s, _)) = listener.accept() {
                    let mut req = [0u8; 1024];
                    let _ = s.read(&mut req);
                    let _ = s.write_all(
                        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
                    );
                    let _ = s.flush();
                }
            });
            (addr, handle)
        };

        // Ordering A & B: test both worker-cancel barrier stages through real JS fetch().
        for stage in [
            crate::node_compat::LiteReadRaceStage::AfterReadBeforeClaim,
            crate::node_compat::LiteReadRaceStage::AfterClaimBeforeAbortCheck,
        ] {
            let (addr, server_handle) = make_single_chunk_server();
            let mut rt = Runtime::new().expect("lite runtime");
            let wf = rt
                .ctx()
                .with(|ctx| {
                    ctx.userdata::<crate::node_compat::LiteWebFetchTracker>()
                        .map(|t| Arc::clone(&t.state))
                })
                .expect("LiteWebFetchTracker");
            let completions = rt.reactor.borrow().completions_handle();
            let entered = Arc::new(Barrier::new(2));
            let proceed = Arc::new(Barrier::new(2));
            let entered_hook = Arc::clone(&entered);
            let proceed_hook = Arc::clone(&proceed);
            wf.set_read_race_hook_for_test(
                stage,
                Box::new(move || {
                    entered_hook.wait();
                    proceed_hook.wait();
                }),
            );
            let wf_abort = Arc::clone(&wf);
            let comp_abort = Arc::clone(&completions);
            let aborter = thread::spawn(move || {
                entered.wait();
                wf_abort.expire_all_streams_and_abort_for_test(&comp_abort);
                proceed.wait();
            });

            rt.run_source(
                "lite-read-cancel-race.js",
                &format!(
                    r#"
const res = await fetch("http://{addr}/");
const reader = res.body.getReader();
let rejected = false;
try {{
    await reader.read();
}} catch (err) {{
    rejected = err instanceof TypeError;
}}
if (!rejected) throw new Error("expected aborted read promise to reject");
"#,
                ),
            )
            .expect("lite read-cancel barrier test");
            let _ = aborter.join();
            let _ = server_handle.join();
            assert_eq!(rt.reactor.borrow().pending_promises_len(), 0);
            assert_eq!(wf.stats().open_streams, 0);
        }

        // Ordering C: Worker-side open handoff reap settles pending read op from another stream.
        // Inject expiry AFTER JS-side start admission inside the worker handoff hook so
        // JS-side admission reaping cannot preempt the worker-side handoff reap path.
        let (addr, server_handle) = make_single_chunk_server();
        let mut rt = Runtime::new().expect("lite runtime");
        let wf = rt
            .ctx()
            .with(|ctx| {
                ctx.userdata::<crate::node_compat::LiteWebFetchTracker>()
                    .map(|t| Arc::clone(&t.state))
            })
            .expect("LiteWebFetchTracker");
        let pending_op_id = rt.ctx().with(|ctx| {
            let mut r = rt.reactor.borrow_mut();
            let (op_id, promise) = r.create_promise(&ctx, false, None).expect("create_promise");
            ctx.globals()
                .set("__leakedPending", promise.into_value())
                .expect("set __leakedPending");
            op_id
        });
        let handoff_hook_ran = Arc::new(AtomicBool::new(false));
        let handoff_hook_ran_cb = Arc::clone(&handoff_hook_ran);
        let wf_handoff = Arc::clone(&wf);
        wf.set_start_handoff_hook_for_test(Box::new(move || {
            wf_handoff.insert_expired_stream_with_pending_op_for_test(777_001, pending_op_id);
            handoff_hook_ran_cb.store(true, Ordering::Release);
        }));
        assert_eq!(rt.reactor.borrow().pending_promises_len(), 1);
        assert_eq!(wf.stats().open_streams, 0);
        rt.run_source(
            "lite-handoff-reap.js",
            &format!(
                r#"
let leakedErr = null;
const settled = globalThis.__leakedPending.then(
    () => {{ throw new Error("reaped read op unexpectedly resolved"); }},
    (err) => {{ leakedErr = err; }},
);
const res = await fetch("http://{addr}/");
if (await res.text() !== "hello") throw new Error("unexpected body");
await settled;
if (!(leakedErr instanceof TypeError) || !String(leakedErr.message).includes("timed out")) {{
    throw new Error("unexpected reaped op error: " + leakedErr);
}}
"#,
            ),
        )
        .expect("second fetch triggering worker handoff reap");
        assert!(
            handoff_hook_ran.load(Ordering::Acquire),
            "worker start handoff hook must have executed"
        );
        assert_eq!(rt.reactor.borrow().pending_promises_len(), 0);
        assert_eq!(wf.stats().open_streams, 0);
        let _ = server_handle.join();
    }

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-fetch",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn lite_empty_cl0_framing_eof_and_ratio_guard() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let payload = b"lite-framing-eof-payload-".repeat(12);
        let defl = vaeljs_node_core::zlib::deflate(&payload, None).unwrap();
        let br = vaeljs_node_core::zlib::brotli_compress(&payload, None, None).unwrap();
        let gz = vaeljs_node_core::zlib::gzip(&payload, None).unwrap();
        let stacked = vaeljs_node_core::zlib::brotli_compress(&gz, None, None).unwrap();
        let bomb_gz = vaeljs_node_core::zlib::gzip(&vec![0u8; 1024 * 1024 + 65_536], None).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind lite pass4 listener");
        let addr = listener.local_addr().expect("addr");
        let server = thread::spawn(move || {
            let responses: Vec<Vec<u8>> = vec![
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
                b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec(),
                b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n".to_vec(),
                b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n".to_vec(),
                b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 0\r\n\r\n".to_vec(),
                {
                    let mut h = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: deflate\r\nContent-Length: {}\r\n\r\n",
                        defl.len() + 3
                    )
                    .into_bytes();
                    h.extend_from_slice(&defl);
                    h
                },
                {
                    let mut h = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nContent-Length: {}\r\n\r\n",
                        br.len() + 3
                    )
                    .into_bytes();
                    h.extend_from_slice(&br);
                    h
                },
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
                {
                    let mut h = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: br\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                        br.len()
                    )
                    .into_bytes();
                    h.extend_from_slice(&br);
                    h
                },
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
                {
                    let mut h = format!(
                        "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
                        bomb_gz.len()
                    )
                    .into_bytes();
                    h.extend_from_slice(&bomb_gz);
                    h
                },
                // 12..=13: valid empty chunked 205
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".to_vec(),
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX-Trailer: ok\r\n\r\n"
                    .to_vec(),
                // 14..=16: invalid non-empty/truncated chunked 205 and CL > 0 205
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n0\r\n\r\n"
                    .to_vec(),
                b"HTTP/1.1 205 Reset Content\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n".to_vec(),
                b"HTTP/1.1 205 Reset Content\r\nContent-Length: 5\r\n\r\nhello".to_vec(),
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

        let mut rt = Runtime::new().expect("lite runtime");
        let wf = rt
            .ctx()
            .with(|ctx| {
                ctx.userdata::<crate::node_compat::LiteWebFetchTracker>()
                    .map(|t| Arc::clone(&t.state))
            })
            .expect("LiteWebFetchTracker");
        rt.run_source(
            "lite-empty-and-framing.js",
            &format!(
                r#"
const url = "http://{addr}/";
const pText = await fetch(url);
if (pText.body === null) throw new Error("expected non-null empty body stream (plain)");
if (await pText.text() !== "") throw new Error("expected empty text (plain)");
const pBytes = await fetch(url);
if ((await pBytes.bytes()).byteLength !== 0) throw new Error("expected empty bytes (plain)");
const pReader = await fetch(url);
const pStep = await pReader.body.getReader().read();
if (!pStep.done || pStep.value !== undefined) throw new Error("expected immediate EOF reader (plain)");

const gText = await fetch(url);
if (gText.body === null) throw new Error("expected non-null empty body stream (gzip)");
if (await gText.text() !== "") throw new Error("expected empty text (gzip)");
const gBytes = await fetch(url);
if ((await gBytes.bytes()).byteLength !== 0) throw new Error("expected empty bytes (gzip)");
const gReader = await fetch(url);
const gStep = await gReader.body.getReader().read();
if (!gStep.done || gStep.value !== undefined) throw new Error("expected immediate EOF reader (gzip)");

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

for (let i = 0; i < 2; i++) {{
    const r205 = await fetch(url);
    if (r205.status !== 205 || r205.body !== null) {{
        throw new Error("expected 205 with null body, got status=" + r205.status + " body=" + r205.body);
    }}
    if (await r205.text() !== "" || r205.bodyUsed !== false) {{
        throw new Error("expected empty reusable 205 response");
    }}
}}

for (let i = 0; i < 3; i++) {{
    let rejected = false;
    try {{
        await fetch(url);
    }} catch (err) {{
        rejected = err instanceof TypeError;
    }}
    if (!rejected) throw new Error("invalid 205 case " + i + " must reject with TypeError");
}}
"#,
            ),
        )
        .expect("lite empty CL:0, framing EOF, and ratio checks");
        assert_eq!(wf.stats().open_streams, 0);
        assert_eq!(rt.reactor.borrow().pending_promises_len(), 0);
        let _ = server.join();
    }

    #[cfg(all(
        feature = "node-compat",
        feature = "vael-fetch",
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn lite_web_fetch_brotli_concurrent_and_worker_tree_budget_recovery() {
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

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind lite brotli listener");
        let addr = listener.local_addr().expect("addr");
        let (release_first_tx, release_first_rx) = mpsc::channel::<()>();
        let br_server = br_wire.clone();
        let server = thread::spawn(move || {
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

        let wait_for_zero =
            |completions: &crate::reactor::CompletionQueue,
             wf: &crate::node_compat::WebFetchLiteState| {
                let dl = Instant::now() + Duration::from_secs(3);
                loop {
                    let st = wf.stats();
                    let acct = completions.accounted_bytes();
                    let tree = completions.tree_accounted_bytes();
                    if st.open_streams == 0 && acct == 0 && tree == 0 {
                        break;
                    }
                    assert!(
                        Instant::now() < dl,
                        "Lite Brotli budget stats did not drain to zero: {st:?} acct={acct} tree={tree}"
                    );
                    thread::sleep(Duration::from_millis(10));
                }
            };

        // Leg 1: Two concurrent Brotli readers in one 8 MiB Lite runtime share CompletionQueue budget.
        {
            let mut rt = Runtime::with_options(
                RuntimeOptions::new()
                    .with_memory_limit(8 * 1024 * 1024)
                    .with_worker_host(true),
            )
            .expect("8 MiB lite runtime");
            let completions = rt.reactor.borrow().completions_handle();
            let wf = rt
                .ctx()
                .with(|ctx| {
                    ctx.userdata::<crate::node_compat::LiteWebFetchTracker>()
                        .map(|t| Arc::clone(&t.state))
                })
                .expect("LiteWebFetchTracker");
            let mod_h = rt
                .load_source(
                    "lite-brotli-budget.js",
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
                .expect("load lite brotli budget module");

            rt.call_export(&mod_h, "openFirst", vec![])
                .expect("openFirst");
            let acct = completions.accounted_bytes();
            let tree = completions.tree_accounted_bytes();
            assert!(
                acct > 3 * 1024 * 1024 && acct <= 8 * 1024 * 1024,
                "expected active Lite Brotli bytes accounted, got acct={acct}"
            );
            assert_eq!(tree, acct);

            rt.call_export(&mod_h, "trySecond", vec![])
                .expect("trySecond must hit SharedDecompressionMemoryExceeded");
            rt.call_export(&mod_h, "closeFirst", vec![])
                .expect("closeFirst");
            let _ = release_first_tx.send(());
            wait_for_zero(&completions, &wf);

            rt.call_export(&mod_h, "readThird", vec![])
                .expect("readThird must recover cleanly");
            wait_for_zero(&completions, &wf);
        }

        // Leg 2: Worker shares parent's CompletionTreeBudget for Brotli decompression.
        {
            let mut rt = Runtime::with_options(RuntimeOptions::new().with_worker_host(true))
                .expect("worker host lite runtime");
            let completions = rt.reactor.borrow().completions_handle();
            let wf = rt
                .ctx()
                .with(|ctx| {
                    ctx.userdata::<crate::node_compat::LiteWebFetchTracker>()
                        .map(|t| Arc::clone(&t.state))
                })
                .expect("LiteWebFetchTracker");
            let mod_h = rt
                .load_source(
                    "lite-worker-brotli-tree.js",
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
                .expect("load lite worker brotli tree module");

            let held = completions
                .reserve_bytes(60 * 1024 * 1024)
                .expect("reserve 60 MiB tree headroom");
            let out_denied = rt
                .call_export(&mod_h, "runWorkerFetch", vec![])
                .expect("worker fetch under tight tree budget");
            let denied_str = out_denied.as_str().unwrap_or("");
            assert!(
                denied_str.starts_with("err:")
                    && denied_str.contains("shared native decompression memory budget")
                    && !denied_str.contains("byte decoder budget")
                    && !denied_str.contains("20971520"),
                "expected lite worker Brotli tree budget rejection without local cap, got {denied_str}"
            );
            drop(held);
            wait_for_zero(&completions, &wf);

            let out_ok = rt
                .call_export(&mod_h, "runWorkerFetch", vec![])
                .expect("worker fetch after releasing tree budget");
            assert_eq!(out_ok.as_str(), Some("ok:5242880"));
            wait_for_zero(&completions, &wf);
        }

        let _ = server.join();
    }
}
