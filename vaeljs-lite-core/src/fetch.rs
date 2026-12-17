//! Native `vael:fetch` synchronous bindings for QuickJS.
//!
//! All SSRF guards, redirect validation, bounded reads, atomic temporary-file
//! streaming, SHA-256 verification, and `VAEL_FETCH_*` error codes live in
//! [`vaeljs_std::fetch`]. This module wires synchronous QuickJS host
//! operations into `fetch.js` (which captures ECMAScript primordials at realm
//! initialization), builds one frozen registry object per context, and serves
//! those exact exports from both `Vael.getBuiltInModule("vael:fetch")` and
//! `import ... from "vael:fetch"` without installing `globalThis.fetch`.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use rquickjs::{
    Array, Ctx, Exception, Function, Object, Result, String as JsString, TypedArray, Value,
    function::{Opt, Rest},
    module::ModuleDef,
    object::Property,
    qjs,
};
use vaeljs_std::fetch::{
    DownloadOptions, DownloadProgress, DownloadResult, FetchActivePermit, FetchBody,
    FetchBudgetHold, FetchByteBudget, FetchByteReservation, FetchError, FetchErrorCode,
    FetchOptions, FetchQueuePermit, FetchResponse, MAX_ALLOWED_DOWNLOAD_BYTES,
    MAX_ALLOWED_REDIRECTS, MAX_ALLOWED_RESPONSE_BYTES, MAX_REQUEST_HEADER_BYTES, MAX_TIMEOUT,
    MAX_URL_BYTES, RedirectPolicy, Zeroizing, decode_worst_case_bytes,
    download_sync_cancellable_with_budget, download_sync_cancellable_with_budget_and_deadline,
    fetch_sync_cancellable_with_deadline, redact_url_str,
};

use crate::native::{
    define_own_method, define_own_prop, freeze_native, get_prototype, js_string_utf16_len,
    new_null_proto_object, own_array_element, parse_options, parse_options_raw_keys,
    with_uint8_array_bytes,
};

/// Canonical module specifier for `vael:fetch`.
pub(super) const SPECIFIER: &str = vaeljs_std::fetch::MODULE_SPECIFIER;

/// Exact sorted named exports of `vael:fetch`.
pub(super) const EXPORTS: &[&str] = &[
    "FetchError",
    "download",
    "downloadSync",
    "fetch",
    "fetchSync",
];

#[cfg(not(target_arch = "wasm32"))]
const MAX_OPEN_DOWNLOADS: usize = 64;

/// Race-free arbitration between the download worker's progress-ack
/// timeout and the JS-thread stream handler's `onProgress`
/// outcome. Both sides serialize on ONE `Mutex` against ONE
/// shared absolute deadline: a callback recorded strictly BEFORE
/// the deadline is honored even if the worker's ack receive times
/// out afterwards; at/after the deadline the timeout always wins.
/// State resets to `Pending` per progress cycle (worker side,
/// before the item is handed to the JS thread).
#[derive(Clone, Copy, PartialEq, Eq)]
enum AckStateKind {
    Pending,
    CallbackOk,
    CallbackAborted,
    TimedOut,
}

struct AckShared {
    kind: AckStateKind,
    callback_at: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AckOutcome {
    Ok,
    CallbackAborted,
    TimedOut,
}

#[derive(Clone, Copy)]
enum AckRecv {
    Value(bool),
    Timeout,
    Disconnected,
}

struct AckArbitrator {
    shared: std::sync::Mutex<AckShared>,
    deadline: Instant,
}

impl AckArbitrator {
    fn new(deadline: Instant) -> Arc<Self> {
        Arc::new(Self {
            shared: std::sync::Mutex::new(AckShared {
                kind: AckStateKind::Pending,
                callback_at: None,
            }),
            deadline,
        })
    }

    fn reset_for_progress(&self) {
        let mut guard = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        if guard.kind != AckStateKind::TimedOut {
            guard.kind = AckStateKind::Pending;
            guard.callback_at = None;
        }
    }

    /// JS-thread pre-callback check: if already `TimedOut` OR at/
    /// after the deadline while still `Pending`, record `TimedOut`
    /// under the lock and report true (skip `onProgress`).
    fn check_timed_out(&self) -> bool {
        let mut guard = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        match guard.kind {
            AckStateKind::TimedOut => true,
            AckStateKind::Pending if Instant::now() >= self.deadline => {
                guard.kind = AckStateKind::TimedOut;
                true
            }
            _ => false,
        }
    }

    /// JS-thread post-callback record: returns true when the
    /// timeout wins; otherwise records the callback outcome
    /// (stamped strictly before the deadline) and returns false.
    fn record_callback(&self, ok: bool) -> bool {
        let mut guard = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        if guard.kind == AckStateKind::TimedOut {
            return true;
        }
        let now = Instant::now();
        if now >= self.deadline {
            guard.kind = AckStateKind::TimedOut;
            return true;
        }
        if guard.kind == AckStateKind::Pending {
            guard.kind = if ok {
                AckStateKind::CallbackOk
            } else {
                AckStateKind::CallbackAborted
            };
            guard.callback_at = Some(now);
        }
        false
    }

    /// Worker resolution after its ack receive settles, serialized
    /// under the same lock.
    fn resolve_worker(&self, recv: AckRecv) -> AckOutcome {
        let mut guard = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        if guard.kind == AckStateKind::TimedOut {
            return AckOutcome::TimedOut;
        }
        if let Some(at) = guard.callback_at
            && at < self.deadline
        {
            return if guard.kind == AckStateKind::CallbackAborted {
                AckOutcome::CallbackAborted
            } else {
                AckOutcome::Ok
            };
        }
        if Instant::now() >= self.deadline || matches!(recv, AckRecv::Timeout) {
            guard.kind = AckStateKind::TimedOut;
            return AckOutcome::TimedOut;
        }
        match recv {
            AckRecv::Value(true) => AckOutcome::Ok,
            AckRecv::Value(false) | AckRecv::Disconnected | AckRecv::Timeout => {
                AckOutcome::CallbackAborted
            }
        }
    }
}

const FACTORY_SOURCE: &str = concat!("(\n", include_str!("fetch.js"), "\n)");
const MAX_PAIR_COUNT: u32 = 4096;
const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
const MAX_JSON_DEPTH: usize = 128;
const MAX_JSON_NODES: usize = 100_000;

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

struct PropertyEnumGuard {
    raw: *mut qjs::JSContext,
    tab: *mut qjs::JSPropertyEnum,
    len: u32,
}

impl Drop for PropertyEnumGuard {
    fn drop(&mut self) {
        if !self.tab.is_null() {
            // SAFETY: `tab` and `len` were returned by `JS_GetOwnPropertyNames`
            // on the active `JSContext`.
            unsafe { qjs::JS_FreePropertyEnum(self.raw, self.tab, self.len) };
        }
    }
}

/// Creates the frozen public registry object for `vael:fetch`.
pub(super) fn object<'js>(ctx: &Ctx<'js>) -> Result<Object<'js>> {
    let factory: Function<'js> = ctx.eval(FACTORY_SOURCE)?;
    let host = new_null_proto_object(ctx)?;
    define_own_method(
        ctx,
        &host,
        "fetchSync",
        Function::new(ctx.clone(), host_fetch_sync)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "fetchStart",
        Function::new(ctx.clone(), host_fetch_start)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "downloadSync",
        Function::new(ctx.clone(), host_download_sync)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "isProxy",
        Function::new(ctx.clone(), host_is_proxy)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "isPlainObject",
        Function::new(ctx.clone(), host_is_plain_object)?,
        1,
    )?;
    define_own_method(
        ctx,
        &host,
        "downloadStart",
        Function::new(ctx.clone(), host_download_start)?,
        3,
    )?;
    define_own_method(
        ctx,
        &host,
        "cancelOp",
        Function::new(ctx.clone(), host_cancel_op)?,
        2,
    )?;
    define_own_method(
        ctx,
        &host,
        "decodeUtf8Strict",
        Function::new(ctx.clone(), host_decode_utf8_strict)?,
        1,
    )?;
    define_own_prop(
        ctx,
        &host,
        "boot",
        super::vael::captured_boot_intrinsics(ctx)?,
    )?;
    // Wire the private bootstrap abort hooks captured by
    // `fs_hooks`/`node_compat` (`signalState`/`signalSubscribe`,
    // built on pristine `AbortSignal.prototype` getters/methods at
    // realm setup) onto this host bag, so Lite `fetch.js` reads
    // `{ aborted, reason }` and subscribes through them — a
    // guest-shadowed `signal.aborted`/`signal.reason`/
    // `addEventListener` on a genuine `AbortSignal` can then never
    // alter fetch/download cancellation.
    #[cfg(any(feature = "vael-fs", feature = "virtual-fs", feature = "vael-fetch"))]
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
    #[cfg(any(
        feature = "vael-fetch",
        feature = "vael-log",
        feature = "vael-metrics",
        feature = "vael-trace"
    ))]
    define_own_prop(
        ctx,
        &host,
        "fetchInstrumentation",
        super::vael::fetch_instrumentation_slot(ctx)?.into_value(),
    )?;
    freeze_native(ctx, &host)?;
    let module: Object<'js> = factory.call((host,))?;
    freeze_native(ctx, &module)?;
    Ok(module)
}

fn read_strict_string<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    on_not_string: impl FnOnce() -> FetchError,
    on_surrogate: impl FnOnce() -> FetchError,
) -> Result<String> {
    if !value.is_string() {
        return Err(Exception::throw_type(ctx, &on_not_string().to_string()));
    }
    let Ok(js_str) = JsString::from_value(value.clone()) else {
        // Propagate any pending QuickJS exception; never clear/swallow it.
        throw_if_exception(ctx)?;
        return Err(Exception::throw_type(ctx, &on_not_string().to_string()));
    };
    match js_str.to_string() {
        Ok(text) => Ok(text),
        Err(rquickjs::Error::FromJs { .. } | rquickjs::Error::Utf8(_)) => {
            throw_if_exception(ctx)?;
            Err(Exception::throw_type(ctx, &on_surrogate().to_string()))
        }
        Err(_) => {
            // Propagate the pending exception instead of catching/clearing
            // it and masking it as a fetch validation error.
            throw_if_exception(ctx)?;
            Err(Exception::throw_type(ctx, &on_not_string().to_string()))
        }
    }
}

fn error_object<'js>(ctx: &Ctx<'js>, err: &FetchError) -> Result<Object<'js>> {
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
    if let FetchError::HttpStatus { status, .. } = err {
        obj.prop(
            "status",
            Property::from(f64::from(*status))
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    if let Some(url) = err.url() {
        obj.prop(
            "url",
            Property::from(url).writable().enumerable().configurable(),
        )?;
    }
    Ok(obj)
}

/// Propagates a pending QuickJS exception instead of masking it as a
/// fetch validation error (conversion failures must never be swallowed).
fn throw_if_exception<'js>(ctx: &Ctx<'js>) -> Result<()> {
    if ctx.has_exception() {
        Err(rquickjs::Error::Exception)
    } else {
        Ok(())
    }
}

fn invalid_option(reason: &'static str) -> FetchError {
    FetchError::InvalidOption { reason }
}

fn read_strict_string_type<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &'static str,
) -> Result<String> {
    read_strict_string(
        ctx,
        value,
        || invalid_option(type_msg),
        || invalid_option("string contains an unpaired UTF-16 surrogate"),
    )
}

/// Copy a request URL with a pre-copy length cap and budget
/// reservation, mirroring the V8 binding: the QuickJS string's UTF-16
/// length is checked against [`MAX_URL_BYTES`] and the conservative
/// transcode peak (`8 * utf16`, as in `parse_string_pairs`) is charged
/// to `hold` BEFORE copying, so an oversized URL fails closed before
/// copying and URL bytes count against the isolate fetch budget for
/// the hold's lifetime. The charge is trimmed to the exact retained
/// `String` capacity (16-byte floor) after copying.
fn read_bounded_url<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    hold: &mut FetchBudgetHold,
) -> Result<std::result::Result<String, FetchError>> {
    let utf16_len = js_string_utf16_len(ctx, value);
    throw_if_exception(ctx)?;
    let Some(utf16_len) = utf16_len else {
        return Err(Exception::throw_type(ctx, "URL must be a string"));
    };
    if utf16_len > MAX_URL_BYTES {
        return Ok(Err(FetchError::InvalidUrl {
            reason: "URL exceeds maximum length (64 KiB)".to_owned(),
        }));
    }
    let peak = utf16_len.saturating_mul(8).max(16);
    let prev_hold_bytes = hold.bytes();
    if let Err(err) = hold.try_grow(peak) {
        return Ok(Err(err));
    }
    let url = read_strict_string_type(ctx, value, "URL must be a string")?;
    let retained = url.capacity().max(16);
    if retained > peak {
        if let Err(err) = hold.try_grow(retained - peak) {
            return Ok(Err(err));
        }
    } else {
        hold.trim_to(prev_hold_bytes.saturating_add(retained));
    }
    Ok(Ok(url))
}

/// Exact retained bytes for a copied string pair: real `String`
/// capacities, with a non-zero floor so even an empty pair charges
/// the isolate budget (never zero). The pair's slot in the backing
/// `Vec` is NOT charged here — it is charged separately from the
/// backing `Vec`'s exact capacity (see `parse_string_pairs`), so
/// charging `size_of::<(String, String)>()` per pair on top would
/// double-count slots the `Vec` capacity charge already covers.
fn retained_pair_bytes(key: &String, val: &String) -> usize {
    key.capacity().saturating_add(val.capacity()).max(16)
}

/// Trim a pre-copy peak reservation in `hold` down to the exact
/// retained bytes charged on top of `prev_hold_bytes` (growing
/// instead when the retained allocation exceeds the peak).
fn trim_hold_to_retained(
    hold: &mut FetchBudgetHold,
    prev_hold_bytes: usize,
    peak: usize,
    retained: usize,
) -> std::result::Result<(), FetchError> {
    if retained > peak {
        hold.try_grow(retained - peak)?;
    } else {
        hold.trim_to(prev_hold_bytes.saturating_add(retained));
    }
    Ok(())
}

/// Byte-limit error for header/query pair collections (charged and
/// checked BEFORE any string is copied out of QuickJS).
fn pairs_byte_limit_error(label: &'static str) -> FetchError {
    invalid_option(if label.contains("query") {
        "request query exceeds 64 KiB limit"
    } else {
        "request headers exceed 64 KiB limit"
    })
}

fn parse_string_pairs<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    label: &'static str,
    hold: &mut FetchBudgetHold,
    max_total_bytes: usize,
) -> Result<std::result::Result<Vec<(String, String)>, FetchError>> {
    if value.is_undefined() {
        return Ok(Ok(Vec::new()));
    }
    if !value.is_object()
        || value.is_proxy()
        || unsafe { qjs::JS_IsFunction(ctx.as_raw().as_ptr(), value.as_raw()) }
    {
        return Err(Exception::throw_type(ctx, label));
    }
    if unsafe { qjs::JS_IsArray(value.as_raw()) } {
        let Some(arr) = value.as_array() else {
            return Err(Exception::throw_type(ctx, label));
        };
        let len = arr.len();
        if len > MAX_PAIR_COUNT as usize {
            return Ok(Err(invalid_option("too many header or query entries")));
        }
        // The backing `Vec<(String, String)>` slots are charged BEFORE
        // allocation: `len * size_of::<(String, String)>()` is reserved
        // in the hold before `try_reserve_exact(len)`, so the charge is
        // exactly `capacity * size_of::<(String, String)>()` from the
        // first allocation — never a per-pair slot charge stacked on
        // top of it, and never an uncharged allocation window.
        let reserved_vec_bytes = len.saturating_mul(std::mem::size_of::<(String, String)>());
        if let Err(err) = hold.try_grow(reserved_vec_bytes) {
            return Ok(Err(err));
        }
        let mut pairs = Vec::new();
        if pairs.try_reserve_exact(len).is_err() {
            return Ok(Err(FetchError::Io {
                reason: "failed to allocate header/query pairs".to_owned(),
            }));
        }
        let mut vec_cap_charged: usize = reserved_vec_bytes;
        // Cumulative header/query bytes, tracked in BOTH UTF-16 units
        // (pre-copy gate) and actual UTF-8 bytes (post-copy exact gate).
        let mut cumulative_utf16: usize = 0;
        let mut cumulative_actual: usize = 0;
        for idx in 0..len as u32 {
            let elem =
                own_array_element(ctx, arr, idx, "header/query entry must not use an accessor")?;
            let Some(elem) = elem else {
                return Err(Exception::throw_type(ctx, label));
            };
            if !elem.is_object() || elem.is_proxy() || !unsafe { qjs::JS_IsArray(elem.as_raw()) } {
                return Err(Exception::throw_type(ctx, label));
            }
            let Some(pair_arr) = elem.as_array() else {
                return Err(Exception::throw_type(ctx, label));
            };
            if pair_arr.len() != 2 {
                return Err(Exception::throw_type(ctx, label));
            }
            let Some(k_val) =
                own_array_element(ctx, pair_arr, 0, "entry key must not use an accessor")?
            else {
                return Err(Exception::throw_type(ctx, label));
            };
            let Some(v_val) =
                own_array_element(ctx, pair_arr, 1, "entry value must not use an accessor")?
            else {
                return Err(Exception::throw_type(ctx, label));
            };
            // PRE-COPY gate: UTF-16 lengths (no copy) against the REMAINING
            // byte budget first, then charge the transcode peak to the
            // isolate hold BEFORE `to_cstring`/`to_string` copies either
            // string. Many pairs referencing one large JS string
            // therefore fail closed instead of repeatedly
            // flattening/transcoding it.
            let k_utf16 = js_string_utf16_len(ctx, &k_val);
            let v_utf16 = js_string_utf16_len(ctx, &v_val);
            throw_if_exception(ctx)?;
            // BOTH entries must be strings before anything is copied:
            // a huge string key paired with a non-string value must
            // throw TypeError immediately instead of copying the
            // uncapped key and only then rejecting the value.
            let (Some(ku), Some(vu)) = (k_utf16, v_utf16) else {
                return Err(Exception::throw_type(ctx, label));
            };
            let pair_utf16 = ku.saturating_add(vu);
            if pair_utf16 > max_total_bytes.saturating_sub(cumulative_utf16) {
                return Ok(Err(pairs_byte_limit_error(label)));
            }
            // Simultaneous buffers during the copy: the C UTF-8 buffer
            // (<= 3x utf16) held by `JS_ToCStringLen2`/`to_string`, the
            // copied Rust `String` (<= 3x utf16), plus JS string storage
            // (<= 2x) = `8 * utf16` conservative peak (at minimum the
            // two simultaneous UTF-8 buffers, 6x).
            let prev_hold_bytes = hold.bytes();
            let reserved_peak = pair_utf16.saturating_mul(8);
            if let Err(err) = hold.try_grow(reserved_peak) {
                return Ok(Err(err));
            }
            let key = read_strict_string_type(ctx, &k_val, label)?;
            let val = read_strict_string_type(ctx, &v_val, label)?;
            let actual = key.len().saturating_add(val.len());
            if actual > max_total_bytes.saturating_sub(cumulative_actual) {
                return Ok(Err(pairs_byte_limit_error(label)));
            }
            // Trim the peak charge down to the exact RETAINED pair
            // capacity instead of `len()`: spare allocation stays
            // charged, and an empty pair still charges the 16-byte
            // floor (never zero) via the helper's growth path when
            // retained exceeds the zero peak.
            if let Err(err) = trim_hold_to_retained(
                hold,
                prev_hold_bytes,
                reserved_peak,
                retained_pair_bytes(&key, &val),
            ) {
                return Ok(Err(err));
            }
            cumulative_actual = cumulative_actual.saturating_add(actual);
            cumulative_utf16 = cumulative_utf16.saturating_add(pair_utf16);
            pairs.push((key, val));
            let vec_bytes = pairs
                .capacity()
                .saturating_mul(std::mem::size_of::<(String, String)>());
            if vec_bytes > vec_cap_charged {
                if let Err(err) = hold.try_grow(vec_bytes - vec_cap_charged) {
                    return Ok(Err(err));
                }
                vec_cap_charged = vec_bytes;
            }
        }
        return Ok(Ok(pairs));
    }

    let mut pairs = Vec::new();
    // Backing-`Vec` bytes charged so far: after each push the exact
    // `capacity * size_of::<(String, String)>()` is charged as a delta
    // from this value (a 1- or 2-entry record's first push allocates
    // 4 slots, which an `len`-based pre-charge would undercharge).
    let mut vec_cap_charged: usize = 0;
    let mut over_limit = false;
    let mut byte_over_limit = false;
    let mut budget_error: Option<FetchError> = None;
    let mut cumulative_utf16: usize = 0;
    let mut cumulative_actual: usize = 0;
    parse_options_raw_keys(ctx, Some(value), label, |ctx, key_val, key_utf16, val| {
        // Stop transcoding/c charging as soon as any earlier entry
        // failed a limit: remaining entries are not copied at all.
        if byte_over_limit || budget_error.is_some() {
            return Ok(());
        }
        if val.is_undefined() {
            return Ok(());
        }
        if pairs.len() >= MAX_PAIR_COUNT as usize {
            over_limit = true;
            return Ok(());
        }
        // PRE-COPY gate for BOTH strings: the key arrives still in
        // QuickJS (atom value + pre-copy UTF-16 length), so an oversized
        // record key is rejected BEFORE it is copied into Rust memory
        // and the simultaneous-buffer peak (`8 * utf16`: C UTF-8 buffer
        // <= 3x + Rust String <= 3x + JS storage <= 2x) is reserved in
        // the hold before either copy.
        throw_if_exception(ctx)?;
        let value_utf16 = js_string_utf16_len(ctx, val);
        throw_if_exception(ctx)?;
        let (Some(ku), Some(vu)) = (key_utf16, value_utf16) else {
            return Err(Exception::throw_type(ctx, label));
        };
        let pair_utf16 = ku.saturating_add(vu);
        if pair_utf16 > max_total_bytes.saturating_sub(cumulative_utf16) {
            byte_over_limit = true;
            return Ok(());
        }
        let prev_hold_bytes = hold.bytes();
        let reserved_peak = pair_utf16.saturating_mul(8);
        if let Err(err) = hold.try_grow(reserved_peak) {
            if budget_error.is_none() {
                budget_error = Some(err);
            }
            return Ok(());
        }
        let key = read_strict_string_type(ctx, key_val, label)?;
        let v = read_strict_string_type(ctx, val, label)?;
        let actual = key.len().saturating_add(v.len());
        if actual > max_total_bytes.saturating_sub(cumulative_actual) {
            // Release this dropped pair's whole peak reservation and
            // stop: the pair must not retain budget, and the guard at
            // the top of this closure prevents any further entry from
            // being transcoded.
            hold.trim_to(prev_hold_bytes);
            byte_over_limit = true;
            return Ok(());
        }
        if let Err(err) = trim_hold_to_retained(
            hold,
            prev_hold_bytes,
            reserved_peak,
            retained_pair_bytes(&key, &v),
        ) {
            if budget_error.is_none() {
                budget_error = Some(err);
            }
            return Ok(());
        }
        cumulative_actual = cumulative_actual.saturating_add(actual);
        cumulative_utf16 = cumulative_utf16.saturating_add(pair_utf16);
        // Charge the PEAK reallocation BEFORE `pairs.push` can
        // allocate: when the Vec is full, the next capacity is
        // `4` for the first push (Rust's initial allocation, not
        // 8) and `2 * cap` afterwards. During a realloc the old
        // buffer is still live while the new one is allocated, so
        // the full `next_cap * elem_size` is charged on top of the
        // already-charged old capacity; after the push the
        // reconciliation below trims the charge back to the exact
        // retained `capacity * elem_size`.
        if pairs.len() == pairs.capacity() {
            let elem_size = std::mem::size_of::<(String, String)>();
            let cap = pairs.capacity();
            let next_capacity = if cap == 0 { 4 } else { cap.saturating_mul(2) };
            let peak_bytes = next_capacity.saturating_mul(elem_size);
            if let Err(err) = hold.try_grow(peak_bytes) {
                hold.trim_to(prev_hold_bytes);
                if budget_error.is_none() {
                    budget_error = Some(err);
                }
                return Ok(());
            }
            if pairs
                .try_reserve_exact(next_capacity - pairs.len())
                .is_err()
            {
                hold.trim_to(hold.bytes().saturating_sub(peak_bytes));
                hold.trim_to(prev_hold_bytes);
                if budget_error.is_none() {
                    budget_error = Some(FetchError::Io {
                        reason: "failed to allocate header/query pairs".to_owned(),
                    });
                }
                return Ok(());
            }
            // Synthetic peak charge (old retained capacity + the
            // full new allocation) so the post-push reconciliation
            // trims exactly the realloc excess.
            vec_cap_charged = vec_cap_charged.saturating_add(peak_bytes);
        }
        pairs.push((key, v));
        let vec_bytes = pairs
            .capacity()
            .saturating_mul(std::mem::size_of::<(String, String)>());
        if vec_bytes > vec_cap_charged {
            if let Err(err) = hold.try_grow(vec_bytes - vec_cap_charged) {
                if budget_error.is_none() {
                    budget_error = Some(err);
                }
                return Ok(());
            }
            vec_cap_charged = vec_bytes;
        } else if vec_bytes < vec_cap_charged {
            hold.trim_to(hold.bytes().saturating_sub(vec_cap_charged - vec_bytes));
            vec_cap_charged = vec_bytes;
        }
        Ok(())
    })?;
    if byte_over_limit {
        return Ok(Err(pairs_byte_limit_error(label)));
    }
    if let Some(err) = budget_error {
        return Ok(Err(err));
    }
    if over_limit {
        return Ok(Err(invalid_option("too many header or query entries")));
    }
    Ok(Ok(pairs))
}

fn parse_timeout_ms<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> Result<std::result::Result<Option<Duration>, FetchError>> {
    if value.is_undefined() {
        return Ok(Ok(None));
    }
    let Some(num) = value.as_number().filter(|_| value.is_number()) else {
        return Err(Exception::throw_type(ctx, "timeoutMs must be a number"));
    };
    let max_ms = MAX_TIMEOUT.as_secs_f64() * 1000.0;
    if !num.is_finite() || num <= 0.0 || num > max_ms {
        return Ok(Err(invalid_option(
            "timeoutMs must be between 0 and 600000 ms",
        )));
    }
    let dur = Duration::from_secs_f64(num / 1000.0);
    if dur.is_zero() {
        return Ok(Err(invalid_option("timeoutMs must be greater than zero")));
    }
    Ok(Ok(Some(dur)))
}

fn parse_bounded_usize<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    min: usize,
    max: usize,
    type_msg: &'static str,
    reason: &'static str,
) -> Result<std::result::Result<Option<usize>, FetchError>> {
    if value.is_undefined() {
        return Ok(Ok(None));
    }
    let Some(num) = value.as_number().filter(|_| value.is_number()) else {
        return Err(Exception::throw_type(ctx, type_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || num < min as f64 || num > max as f64 {
        return Ok(Err(invalid_option(reason)));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(Ok(Some(num as usize)))
}

fn parse_bounded_u64<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    min: u64,
    max: u64,
    type_msg: &'static str,
    reason: &'static str,
) -> Result<std::result::Result<Option<u64>, FetchError>> {
    if value.is_undefined() {
        return Ok(Ok(None));
    }
    let Some(num) = value.as_number().filter(|_| value.is_number()) else {
        return Err(Exception::throw_type(ctx, type_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || num < min as f64 || num > max as f64 {
        return Ok(Err(invalid_option(reason)));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(Ok(Some(num as u64)))
}

fn parse_bool_opt<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    type_msg: &'static str,
) -> Result<Option<bool>> {
    if value.is_undefined() {
        return Ok(None);
    }
    value
        .as_bool()
        .map(Some)
        .ok_or_else(|| Exception::throw_type(ctx, type_msg))
}

fn parse_user_agent_opt<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<Option<Option<String>>> {
    if value.is_undefined() {
        return Ok(None);
    }
    if value.is_null() {
        return Ok(Some(None));
    }
    read_strict_string_type(ctx, value, "userAgent must be a string or null").map(|s| Some(Some(s)))
}

fn qjs_json_append<'js>(
    ctx: &Ctx<'js>,
    out: &mut Vec<u8>,
    part: &[u8],
    hold: &mut FetchBudgetHold,
) -> Result<std::result::Result<(), FetchError>> {
    if part.is_empty() {
        return Ok(Ok(()));
    }
    let Some(next) = out.len().checked_add(part.len()) else {
        return Ok(Err(invalid_option("request body exceeds 64 MiB limit")));
    };
    if next > vaeljs_std::fetch::MAX_REQUEST_BODY_BYTES {
        return Ok(Err(invalid_option("request body exceeds 64 MiB limit")));
    }
    match charge_budget(ctx, part.len(), hold) {
        Ok(Ok(())) => {}
        Ok(Err(err)) => return Ok(Err(err)),
        Err(err) => return Err(err),
    }
    if out.try_reserve_exact(part.len()).is_err() {
        return Ok(Err(FetchError::Io {
            reason: "failed to allocate json body".to_owned(),
        }));
    }
    out.extend_from_slice(part);
    Ok(Ok(()))
}

struct QjsJsonWriter<'a, 'js> {
    ctx: &'a Ctx<'js>,
    out: &'a mut Vec<u8>,
    hold: &'a mut FetchBudgetHold,
    failure: Option<FetchError>,
    fatal: bool,
}

impl std::io::Write for QjsJsonWriter<'_, '_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match qjs_json_append(self.ctx, self.out, buf, self.hold) {
            Ok(Ok(())) => Ok(buf.len()),
            Ok(Err(err)) => {
                self.failure = Some(err);
                Err(std::io::Error::other("json serialization failed"))
            }
            Err(_) => {
                self.fatal = true;
                Err(std::io::Error::other("json serialization failed"))
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

macro_rules! qjs_json_to_writer {
    ($ctx:expr, $out:expr, $hold:expr, $value:expr) => {{
        let mut writer = QjsJsonWriter {
            ctx: $ctx,
            out: &mut *$out,
            hold: &mut *$hold,
            failure: None,
            fatal: false,
        };
        let result = serde_json::to_writer(&mut writer, $value);
        let failure = writer.failure.take();
        let fatal = writer.fatal;
        drop(writer);
        if fatal {
            return Err(rquickjs::Error::Unknown);
        }
        if let Some(err) = failure {
            return Ok(Err(err));
        }
        if result.is_err() {
            return Ok(Err(invalid_option("failed to serialize json option")));
        }
    }};
}

#[allow(clippy::too_many_arguments)]
fn qjs_write_json<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    depth: usize,
    nodes: &mut usize,
    ancestors: &mut Vec<Value<'js>>,
    hold: &mut FetchBudgetHold,
    out: &mut Vec<u8>,
) -> Result<std::result::Result<(), FetchError>> {
    if depth > MAX_JSON_DEPTH {
        return Ok(Err(invalid_option("json body nesting depth exceeds limit")));
    }
    if *nodes >= MAX_JSON_NODES {
        return Ok(Err(invalid_option("json body exceeds maximum node count")));
    }
    *nodes += 1;

    if value.is_null() {
        return qjs_json_append(ctx, out, b"null", hold);
    }
    if let Some(b) = value.as_bool() {
        return qjs_json_append(ctx, out, if b { b"true" } else { b"false" }, hold);
    }
    if value.is_number() {
        let Some(num) = value.as_number() else {
            return Ok(Err(invalid_option("invalid number in json option")));
        };
        if !num.is_finite() {
            return Ok(Err(invalid_option(
                "json option must not contain NaN or Infinity",
            )));
        }
        if num.fract() == 0.0 && (-MAX_SAFE_INTEGER_F64..=MAX_SAFE_INTEGER_F64).contains(&num) {
            #[allow(clippy::cast_possible_truncation)]
            let int = num as i64;
            qjs_json_to_writer!(ctx, out, hold, &int);
            return Ok(Ok(()));
        }
        let Some(number) = serde_json::Number::from_f64(num) else {
            return Ok(Err(invalid_option(
                "invalid floating-point number in json option",
            )));
        };
        qjs_json_to_writer!(ctx, out, hold, &number);
        return Ok(Ok(()));
    }
    if value.is_string() {
        let Ok(js_str) = JsString::from_value(value.clone()) else {
            throw_if_exception(ctx)?;
            return Ok(Err(invalid_option("json string expected")));
        };
        // Check JS string length BEFORE copying it into a Rust string.
        let utf16_len = js_string_utf16_len(ctx, value);
        throw_if_exception(ctx)?;
        if utf16_len.is_some_and(|len| len > vaeljs_std::fetch::MAX_REQUEST_BODY_BYTES) {
            return Ok(Err(FetchError::Limit));
        }
        // Reserve the QuickJS peak (`utf16_len * 5` = flattened rope
        // <=2x plus UTF-8 transcode <=3x, both live at once) BEFORE
        // transcoding; the hold is declared before the temporary view so
        // the view drops before the charge is released, then trim to exact.
        let worst_peak = utf16_len
            .map(|len| len.saturating_mul(5))
            .unwrap_or(vaeljs_std::fetch::MAX_REQUEST_BODY_BYTES);
        let mut temp_hold = FetchBudgetHold::new(hold.budget());
        if let Err(err) = temp_hold.try_grow(worst_peak) {
            return Ok(Err(err));
        }
        let Ok(view) = js_str.to_cstring() else {
            throw_if_exception(ctx)?;
            return Ok(Err(invalid_option("json string expected")));
        };
        let utf8_len = view.as_bytes().len();
        if utf8_len > vaeljs_std::fetch::MAX_REQUEST_BODY_BYTES {
            return Ok(Err(FetchError::Limit));
        }
        // Keep the worst-case reservation held while the QuickJS transcode
        // buffer (`view`) is live; trim only after it is dropped below.
        let Ok(text) = std::str::from_utf8(view.as_bytes()) else {
            return Ok(Err(invalid_option(
                "json option contains an unpaired UTF-16 surrogate",
            )));
        };
        qjs_json_to_writer!(ctx, out, hold, text);
        drop(view);
        temp_hold.trim_to(utf8_len);
        return Ok(Ok(()));
    }
    let raw_ctx = ctx.as_raw().as_ptr();
    if value.is_undefined()
        || value.is_symbol()
        || value.is_big_int()
        || value.is_proxy()
        || unsafe { qjs::JS_IsFunction(raw_ctx, value.as_raw()) }
    {
        return Ok(Err(invalid_option(
            "json option contains an unsupported value",
        )));
    }
    if unsafe { qjs::JS_IsArray(value.as_raw()) } {
        let Some(arr) = value.as_array() else {
            return Ok(Err(invalid_option("invalid array in json option")));
        };
        if ancestors.iter().any(|a| a == value) {
            return Ok(Err(invalid_option(
                "json option contains a circular reference",
            )));
        }
        let len = arr.len();
        if len > MAX_JSON_NODES - *nodes {
            return Ok(Err(invalid_option("json array exceeds maximum node count")));
        }
        ancestors.push(value.clone());
        let result = (|| -> Result<std::result::Result<(), FetchError>> {
            match qjs_json_append(ctx, out, b"[", hold)? {
                Ok(()) => {}
                Err(err) => return Ok(Err(err)),
            }
            for idx in 0..len as u32 {
                // Charge holes/undefined elements against the node cap.
                if *nodes >= MAX_JSON_NODES {
                    return Ok(Err(invalid_option("json body exceeds maximum node count")));
                }
                *nodes += 1;
                if idx > 0 {
                    match qjs_json_append(ctx, out, b",", hold)? {
                        Ok(()) => {}
                        Err(err) => return Ok(Err(err)),
                    }
                }
                let elem = own_array_element(
                    ctx,
                    arr,
                    idx,
                    "options must not contain accessor properties",
                )?;
                match elem {
                    Some(v) if !v.is_undefined() => {
                        match qjs_write_json(ctx, &v, depth + 1, nodes, ancestors, hold, out)? {
                            Ok(()) => {}
                            Err(fe) => return Ok(Err(fe)),
                        }
                    }
                    _ => match qjs_json_append(ctx, out, b"null", hold)? {
                        Ok(()) => {}
                        Err(err) => return Ok(Err(err)),
                    },
                }
            }
            match qjs_json_append(ctx, out, b"]", hold)? {
                Ok(()) => {}
                Err(err) => return Ok(Err(err)),
            }
            Ok(Ok(()))
        })();
        ancestors.pop();
        return result;
    }
    if value.is_object() {
        let proto = get_prototype(ctx, value.as_raw())?;
        let plain = Object::new(ctx.clone())?;
        let plain_proto = get_prototype(ctx, plain.as_raw())?;
        if !proto.is_null() && proto != plain_proto {
            return Ok(Err(invalid_option(
                "json option objects must be plain objects",
            )));
        }
        let raw_val = value.as_raw();
        if ancestors.iter().any(|a| a == value) {
            return Ok(Err(invalid_option(
                "json option contains a circular reference",
            )));
        }
        let mut tab: *mut qjs::JSPropertyEnum = std::ptr::null_mut();
        let mut len: u32 = 0;
        let flags = (qjs::JS_GPN_STRING_MASK | qjs::JS_GPN_SYMBOL_MASK) as std::ffi::c_int;
        let rc =
            unsafe { qjs::JS_GetOwnPropertyNames(raw_ctx, &mut tab, &mut len, raw_val, flags) };
        let _guard = PropertyEnumGuard {
            raw: raw_ctx,
            tab,
            len,
        };
        if rc < 0 {
            if ctx.has_exception() {
                return Err(rquickjs::Error::Exception);
            }
            return Ok(Err(invalid_option(
                "failed to enumerate json object properties",
            )));
        }
        ancestors.push(value.clone());
        let result = (|| -> Result<std::result::Result<(), FetchError>> {
            match qjs_json_append(ctx, out, b"{", hold)? {
                Ok(()) => {}
                Err(err) => return Ok(Err(err)),
            }
            let mut wrote_any = false;
            for i in 0..len {
                // Charge every enumerated property (symbol, non-enumerable,
                // and undefined-valued skips included) against the node cap.
                if *nodes >= MAX_JSON_NODES {
                    return Ok(Err(invalid_option("json body exceeds maximum node count")));
                }
                *nodes += 1;
                let atom = unsafe { (*tab.add(i as usize)).atom };
                let raw_atom_val = unsafe { qjs::JS_AtomToValue(raw_ctx, atom) };
                // A failed atom conversion leaves a pending exception
                // value: surface it immediately instead of wrapping it
                // as a normal value and continuing to serialize.
                if unsafe { qjs::JS_IsException(raw_atom_val) } {
                    return Err(rquickjs::Error::Exception);
                }
                throw_if_exception(ctx)?;
                let atom_val = unsafe { Value::from_raw(ctx.clone(), raw_atom_val) };
                if atom_val.is_symbol() {
                    continue;
                }
                let mut desc = MaybeUninit::<qjs::JSPropertyDescriptor>::uninit();
                let found =
                    unsafe { qjs::JS_GetOwnProperty(raw_ctx, desc.as_mut_ptr(), raw_val, atom) };
                if found < 0 {
                    // Propagate JS exceptions from descriptor inspection
                    // instead of swallowing them.
                    return Err(rquickjs::Error::Exception);
                }
                if found == 0 {
                    continue;
                }
                let desc = unsafe { desc.assume_init() };
                let field_val = unsafe { Value::from_raw(ctx.clone(), desc.value) };
                let _getter = unsafe { Value::from_raw(ctx.clone(), desc.getter) };
                let _setter = unsafe { Value::from_raw(ctx.clone(), desc.setter) };
                if (desc.flags as u32 & qjs::JS_PROP_GETSET) != 0 {
                    return Err(Exception::throw_type(
                        ctx,
                        "options must not contain accessor properties",
                    ));
                }
                if (desc.flags as u32 & qjs::JS_PROP_ENUMERABLE) == 0 || field_val.is_undefined() {
                    continue;
                }
                let Ok(js_str) = JsString::from_value(atom_val.clone()) else {
                    throw_if_exception(ctx)?;
                    return Ok(Err(invalid_option("json property key must be a string")));
                };
                let key_utf16_len = js_string_utf16_len(ctx, &atom_val);
                throw_if_exception(ctx)?;
                if key_utf16_len.is_some_and(|len| len > vaeljs_std::fetch::MAX_REQUEST_BODY_BYTES)
                {
                    return Ok(Err(invalid_option("request body exceeds 64 MiB limit")));
                }
                // Reserve worst-case peak (`utf16_len * 5`) BEFORE transcoding,
                // declared before the temporary view/key text so both drop
                // before the charge releases; trim to exact afterwards.
                let worst_key = key_utf16_len
                    .map(|len| len.saturating_mul(5))
                    .unwrap_or(vaeljs_std::fetch::MAX_REQUEST_BODY_BYTES);
                let mut temp_hold = FetchBudgetHold::new(hold.budget());
                if let Err(err) = temp_hold.try_grow(worst_key) {
                    return Ok(Err(err));
                }
                let Ok(view) = js_str.to_cstring() else {
                    throw_if_exception(ctx)?;
                    return Ok(Err(invalid_option("json property key must be a string")));
                };
                let key_len = view.as_bytes().len();
                if key_len > vaeljs_std::fetch::MAX_REQUEST_BODY_BYTES {
                    return Ok(Err(invalid_option("request body exceeds 64 MiB limit")));
                }
                // Keep the worst-case reservation held while the QuickJS
                // transcode buffer (`view`) is live; trim only after drop.
                let Ok(key_text) = std::str::from_utf8(view.as_bytes()) else {
                    return Ok(Err(invalid_option(
                        "json property key contains an unpaired UTF-16 surrogate",
                    )));
                };
                if wrote_any {
                    match qjs_json_append(ctx, out, b",", hold)? {
                        Ok(()) => {}
                        Err(err) => return Ok(Err(err)),
                    }
                }
                qjs_json_to_writer!(ctx, out, hold, key_text);
                match qjs_json_append(ctx, out, b":", hold)? {
                    Ok(()) => {}
                    Err(err) => return Ok(Err(err)),
                }
                drop(view);
                temp_hold.trim_to(key_len);
                match qjs_write_json(ctx, &field_val, depth + 1, nodes, ancestors, hold, out)? {
                    Ok(()) => {}
                    Err(fe) => return Ok(Err(fe)),
                }
                wrote_any = true;
            }
            match qjs_json_append(ctx, out, b"}", hold)? {
                Ok(()) => {}
                Err(err) => return Ok(Err(err)),
            }
            Ok(Ok(()))
        })();
        ancestors.pop();
        return result;
    }
    Ok(Err(invalid_option(
        "json option contains an unsupported value",
    )))
}

fn parse_body_or_json<'js>(
    ctx: &Ctx<'js>,
    body_val: Option<&Value<'js>>,
    json_val: Option<&Value<'js>>,
    hold: &mut FetchBudgetHold,
) -> Result<std::result::Result<FetchBody, FetchError>> {
    let has_body = body_val.is_some_and(|v| !v.is_undefined());
    let has_json = json_val.is_some_and(|v| !v.is_undefined());
    if has_body && has_json {
        return Ok(Err(invalid_option(
            "body and json options are mutually exclusive",
        )));
    }
    if let Some(body) = body_val
        && !body.is_undefined()
    {
        if body.is_string() {
            let js_str = match JsString::from_value(body.clone()) {
                Ok(js_str) => js_str,
                Err(_) => {
                    throw_if_exception(ctx)?;
                    return Err(Exception::throw_type(
                        ctx,
                        "body must be a string or Uint8Array",
                    ));
                }
            };
            let utf16_len = js_string_utf16_len(ctx, body);
            throw_if_exception(ctx)?;
            if utf16_len.is_some_and(|len| len > vaeljs_std::fetch::MAX_REQUEST_BODY_BYTES) {
                return Ok(Err(invalid_option("request body exceeds 64 MiB limit")));
            }
            // Reserve worst-case peak (`utf16_len * 5`) on the long-lived hold
            // BEFORE transcoding, then trim to the exact UTF-8 length.
            let base_bytes = hold.bytes();
            let worst_peak = utf16_len
                .map(|len| len.saturating_mul(5))
                .unwrap_or(vaeljs_std::fetch::MAX_REQUEST_BODY_BYTES);
            if let Err(err) = charge_budget(ctx, worst_peak, hold)? {
                return Ok(Err(err));
            }
            let view = match js_str.to_cstring() {
                Ok(view) => view,
                Err(_) => {
                    hold.trim_to(base_bytes);
                    throw_if_exception(ctx)?;
                    return Err(Exception::throw_type(
                        ctx,
                        "body must be a string or Uint8Array",
                    ));
                }
            };
            let utf8_len = view.as_bytes().len();
            if utf8_len > vaeljs_std::fetch::MAX_REQUEST_BODY_BYTES {
                drop(view);
                hold.trim_to(base_bytes);
                return Ok(Err(invalid_option("request body exceeds 64 MiB limit")));
            }
            // Charge BOTH the live transcode buffer (worst-case reservation
            // above) AND the Rust `String` copy during their brief overlap:
            // reserve the copy's exact bytes on top of the worst case
            // before copying, then release the transcode reservation right
            // after `view` is dropped, leaving only the exact copy charged.
            if let Err(err) = charge_budget(ctx, utf8_len, hold)? {
                drop(view);
                hold.trim_to(base_bytes);
                return Ok(Err(err));
            }
            let text = match std::str::from_utf8(view.as_bytes()) {
                Ok(text) => text,
                Err(_) => {
                    drop(view);
                    hold.trim_to(base_bytes);
                    return Ok(Err(invalid_option(
                        "body string contains an unpaired UTF-16 surrogate",
                    )));
                }
            };
            let text = text.to_owned();
            drop(view);
            hold.trim_to(base_bytes.saturating_add(utf8_len));
            return Ok(Ok(FetchBody::Text(text)));
        }
        let len =
            with_uint8_array_bytes(ctx, body, "body must be a string or Uint8Array", |slice| {
                Ok(slice.len())
            })?;
        if let Err(err) = charge_budget(ctx, len, hold)? {
            return Ok(Err(err));
        }
        let bytes =
            with_uint8_array_bytes(ctx, body, "body must be a string or Uint8Array", |slice| {
                Ok(slice.to_vec())
            })?;
        return Ok(Ok(FetchBody::Bytes(bytes)));
    }
    if let Some(json) = json_val
        && !json.is_undefined()
    {
        let mut nodes = 0usize;
        let mut ancestors = Vec::new();
        let mut out = Vec::new();
        return match qjs_write_json(ctx, json, 0, &mut nodes, &mut ancestors, hold, &mut out)? {
            Ok(()) => Ok(Ok(FetchBody::JsonRaw(out))),
            Err(e) => Ok(Err(e)),
        };
    }
    Ok(Ok(FetchBody::None))
}

#[derive(Default)]
struct RawFetchFields<'js> {
    method: Option<Value<'js>>,
    headers: Option<Value<'js>>,
    query: Option<Value<'js>>,
    bearer_token: Option<Value<'js>>,
    body: Option<Value<'js>>,
    json: Option<Value<'js>>,
    timeout_ms: Option<Value<'js>>,
    max_response_bytes: Option<Value<'js>>,
    max_redirects: Option<Value<'js>>,
    allow_private_ips: Option<Value<'js>>,
    allow_insecure_redirects: Option<Value<'js>>,
    keep_alive: Option<Value<'js>>,
    redirect: Option<Value<'js>>,
    tls_ca: Option<Value<'js>>,
    tls_cert: Option<Value<'js>>,
    tls_key: Option<Value<'js>>,
    proxy: Option<Value<'js>>,
    user_agent: Option<Value<'js>>,
    signal: Option<Value<'js>>,
}

struct ParsedSignal<'js> {
    has_signal: bool,
    aborted: bool,
    reason: Option<Value<'js>>,
}

/// Pristine abort-state probe through the private bootstrap
/// `signalState` hook captured by `fs_hooks`/`node_compat`
/// (prototype getters + brand check, immune to guest-shadowed
/// `aborted`/`reason`). Returns `None` when no hook is wired or
/// the value is not a genuine `AbortSignal` (fake signal-like
/// objects keep the legacy mutable-read path below).
#[cfg(any(feature = "vael-fs", feature = "virtual-fs", feature = "vael-fetch"))]
fn pristine_signal_state<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
) -> Result<Option<(bool, Option<Value<'js>>)>> {
    let Some(saved_hooks) = ctx
        .userdata::<super::vael::VaelState>()
        .and_then(|state| state.fs_signal_hooks.borrow().clone())
    else {
        return Ok(None);
    };
    let hooks: Object<'js> = saved_hooks.restore(ctx)?;
    let Ok(func) = hooks.get::<_, Function<'js>>("signalState") else {
        return Ok(None);
    };
    let state_val: Value<'js> = func.call((val.clone(),))?;
    let Some(state_obj) = state_val.as_object() else {
        return Ok(None);
    };
    let aborted_val: Value<'js> = state_obj.get("aborted")?;
    let Some(aborted) = aborted_val.as_bool() else {
        return Ok(None);
    };
    let reason = if aborted {
        Some(state_obj.get::<_, Value<'js>>("reason")?)
    } else {
        None
    };
    Ok(Some((aborted, reason)))
}

fn validate_signal_opt<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
) -> Result<ParsedSignal<'js>> {
    let Some(val) = value else {
        return Ok(ParsedSignal {
            has_signal: false,
            aborted: false,
            reason: None,
        });
    };
    if val.is_undefined() {
        return Ok(ParsedSignal {
            has_signal: false,
            aborted: false,
            reason: None,
        });
    }
    // Genuine `AbortSignal`: pristine bootstrap state wins over
    // any instance-shadowed `aborted`/`reason`/`addEventListener`.
    #[cfg(any(feature = "vael-fs", feature = "virtual-fs", feature = "vael-fetch"))]
    if let Some((aborted, reason)) = pristine_signal_state(ctx, val)? {
        return Ok(ParsedSignal {
            has_signal: true,
            aborted,
            reason,
        });
    }
    let Some(obj) = val.as_object() else {
        return Err(Exception::throw_type(
            ctx,
            "options.signal must be an AbortSignal",
        ));
    };
    let aborted_val: Value<'js> = obj.get("aborted")?;
    let Some(aborted) = aborted_val.as_bool() else {
        return Err(Exception::throw_type(
            ctx,
            "options.signal must be an AbortSignal",
        ));
    };
    let add_listener: Value<'js> = obj.get("addEventListener")?;
    if !add_listener.is_function() {
        return Err(Exception::throw_type(
            ctx,
            "options.signal must be an AbortSignal",
        ));
    }
    let reason = if aborted {
        Some(obj.get::<_, Value<'js>>("reason")?)
    } else {
        None
    };
    Ok(ParsedSignal {
        has_signal: true,
        aborted,
        reason,
    })
}

fn aborted_object<'js>(ctx: &Ctx<'js>, reason: Option<Value<'js>>) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    obj.prop(
        "ok",
        Property::from(false).writable().enumerable().configurable(),
    )?;
    obj.prop(
        "aborted",
        Property::from(true).writable().enumerable().configurable(),
    )?;
    if let Some(reason) = reason {
        obj.prop(
            "reason",
            Property::from(reason)
                .writable()
                .enumerable()
                .configurable(),
        )?;
    }
    Ok(obj)
}

#[allow(clippy::too_many_arguments)]
fn apply_shared_lite<'js>(
    ctx: &Ctx<'js>,
    allow_insecure: &mut bool,
    keep_alive: &mut bool,
    redirect: &mut RedirectPolicy,
    tls_ca: &mut Option<PathBuf>,
    tls_cert: &mut Option<PathBuf>,
    tls_key: &mut Option<PathBuf>,
    proxy: &mut Option<String>,
    allow_insecure_val: Option<&Value<'js>>,
    keep_alive_val: Option<&Value<'js>>,
    redirect_val: Option<&Value<'js>>,
    tls_ca_val: Option<&Value<'js>>,
    tls_cert_val: Option<&Value<'js>>,
    tls_key_val: Option<&Value<'js>>,
    proxy_val: Option<&Value<'js>>,
) -> Result<std::result::Result<(), FetchError>> {
    if let Some(val) = allow_insecure_val
        && let Some(flag) = parse_bool_opt(ctx, val, "allowInsecureRedirects must be a boolean")?
    {
        *allow_insecure = flag;
    }
    if let Some(val) = keep_alive_val
        && let Some(flag) = parse_bool_opt(ctx, val, "keepAlive must be a boolean")?
    {
        *keep_alive = flag;
    }
    if let Some(val) = redirect_val
        && !val.is_undefined()
    {
        let text = read_strict_string_type(ctx, val, "redirect must be a string")?;
        *redirect = match text.as_str() {
            "follow" => RedirectPolicy::Follow,
            "manual" => RedirectPolicy::Manual,
            "error" => RedirectPolicy::Error,
            _ => {
                return Err(Exception::throw_type(
                    ctx,
                    "redirect must be \"follow\", \"manual\", or \"error\"",
                ));
            }
        };
    }
    if let Some(val) = tls_ca_val
        && !val.is_undefined()
    {
        *tls_ca = Some(PathBuf::from(read_strict_string_type(
            ctx,
            val,
            "tlsCaPemPath must be a string",
        )?));
    }
    if let Some(val) = tls_cert_val
        && !val.is_undefined()
    {
        *tls_cert = Some(PathBuf::from(read_strict_string_type(
            ctx,
            val,
            "tlsClientCertPemPath must be a string",
        )?));
    }
    if let Some(val) = tls_key_val
        && !val.is_undefined()
    {
        *tls_key = Some(PathBuf::from(read_strict_string_type(
            ctx,
            val,
            "tlsClientKeyPemPath must be a string",
        )?));
    }
    if let Some(val) = proxy_val
        && !val.is_undefined()
    {
        *proxy = Some(read_strict_string_type(ctx, val, "proxy must be a string")?);
    }
    Ok(Ok(()))
}

fn build_fetch_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    hold: &mut FetchBudgetHold,
) -> Result<std::result::Result<(FetchOptions, ParsedSignal<'js>), FetchError>> {
    let mut fields = RawFetchFields::default();
    let mut unknown = false;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |_ctx, key, val| {
            if unknown {
                return Ok(());
            }
            match key {
                "method" => fields.method = Some(val.clone()),
                "headers" => fields.headers = Some(val.clone()),
                "query" => fields.query = Some(val.clone()),
                "bearerToken" => fields.bearer_token = Some(val.clone()),
                "body" => fields.body = Some(val.clone()),
                "json" => fields.json = Some(val.clone()),
                "timeoutMs" => fields.timeout_ms = Some(val.clone()),
                "maxResponseBytes" => fields.max_response_bytes = Some(val.clone()),
                "maxRedirects" => fields.max_redirects = Some(val.clone()),
                "allowPrivateIps" => fields.allow_private_ips = Some(val.clone()),
                "allowInsecureRedirects" => fields.allow_insecure_redirects = Some(val.clone()),
                "keepAlive" => fields.keep_alive = Some(val.clone()),
                "redirect" => fields.redirect = Some(val.clone()),
                "tlsCaPemPath" => fields.tls_ca = Some(val.clone()),
                "tlsClientCertPemPath" => fields.tls_cert = Some(val.clone()),
                "tlsClientKeyPemPath" => fields.tls_key = Some(val.clone()),
                "proxy" => fields.proxy = Some(val.clone()),
                "userAgent" => fields.user_agent = Some(val.clone()),
                "signal" => fields.signal = Some(val.clone()),
                _ => unknown = true,
            }
            Ok(())
        },
    )?;
    if unknown {
        return Err(Exception::throw_type(ctx, "unknown fetch option"));
    }
    let signal = validate_signal_opt(ctx, fields.signal.as_ref())?;

    let mut opts = FetchOptions::new();

    if let Some(ref val) = fields.method
        && !val.is_undefined()
    {
        opts.method = read_strict_string_type(ctx, val, "method must be a string")?;
    }

    if let Some(ref val) = fields.headers {
        match parse_string_pairs(
            ctx,
            val,
            "headers must be a plain object or [name, value] array",
            hold,
            MAX_REQUEST_HEADER_BYTES,
        )? {
            Ok(pairs) => opts.headers = pairs,
            Err(e) => return Ok(Err(e)),
        }
    }

    if let Some(ref val) = fields.query {
        match parse_string_pairs(
            ctx,
            val,
            "query must be a plain object or [key, value] array",
            hold,
            MAX_REQUEST_HEADER_BYTES,
        )? {
            Ok(pairs) => opts.query = pairs,
            Err(e) => return Ok(Err(e)),
        }
    }

    if let Some(ref val) = fields.bearer_token
        && !val.is_undefined()
    {
        let token = read_strict_string_type(ctx, val, "bearerToken must be a string")?;
        opts.bearer_token = Some(Zeroizing::new(token));
    }

    match parse_body_or_json(ctx, fields.body.as_ref(), fields.json.as_ref(), hold)? {
        Ok(body) => opts.body = body,
        Err(e) => return Ok(Err(e)),
    }

    if let Some(ref val) = fields.timeout_ms {
        match parse_timeout_ms(ctx, val)? {
            Ok(Some(dur)) => opts.timeout = dur,
            Ok(None) => {}
            Err(e) => return Ok(Err(e)),
        }
    }

    if let Some(ref val) = fields.max_response_bytes {
        match parse_bounded_usize(
            ctx,
            val,
            1,
            MAX_ALLOWED_RESPONSE_BYTES,
            "maxResponseBytes must be a number",
            "maxResponseBytes must be an integer between 1 and 268435456",
        )? {
            Ok(Some(n)) => opts.max_response_bytes = n,
            Ok(None) => {}
            Err(e) => return Ok(Err(e)),
        }
    }

    if let Some(ref val) = fields.max_redirects {
        match parse_bounded_usize(
            ctx,
            val,
            0,
            MAX_ALLOWED_REDIRECTS,
            "maxRedirects must be a number",
            "maxRedirects must be an integer between 0 and 20",
        )? {
            Ok(Some(n)) => opts.max_redirects = n,
            Ok(None) => {}
            Err(e) => return Ok(Err(e)),
        }
    }

    if let Some(ref val) = fields.allow_private_ips
        && let Some(b) = parse_bool_opt(ctx, val, "allowPrivateIps must be a boolean")?
    {
        opts.allow_private_ips = b;
    }

    if let Some(ref val) = fields.user_agent
        && let Some(ua) = parse_user_agent_opt(ctx, val)?
    {
        opts.user_agent = ua;
    }
    if let Err(err) = apply_shared_lite(
        ctx,
        &mut opts.allow_insecure_redirects,
        &mut opts.keep_alive,
        &mut opts.redirect,
        &mut opts.tls_ca_pem_path,
        &mut opts.tls_client_cert_pem_path,
        &mut opts.tls_client_key_pem_path,
        &mut opts.proxy,
        fields.allow_insecure_redirects.as_ref(),
        fields.keep_alive.as_ref(),
        fields.redirect.as_ref(),
        fields.tls_ca.as_ref(),
        fields.tls_cert.as_ref(),
        fields.tls_key.as_ref(),
        fields.proxy.as_ref(),
    )? {
        return Ok(Err(err));
    }

    Ok(Ok((opts, signal)))
}

#[derive(Default)]
struct RawDownloadFields<'js> {
    headers: Option<Value<'js>>,
    query: Option<Value<'js>>,
    bearer_token: Option<Value<'js>>,
    timeout_ms: Option<Value<'js>>,
    max_redirects: Option<Value<'js>>,
    allow_private_ips: Option<Value<'js>>,
    allow_insecure_redirects: Option<Value<'js>>,
    keep_alive: Option<Value<'js>>,
    redirect: Option<Value<'js>>,
    tls_ca: Option<Value<'js>>,
    tls_cert: Option<Value<'js>>,
    tls_key: Option<Value<'js>>,
    proxy: Option<Value<'js>>,
    user_agent: Option<Value<'js>>,
    max_bytes: Option<Value<'js>>,
    expected_sha256: Option<Value<'js>>,
    overwrite: Option<Value<'js>>,
    on_progress: Option<Value<'js>>,
    signal: Option<Value<'js>>,
}

type ParsedDownloadOptions<'js> =
    std::result::Result<(DownloadOptions, Option<Function<'js>>, ParsedSignal<'js>), FetchError>;

fn build_download_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<&Value<'js>>,
    hold: &mut FetchBudgetHold,
) -> Result<ParsedDownloadOptions<'js>> {
    let mut fields = RawDownloadFields::default();
    let mut unknown = false;
    parse_options(
        ctx,
        value,
        "options must be a plain object",
        |_ctx, key, val| {
            if unknown {
                return Ok(());
            }
            match key {
                "headers" => fields.headers = Some(val.clone()),
                "query" => fields.query = Some(val.clone()),
                "bearerToken" => fields.bearer_token = Some(val.clone()),
                "timeoutMs" => fields.timeout_ms = Some(val.clone()),
                "maxRedirects" => fields.max_redirects = Some(val.clone()),
                "allowPrivateIps" => fields.allow_private_ips = Some(val.clone()),
                "allowInsecureRedirects" => fields.allow_insecure_redirects = Some(val.clone()),
                "keepAlive" => fields.keep_alive = Some(val.clone()),
                "redirect" => fields.redirect = Some(val.clone()),
                "tlsCaPemPath" => fields.tls_ca = Some(val.clone()),
                "tlsClientCertPemPath" => fields.tls_cert = Some(val.clone()),
                "tlsClientKeyPemPath" => fields.tls_key = Some(val.clone()),
                "proxy" => fields.proxy = Some(val.clone()),
                "userAgent" => fields.user_agent = Some(val.clone()),
                "maxBytes" => fields.max_bytes = Some(val.clone()),
                "expectedSha256" => fields.expected_sha256 = Some(val.clone()),
                "overwrite" => fields.overwrite = Some(val.clone()),
                "onProgress" => fields.on_progress = Some(val.clone()),
                "signal" => fields.signal = Some(val.clone()),
                _ => unknown = true,
            }
            Ok(())
        },
    )?;
    if unknown {
        return Err(Exception::throw_type(ctx, "unknown download option"));
    }
    let signal = validate_signal_opt(ctx, fields.signal.as_ref())?;

    let mut opts = DownloadOptions::new();

    if let Some(ref val) = fields.headers {
        match parse_string_pairs(
            ctx,
            val,
            "headers must be a plain object or [name, value] array",
            hold,
            MAX_REQUEST_HEADER_BYTES,
        )? {
            Ok(pairs) => opts.headers = pairs,
            Err(e) => return Ok(Err(e)),
        }
    }

    if let Some(ref val) = fields.query {
        match parse_string_pairs(
            ctx,
            val,
            "query must be a plain object or [key, value] array",
            hold,
            MAX_REQUEST_HEADER_BYTES,
        )? {
            Ok(pairs) => opts.query = pairs,
            Err(e) => return Ok(Err(e)),
        }
    }

    if let Some(ref val) = fields.bearer_token
        && !val.is_undefined()
    {
        let token = read_strict_string_type(ctx, val, "bearerToken must be a string")?;
        opts.bearer_token = Some(Zeroizing::new(token));
    }

    if let Some(ref val) = fields.timeout_ms {
        match parse_timeout_ms(ctx, val)? {
            Ok(Some(dur)) => opts.timeout = dur,
            Ok(None) => {}
            Err(e) => return Ok(Err(e)),
        }
    }

    if let Some(ref val) = fields.max_redirects {
        match parse_bounded_usize(
            ctx,
            val,
            0,
            MAX_ALLOWED_REDIRECTS,
            "maxRedirects must be a number",
            "maxRedirects must be an integer between 0 and 20",
        )? {
            Ok(Some(n)) => opts.max_redirects = n,
            Ok(None) => {}
            Err(e) => return Ok(Err(e)),
        }
    }

    if let Some(ref val) = fields.allow_private_ips
        && let Some(b) = parse_bool_opt(ctx, val, "allowPrivateIps must be a boolean")?
    {
        opts.allow_private_ips = b;
    }

    if let Some(ref val) = fields.user_agent
        && let Some(ua) = parse_user_agent_opt(ctx, val)?
    {
        opts.user_agent = ua;
    }
    if let Err(err) = apply_shared_lite(
        ctx,
        &mut opts.allow_insecure_redirects,
        &mut opts.keep_alive,
        &mut opts.redirect,
        &mut opts.tls_ca_pem_path,
        &mut opts.tls_client_cert_pem_path,
        &mut opts.tls_client_key_pem_path,
        &mut opts.proxy,
        fields.allow_insecure_redirects.as_ref(),
        fields.keep_alive.as_ref(),
        fields.redirect.as_ref(),
        fields.tls_ca.as_ref(),
        fields.tls_cert.as_ref(),
        fields.tls_key.as_ref(),
        fields.proxy.as_ref(),
    )? {
        return Ok(Err(err));
    }

    if let Some(ref val) = fields.max_bytes {
        match parse_bounded_u64(
            ctx,
            val,
            1,
            MAX_ALLOWED_DOWNLOAD_BYTES,
            "maxBytes must be a number",
            "maxBytes must be an integer between 1 and 4294967296",
        )? {
            Ok(Some(n)) => opts.max_bytes = n,
            Ok(None) => {}
            Err(e) => return Ok(Err(e)),
        }
    }

    if let Some(ref val) = fields.expected_sha256
        && !val.is_undefined()
    {
        opts.expected_sha256 = Some(read_strict_string_type(
            ctx,
            val,
            "expectedSha256 must be a string",
        )?);
    }

    if let Some(ref val) = fields.overwrite
        && let Some(b) = parse_bool_opt(ctx, val, "overwrite must be a boolean")?
    {
        opts.overwrite = b;
    }

    let on_progress = if let Some(ref val) = fields.on_progress
        && !val.is_undefined()
    {
        let Some(func) = val.as_function().cloned() else {
            return Err(Exception::throw_type(ctx, "onProgress must be a function"));
        };
        Some(func)
    } else {
        None
    };

    Ok(Ok((opts, on_progress, signal)))
}

fn fetch_response_to_js<'js>(ctx: &Ctx<'js>, response: FetchResponse) -> Result<Object<'js>> {
    let headers_arr = Array::new(ctx.clone())?;
    for (idx, (k, v)) in response.headers.into_iter().enumerate() {
        let pair = Array::new(ctx.clone())?;
        pair.as_object().prop(
            0u32,
            Property::from(k).writable().enumerable().configurable(),
        )?;
        pair.as_object().prop(
            1u32,
            Property::from(v).writable().enumerable().configurable(),
        )?;
        headers_arr.as_object().prop(
            idx as u32,
            Property::from(pair).writable().enumerable().configurable(),
        )?;
    }

    let body = bytes_to_array_buffer(ctx, response.body, response.body_hold)?;
    let out = Object::new(ctx.clone())?;
    set_null_proto(ctx, &out)?;
    out.prop(
        "ok",
        Property::from(true).writable().enumerable().configurable(),
    )?;
    out.prop(
        "status",
        Property::from(f64::from(response.status))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "statusText",
        Property::from(response.status_text)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "isOk",
        Property::from(response.ok)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "url",
        Property::from(response.url)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "redirected",
        Property::from(response.redirected)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "headers",
        Property::from(headers_arr)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "body",
        Property::from(body).writable().enumerable().configurable(),
    )?;
    Ok(out)
}

fn download_result_to_js<'js>(ctx: &Ctx<'js>, info: DownloadResult) -> Result<Object<'js>> {
    let out = Object::new(ctx.clone())?;
    set_null_proto(ctx, &out)?;
    out.prop(
        "ok",
        Property::from(true).writable().enumerable().configurable(),
    )?;
    out.prop(
        "path",
        Property::from(info.path.to_string_lossy().into_owned())
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "status",
        Property::from(f64::from(info.status))
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "url",
        Property::from(info.url)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "bytesWritten",
        Property::from(info.bytes_written as f64)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    out.prop(
        "sha256",
        Property::from(info.sha256)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    let content_type = match info.content_type {
        Some(ct) => JsString::from_str(ctx.clone(), &ct)?.into_value(),
        None => Value::new_null(ctx.clone()),
    };
    out.prop(
        "contentType",
        Property::from(content_type)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    let etag = match info.etag {
        Some(et) => JsString::from_str(ctx.clone(), &et)?.into_value(),
        None => Value::new_null(ctx.clone()),
    };
    out.prop(
        "etag",
        Property::from(etag).writable().enumerable().configurable(),
    )?;
    Ok(out)
}

fn progress_to_js<'js>(ctx: &Ctx<'js>, progress: DownloadProgress) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    set_null_proto(ctx, &obj)?;
    obj.prop(
        "bytesWritten",
        Property::from(progress.bytes_written as f64).enumerable(),
    )?;
    let total = match progress.total_bytes {
        Some(n) => Value::new_number(ctx.clone(), n as f64),
        None => Value::new_null(ctx.clone()),
    };
    obj.prop("totalBytes", Property::from(total).enumerable())?;
    freeze_native(ctx, &obj)?;
    Ok(obj)
}

struct LiteHeldBytes {
    bytes: Vec<u8>,
    #[allow(dead_code)]
    hold: Option<FetchByteReservation>,
}

unsafe extern "C" fn free_lite_held_bytes(
    _runtime: *mut qjs::JSRuntime,
    opaque: *mut std::ffi::c_void,
    _pointer: *mut std::ffi::c_void,
    _size: qjs::size_t,
) -> *mut std::ffi::c_void {
    if !opaque.is_null() {
        // SAFETY: `opaque` is the `Box<LiteHeldBytes>` passed to `JS_NewArrayBuffer`.
        drop(unsafe { Box::from_raw(opaque.cast::<LiteHeldBytes>()) });
    }
    std::ptr::null_mut()
}

fn bytes_to_array_buffer<'js>(
    ctx: &Ctx<'js>,
    bytes: Vec<u8>,
    hold: Option<FetchByteReservation>,
) -> Result<Value<'js>> {
    let length = bytes.len();
    if length == 0 {
        drop(hold);
        return Ok(TypedArray::<u8>::new(ctx.clone(), Vec::<u8>::new())?.into_value());
    }
    let mut owner = Box::new(LiteHeldBytes { bytes, hold });
    let ptr = owner.bytes.as_mut_ptr();
    let opaque = Box::into_raw(owner).cast::<std::ffi::c_void>();
    let raw = unsafe {
        qjs::JS_NewArrayBuffer(
            ctx.as_raw().as_ptr(),
            ptr,
            length as u64,
            0,
            Some(free_lite_held_bytes),
            opaque,
            false,
        )
    };
    if unsafe { qjs::JS_IsException(raw) } {
        // The buffer was not adopted. Free the owner ourselves.
        drop(unsafe { Box::from_raw(opaque.cast::<LiteHeldBytes>()) });
        return Err(rquickjs::Error::Exception);
    }
    let buffer = unsafe { Value::from_raw(ctx.clone(), raw) };
    // Pristine intrinsic view via JS_NewTypedArray: never consult the
    // mutable global `Uint8Array` binding.
    let mut view_args = [
        buffer.as_raw(),
        Value::new_float(ctx.clone(), 0.0).as_raw(),
        Value::new_float(ctx.clone(), length as f64).as_raw(),
    ];
    let view_raw = unsafe {
        qjs::JS_NewTypedArray(
            ctx.as_raw().as_ptr(),
            3,
            view_args.as_mut_ptr(),
            qjs::JSTypedArrayEnum_JS_TYPED_ARRAY_UINT8,
        )
    };
    if unsafe { qjs::JS_IsException(view_raw) } {
        return Err(rquickjs::Error::Exception);
    }
    Ok(unsafe { Value::from_raw(ctx.clone(), view_raw) })
}

fn lite_fetch_budget<'js>(ctx: &Ctx<'js>) -> Option<Arc<FetchByteBudget>> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        None
    }
    #[cfg(not(target_arch = "wasm32"))]
    ctx.userdata::<super::vael::VaelState>()
        .map(|state| Arc::clone(&state.fetch_budget))
}

fn charge_budget<'js>(
    _ctx: &Ctx<'js>,
    len: usize,
    hold: &mut FetchBudgetHold,
) -> Result<std::result::Result<(), FetchError>> {
    match hold.try_grow(len) {
        Ok(()) => Ok(Ok(())),
        Err(err) => Ok(Err(err)),
    }
}

struct GatePermit {
    permit: Option<FetchActivePermit>,
    gate: std::sync::Arc<(std::sync::Mutex<()>, std::sync::Condvar)>,
}

impl Drop for GatePermit {
    fn drop(&mut self) {
        let _guard = self.gate.0.lock().unwrap_or_else(|err| err.into_inner());
        self.permit.take();
        self.gate.1.notify_one();
    }
}

/// One async fetch waiting for an admission permit.
///
/// The waiter lives ONLY in this FIFO queue: it never occupies a
/// worker-pool thread while waiting. Its absolute deadline starts at
/// JS invocation time (before queueing), so queue wait counts against
/// `timeoutMs`; a reactor deadline callback removes and rejects it
/// with a timeout when that instant passes, and abort (the reactor
/// cancel flag) discards it without running.
#[cfg(not(target_arch = "wasm32"))]
struct QueuedFetch {
    op_id: u64,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
    // ONE shared redacted URL for the waiter and its run closure:
    // charged once in the request `FetchBudgetHold`, so a queued
    // request holds zero uncharged URL copies.
    redacted_url: Arc<str>,
    // The request budget hold, carried by the waiter (not the run
    // closure) so a queued-timeout resolution can MOVE it into the
    // completion closure, trimmed to the timeout error string's
    // retained bytes. On grant it moves back into the worker job
    // alongside `run`, preserving the charged lifetime during fetch.
    hold: Option<FetchBudgetHold>,
    completions: Arc<crate::reactor::CompletionQueue>,
    // Reactor deadline-callback registration for this waiter's
    // timeout; cancelled immediately on admission/abort/expiry so no
    // stale callback state lingers until the original deadline.
    deadline_callback_id: Option<u64>,
    _queue_permit: FetchQueuePermit,
    run: Box<dyn FnOnce(Option<FetchActivePermit>, Option<FetchBudgetHold>) + Send>,
}

/// JS-thread FIFO admission queue for async fetches (see
/// [`QueuedFetch`]). `submit_handle` is refreshed from the reactor by
/// `host_fetch_start` so deadline-callback dispatch (which has no
/// reactor borrow) can submit granted jobs to the worker pool.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(super) struct FetchWaitQueue {
    waiters: VecDeque<QueuedFetch>,
    poll_scheduled: bool,
    submit_handle: Option<crate::reactor::WorkerSubmitHandle>,
}

#[cfg(not(target_arch = "wasm32"))]
type FetchWaitQueueHandle = Arc<std::sync::Mutex<FetchWaitQueue>>;

/// Push a terminal timeout resolution for a queued fetch that expired
/// before a permit was granted.
#[cfg(not(target_arch = "wasm32"))]
fn resolve_queued_fetch_timeout(
    completions: &crate::reactor::CompletionQueue,
    op_id: u64,
    redacted_url: Arc<str>,
    hold: Option<FetchBudgetHold>,
) {
    // Format the (already length-capped) timeout URL string NOW and
    // drop the shared `Arc<str>` immediately: the completion closure
    // retains only the error's own bounded string, never the charged
    // shared URL copy. The request hold moves INTO the completion
    // closure (trimmed to the error string's retained capacity) so
    // the charge stays held until JS consumes/discards the
    // completion instead of dropping with the waiter/run closure
    // while the completion still owns the formatted URL bytes.
    //
    // Lifetime discipline: every caller drops the waiter's `run`
    // closure (which owns the request and its `Arc<str>` clone)
    // BEFORE calling here, and this function drops `redacted_url`
    // BEFORE the final trim — so at that trim the only retained
    // request bytes are the error string itself. BOTH retained
    // copies are reserved BEFORE any of them is allocated: the
    // `timeout_url` copy AND the formatted error message (which
    // embeds the URL a second time, `request timed out for {url}`).
    // The reservation therefore covers `2 * len + 64` while the
    // shared `Arc<str>` (already charged in the hold) is still
    // live; on budget denial the message falls back to a borrowed
    // static `Cow` with NO URL copy allocated at all.
    let mut hold = hold.unwrap_or_else(|| FetchBudgetHold::new(None));
    // NEVER allocate the uncharged URL copy when the budget denies
    // the reservation: on denial fall back to a borrowed static
    // message (`Cow::Borrowed`) so the denial allocates literally
    // 0 heap bytes — formatting even an empty-URL `FetchError`
    // would allocate a fresh `String`. When charged, the owned
    // message (URL copy + formatted message, both reserved above)
    // is carried as `Cow::Owned`.
    let reservation = redacted_url.len().saturating_mul(2).saturating_add(64);
    let message: Cow<'static, str> = match hold.try_grow(reservation) {
        Ok(()) => Cow::Owned(
            FetchError::Timeout {
                url: (*redacted_url).to_owned(),
            }
            .to_string(),
        ),
        Err(_) => Cow::Borrowed("fetch timed out"),
    };
    drop(redacted_url);
    // Trim to the exact retained message capacity (0 for the
    // borrowed denial fallback): the completion closure retains
    // only `message`.
    hold.trim_to(match &message {
        Cow::Owned(owned) => owned.capacity(),
        Cow::Borrowed(_) => 0,
    });
    completions.push_resolve(
        op_id,
        Box::new(move |ctx| {
            // Kept alive until the closure has run (JS consumed the
            // completion); dropped with the closure afterwards.
            let _hold = hold;
            // Same shape as `error_object` for `FetchError::Timeout`,
            // but sourced from the pre-formatted, pre-charged
            // `message` instead of re-formatting (the `url` prop is
            // the message suffix after the display prefix — no
            // second URL copy is allocated).
            let obj = Object::new(ctx.clone())?;
            set_null_proto(ctx, &obj)?;
            obj.prop(
                "ok",
                Property::from(false).writable().enumerable().configurable(),
            )?;
            obj.prop(
                "code",
                Property::from(FetchErrorCode::Timeout.as_str())
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
            obj.prop(
                "message",
                Property::from(&*message)
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
            let url_part = message.strip_prefix("request timed out for ").unwrap_or("");
            obj.prop(
                "url",
                Property::from(url_part)
                    .writable()
                    .enumerable()
                    .configurable(),
            )?;
            Ok(crate::reactor::JsOutcome::Resolve(obj.into_value()))
        }),
    );
}

/// Grant permits to queued fetches in FIFO order, submitting each
/// granted job to the worker pool via `submit`. Expired waiters are
/// resolved with a timeout and cancelled waiters dropped (their
/// promise was already rejected by the abort path). Never blocks:
/// when no permit is free the queue is left untouched for the next
/// dispatch opportunity (new `fetchStart`, permit release observed
/// by the poll deadline callback, or the waiter's own deadline).
#[cfg(not(target_arch = "wasm32"))]
fn dispatch_queued_fetches(
    admission: &Arc<vaeljs_std::fetch::FetchAdmission>,
    queue: &FetchWaitQueueHandle,
    submit: &mut dyn FnMut(
        Box<dyn FnOnce() + Send>,
    ) -> std::result::Result<(), crate::reactor::WorkerDispatchError>,
) {
    loop {
        #[allow(dead_code)]
        enum Action {
            Empty,
            Blocked,
            Cancelled(QueuedFetch),
            Expired(QueuedFetch),
            Grant(QueuedFetch, FetchActivePermit),
        }
        let action = {
            let mut guard = queue.lock().unwrap_or_else(|err| err.into_inner());
            let front_state = guard.waiters.front().map(|front| {
                (
                    front.cancel.load(Ordering::Acquire),
                    Instant::now() >= front.deadline,
                )
            });
            match front_state {
                None => Action::Empty,
                Some((true, _)) => {
                    Action::Cancelled(guard.waiters.pop_front().expect("front checked"))
                }
                Some((false, true)) => {
                    Action::Expired(guard.waiters.pop_front().expect("front checked"))
                }
                Some((false, false)) => match admission.try_acquire_active() {
                    Some(permit) => {
                        Action::Grant(guard.waiters.pop_front().expect("front checked"), permit)
                    }
                    None => Action::Blocked,
                },
            }
        };
        match action {
            Action::Empty | Action::Blocked => return,
            // Abort already rejected the promise via `cancel_op`; the
            // waiter (and its budget hold / queue permit) just drops.
            Action::Cancelled(waiter) => {
                if let Some(id) = waiter.deadline_callback_id {
                    waiter.completions.cancel_deadline_callback(id);
                }
            }
            Action::Expired(waiter) => {
                if let Some(id) = waiter.deadline_callback_id {
                    waiter.completions.cancel_deadline_callback(id);
                }
                // Destructure by value and DROP the `run` closure
                // (which owns the request and its `Arc<str>` clone)
                // BEFORE the timeout resolution trims the hold to
                // the error completion's retained bytes.
                let QueuedFetch {
                    completions,
                    op_id,
                    redacted_url,
                    hold,
                    run,
                    ..
                } = waiter;
                drop(run);
                resolve_queued_fetch_timeout(&completions, op_id, redacted_url, hold);
            }
            Action::Grant(waiter, permit) => {
                let QueuedFetch {
                    op_id,
                    completions,
                    deadline_callback_id,
                    hold,
                    run,
                    ..
                } = waiter;
                // Admitted: unregister the queued-timeout callback
                // NOW instead of letting it linger until the deadline.
                if let Some(id) = deadline_callback_id {
                    completions.cancel_deadline_callback(id);
                }
                let job: Box<dyn FnOnce() + Send> = Box::new(move || run(Some(permit), hold));
                if let Err(dispatch_err) = submit(job) {
                    // Pool queue full / shutting down: settle with the
                    // SAME error the immediate dispatch path returns
                    // (`FetchError::Io`), instead of losing the waiter.
                    let msg = match dispatch_err {
                        crate::reactor::WorkerDispatchError::QueueFull => {
                            "worker pool queue is full"
                        }
                        crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
                    };
                    completions.push_resolve(
                        op_id,
                        Box::new(move |ctx| {
                            let obj = error_object(
                                ctx,
                                &FetchError::Io {
                                    reason: msg.to_owned(),
                                },
                            )?;
                            Ok(crate::reactor::JsOutcome::Resolve(obj.into_value()))
                        }),
                    );
                }
            }
        }
    }
}

/// Ensure a short-interval poll deadline callback is armed so permits
/// freed by finishing workers are granted to queued fetches promptly
/// even when no new `fetchStart` arrives. The callback runs on the JS
/// thread (reactor park loop) and only enqueues worker jobs — it
/// never parks a worker thread.
#[cfg(not(target_arch = "wasm32"))]
fn schedule_fetch_queue_poll(
    queue: &FetchWaitQueueHandle,
    admission: Arc<vaeljs_std::fetch::FetchAdmission>,
    completions: Arc<crate::reactor::CompletionQueue>,
) {
    let mut guard = queue.lock().unwrap_or_else(|err| err.into_inner());
    if guard.poll_scheduled || guard.waiters.is_empty() {
        return;
    }
    guard.poll_scheduled = true;
    drop(guard);
    let queue_cb = Arc::clone(queue);
    let completions_cb = Arc::clone(&completions);
    completions.register_deadline_callback(
        Instant::now() + Duration::from_millis(10),
        Box::new(move || {
            {
                let mut guard = queue_cb.lock().unwrap_or_else(|err| err.into_inner());
                guard.poll_scheduled = false;
            }
            let handle = {
                let guard = queue_cb.lock().unwrap_or_else(|err| err.into_inner());
                guard.submit_handle.clone()
            };
            if let Some(handle) = handle {
                let mut submit = |job| handle.submit(job);
                dispatch_queued_fetches(&admission, &queue_cb, &mut submit);
            }
            schedule_fetch_queue_poll(&queue_cb, admission, completions_cb);
        }),
    );
}

fn host_is_proxy<'js>(value: Value<'js>) -> bool {
    unsafe { qjs::JS_IsProxy(value.as_raw()) }
}

/// Strict plain-object class check matching the native options parser
/// exactly: exotic objects (Date/RegExp/Map/Set/Array/TypedArray/Promise/
/// Error/...) are rejected by class identity even if their prototype was
/// reset to `Object.prototype` or `null`.
fn host_is_plain_object<'js>(ctx: Ctx<'js>, value: Value<'js>) -> Result<bool> {
    if value.is_proxy()
        || value.is_array()
        || value.is_function()
        || value.is_error()
        || value.is_promise()
        || unsafe { qjs::JS_IsDate(value.as_raw()) }
        || TypedArray::<u8>::from_value(value.clone()).is_ok()
    {
        return Ok(false);
    }
    let plain = Object::new(ctx.clone())?;
    let expected = unsafe { qjs::JS_GetClassID(plain.as_raw()) };
    let actual = unsafe { qjs::JS_GetClassID(value.as_raw()) };
    if actual != expected {
        return Ok(false);
    }
    // Prototype must ALSO match the native parser exactly
    // (`proto == null || proto === Object.prototype`), so tracing can
    // never normalize a rejected non-plain object into a plain one.
    let proto = get_prototype(&ctx, value.as_raw())?;
    let plain_proto = get_prototype(&ctx, plain.as_raw())?;
    Ok(proto.is_null() || proto == plain_proto)
}

fn host_fetch_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    // Deadline anchor at the VERY TOP, before URL/option parsing, so
    // request preparation time counts against `timeoutMs`.
    let invoked_at = Instant::now();
    if args.0.len() != 2 {
        return Err(Exception::throw_type(
            &ctx,
            "internal fetchSync arity error",
        ));
    }
    let mut request_hold = FetchBudgetHold::new(lite_fetch_budget(&ctx));
    let url = match read_bounded_url(&ctx, &args.0[0], &mut request_hold)? {
        Ok(u) => u,
        Err(e) => return error_object(&ctx, &e),
    };
    let built = build_fetch_options(&ctx, args.0.get(1), &mut request_hold);
    let _request_hold = &request_hold;
    let (opts, signal) = match built? {
        Ok(pair) => pair,
        Err(e) => return error_object(&ctx, &e),
    };
    if signal.has_signal {
        return Err(Exception::throw_type(
            &ctx,
            "options.signal is not supported on synchronous fetch",
        ));
    }
    if signal.aborted {
        return aborted_object(&ctx, signal.reason);
    }

    #[cfg(not(target_arch = "wasm32"))]
    let budget = ctx
        .userdata::<super::vael::VaelState>()
        .map(|state| std::sync::Arc::clone(&state.fetch_budget));
    #[cfg(target_arch = "wasm32")]
    let budget: Option<std::sync::Arc<vaeljs_std::fetch::FetchByteBudget>> = None;
    let invocation_deadline = invoked_at
        .checked_add(opts.timeout)
        .unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
    let response = match fetch_sync_cancellable_with_deadline(
        &url,
        &opts,
        None,
        budget.as_ref(),
        Some(invocation_deadline),
    ) {
        Ok(resp) => resp,
        Err(e) => return error_object(&ctx, &e),
    };
    fetch_response_to_js(&ctx, response)
}

fn host_fetch_start<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    // Deadline anchor at the VERY TOP, before URL/option parsing, so
    // request preparation time counts against `timeoutMs`.
    let invoked_at = Instant::now();
    if args.0.len() != 2 {
        return Err(Exception::throw_type(&ctx, "internal fetch arity error"));
    }
    let mut request_hold = FetchBudgetHold::new(lite_fetch_budget(&ctx));
    let url = match read_bounded_url(&ctx, &args.0[0], &mut request_hold)? {
        Ok(u) => u,
        Err(e) => return error_object(&ctx, &e),
    };
    let built = build_fetch_options(&ctx, args.0.get(1), &mut request_hold);
    let (opts, signal) = match built? {
        Ok(pair) => pair,
        Err(e) => return error_object(&ctx, &e),
    };
    if signal.aborted {
        return aborted_object(&ctx, signal.reason);
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = (url, opts);
        return error_object(
            &ctx,
            &FetchError::Io {
                reason: "async fetch is unavailable on wasm32".to_owned(),
            },
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if state.in_virtual_fs {
            return error_object(
                &ctx,
                &FetchError::Io {
                    reason: "vael:fetch is unavailable in virtual-fs mode".to_owned(),
                },
            );
        }
        let admission = std::sync::Arc::clone(&state.fetch_admission);
        let gate = std::sync::Arc::clone(&state.fetch_gate);
        let budget = std::sync::Arc::clone(&state.fetch_budget);
        let wait_queue = std::sync::Arc::clone(&state.fetch_wait_queue);
        // The request deadline starts at JS invocation (captured at
        // the very top of this host fn, before parsing): queue wait
        // counts against it and a queued fetch that outlives it
        // times out without running.
        let invocation_deadline = invoked_at
            .checked_add(opts.timeout)
            .unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
        // ONE redacted URL copy, shared by the waiter and the run
        // closure as an `Arc<str>` and charged to the request hold
        // here, so queued requests hold zero uncharged URL copies.
        // Reserve the WORST-CASE redaction peak
        // (`6 * len + 256`: accounting simultaneously for the
        // parsed `Url` and the resulting redacted `String`, whose
        // percent-encoding expansion can run well beyond the raw
        // input length) BEFORE `redact_url_str` allocates anything.
        // Once the temporary `String` exists, its actual length is
        // charged first (the difference, if it somehow exceeded the
        // initial reservation), then the `Arc<str>` copy is charged
        // by the actual length BEFORE `Arc::from` allocates it, so
        // the simultaneous `String + Arc<str>` peak is always
        // charged; afterwards the reservation trims to the exact
        // retained `Arc<str>` length.
        let prev_hold_bytes = request_hold.bytes();
        let reserved_peak = url.len().saturating_mul(6).saturating_add(256);
        if let Err(err) = request_hold.try_grow(reserved_peak) {
            return error_object(&ctx, &err);
        }
        let redacted_string = redact_url_str(&url);
        let actual_str = redacted_string.len();
        if actual_str > reserved_peak
            && let Err(err) = request_hold.try_grow(actual_str - reserved_peak)
        {
            return error_object(&ctx, &err);
        }
        if let Err(err) = request_hold.try_grow(actual_str) {
            return error_object(&ctx, &err);
        }
        let redacted_url: Arc<str> = Arc::from(redacted_string.as_str());
        drop(redacted_string);
        request_hold.trim_to(prev_hold_bytes.saturating_add(redacted_url.len()));
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let (op_id, promise) = {
            let mut reactor = state.reactor.borrow_mut();
            let completions = reactor.completions_handle();
            // FIFO fairness: grant permits to earlier waiters before
            // considering this request, and refresh the queue's
            // worker-submit handle for deadline-callback dispatch.
            {
                let mut submit = |job| reactor.spawn_worker(job);
                dispatch_queued_fetches(&admission, &wait_queue, &mut submit);
            }
            {
                let handle = reactor.worker_submit_handle();
                wait_queue
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .submit_handle = handle;
            }
            let (op_id, promise) = reactor.create_promise(
                &ctx,
                false,
                Some(crate::reactor::CancelHandle::Flag(Arc::clone(&cancel))),
            )?;
            let gate_for_run = std::sync::Arc::clone(&gate);
            let deadline_for_run = invocation_deadline;
            let redacted_for_run = Arc::clone(&redacted_url);
            let completions_for_run = std::sync::Arc::clone(&completions);
            let run = move |permit: Option<FetchActivePermit>,
                            request_hold: Option<FetchBudgetHold>| {
                // `request_hold` lives in this frame until the fetch
                // finishes (then drops), or moves into the queued
                // timeout completion below on the expired path.
                let _permit = permit.map(|permit| GatePermit {
                    permit: Some(permit),
                    gate: std::sync::Arc::clone(&gate_for_run),
                });
                if cancel_worker.load(Ordering::Acquire) {
                    return;
                }
                if Instant::now() >= deadline_for_run {
                    // Drop this frame's request copies before the
                    // resolution trims the hold to the error
                    // string: `redacted_for_run` itself is dropped
                    // inside the resolution before its trim.
                    drop(url);
                    drop(opts);
                    resolve_queued_fetch_timeout(
                        &completions_for_run,
                        op_id,
                        redacted_for_run,
                        request_hold,
                    );
                    return;
                }
                let res = fetch_sync_cancellable_with_deadline(
                    &url,
                    &opts,
                    Some(&cancel_worker),
                    Some(&budget),
                    Some(deadline_for_run),
                );
                completions_for_run.push_resolve(
                    op_id,
                    Box::new(move |ctx| {
                        let obj = match res {
                            Ok(resp) => fetch_response_to_js(ctx, resp)?,
                            Err(err) => error_object(ctx, &err)?,
                        };
                        Ok(crate::reactor::JsOutcome::Resolve(obj.into_value()))
                    }),
                );
            };
            let queue_empty = wait_queue
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .waiters
                .is_empty();
            let acquired = if queue_empty {
                admission.try_acquire_active()
            } else {
                None
            };
            if let Some(permit) = acquired {
                let job = Box::new(move || run(Some(permit), Some(request_hold)));
                if let Err(err) = reactor.spawn_worker(job) {
                    let _ = reactor.cancel_op(op_id);
                    let msg = match err {
                        crate::reactor::WorkerDispatchError::QueueFull => {
                            "worker pool queue is full"
                        }
                        crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
                    };
                    return error_object(
                        &ctx,
                        &FetchError::Io {
                            reason: msg.to_owned(),
                        },
                    );
                }
            } else {
                // Non-blocking admission: park the waiter in the FIFO
                // queue (never on a worker-pool thread) with its
                // invocation deadline / abort hook; it is submitted
                // to the worker pool only when a permit is granted.
                let queue_permit = match admission.try_enqueue() {
                    Ok(queue) => queue,
                    Err(err) => {
                        let _ = reactor.cancel_op(op_id);
                        return error_object(&ctx, &err);
                    }
                };
                wait_queue
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .waiters
                    .push_back(QueuedFetch {
                        op_id,
                        cancel: Arc::clone(&cancel),
                        deadline: invocation_deadline,
                        redacted_url,
                        hold: Some(request_hold),
                        completions: Arc::clone(&completions),
                        deadline_callback_id: None,
                        _queue_permit: queue_permit,
                        run: Box::new(run),
                    });
                // Reject immediately on timeout while queued. The
                // registration id is stored on the waiter so admission
                // or abort can cancel this callback IMMEDIATELY
                // instead of leaving it registered until the deadline.
                let queue_timeout = std::sync::Arc::clone(&wait_queue);
                let deadline_callback_id = completions.register_deadline_callback(
                    invocation_deadline,
                    Box::new(move || {
                        let removed = {
                            let mut guard =
                                queue_timeout.lock().unwrap_or_else(|err| err.into_inner());
                            match guard.waiters.iter().position(|w| w.op_id == op_id) {
                                Some(pos) => guard.waiters.remove(pos),
                                None => None,
                            }
                        };
                        if let Some(waiter) = removed {
                            // Drop the waiter's `run` closure (and
                            // its `Arc<str>` clone) BEFORE trimming
                            // the hold inside the resolution.
                            let QueuedFetch {
                                completions,
                                op_id,
                                redacted_url,
                                hold,
                                run,
                                ..
                            } = waiter;
                            drop(run);
                            resolve_queued_fetch_timeout(&completions, op_id, redacted_url, hold);
                        }
                    }),
                );
                if let Some(callback_id) = deadline_callback_id {
                    let mut guard = wait_queue.lock().unwrap_or_else(|err| err.into_inner());
                    if let Some(waiter) = guard.waiters.iter_mut().find(|w| w.op_id == op_id) {
                        waiter.deadline_callback_id = Some(callback_id);
                    }
                }
                {
                    let handle = reactor.worker_submit_handle();
                    wait_queue
                        .lock()
                        .unwrap_or_else(|err| err.into_inner())
                        .submit_handle = handle;
                }
                schedule_fetch_queue_poll(
                    &wait_queue,
                    std::sync::Arc::clone(&admission),
                    std::sync::Arc::clone(&completions),
                );
            }
            (op_id, promise)
        };

        let out = Object::new(ctx.clone())?;
        set_null_proto(&ctx, &out)?;
        out.prop(
            "ok",
            Property::from(true).writable().enumerable().configurable(),
        )?;
        out.prop(
            "opId",
            Property::from(op_id as f64)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        out.prop(
            "hasSignal",
            Property::from(signal.has_signal)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        out.prop(
            "promise",
            Property::from(promise)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        Ok(out)
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct DownloadSlotGuard(Arc<AtomicUsize>);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for DownloadSlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Shrink a download's timeout by the preparation time already
/// spent since `invoked_at` (captured at the very top of the host
/// fn), so URL/option parsing counts against `timeoutMs` exactly as
/// the async fetch deadline does. The std download entry computes
/// its deadline as `now + opts.timeout`, so deducting elapsed prep
/// keeps the absolute deadline anchored at JS invocation.
fn shrink_download_timeout_for_prep(
    opts: &mut DownloadOptions,
    invoked_at: Instant,
    url: &str,
) -> std::result::Result<(), FetchError> {
    match opts.timeout.checked_sub(invoked_at.elapsed()) {
        Some(remaining) if !remaining.is_zero() => {
            opts.timeout = remaining;
            Ok(())
        }
        _ => Err(FetchError::Timeout {
            url: redact_url_str(url),
        }),
    }
}

fn host_download_sync<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let invoked_at = Instant::now();
    if args.0.len() != 3 {
        return Err(Exception::throw_type(
            &ctx,
            "internal downloadSync arity error",
        ));
    }
    let byte_budget = lite_fetch_budget(&ctx);
    // URL and header/query pair bytes are charged BEFORE any copy
    // during parsing; the hold lives until the download completes.
    let mut hold = FetchBudgetHold::new(byte_budget.clone());
    let url = match read_bounded_url(&ctx, &args.0[0], &mut hold)? {
        Ok(u) => u,
        Err(e) => return error_object(&ctx, &e),
    };
    let dest_path = read_strict_string_type(&ctx, &args.0[1], "destPath must be a string")?;
    let (mut opts, on_progress, signal) =
        match build_download_options(&ctx, args.0.get(2), &mut hold)? {
            Ok(tuple) => tuple,
            Err(e) => return error_object(&ctx, &e),
        };
    if let Err(err) = shrink_download_timeout_for_prep(&mut opts, invoked_at, &url) {
        return error_object(&ctx, &err);
    }
    let _header_hold = &hold;
    if signal.has_signal {
        return Err(Exception::throw_type(
            &ctx,
            "options.signal is not supported on synchronous fetch",
        ));
    }
    if signal.aborted {
        return aborted_object(&ctx, signal.reason);
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let mut callback_error: Option<Value<'js>> = None;
    let result = if let Some(func) = on_progress {
        let mut cb = |progress: DownloadProgress| -> std::result::Result<(), FetchError> {
            if callback_error.is_some() {
                return Err(FetchError::Io {
                    reason: "aborted by onProgress".to_owned(),
                });
            }
            let obj = progress_to_js(&ctx, progress).map_err(|_| FetchError::Io {
                reason: "failed to allocate progress object".to_owned(),
            })?;
            if let Err(err) = func.call::<_, Value<'js>>((obj,)) {
                if matches!(err, rquickjs::Error::Exception) && ctx.has_exception() {
                    callback_error = Some(ctx.catch());
                }
                cancel.store(true, Ordering::Release);
                return Err(FetchError::Io {
                    reason: "aborted by onProgress".to_owned(),
                });
            }
            Ok(())
        };
        download_sync_cancellable_with_budget(
            &url,
            Path::new(&dest_path),
            &opts,
            Some(&cancel),
            byte_budget.as_ref(),
            Some(&mut cb),
        )
    } else {
        download_sync_cancellable_with_budget(
            &url,
            Path::new(&dest_path),
            &opts,
            None,
            byte_budget.as_ref(),
            None,
        )
    };

    if let Some(exc) = callback_error {
        return Err(ctx.throw(exc));
    }

    let info = match result {
        Ok(info) => info,
        Err(e) => return error_object(&ctx, &e),
    };
    download_result_to_js(&ctx, info)
}

fn host_download_start<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    let invoked_at = Instant::now();
    if args.0.len() != 3 {
        return Err(Exception::throw_type(&ctx, "internal download arity error"));
    }
    // URL and header/query pair bytes are charged BEFORE any copy
    // during parsing; the hold moves into the worker job below.
    let mut hold = FetchBudgetHold::new(lite_fetch_budget(&ctx));
    let url = match read_bounded_url(&ctx, &args.0[0], &mut hold)? {
        Ok(u) => u,
        Err(e) => return error_object(&ctx, &e),
    };
    let dest_path = read_strict_string_type(&ctx, &args.0[1], "destPath must be a string")?;
    let (opts, on_progress, signal) = match build_download_options(&ctx, args.0.get(2), &mut hold)?
    {
        Ok(tuple) => tuple,
        Err(e) => return error_object(&ctx, &e),
    };
    // Absolute deadline anchored at JS invocation (before option
    // parsing returned and before queueing for a worker), mirroring
    // `host_fetch_start`: it is passed INTO the async download
    // worker below, which recomputes the remaining time at start
    // (and times out immediately if the deadline elapsed while
    // queued) instead of starting a fresh relative timeout there.
    let invocation_deadline = invoked_at
        .checked_add(opts.timeout)
        .unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
    if signal.aborted {
        return aborted_object(&ctx, signal.reason);
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = (url, dest_path, opts, on_progress, invocation_deadline);
        return error_object(
            &ctx,
            &FetchError::Io {
                reason: "async download is unavailable on wasm32".to_owned(),
            },
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        let state = ctx
            .userdata::<super::vael::VaelState>()
            .ok_or(rquickjs::Error::Unknown)?;
        if state.in_virtual_fs {
            return error_object(
                &ctx,
                &FetchError::Io {
                    reason: "vael:fetch is unavailable in virtual-fs mode".to_owned(),
                },
            );
        }

        let open_downloads = Arc::clone(&state.open_downloads);
        let prev = open_downloads.fetch_add(1, Ordering::AcqRel);
        if prev >= MAX_OPEN_DOWNLOADS {
            open_downloads.fetch_sub(1, Ordering::AcqRel);
            return error_object(
                &ctx,
                &FetchError::Io {
                    reason: "maximum number of open concurrent downloads exceeded".to_owned(),
                },
            );
        }
        let slot_guard = DownloadSlotGuard(open_downloads);

        let byte_budget = Arc::clone(&state.fetch_budget);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        // Set (Release) by the worker the moment it times out on a
        // progress ack or finishes terminally; the JS-thread stream
        // handler checks it (Acquire) before invoking `onProgress`
        // so a stale progress event can never mask the terminal
        // `FetchError::Timeout` with a late callback exception.
        let worker_finished = Arc::new(AtomicBool::new(false));
        // Shared Mutex+deadline arbitration (see `AckArbitrator`):
        // the JS-thread stream handler and the worker serialize
        // ack-timeout vs callback-outcome decisions on one lock
        // against the shared absolute `invocation_deadline`, so a
        // late `onProgress` exception can never mask the timeout
        // and a pre-deadline callback decision is never masked by it.
        let has_progress = on_progress.is_some();
        let deadline_for_run = invocation_deadline;
        let ack = AckArbitrator::new(deadline_for_run);

        let (op_id, promise) = {
            let mut reactor = state.reactor.borrow_mut();
            let completions = reactor.completions_handle();
            let (op_id, promise) = reactor.create_promise(
                &ctx,
                false,
                Some(crate::reactor::CancelHandle::Flag(Arc::clone(&cancel))),
            )?;
            if let Some(func) = on_progress {
                reactor.register_stream(&ctx, op_id, func);
            }

            let job = Box::new(move || {
                let _slot = slot_guard;
                // Keep the header/query budget charge alive for the download.
                let _held = hold;
                if cancel_worker.load(Ordering::Acquire) {
                    worker_finished.store(true, Ordering::Release);
                    return;
                }
                // Remaining time is recomputed HERE, at worker start:
                // a download whose absolute deadline elapsed while
                // queued in the worker pool times out immediately
                // instead of running with a fresh relative timeout.
                let res = if Instant::now() >= deadline_for_run {
                    Err(FetchError::Timeout {
                        url: redact_url_str(&url),
                    })
                } else if has_progress {
                    let mut cb =
                        |progress: DownloadProgress| -> std::result::Result<(), FetchError> {
                            if cancel_worker.load(Ordering::Acquire) {
                                return Err(FetchError::Io {
                                    reason: "download cancelled".to_owned(),
                                });
                            }
                            ack.reset_for_progress();
                            let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel::<bool>(1);
                            let finished_for_js = Arc::clone(&worker_finished);
                            let ack_for_js = Arc::clone(&ack);
                            let pushed = completions.push_stream(
                                op_id,
                                Box::new(move |ctx, func| {
                                    if finished_for_js.load(Ordering::Acquire) {
                                        // Stale progress after the
                                        // worker timed out / finished:
                                        // drop it WITHOUT invoking
                                        // `onProgress`, so a late
                                        // callback exception can never
                                        // mask `FetchError::Timeout`.
                                        let _ = ack_tx.send(true);
                                        return Ok(true);
                                    }
                                    // BEFORE invoking `onProgress`:
                                    // lock the shared arbitration; if
                                    // `TimedOut` OR at/after the ack
                                    // deadline, record `TimedOut` and
                                    // SKIP the callback. The worker's
                                    // timeout resolution observes the
                                    // same state and rejects with
                                    // `FetchError::Timeout`.
                                    if ack_for_js.check_timed_out() {
                                        let _ = ack_tx.send(true);
                                        return Ok(true);
                                    }
                                    let obj = progress_to_js(ctx, progress)?;
                                    match func.call::<_, Value<'_>>((obj,)) {
                                        Ok(_) => {
                                            // AFTER the callback:
                                            // serialized decision —
                                            // timeout wins at/after
                                            // the deadline.
                                            let _ = ack_for_js.record_callback(true);
                                            let _ = ack_tx.send(true);
                                            Ok(true)
                                        }
                                        Err(err) => {
                                            let timed_out = ack_for_js.record_callback(false);
                                            if timed_out {
                                                // `onProgress` threw at/
                                                // after the deadline (or
                                                // the worker already timed
                                                // out): swallow the late
                                                // exception so the worker's
                                                // `FetchError::Timeout`
                                                // completion rejects the
                                                // promise instead. The
                                                // pending JS exception MUST
                                                // be consumed here, or it
                                                // would escape as an
                                                // uncaught exception at the
                                                // next reactor step despite
                                                // this `Ok(true)` return.
                                                if ctx.has_exception() {
                                                    let _ = ctx.catch();
                                                }
                                                let _ = ack_tx.send(true);
                                                Ok(true)
                                            } else {
                                                let _ = ack_tx.send(false);
                                                Err(err)
                                            }
                                        }
                                    }
                                }),
                            );
                            if !pushed {
                                return Err(FetchError::Io {
                                    reason: "download cancelled".to_owned(),
                                });
                            }
                            // Bounded ack wait: never hold the worker,
                            // download slot, and temp file past the
                            // absolute deadline waiting for the JS thread
                            // to consume the progress completion.
                            let remaining =
                                deadline_for_run.saturating_duration_since(Instant::now());
                            let recv = match ack_rx.recv_timeout(remaining) {
                                Ok(v) => AckRecv::Value(v),
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => AckRecv::Timeout,
                                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                                    AckRecv::Disconnected
                                }
                            };
                            // Serialized resolution under the shared
                            // Mutex: a callback recorded strictly
                            // before the deadline wins even if this
                            // receive timed out; otherwise the
                            // timeout wins and any already-queued
                            // progress is dropped on the JS thread
                            // instead of invoking `onProgress` late.
                            match ack.resolve_worker(recv) {
                                AckOutcome::Ok => Ok(()),
                                AckOutcome::CallbackAborted => {
                                    if matches!(recv, AckRecv::Disconnected)
                                        && cancel_worker.load(Ordering::Acquire)
                                    {
                                        Err(FetchError::Io {
                                            reason: "download cancelled".to_owned(),
                                        })
                                    } else {
                                        Err(FetchError::Io {
                                            reason: "download aborted by onProgress callback"
                                                .to_owned(),
                                        })
                                    }
                                }
                                AckOutcome::TimedOut => {
                                    if matches!(recv, AckRecv::Disconnected)
                                        && cancel_worker.load(Ordering::Acquire)
                                    {
                                        Err(FetchError::Io {
                                            reason: "download cancelled".to_owned(),
                                        })
                                    } else {
                                        worker_finished.store(true, Ordering::Release);
                                        Err(FetchError::Timeout {
                                            url: redact_url_str(&url),
                                        })
                                    }
                                }
                            }
                        };
                    download_sync_cancellable_with_budget_and_deadline(
                        &url,
                        Path::new(&dest_path),
                        &opts,
                        Some(&cancel_worker),
                        Some(&byte_budget),
                        Some(&mut cb),
                        Some(deadline_for_run),
                    )
                } else {
                    download_sync_cancellable_with_budget_and_deadline(
                        &url,
                        Path::new(&dest_path),
                        &opts,
                        Some(&cancel_worker),
                        Some(&byte_budget),
                        None,
                        Some(deadline_for_run),
                    )
                };

                // Terminal: any progress still queued behind this
                // resolution is stale and must not invoke
                // `onProgress` on the JS thread.
                worker_finished.store(true, Ordering::Release);
                completions.push_resolve(
                    op_id,
                    Box::new(move |ctx| {
                        let obj = match res {
                            Ok(info) => download_result_to_js(ctx, info)?,
                            Err(err) => error_object(ctx, &err)?,
                        };
                        Ok(crate::reactor::JsOutcome::Resolve(obj.into_value()))
                    }),
                );
            });

            if let Err(err) = reactor.spawn_worker(job) {
                let _ = reactor.cancel_op(op_id);
                let msg = match err {
                    crate::reactor::WorkerDispatchError::QueueFull => "worker pool queue is full",
                    crate::reactor::WorkerDispatchError::Closed => "runtime is shutting down",
                };
                return error_object(
                    &ctx,
                    &FetchError::Io {
                        reason: msg.to_owned(),
                    },
                );
            }
            (op_id, promise)
        };

        let out = Object::new(ctx.clone())?;
        set_null_proto(&ctx, &out)?;
        out.prop(
            "ok",
            Property::from(true).writable().enumerable().configurable(),
        )?;
        out.prop(
            "opId",
            Property::from(op_id as f64)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        out.prop(
            "hasSignal",
            Property::from(signal.has_signal)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        out.prop(
            "promise",
            Property::from(promise)
                .writable()
                .enumerable()
                .configurable(),
        )?;
        Ok(out)
    }
}

fn host_cancel_op<'js>(
    ctx: Ctx<'js>,
    op_id: f64,
    reason: Value<'js>,
    silent: Opt<Option<bool>>,
) -> Result<()> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (ctx, op_id, reason, silent);
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !op_id.is_finite() || op_id < 1.0 || op_id.fract() != 0.0 {
            return Ok(());
        }
        let Some(state) = ctx.userdata::<super::vael::VaelState>() else {
            return Ok(());
        };
        let pending = state.reactor.borrow_mut().cancel_op(op_id as u64);
        // Abort while queued: drop the waiter from the FIFO admission
        // queue immediately (releasing its queue permit and budget
        // hold) so it can never be granted a permit or run, and
        // unregister its queued-timeout deadline callback at once.
        let removed_waiter = {
            let mut guard = state
                .fetch_wait_queue
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            guard
                .waiters
                .iter()
                .position(|w| w.op_id == op_id as u64)
                .and_then(|pos| guard.waiters.remove(pos))
        };
        if let Some(waiter) = removed_waiter
            && let Some(callback_id) = waiter.deadline_callback_id
        {
            waiter.completions.cancel_deadline_callback(callback_id);
        }
        if !silent.0.flatten().unwrap_or(false)
            && let Some(pending) = pending
        {
            let reject = pending.reject.restore(&ctx)?;
            let _ = reject.call::<_, Value<'js>>((reason,));
        }
        Ok(())
    }
}

fn host_decode_utf8_strict<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> Result<Object<'js>> {
    if args.0.is_empty() || args.0.len() > 2 {
        return Err(Exception::throw_type(
            &ctx,
            "decodeUtf8Strict takes one or two arguments",
        ));
    }
    let charset = if args.0.len() > 1 && !args.0[1].is_undefined() && !args.0[1].is_null() {
        Some(read_strict_string_type(
            &ctx,
            &args.0[1],
            "charset must be a string",
        )?)
    } else {
        None
    };
    // Reserve input length and worst-case output against the isolate
    // budget BEFORE decoding (parity with the V8 decode op); the hold
    // lives until the decoded JS string has been built below.
    let mut hold = FetchBudgetHold::new(lite_fetch_budget(&ctx));
    let decoded = with_uint8_array_bytes(&ctx, &args.0[0], "expected Uint8Array", |slice| {
        if let Err(err) = hold.try_grow(slice.len()) {
            return Ok(Err(err));
        }
        let content_type = charset
            .as_deref()
            .filter(|value| !value.is_empty())
            .map(|value| {
                if value.contains('/') || value.contains(';') {
                    value.to_owned()
                } else {
                    format!("text/plain; charset={value}")
                }
            });
        let worst_output = decode_worst_case_bytes(slice.len(), content_type.as_deref());
        if let Err(err) = hold.try_grow(worst_output) {
            return Ok(Err(err));
        }
        Ok(vaeljs_std::fetch::decode_body_text_limited(
            slice,
            content_type.as_deref(),
            worst_output,
        ))
    })?;
    let _decode_hold = &hold;
    match decoded {
        Ok(text) => {
            let out = Object::new(ctx.clone())?;
            set_null_proto(&ctx, &out)?;
            out.prop(
                "ok",
                Property::from(true).writable().enumerable().configurable(),
            )?;
            out.prop(
                "text",
                Property::from(text).writable().enumerable().configurable(),
            )?;
            Ok(out)
        }
        Err(err) => error_object(&ctx, &err),
    }
}

/// The native QuickJS module served for `vael:fetch`.
pub(super) struct FetchModule;

impl ModuleDef for FetchModule {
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

// Keep unused error code imports honest for exhaustive lint coverage.
const _: fn(FetchErrorCode) -> &'static str = FetchErrorCode::as_str;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_bounded_url_caps_before_copy_and_charges_retained_bytes() {
        // Justification (unit test): the pre-copy cap and the budget
        // charge are only observable inside this binding — a JS-level
        // test can see the rejection but not that nothing was charged
        // for the oversized attempt or that retained capacity (not
        // `len()`) is charged for an accepted URL.
        let budget = FetchByteBudget::new(1024);
        let mut hold = FetchBudgetHold::new(Some(Arc::clone(&budget)));
        let runtime = rquickjs::Runtime::new().expect("quickjs runtime");
        let context = rquickjs::Context::full(&runtime).expect("quickjs context");
        context
            .with(|ctx| {
                let long: Value<'_> = ctx.eval(format!("'x'.repeat({})", MAX_URL_BYTES + 1))?;
                let err = read_bounded_url(&ctx, &long, &mut hold)?
                    .expect_err("oversized URL must fail before copying");
                assert!(
                    matches!(err, FetchError::InvalidUrl { .. }),
                    "oversized URL error: {err:?}"
                );
                assert_eq!(hold.bytes(), 0, "oversized URL must not be charged");
                assert_eq!(budget.remaining(), 1024);

                let short: Value<'_> = ctx.eval("'http://127.0.0.1/'")?;
                let url = read_bounded_url(&ctx, &short, &mut hold)?.expect("copy url");
                assert_eq!(hold.bytes(), url.capacity().max(16));
                assert_eq!(budget.remaining(), 1024 - hold.bytes());
                Ok::<(), rquickjs::Error>(())
            })
            .expect("quickjs context");
    }
}
