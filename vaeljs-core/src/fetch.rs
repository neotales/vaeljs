//! V8/`deno_core` host ops for `vael:fetch`.
//!
//! All SSRF guarding, URL/header/option validation, redirect handling,
//! credential redaction, bounded body reading, and atomic streaming downloads
//! live in the engine-neutral [`vaeljs_std::fetch`] crate. This module parses
//! V8 arguments without invoking getters or Proxy traps, dispatches blocking
//! I/O on `tokio::task::spawn_blocking` for async variants, and returns
//! null-prototype outcome objects to [`crate::builtins`].

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deno_core::FromV8;
use deno_core::OpState;
use deno_core::Resource;
use deno_core::ResourceId;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};
use vaeljs_std::fetch::{
    DownloadOptions, DownloadProgress, DownloadResult, FetchAdmission, FetchBody, FetchBudgetHold,
    FetchByteBudget, FetchError, FetchOptions, FetchResponse, MAX_REQUEST_BODY_BYTES,
    MAX_REQUEST_HEADER_BYTES, MAX_URL_BYTES, Zeroizing, decode_worst_case_bytes,
    download_sync_cancellable_with_budget, download_sync_cancellable_with_budget_and_deadline,
    fetch_sync_cancellable, redact_url_str,
};

const MAX_SAFE_INTEGER_F64: f64 = 9_007_199_254_740_991.0;
const MAX_JSON_DEPTH: usize = 128;
const MAX_JSON_NODES: usize = 100_000;
const MAX_PAIR_ENTRIES: usize = 4_096;
const MAX_OPEN_DOWNLOADS: usize = 64;
const DOWNLOAD_PROGRESS_CHANNEL_CAP: usize = 1_024;

#[derive(Debug)]
enum FetchBindingError {
    Type(&'static str),
    Fetch(FetchError),
}

impl From<FetchError> for FetchBindingError {
    fn from(err: FetchError) -> Self {
        Self::Fetch(err)
    }
}

/// Per-isolate Tokio driver handle captured at isolate creation for fallback
/// when `run_file_async` is polled outside an ambient Tokio runtime.
struct FetchState {
    driver: Option<tokio::runtime::Handle>,
    open_downloads: Arc<AtomicUsize>,
    admission: Arc<FetchAdmission>,
    #[allow(dead_code)]
    budget: Arc<FetchByteBudget>,
    admission_notify: Arc<tokio::sync::Notify>,
}

fn reserve_body_bytes(len: usize, hold: &mut FetchBudgetHold) -> Result<(), FetchBindingError> {
    hold.try_grow(len).map_err(FetchBindingError::Fetch)
}

/// Worst-case bytes `utf8_length`/copying may allocate flattening `string`
/// (a ConsString rope flattens to <= 2 bytes per UTF-16 unit; a known
/// one-byte string needs only 1). `is_onebyte()` is the non-flattening
/// known-representation check (never `contains_only_onebyte()`, which may
/// itself read/flatten the whole string).
fn flatten_bound_bytes(string: &v8::String) -> usize {
    let utf16_len = string.length();
    if string.is_onebyte() {
        utf16_len
    } else {
        utf16_len.saturating_mul(2)
    }
}

/// The [`FetchByteBudget`] belonging to *this* isolate, retrieved from its
/// `OpState` — never from thread-local storage, so two V8 runtimes created
/// on the same OS thread can never cross-charge or retarget each other's
/// budget.
fn state_fetch_budget(state: &OpState) -> Option<Arc<FetchByteBudget>> {
    state
        .try_borrow::<FetchState>()
        .map(|fetch_state| Arc::clone(&fetch_state.budget))
}

impl FetchState {
    fn capture() -> Self {
        let budget = FetchByteBudget::with_default_limit();
        Self {
            // Captured inside the driver runtime so async fetch always uses the
            // documented 4-thread blocking pool, never the ops current-thread runtime.
            driver: tokio::runtime::Handle::try_current().ok(),
            open_downloads: Arc::new(AtomicUsize::new(0)),
            admission: FetchAdmission::with_defaults(),
            budget,
            admission_notify: Arc::new(tokio::sync::Notify::new()),
        }
    }
}

struct NotifyOnDrop {
    permit: Option<vaeljs_std::fetch::FetchActivePermit>,
    notify: Arc<tokio::sync::Notify>,
}

impl Drop for NotifyOnDrop {
    fn drop(&mut self) {
        self.permit.take();
        self.notify.notify_waiters();
    }
}

fn spawn_blocking_work<F, R>(
    state: &Rc<RefCell<OpState>>,
    work: F,
) -> Result<tokio::task::JoinHandle<R>, FetchBindingError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let driver = state
        .borrow()
        .try_borrow::<FetchState>()
        .and_then(|s| s.driver.clone());
    if let Some(driver) = driver {
        return Ok(driver.spawn_blocking(work));
    }
    Err(FetchBindingError::Fetch(FetchError::Io {
        reason: "async fetch requires a Tokio runtime".to_owned(),
    }))
}

type ProgressChannelItem = (DownloadProgress, std::sync::mpsc::SyncSender<bool>);

/// Race-free arbitration between the download worker's progress-ack
/// timeout and the JS thread's `onProgress` callback outcome.
/// Both sides serialize on ONE `Mutex` against ONE shared absolute
/// deadline: whichever decision is recorded first under the lock
/// wins, and a callback recorded strictly BEFORE `deadline` is
/// honored even if the worker's ack receive times out afterwards;
/// at/after the deadline the timeout always wins. State resets to
/// `Pending` per progress cycle (worker side, before handing the
/// next progress item to JS).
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
    shared: Mutex<AckShared>,
    deadline: Instant,
}

impl AckArbitrator {
    fn new(deadline: Instant) -> Arc<Self> {
        Arc::new(Self {
            shared: Mutex::new(AckShared {
                kind: AckStateKind::Pending,
                callback_at: None,
            }),
            deadline,
        })
    }

    /// Begin a fresh progress cycle (worker side, before the item is
    /// handed to JS). A terminal `TimedOut` is never reset.
    fn reset_for_progress(&self) {
        let mut guard = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        if guard.kind != AckStateKind::TimedOut {
            guard.kind = AckStateKind::Pending;
            guard.callback_at = None;
        }
    }

    /// JS pre-callback check: true iff the ack already timed out or
    /// the deadline has passed while still `Pending` (recording
    /// `TimedOut` under the lock). The worker's timeout resolution
    /// observes the same state.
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

    /// JS post-callback record: returns true when the timeout wins
    /// (already `TimedOut`, or now at/after the deadline), in which
    /// case any callback exception must be suppressed and the
    /// worker's `FetchError::Timeout` rejects the download.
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
    /// under the same lock: a callback recorded strictly before the
    /// deadline is honored; otherwise `TimedOut` wins.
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

struct DownloadStreamResource {
    progress_rx: AsyncMutex<mpsc::Receiver<ProgressChannelItem>>,
    pending_ack: AsyncMutex<Option<std::sync::mpsc::SyncSender<bool>>>,
    result_rx: AsyncMutex<Option<oneshot::Receiver<Result<DownloadResult, FetchError>>>>,
    cancel: Arc<AtomicBool>,
    // Set (Release) by the worker when it times out on a progress
    // ack or finishes terminally; `op_download_next` checks it
    // (Acquire) before handing any drained progress to JS, so a
    // stale progress event can never invoke `onProgress` late and
    // mask the terminal `FetchError::Timeout`.
    worker_finished: Arc<AtomicBool>,
    // Shared Mutex+deadline arbitration for progress-ack timeout
    // vs callback outcome (see `AckArbitrator`).
    // `op_vael_fetch_download_timed_out` (pre-callback check) and
    // `op_vael_fetch_download_ack` (post-callback record, returns
    // the serialized `timed_out` decision) expose it to `fetch.js`
    // so a late callback exception can never mask
    // `VAEL_FETCH_TIMEOUT` and a pre-deadline callback decision is
    // never masked by the timeout.
    ack: Arc<AckArbitrator>,
    open_downloads: Arc<AtomicUsize>,
}

impl Drop for DownloadStreamResource {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Ok(mut guard) = self.pending_ack.try_lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(false);
        }
        self.open_downloads.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Resource for DownloadStreamResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::fetch::DownloadStream".into()
    }
}

// ---------------------------------------------------------------------------
// Null-prototype V8 result helpers
// ---------------------------------------------------------------------------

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
    err: &FetchBindingError,
) {
    set_bool(scope, object, "ok", false);
    match err {
        FetchBindingError::Type(msg) => {
            set_string(scope, object, "name", "TypeError");
            set_string(scope, object, "message", msg);
        }
        FetchBindingError::Fetch(fetch_err) => {
            set_string(scope, object, "name", "FetchError");
            set_string(scope, object, "code", fetch_err.code().as_str());
            set_string(scope, object, "message", &fetch_err.to_string());
            if let FetchError::HttpStatus { status, .. } = fetch_err {
                set_number(scope, object, "status", f64::from(*status));
            }
            if let Some(url) = fetch_err.url() {
                set_string(scope, object, "url", url);
            }
        }
    }
}

fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
    hold: Option<vaeljs_std::fetch::FetchByteReservation>,
) -> Result<v8::Local<'s, v8::Value>, FetchBindingError> {
    crate::fetch_backing::bytes_with_hold_to_uint8array(scope, bytes, hold)
        .map(Into::into)
        .ok_or_else(|| {
            FetchBindingError::Fetch(FetchError::Io {
                reason: "failed to allocate Uint8Array".to_owned(),
            })
        })
}

fn headers_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    headers: &[(String, String)],
) -> v8::Local<'s, v8::Array> {
    let mut elements = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let k = v8::String::new(scope, name)
            .map(Into::into)
            .unwrap_or_else(|| v8::String::empty(scope).into());
        let v = v8::String::new(scope, value)
            .map(Into::into)
            .unwrap_or_else(|| v8::String::empty(scope).into());
        let pair = v8::Array::new_with_elements(scope, &[k, v]);
        elements.push(pair.into());
    }
    v8::Array::new_with_elements(scope, &elements)
}

fn fetch_response_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    resp: FetchResponse,
) -> Result<v8::Local<'s, v8::Object>, FetchBindingError> {
    let body = bytes_to_v8(scope, resp.body, resp.body_hold)?;
    let headers = headers_to_v8(scope, &resp.headers);
    let obj = response_obj(scope);
    set_number(scope, obj, "status", f64::from(resp.status));
    set_string(scope, obj, "statusText", &resp.status_text);
    set_bool(scope, obj, "ok", resp.ok);
    set_string(scope, obj, "url", &resp.url);
    set_bool(scope, obj, "redirected", resp.redirected);
    set(scope, obj, "headers", headers.into());
    set(scope, obj, "body", body);
    Ok(obj)
}

fn download_result_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    res: &DownloadResult,
) -> v8::Local<'s, v8::Object> {
    let obj = response_obj(scope);
    set_string(scope, obj, "path", &res.path.to_string_lossy());
    set_number(scope, obj, "status", f64::from(res.status));
    set_string(scope, obj, "url", &res.url);
    #[allow(clippy::cast_precision_loss)]
    set_number(scope, obj, "bytesWritten", res.bytes_written as f64);
    set_string(scope, obj, "sha256", &res.sha256);
    match &res.content_type {
        Some(ct) => set_string(scope, obj, "contentType", ct),
        None => set(scope, obj, "contentType", v8::null(scope).into()),
    }
    match &res.etag {
        Some(etag) => set_string(scope, obj, "etag", etag),
        None => set(scope, obj, "etag", v8::null(scope).into()),
    }
    obj
}

fn progress_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    progress: DownloadProgress,
) -> v8::Local<'s, v8::Object> {
    let obj = response_obj(scope);
    #[allow(clippy::cast_precision_loss)]
    set_number(scope, obj, "bytesWritten", progress.bytes_written as f64);
    match progress.total_bytes {
        #[allow(clippy::cast_precision_loss)]
        Some(total) => set_number(scope, obj, "totalBytes", total as f64),
        None => set(scope, obj, "totalBytes", v8::null(scope).into()),
    }
    obj
}

// ---------------------------------------------------------------------------
// Strict V8 argument & prototype-safe option parsing
// ---------------------------------------------------------------------------

fn copy_strict_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<String, FetchBindingError> {
    if !value.is_string() {
        return Err(FetchBindingError::Type(type_msg));
    }
    let string =
        v8::Local::<v8::String>::try_from(value).map_err(|_| FetchBindingError::Type(type_msg))?;
    let length = string.utf8_length(scope);
    let capacity =
        length
            .checked_add(4)
            .ok_or(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "string exceeds maximum buffer length",
            }))?;
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(capacity).map_err(|_| {
        FetchBindingError::Fetch(FetchError::Io {
            reason: "failed to allocate string buffer".to_owned(),
        })
    })?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    buffer.truncate(written);
    String::from_utf8(buffer).map_err(|_| {
        FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: "string contains an unpaired UTF-16 surrogate",
        })
    })
}

/// Exact retained bytes for a copied string pair: real `String`
/// capacities (which include V8's spare allocation and any retained
/// `Vec` capacity from the transcode buffer), with a non-zero floor
/// so even an empty pair charges the isolate budget. Charging only
/// `len()` would let thousands of tiny pairs accumulate uncharged
/// allocations against the budget. The pair's slot in the backing
/// `Vec` is NOT charged here — it is charged separately from the
/// backing `Vec`'s exact capacity (see `parse_string_pairs`), so
/// charging `size_of::<(String, String)>()` per pair on top would
/// double-count slots the `Vec` capacity charge already covers.
fn retained_pair_bytes(key: &String, val: &String) -> usize {
    key.capacity().saturating_add(val.capacity()).max(16)
}

/// Trim a worst-case peak reservation in `hold` down to the exact
/// retained bytes charged on top of `prev_hold_bytes` (growing
/// instead when the retained allocation somehow exceeds the peak,
/// which the 16-byte floor can do for a zero-length pair).
fn trim_hold_to_retained(
    hold: &mut FetchBudgetHold,
    prev_hold_bytes: usize,
    peak: usize,
    retained: usize,
) -> Result<(), FetchBindingError> {
    if retained > peak {
        hold.try_grow(retained - peak)
            .map_err(FetchBindingError::Fetch)?;
    } else {
        hold.trim_to(prev_hold_bytes.saturating_add(retained));
    }
    Ok(())
}

/// Copy a request URL string with a pre-copy length cap and budget
/// reservation: the UTF-16 length is checked against
/// [`MAX_URL_BYTES`] and the conservative transcode peak
/// (`5 * utf16`: flattened UTF-16 <= 2x plus UTF-8 <= 3x, floored at
/// 16) is charged to `hold` BEFORE any copy, so an oversized URL
/// fails closed before copying and URL bytes count against the
/// isolate fetch budget for the hold's whole lifetime. The charge is
/// trimmed to the exact retained `String` capacity after copying.
fn copy_url_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    hold: &mut FetchBudgetHold,
) -> Result<String, FetchBindingError> {
    if !value.is_string() {
        return Err(FetchBindingError::Type("url must be a string"));
    }
    let string = v8::Local::<v8::String>::try_from(value)
        .map_err(|_| FetchBindingError::Type("url must be a string"))?;
    let utf16_len = string.length();
    if utf16_len > MAX_URL_BYTES {
        return Err(FetchBindingError::Fetch(FetchError::InvalidUrl {
            reason: "URL exceeds maximum length (64 KiB)".to_owned(),
        }));
    }
    let peak = utf16_len.saturating_mul(5).max(16);
    let prev_hold_bytes = hold.bytes();
    hold.try_grow(peak).map_err(FetchBindingError::Fetch)?;
    let url = copy_strict_string(scope, value, "url must be a string")?;
    let retained = url.capacity().max(16);
    trim_hold_to_retained(hold, prev_hold_bytes, peak, retained)?;
    Ok(url)
}

fn copy_strict_secret_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<Zeroizing<String>, FetchBindingError> {
    if !value.is_string() {
        return Err(FetchBindingError::Type(type_msg));
    }
    let string =
        v8::Local::<v8::String>::try_from(value).map_err(|_| FetchBindingError::Type(type_msg))?;
    let length = string.utf8_length(scope);
    let capacity =
        length
            .checked_add(4)
            .ok_or(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "bearerToken exceeds maximum buffer length",
            }))?;
    let mut buffer = Zeroizing::new(Vec::new());
    buffer.try_reserve_exact(capacity).map_err(|_| {
        FetchBindingError::Fetch(FetchError::Io {
            reason: "failed to allocate bearerToken buffer".to_owned(),
        })
    })?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    buffer.truncate(written);
    let text = std::str::from_utf8(&buffer).map_err(|_| {
        FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: "bearerToken contains an unpaired UTF-16 surrogate",
        })
    })?;
    Ok(Zeroizing::new(text.to_owned()))
}

fn read_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    hold: &mut FetchBudgetHold,
    charge: bool,
) -> Result<Vec<u8>, FetchBindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(FetchBindingError::Type(type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(FetchBindingError::Type("Uint8Array buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(FetchBindingError::Type("Uint8Array buffer is detached"));
    }
    let length = view.byte_length();
    if charge {
        reserve_body_bytes(length, hold)?;
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| {
        FetchBindingError::Fetch(FetchError::Io {
            reason: "failed to allocate byte buffer".to_owned(),
        })
    })?;
    bytes.resize(length, 0);
    if length <= i32::MAX as usize {
        if view.copy_contents(&mut bytes) != length {
            return Err(FetchBindingError::Type(
                "Uint8Array buffer is detached or out of bounds",
            ));
        }
    } else {
        let store = buffer.get_backing_store();
        let offset = view.byte_offset();
        let end = offset.checked_add(length).ok_or(FetchBindingError::Type(
            "Uint8Array buffer is out of bounds",
        ))?;
        let slice = store.get(offset..end).ok_or(FetchBindingError::Type(
            "Uint8Array buffer is out of bounds",
        ))?;
        for (dst, src) in bytes.iter_mut().zip(slice.iter()) {
            *dst = src.get();
        }
    }
    Ok(bytes)
}

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, FetchBindingError> {
    let object = v8::Object::new(scope);
    object
        .get_prototype(scope)
        .ok_or(FetchBindingError::Type("options must be a plain object"))
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, FetchBindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(FetchBindingError::Type("options must be a plain object"));
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => object
            .get(scope, key.into())
            .map(Some)
            .ok_or(FetchBindingError::Type("options must be a plain object")),
        Some(false) => Ok(None),
        None => Err(FetchBindingError::Type("options must be a plain object")),
    }
}

fn own_descriptor_boolean(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, FetchBindingError> {
    let Some(value) = own_descriptor_field(scope, object, name)? else {
        return Err(FetchBindingError::Type("options must be a plain object"));
    };
    if !value.is_boolean() {
        return Err(FetchBindingError::Type("options must be a plain object"));
    }
    Ok(value.boolean_value(scope))
}

/// Visits own data properties of a plain object WITHOUT copying any key
/// into Rust first: the callback receives the still-in-V8 key string, so
/// budgeted callers (header/query pair parsing) can measure its UTF-16
/// length and reserve the transcode peak BEFORE any copy allocates.
fn visit_plain_object_own_raw<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    type_msg: &'static str,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        v8::Local<'s, v8::String>,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), FetchBindingError>,
) -> Result<(), FetchBindingError> {
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(FetchBindingError::Type(type_msg));
    }
    let object =
        v8::Local::<v8::Object>::try_from(value).map_err(|_| FetchBindingError::Type(type_msg))?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(FetchBindingError::Type(type_msg));
    };
    if !prototype.is_null() && prototype != plain_object_prototype(scope)? {
        return Err(FetchBindingError::Type(type_msg));
    }
    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(FetchBindingError::Type(type_msg));
    };
    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(FetchBindingError::Type(type_msg));
        };
        if name_value.is_symbol() {
            return Err(FetchBindingError::Type(
                "options must not contain symbol properties",
            ));
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(FetchBindingError::Type(type_msg));
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(FetchBindingError::Type(type_msg));
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(FetchBindingError::Type(type_msg));
        };
        if !own_descriptor_boolean(scope, descriptor, "enumerable")? {
            return Err(FetchBindingError::Type(
                "options must not contain non-enumerable properties",
            ));
        }
        if own_descriptor_field(scope, descriptor, "get")?.is_some()
            || own_descriptor_field(scope, descriptor, "set")?.is_some()
        {
            return Err(FetchBindingError::Type(
                "options must not contain accessor properties",
            ));
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(FetchBindingError::Type(type_msg));
        };
        let Some(field_value) = own_descriptor_field(scope, descriptor, "value")? else {
            return Err(FetchBindingError::Type(type_msg));
        };
        on_field(scope, key_str, field_value)?;
    }
    Ok(())
}

fn visit_plain_object_own<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    type_msg: &'static str,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), FetchBindingError>,
) -> Result<(), FetchBindingError> {
    visit_plain_object_own_raw(scope, value, type_msg, |scope, key_str, field_value| {
        let key = copy_strict_string(scope, key_str.into(), type_msg)?;
        on_field(scope, &key, field_value)
    })
}

/// Byte-limit error for header/query pair collections, charged and
/// checked BEFORE any string is copied out of V8 (see
/// [`parse_string_pairs`]).
fn pairs_byte_limit_error(label: &'static str) -> FetchBindingError {
    FetchBindingError::Fetch(FetchError::InvalidOption {
        reason: if label.contains("query") {
            "request query exceeds 64 KiB limit"
        } else {
            "request headers exceed 64 KiB limit"
        },
    })
}

fn parse_string_pairs(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    label: &'static str,
    hold: &mut FetchBudgetHold,
    max_total_bytes: usize,
) -> Result<Vec<(String, String)>, FetchBindingError> {
    if value.is_undefined() {
        return Ok(Vec::new());
    }
    if value.is_proxy() {
        return Err(FetchBindingError::Type(label));
    }
    if value.is_array() {
        let arr =
            v8::Local::<v8::Array>::try_from(value).map_err(|_| FetchBindingError::Type(label))?;
        let len = arr.length() as usize;
        if len > MAX_PAIR_ENTRIES {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "too many entries",
            }));
        }
        let arr_obj: v8::Local<'_, v8::Object> = arr.into();
        // The backing `Vec<(String, String)>` slots are charged BEFORE
        // allocation: `len * size_of::<(String, String)>()` is reserved
        // in the hold before `try_reserve_exact(len)`, so the charge is
        // exactly `capacity * size_of::<(String, String)>()` from the
        // first allocation — never a per-pair slot charge stacked on
        // top of it, and never an uncharged allocation window.
        let reserved_vec_bytes = len.saturating_mul(std::mem::size_of::<(String, String)>());
        hold.try_grow(reserved_vec_bytes)
            .map_err(FetchBindingError::Fetch)?;
        let mut out = Vec::new();
        out.try_reserve_exact(len).map_err(|_| {
            FetchBindingError::Fetch(FetchError::Io {
                reason: "failed to allocate header/query pairs".to_owned(),
            })
        })?;
        let mut vec_cap_charged: usize = reserved_vec_bytes;
        // Cumulative header/query bytes, tracked in BOTH UTF-16 units
        // (pre-copy gate) and actual UTF-8 bytes (post-copy exact gate).
        let mut cumulative_utf16: usize = 0;
        let mut cumulative_actual: usize = 0;
        for index in 0..arr.length() {
            let entry_val = read_own_array_element(scope, arr_obj, index, label)?;
            if !entry_val.is_array() || entry_val.is_proxy() {
                return Err(FetchBindingError::Type(label));
            }
            let entry = v8::Local::<v8::Array>::try_from(entry_val)
                .map_err(|_| FetchBindingError::Type(label))?;
            if entry.length() != 2 {
                return Err(FetchBindingError::Type(label));
            }
            let entry_obj: v8::Local<'_, v8::Object> = entry.into();
            let k_val = read_own_array_element(scope, entry_obj, 0, label)?;
            let v_val = read_own_array_element(scope, entry_obj, 1, label)?;
            // PRE-COPY gate: measure both strings by their (non-flattening)
            // UTF-16 lengths against the REMAINING byte budget BEFORE any
            // `utf8_length`/copy can flatten or transcode them, then charge
            // the flattening peak to the isolate hold BEFORE copying. Many
            // pairs referencing one large JS string therefore fail closed
            // instead of repeatedly flattening/transcoding it.
            if !k_val.is_string() || !v_val.is_string() {
                return Err(FetchBindingError::Type(label));
            }
            let k_str = v8::Local::<v8::String>::try_from(k_val)
                .map_err(|_| FetchBindingError::Type(label))?;
            let v_str = v8::Local::<v8::String>::try_from(v_val)
                .map_err(|_| FetchBindingError::Type(label))?;
            let pair_utf16 = k_str
                .length()
                .checked_add(v_str.length())
                .ok_or_else(|| pairs_byte_limit_error(label))?;
            if pair_utf16 > max_total_bytes.saturating_sub(cumulative_utf16) {
                return Err(pairs_byte_limit_error(label));
            }
            // `copy_strict_string` may hold the flattened UTF-16 buffer
            // (<= 2 bytes/unit) and the UTF-8 `String` (<= 3 bytes/unit)
            // simultaneously for one string, and both pair strings are
            // live together once copied: reserve the conservative
            // `5 * utf16 + 8` peak for the pair BEFORE copying either
            // (the `+8` covers V8's spare allocation per string).
            let peak = pair_utf16.saturating_mul(5).saturating_add(8);
            let prev_hold_bytes = hold.bytes();
            hold.try_grow(peak).map_err(FetchBindingError::Fetch)?;
            let k = copy_strict_string(scope, k_val, label)?;
            let v = copy_strict_string(scope, v_val, label)?;
            let actual = k.len().saturating_add(v.len());
            if actual > max_total_bytes.saturating_sub(cumulative_actual) {
                return Err(pairs_byte_limit_error(label));
            }
            // Trim the peak charge down to the exact RETAINED pair
            // capacity (incl. the 16-byte floor), not `len()`: spare
            // allocation from the transcode buffer stays charged.
            trim_hold_to_retained(hold, prev_hold_bytes, peak, retained_pair_bytes(&k, &v))?;
            cumulative_actual = cumulative_actual.saturating_add(actual);
            cumulative_utf16 = cumulative_utf16.saturating_add(pair_utf16);
            out.push((k, v));
            let vec_bytes = out
                .capacity()
                .saturating_mul(std::mem::size_of::<(String, String)>());
            if vec_bytes > vec_cap_charged {
                hold.try_grow(vec_bytes - vec_cap_charged)
                    .map_err(FetchBindingError::Fetch)?;
                vec_cap_charged = vec_bytes;
            }
        }
        return Ok(out);
    }

    let mut out = Vec::new();
    // Backing-`Vec` bytes charged so far: after each push the exact
    // `capacity * size_of::<(String, String)>()` is charged as a delta
    // from this value (a 1- or 2-entry record's first push allocates
    // 4 slots, which an `len`-based pre-charge would undercharge).
    let mut vec_cap_charged: usize = 0;
    let mut cumulative_utf16: usize = 0;
    let mut cumulative_actual: usize = 0;
    visit_plain_object_own_raw(scope, value, label, |scope, key_str, val| {
        if out.len() >= MAX_PAIR_ENTRIES {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "too many entries",
            }));
        }
        if val.is_undefined() {
            return Ok(());
        }
        // PRE-COPY gate for BOTH strings: measure the still-in-V8 key
        // and value by their (non-flattening) UTF-16 lengths against
        // the REMAINING byte budget, then charge the conservative
        // `5 * utf16` simultaneous-buffer peak (flattened UTF-16
        // <= 2x plus UTF-8 <= 3x) to the hold BEFORE copying either
        // string into Rust. An oversized record key is therefore
        // rejected without ever being copied.
        if !val.is_string() {
            return Err(FetchBindingError::Type(label));
        }
        let v_str =
            v8::Local::<v8::String>::try_from(val).map_err(|_| FetchBindingError::Type(label))?;
        let pair_utf16 = key_str
            .length()
            .checked_add(v_str.length())
            .ok_or_else(|| pairs_byte_limit_error(label))?;
        if pair_utf16 > max_total_bytes.saturating_sub(cumulative_utf16) {
            return Err(pairs_byte_limit_error(label));
        }
        let prev_hold_bytes = hold.bytes();
        let peak = pair_utf16.saturating_mul(5).saturating_add(8);
        hold.try_grow(peak).map_err(FetchBindingError::Fetch)?;
        let key = copy_strict_string(scope, key_str.into(), label)?;
        let v = copy_strict_string(scope, val, label)?;
        let actual = key.len().saturating_add(v.len());
        if actual > max_total_bytes.saturating_sub(cumulative_actual) {
            return Err(pairs_byte_limit_error(label));
        }
        // Charge exact retained capacity (16-byte floor), as in the
        // array branch above.
        trim_hold_to_retained(hold, prev_hold_bytes, peak, retained_pair_bytes(&key, &v))?;
        cumulative_actual = cumulative_actual.saturating_add(actual);
        cumulative_utf16 = cumulative_utf16.saturating_add(pair_utf16);
        // Charge the PEAK reallocation BEFORE `out.push` can
        // allocate: when the Vec is full, the next capacity is
        // `4` for the first push (Rust's initial allocation, not
        // 8) and `2 * cap` afterwards. During a realloc the old
        // buffer is still live while the new one is allocated, so
        // the full `next_cap * elem_size` is charged on top of the
        // already-charged old capacity; after the push the
        // reconciliation below trims the charge back to the exact
        // retained `capacity * elem_size`.
        if out.len() == out.capacity() {
            let elem_size = std::mem::size_of::<(String, String)>();
            let cap = out.capacity();
            let next_capacity = if cap == 0 { 4 } else { cap.saturating_mul(2) };
            let peak_bytes = next_capacity.saturating_mul(elem_size);
            if let Err(err) = hold.try_grow(peak_bytes) {
                hold.trim_to(prev_hold_bytes);
                return Err(FetchBindingError::Fetch(err));
            }
            if out.try_reserve_exact(next_capacity - out.len()).is_err() {
                hold.trim_to(hold.bytes().saturating_sub(peak_bytes));
                hold.trim_to(prev_hold_bytes);
                return Err(FetchBindingError::Fetch(FetchError::Io {
                    reason: "failed to allocate header/query pairs".to_owned(),
                }));
            }
            // Synthetic peak charge (old retained capacity + the
            // full new allocation) so the post-push reconciliation
            // trims exactly the realloc excess.
            vec_cap_charged = vec_cap_charged.saturating_add(peak_bytes);
        }
        out.push((key, v));
        let vec_bytes = out
            .capacity()
            .saturating_mul(std::mem::size_of::<(String, String)>());
        if vec_bytes > vec_cap_charged {
            hold.try_grow(vec_bytes - vec_cap_charged)
                .map_err(FetchBindingError::Fetch)?;
            vec_cap_charged = vec_bytes;
        } else if vec_bytes < vec_cap_charged {
            hold.trim_to(hold.bytes().saturating_sub(vec_cap_charged - vec_bytes));
            vec_cap_charged = vec_bytes;
        }
        Ok(())
    })?;
    Ok(out)
}

fn read_own_array_element<'s>(
    scope: &v8::PinScope<'s, '_>,
    array_obj: v8::Local<'s, v8::Object>,
    index: u32,
    type_msg: &'static str,
) -> Result<v8::Local<'s, v8::Value>, FetchBindingError> {
    let idx_num = v8::Integer::new_from_unsigned(scope, index);
    let Some(key_str) = idx_num.to_string(scope) else {
        return Err(FetchBindingError::Type(type_msg));
    };
    let key: v8::Local<'s, v8::Name> = key_str.into();
    let Some(desc_val) = array_obj.get_own_property_descriptor(scope, key) else {
        return Err(FetchBindingError::Type(type_msg));
    };
    let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
        return Err(FetchBindingError::Type(type_msg));
    };
    if own_descriptor_field(scope, desc, "get")?.is_some()
        || own_descriptor_field(scope, desc, "set")?.is_some()
    {
        return Err(FetchBindingError::Type(
            "options must not contain accessor properties",
        ));
    }
    own_descriptor_field(scope, desc, "value")?.ok_or(FetchBindingError::Type(type_msg))
}

fn parse_bool(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    msg: &'static str,
) -> Result<Option<bool>, FetchBindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    if !value.is_boolean() {
        return Err(FetchBindingError::Type(msg));
    }
    Ok(Some(value.boolean_value(scope)))
}

fn parse_timeout_ms(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<Option<Duration>, FetchBindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    if !value.is_number() {
        return Err(FetchBindingError::Type(
            "options.timeoutMs must be a number",
        ));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(FetchBindingError::Type(
            "options.timeoutMs must be a number",
        ));
    };
    if !num.is_finite() || num <= 0.0 || num > MAX_SAFE_INTEGER_F64 {
        return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: "timeoutMs must be a positive finite number",
        }));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let millis = num.round() as u64;
    if millis == 0 {
        return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: "timeoutMs must be greater than zero",
        }));
    }
    Ok(Some(Duration::from_millis(millis)))
}

fn parse_safe_u64(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
    invalid_reason: &'static str,
) -> Result<Option<u64>, FetchBindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    if !value.is_number() {
        return Err(FetchBindingError::Type(type_msg));
    }
    let Some(num) = value.number_value(scope) else {
        return Err(FetchBindingError::Type(type_msg));
    };
    if !num.is_finite() || num.fract() != 0.0 || num < 0.0 || num > MAX_SAFE_INTEGER_F64 {
        return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: invalid_reason,
        }));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(Some(num as u64))
}

fn is_disallowed_json_object(value: v8::Local<'_, v8::Value>) -> bool {
    value.is_function()
        || value.is_proxy()
        || value.is_map()
        || value.is_set()
        || value.is_weak_map()
        || value.is_weak_set()
        || value.is_arguments_object()
        || value.is_generator_object()
        || value.is_module_namespace_object()
        || value.is_map_iterator()
        || value.is_set_iterator()
        || value.is_wasm_memory_object()
        || value.is_wasm_module_object()
        || value.is_external()
        || value.is_date()
        || value.is_reg_exp()
        || value.is_promise()
        || value.is_native_error()
        || value.is_array_buffer()
        || value.is_shared_array_buffer()
        || value.is_array_buffer_view()
        || value.is_symbol_object()
        || value.is_big_int_object()
        || value.is_number_object()
        || value.is_string_object()
        || value.is_boolean_object()
}

fn json_append(
    out: &mut Vec<u8>,
    part: &[u8],
    hold: &mut FetchBudgetHold,
) -> Result<(), FetchBindingError> {
    let next = out
        .len()
        .checked_add(part.len())
        .ok_or(FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: "request body exceeds 64 MiB limit",
        }))?;
    if next > MAX_REQUEST_BODY_BYTES {
        return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: "request body exceeds 64 MiB limit",
        }));
    }
    if part.is_empty() {
        return Ok(());
    }
    reserve_body_bytes(part.len(), hold)?;
    out.try_reserve_exact(part.len()).map_err(|_| {
        FetchBindingError::Fetch(FetchError::Io {
            reason: "failed to allocate json body".to_owned(),
        })
    })?;
    out.extend_from_slice(part);
    Ok(())
}

struct JsonChunkWriter<'a> {
    out: &'a mut Vec<u8>,
    hold: &'a mut FetchBudgetHold,
    failure: Option<FetchBindingError>,
}

impl std::io::Write for JsonChunkWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match json_append(self.out, buf, self.hold) {
            Ok(()) => Ok(buf.len()),
            Err(err) => {
                self.failure = Some(err);
                Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "json serialization failed",
                ))
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

macro_rules! json_to_writer {
    ($out:expr, $hold:expr, $value:expr) => {{
        let mut writer = JsonChunkWriter {
            out: &mut *$out,
            hold: &mut *$hold,
            failure: None,
        };
        let result = serde_json::to_writer(&mut writer, $value);
        let failure = writer.failure.take();
        drop(writer);
        if let Some(err) = failure {
            return Err(err);
        }
        if result.is_err() {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "failed to serialize json option",
            }));
        }
    }};
}

#[allow(clippy::too_many_arguments)]
fn v8_write_json<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    depth: usize,
    nodes: &mut usize,
    ancestors: &mut Vec<v8::Local<'s, v8::Object>>,
    hold: &mut FetchBudgetHold,
    out: &mut Vec<u8>,
) -> Result<(), FetchBindingError> {
    if depth > MAX_JSON_DEPTH {
        return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: "json body nesting depth exceeds limit",
        }));
    }
    if *nodes >= MAX_JSON_NODES {
        return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: "json body exceeds maximum node count",
        }));
    }
    *nodes += 1;

    if value.is_null() {
        json_append(out, b"null", hold)?;
        return Ok(());
    }
    if value.is_boolean() {
        json_append(
            out,
            if value.boolean_value(scope) {
                b"true"
            } else {
                b"false"
            },
            hold,
        )?;
        return Ok(());
    }
    if value.is_number() {
        let Some(num) = value.number_value(scope) else {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "invalid number in json option",
            }));
        };
        if !num.is_finite() {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "json option must not contain NaN or Infinity",
            }));
        }
        if num.fract() == 0.0 && (-MAX_SAFE_INTEGER_F64..=MAX_SAFE_INTEGER_F64).contains(&num) {
            #[allow(clippy::cast_possible_truncation)]
            let int = num as i64;
            json_to_writer!(out, hold, &int);
            return Ok(());
        }
        let number = serde_json::Number::from_f64(num).ok_or(FetchBindingError::Fetch(
            FetchError::InvalidOption {
                reason: "invalid floating-point number in json option",
            },
        ))?;
        json_to_writer!(out, hold, &number);
        return Ok(());
    }
    if value.is_string() {
        let string = v8::Local::<v8::String>::try_from(value)
            .map_err(|_| FetchBindingError::Type("json string expected"))?;
        // Length check FIRST (O(1), never flattens a ConsString rope);
        // only then reserve the flattening budget BEFORE `utf8_length`,
        // which may flatten the rope into a fresh allocation.
        let utf16_len = string.length();
        if utf16_len > MAX_REQUEST_BODY_BYTES {
            return Err(FetchBindingError::Fetch(FetchError::Limit));
        }
        let mut flatten_hold = FetchBudgetHold::new(hold.budget());
        flatten_hold
            .try_grow(flatten_bound_bytes(&string))
            .map_err(FetchBindingError::Fetch)?;
        let utf8_len = string.utf8_length(scope);
        if utf8_len > MAX_REQUEST_BODY_BYTES {
            return Err(FetchBindingError::Fetch(FetchError::Limit));
        }
        // Temporary copy reservation stays scoped to this local buffer and
        // is released on drop; only the serialized output is charged to
        // the long-lived request hold (via `json_to_writer!`).
        let mut temp_hold = FetchBudgetHold::new(hold.budget());
        temp_hold
            .try_grow(utf8_len)
            .map_err(FetchBindingError::Fetch)?;
        let text = copy_strict_string(scope, value, "json string expected")?;
        drop(flatten_hold);
        json_to_writer!(out, hold, &text);
        // No explicit `drop(temp_hold)`: the hold is declared before
        // `text`, so scope exit drops `text` before releasing the charge.
        return Ok(());
    }
    if value.is_undefined()
        || value.is_symbol()
        || value.is_big_int()
        || is_disallowed_json_object(value)
    {
        return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: "json option contains an unsupported value",
        }));
    }
    if value.is_array() {
        let arr = v8::Local::<v8::Array>::try_from(value).map_err(|_| {
            FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "invalid array in json option",
            })
        })?;
        let obj: v8::Local<'s, v8::Object> = arr.into();
        if ancestors.contains(&obj) {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "json option contains a circular reference",
            }));
        }
        let len = arr.length() as usize;
        if len > MAX_JSON_NODES - *nodes {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "json array exceeds maximum node count",
            }));
        }
        ancestors.push(obj);
        let result: Result<(), FetchBindingError> = (|| {
            json_append(out, b"[", hold)?;
            for index in 0..arr.length() {
                // Charge holes and skipped elements against the node cap so
                // giant sparse arrays fail immediately.
                if *nodes >= MAX_JSON_NODES {
                    return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                        reason: "json body exceeds maximum node count",
                    }));
                }
                *nodes += 1;
                if index > 0 {
                    json_append(out, b",", hold)?;
                }
                let idx_num = v8::Integer::new_from_unsigned(scope, index);
                let Some(key_str) = idx_num.to_string(scope) else {
                    return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                        reason: "failed to index json array",
                    }));
                };
                let key: v8::Local<'s, v8::Name> = key_str.into();
                match obj.get_own_property_descriptor(scope, key) {
                    Some(desc_val) if desc_val.is_object() => {
                        let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
                            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                                reason: "invalid array element descriptor in json option",
                            }));
                        };
                        if own_descriptor_field(scope, desc, "get")?.is_some()
                            || own_descriptor_field(scope, desc, "set")?.is_some()
                        {
                            return Err(FetchBindingError::Type(
                                "options must not contain accessor properties",
                            ));
                        }
                        let elem = own_descriptor_field(scope, desc, "value")?
                            .unwrap_or_else(|| v8::undefined(scope).into());
                        if elem.is_undefined() {
                            json_append(out, b"null", hold)?;
                        } else {
                            v8_write_json(scope, elem, depth + 1, nodes, ancestors, hold, out)?;
                        }
                    }
                    _ => json_append(out, b"null", hold)?,
                }
            }
            json_append(out, b"]", hold)?;
            Ok(())
        })();
        ancestors.pop();
        result?;
        return Ok(());
    }
    if value.is_object() {
        let obj = v8::Local::<v8::Object>::try_from(value).map_err(|_| {
            FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "invalid object in json option",
            })
        })?;
        let Some(prototype) = obj.get_prototype(scope) else {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "invalid object prototype in json option",
            }));
        };
        if !prototype.is_null() && prototype != plain_object_prototype(scope)? {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "json option objects must be plain objects",
            }));
        }
        if ancestors.contains(&obj) {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "json option contains a circular reference",
            }));
        }
        let args = v8::GetPropertyNamesArgs {
            mode: v8::KeyCollectionMode::OwnOnly,
            property_filter: v8::PropertyFilter::ALL_PROPERTIES,
            index_filter: v8::IndexFilter::IncludeIndices,
            key_conversion: v8::KeyConversionMode::ConvertToString,
        };
        let Some(names) = obj.get_own_property_names(scope, args) else {
            return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                reason: "failed to enumerate json object properties",
            }));
        };
        ancestors.push(obj);
        let result: Result<(), FetchBindingError> = (|| {
            json_append(out, b"{", hold)?;
            let mut wrote_any = false;
            for index in 0..names.length() {
                // Charge every enumerated property (including symbol,
                // non-enumerable, and undefined-valued skips) against the
                // node cap before any `continue`.
                if *nodes >= MAX_JSON_NODES {
                    return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                        reason: "json body exceeds maximum node count",
                    }));
                }
                *nodes += 1;
                let Some(name_value) = names.get_index(scope, index) else {
                    return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                        reason: "failed to read json property name",
                    }));
                };
                if name_value.is_symbol() {
                    continue;
                }
                let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
                    return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                        reason: "invalid property name in json option",
                    }));
                };
                let Some(desc_val) = obj.get_own_property_descriptor(scope, name) else {
                    return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                        reason: "failed to read property descriptor in json option",
                    }));
                };
                let Ok(desc) = v8::Local::<v8::Object>::try_from(desc_val) else {
                    return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                        reason: "invalid property descriptor in json option",
                    }));
                };
                if !own_descriptor_boolean(scope, desc, "enumerable")? {
                    continue;
                }
                if own_descriptor_field(scope, desc, "get")?.is_some()
                    || own_descriptor_field(scope, desc, "set")?.is_some()
                {
                    return Err(FetchBindingError::Type(
                        "options must not contain accessor properties",
                    ));
                }
                let Some(field_val) = own_descriptor_field(scope, desc, "value")? else {
                    continue;
                };
                if field_val.is_undefined() {
                    continue;
                }
                let Ok(name_str) = v8::Local::<v8::String>::try_from(name_value) else {
                    return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                        reason: "json property key must be a string",
                    }));
                };
                let key_utf16_len = name_str.length();
                if key_utf16_len > MAX_REQUEST_BODY_BYTES {
                    return Err(FetchBindingError::Fetch(FetchError::Limit));
                }
                let mut flatten_hold = FetchBudgetHold::new(hold.budget());
                flatten_hold
                    .try_grow(flatten_bound_bytes(&name_str))
                    .map_err(FetchBindingError::Fetch)?;
                let key_utf8_len = name_str.utf8_length(scope);
                if key_utf8_len > MAX_REQUEST_BODY_BYTES {
                    return Err(FetchBindingError::Fetch(FetchError::Limit));
                }
                let mut temp_hold = FetchBudgetHold::new(hold.budget());
                temp_hold
                    .try_grow(key_utf8_len)
                    .map_err(FetchBindingError::Fetch)?;
                let key =
                    copy_strict_string(scope, name_value, "json property key must be a string")?;
                drop(flatten_hold);
                if wrote_any {
                    json_append(out, b",", hold)?;
                }
                json_to_writer!(out, hold, &key);
                json_append(out, b":", hold)?;
                // `temp_hold` (declared before `key`) drops at iteration
                // end, after `key` itself.
                v8_write_json(scope, field_val, depth + 1, nodes, ancestors, hold, out)?;
                wrote_any = true;
            }
            json_append(out, b"}", hold)?;
            Ok(())
        })();
        ancestors.pop();
        result?;
        return Ok(());
    }

    Err(FetchBindingError::Fetch(FetchError::InvalidOption {
        reason: "json option contains an unsupported value",
    }))
}

trait SharedTransportOpts {
    fn allow_insecure_redirects_mut(&mut self) -> &mut bool;
    fn keep_alive_mut(&mut self) -> &mut bool;
    fn redirect_mut(&mut self) -> &mut vaeljs_std::fetch::RedirectPolicy;
    fn tls_ca_mut(&mut self) -> &mut Option<std::path::PathBuf>;
    fn tls_cert_mut(&mut self) -> &mut Option<std::path::PathBuf>;
    fn tls_key_mut(&mut self) -> &mut Option<std::path::PathBuf>;
    fn proxy_mut(&mut self) -> &mut Option<String>;
}

impl SharedTransportOpts for FetchOptions {
    fn allow_insecure_redirects_mut(&mut self) -> &mut bool {
        &mut self.allow_insecure_redirects
    }
    fn keep_alive_mut(&mut self) -> &mut bool {
        &mut self.keep_alive
    }
    fn redirect_mut(&mut self) -> &mut vaeljs_std::fetch::RedirectPolicy {
        &mut self.redirect
    }
    fn tls_ca_mut(&mut self) -> &mut Option<std::path::PathBuf> {
        &mut self.tls_ca_pem_path
    }
    fn tls_cert_mut(&mut self) -> &mut Option<std::path::PathBuf> {
        &mut self.tls_client_cert_pem_path
    }
    fn tls_key_mut(&mut self) -> &mut Option<std::path::PathBuf> {
        &mut self.tls_client_key_pem_path
    }
    fn proxy_mut(&mut self) -> &mut Option<String> {
        &mut self.proxy
    }
}

impl SharedTransportOpts for DownloadOptions {
    fn allow_insecure_redirects_mut(&mut self) -> &mut bool {
        &mut self.allow_insecure_redirects
    }
    fn keep_alive_mut(&mut self) -> &mut bool {
        &mut self.keep_alive
    }
    fn redirect_mut(&mut self) -> &mut vaeljs_std::fetch::RedirectPolicy {
        &mut self.redirect
    }
    fn tls_ca_mut(&mut self) -> &mut Option<std::path::PathBuf> {
        &mut self.tls_ca_pem_path
    }
    fn tls_cert_mut(&mut self) -> &mut Option<std::path::PathBuf> {
        &mut self.tls_client_cert_pem_path
    }
    fn tls_key_mut(&mut self) -> &mut Option<std::path::PathBuf> {
        &mut self.tls_client_key_pem_path
    }
    fn proxy_mut(&mut self) -> &mut Option<String> {
        &mut self.proxy
    }
}

fn apply_shared_option(
    scope: &v8::PinScope<'_, '_>,
    key: &str,
    val: v8::Local<'_, v8::Value>,
    opts: &mut impl SharedTransportOpts,
    reject_signal: bool,
) -> Result<bool, FetchBindingError> {
    match key {
        "allowInsecureRedirects" => {
            if let Some(b) = parse_bool(
                scope,
                val,
                "options.allowInsecureRedirects must be a boolean",
            )? {
                *opts.allow_insecure_redirects_mut() = b;
            }
            Ok(true)
        }
        "keepAlive" => {
            if let Some(b) = parse_bool(scope, val, "options.keepAlive must be a boolean")? {
                *opts.keep_alive_mut() = b;
            }
            Ok(true)
        }
        "redirect" => {
            if !val.is_undefined() {
                *opts.redirect_mut() = parse_redirect_policy(scope, val)?;
            }
            Ok(true)
        }
        "tlsCaPemPath" => {
            *opts.tls_ca_mut() =
                parse_optional_path(scope, val, "options.tlsCaPemPath must be a string")?;
            Ok(true)
        }
        "tlsClientCertPemPath" => {
            *opts.tls_cert_mut() =
                parse_optional_path(scope, val, "options.tlsClientCertPemPath must be a string")?;
            Ok(true)
        }
        "tlsClientKeyPemPath" => {
            *opts.tls_key_mut() =
                parse_optional_path(scope, val, "options.tlsClientKeyPemPath must be a string")?;
            Ok(true)
        }
        "proxy" => {
            *opts.proxy_mut() =
                parse_optional_string(scope, val, "options.proxy must be a string")?;
            Ok(true)
        }
        "signal" => {
            if reject_signal && !val.is_undefined() && !val.is_null() {
                return Err(FetchBindingError::Type(
                    "options.signal is not supported on synchronous fetch",
                ));
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn parse_redirect_policy(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
) -> Result<vaeljs_std::fetch::RedirectPolicy, FetchBindingError> {
    let text = copy_strict_string(scope, val, "options.redirect must be a string")?;
    match text.as_str() {
        "follow" => Ok(vaeljs_std::fetch::RedirectPolicy::Follow),
        "manual" => Ok(vaeljs_std::fetch::RedirectPolicy::Manual),
        "error" => Ok(vaeljs_std::fetch::RedirectPolicy::Error),
        _ => Err(FetchBindingError::Type(
            "options.redirect must be \"follow\", \"manual\", or \"error\"",
        )),
    }
}

fn parse_optional_path(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    msg: &'static str,
) -> Result<Option<std::path::PathBuf>, FetchBindingError> {
    parse_optional_string(scope, val, msg).map(|s| s.map(std::path::PathBuf::from))
}

fn parse_optional_string(
    scope: &v8::PinScope<'_, '_>,
    val: v8::Local<'_, v8::Value>,
    msg: &'static str,
) -> Result<Option<String>, FetchBindingError> {
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    Ok(Some(copy_strict_string(scope, val, msg)?))
}

fn parse_fetch_options(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    hold: &mut FetchBudgetHold,
    reject_signal: bool,
) -> Result<FetchOptions, FetchBindingError> {
    let mut opts = FetchOptions::default();
    if value.is_undefined() {
        return Ok(opts);
    }
    let mut saw_body = false;
    let mut saw_json = false;

    visit_plain_object_own(
        scope,
        value,
        "fetch options must be a plain object",
        |scope, key, val| match key {
            "method" => {
                if !val.is_undefined() {
                    opts.method =
                        copy_strict_string(scope, val, "options.method must be a string")?;
                }
                Ok(())
            }
            "headers" => {
                opts.headers = parse_string_pairs(
                    scope,
                    val,
                    "options.headers must be a plain object or [name, value][]",
                    hold,
                    MAX_REQUEST_HEADER_BYTES,
                )?;
                Ok(())
            }
            "query" => {
                opts.query = parse_string_pairs(
                    scope,
                    val,
                    "options.query must be a plain object or [key, value][]",
                    hold,
                    MAX_REQUEST_HEADER_BYTES,
                )?;
                Ok(())
            }
            "bearerToken" => {
                if !val.is_undefined() {
                    opts.bearer_token = Some(copy_strict_secret_string(
                        scope,
                        val,
                        "options.bearerToken must be a string",
                    )?);
                }
                Ok(())
            }
            "body" => {
                if val.is_undefined() {
                    return Ok(());
                }
                saw_body = true;
                if val.is_string() {
                    let string = v8::Local::<v8::String>::try_from(val).map_err(|_| {
                        FetchBindingError::Type("options.body must be a string or Uint8Array")
                    })?;
                    let utf16_len = string.length();
                    if utf16_len > MAX_REQUEST_BODY_BYTES {
                        return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                            reason: "request body exceeds 64 MiB limit",
                        }));
                    }
                    let mut flatten_hold = FetchBudgetHold::new(hold.budget());
                    flatten_hold
                        .try_grow(flatten_bound_bytes(&string))
                        .map_err(FetchBindingError::Fetch)?;
                    let utf8_len = string.utf8_length(scope);
                    if utf8_len > MAX_REQUEST_BODY_BYTES {
                        return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
                            reason: "request body exceeds 64 MiB limit",
                        }));
                    }
                    reserve_body_bytes(utf8_len, hold)?;
                    let text = copy_strict_string(
                        scope,
                        val,
                        "options.body must be a string or Uint8Array",
                    )?;
                    drop(flatten_hold);
                    opts.body = FetchBody::Text(text);
                } else if val.is_uint8_array() {
                    let bytes = read_uint8_array(
                        scope,
                        val,
                        "options.body must be a string or Uint8Array",
                        hold,
                        true,
                    )?;
                    opts.body = FetchBody::Bytes(bytes);
                } else {
                    return Err(FetchBindingError::Type(
                        "options.body must be a string or Uint8Array",
                    ));
                }
                Ok(())
            }
            "json" => {
                if val.is_undefined() {
                    return Ok(());
                }
                saw_json = true;
                let mut nodes = 0usize;
                let mut ancestors = Vec::new();
                let mut json_bytes = Vec::new();
                v8_write_json(
                    scope,
                    val,
                    0,
                    &mut nodes,
                    &mut ancestors,
                    hold,
                    &mut json_bytes,
                )?;
                opts.body = FetchBody::JsonRaw(json_bytes);
                Ok(())
            }
            "timeoutMs" => {
                if let Some(dur) = parse_timeout_ms(scope, val)? {
                    opts.timeout = dur;
                }
                Ok(())
            }
            "maxResponseBytes" => {
                if let Some(n) = parse_safe_u64(
                    scope,
                    val,
                    "options.maxResponseBytes must be a number",
                    "maxResponseBytes must be a non-negative integer",
                )? {
                    opts.max_response_bytes = usize::try_from(n).unwrap_or(usize::MAX);
                }
                Ok(())
            }
            "maxRedirects" => {
                if let Some(n) = parse_safe_u64(
                    scope,
                    val,
                    "options.maxRedirects must be a number",
                    "maxRedirects must be a non-negative integer",
                )? {
                    opts.max_redirects = usize::try_from(n).unwrap_or(usize::MAX);
                }
                Ok(())
            }
            "allowPrivateIps" => {
                if let Some(b) =
                    parse_bool(scope, val, "options.allowPrivateIps must be a boolean")?
                {
                    opts.allow_private_ips = b;
                }
                Ok(())
            }
            "userAgent" => {
                if val.is_undefined() {
                    return Ok(());
                }
                if val.is_null() {
                    opts.user_agent = None;
                } else {
                    opts.user_agent = Some(copy_strict_string(
                        scope,
                        val,
                        "options.userAgent must be a string or null",
                    )?);
                }
                Ok(())
            }
            other => {
                if apply_shared_option(scope, other, val, &mut opts, reject_signal)? {
                    Ok(())
                } else {
                    Err(FetchBindingError::Type("unknown fetch option"))
                }
            }
        },
    )?;

    if saw_body && saw_json {
        return Err(FetchBindingError::Fetch(FetchError::InvalidOption {
            reason: "body and json options are mutually exclusive",
        }));
    }

    Ok(opts)
}

fn parse_download_options<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    reject_signal: bool,
    hold: &mut FetchBudgetHold,
) -> Result<(DownloadOptions, Option<v8::Local<'s, v8::Function>>), FetchBindingError> {
    let mut opts = DownloadOptions::default();
    let mut progress_fn: Option<v8::Local<'s, v8::Function>> = None;
    if value.is_undefined() {
        return Ok((opts, progress_fn));
    }

    visit_plain_object_own(
        scope,
        value,
        "download options must be a plain object",
        |scope, key, val| match key {
            "headers" => {
                opts.headers = parse_string_pairs(
                    scope,
                    val,
                    "options.headers must be a plain object or [name, value][]",
                    hold,
                    MAX_REQUEST_HEADER_BYTES,
                )?;
                Ok(())
            }
            "query" => {
                opts.query = parse_string_pairs(
                    scope,
                    val,
                    "options.query must be a plain object or [key, value][]",
                    hold,
                    MAX_REQUEST_HEADER_BYTES,
                )?;
                Ok(())
            }
            "bearerToken" => {
                if !val.is_undefined() {
                    opts.bearer_token = Some(copy_strict_secret_string(
                        scope,
                        val,
                        "options.bearerToken must be a string",
                    )?);
                }
                Ok(())
            }
            "timeoutMs" => {
                if let Some(dur) = parse_timeout_ms(scope, val)? {
                    opts.timeout = dur;
                }
                Ok(())
            }
            "maxRedirects" => {
                if let Some(n) = parse_safe_u64(
                    scope,
                    val,
                    "options.maxRedirects must be a number",
                    "maxRedirects must be a non-negative integer",
                )? {
                    opts.max_redirects = usize::try_from(n).unwrap_or(usize::MAX);
                }
                Ok(())
            }
            "allowPrivateIps" => {
                if let Some(b) =
                    parse_bool(scope, val, "options.allowPrivateIps must be a boolean")?
                {
                    opts.allow_private_ips = b;
                }
                Ok(())
            }
            "userAgent" => {
                if val.is_undefined() {
                    return Ok(());
                }
                if val.is_null() {
                    opts.user_agent = None;
                } else {
                    opts.user_agent = Some(copy_strict_string(
                        scope,
                        val,
                        "options.userAgent must be a string or null",
                    )?);
                }
                Ok(())
            }
            "maxBytes" => {
                if let Some(n) = parse_safe_u64(
                    scope,
                    val,
                    "options.maxBytes must be a number",
                    "maxBytes must be a non-negative integer",
                )? {
                    opts.max_bytes = n;
                }
                Ok(())
            }
            "expectedSha256" => {
                if !val.is_undefined() {
                    opts.expected_sha256 = Some(copy_strict_string(
                        scope,
                        val,
                        "options.expectedSha256 must be a string",
                    )?);
                }
                Ok(())
            }
            "overwrite" => {
                if let Some(b) = parse_bool(scope, val, "options.overwrite must be a boolean")? {
                    opts.overwrite = b;
                }
                Ok(())
            }
            "onProgress" => {
                if !val.is_undefined() {
                    let Ok(func) = v8::Local::<v8::Function>::try_from(val) else {
                        return Err(FetchBindingError::Type(
                            "options.onProgress must be a function",
                        ));
                    };
                    progress_fn = Some(func);
                }
                Ok(())
            }
            other => {
                if apply_shared_option(scope, other, val, &mut opts, reject_signal)? {
                    Ok(())
                } else {
                    Err(FetchBindingError::Type("unknown download option"))
                }
            }
        },
    )?;

    Ok((opts, progress_fn))
}

// ---------------------------------------------------------------------------
// FromV8 / ToV8 types for async ops
// ---------------------------------------------------------------------------

struct FetchStrArg {
    url: Result<String, FetchBindingError>,
    hold: FetchBudgetHold,
}

impl<'a> FromV8<'a> for FetchStrArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        // Charge the URL against THIS isolate's budget before copying
        // it (pre-copy UTF-16 cap + peak reservation), exactly like
        // the synchronous ops; the hold moves into the worker with
        // the request so the charge lives for the whole fetch.
        let op_state = deno_core::JsRuntime::op_state_from(scope);
        let budget = {
            let borrowed = op_state.borrow();
            borrowed
                .try_borrow::<FetchState>()
                .map(|fetch_state| Arc::clone(&fetch_state.budget))
        };
        let mut hold = FetchBudgetHold::new(budget);
        let url = copy_url_string(scope, value, &mut hold);
        Ok(Self { url, hold })
    }
}

struct FetchOptsArg {
    opts: Result<FetchOptions, FetchBindingError>,
    hold: FetchBudgetHold,
}

impl<'a> FromV8<'a> for FetchOptsArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        // Charge against THIS isolate's `FetchByteBudget` (from its
        // `OpState`, recovered via the runtime owning `scope`) BEFORE any
        // request body is copied or serialized: the hold created here is
        // threaded through parsing, so admission and reservation happen
        // before the copies, never re-charged afterwards.
        let op_state = deno_core::JsRuntime::op_state_from(scope);
        let budget = {
            let borrowed = op_state.borrow();
            borrowed
                .try_borrow::<FetchState>()
                .map(|fetch_state| Arc::clone(&fetch_state.budget))
        };
        let mut hold = FetchBudgetHold::new(budget);
        let opts = parse_fetch_options(scope, value, &mut hold, false);
        Ok(Self { opts, hold })
    }
}

enum FetchOutcome {
    Response(FetchResponse),
    Err(FetchBindingError),
}

impl<'a> ToV8<'a> for FetchOutcome {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let obj = response_obj(scope);
        match self {
            Self::Response(resp) => match fetch_response_to_v8(scope, resp) {
                Ok(val) => {
                    set_bool(scope, obj, "ok", true);
                    set(scope, obj, "value", val.into());
                }
                Err(err) => set_failure(scope, obj, &err),
            },
            Self::Err(err) => set_failure(scope, obj, &err),
        }
        Ok(obj.into())
    }
}

enum DownloadNextOutcome {
    Progress(DownloadProgress),
    Done(DownloadResult),
    Err(FetchBindingError),
}

impl<'a> ToV8<'a> for DownloadNextOutcome {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let obj = response_obj(scope);
        match self {
            Self::Progress(p) => {
                set_bool(scope, obj, "ok", true);
                set_string(scope, obj, "kind", "progress");
                let val = progress_to_v8(scope, p);
                set(scope, obj, "value", val.into());
            }
            Self::Done(res) => {
                set_bool(scope, obj, "ok", true);
                set_string(scope, obj, "kind", "done");
                let val = download_result_to_v8(scope, &res);
                set(scope, obj, "value", val.into());
            }
            Self::Err(err) => set_failure(scope, obj, &err),
        }
        Ok(obj.into())
    }
}

// ---------------------------------------------------------------------------
// Host ops
// ---------------------------------------------------------------------------

#[op2]
fn op_vael_fetch_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    url: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let Some(budget) = state_fetch_budget(state) else {
        let obj = response_obj(scope);
        set_failure(
            scope,
            obj,
            &FetchBindingError::Fetch(FetchError::Io {
                reason: "fetch state is unavailable".to_owned(),
            }),
        );
        return obj.into();
    };
    let mut hold = FetchBudgetHold::new(Some(Arc::clone(&budget)));
    let url = match copy_url_string(scope, url, &mut hold) {
        Ok(u) => u,
        Err(err) => {
            let obj = response_obj(scope);
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let opts = match parse_fetch_options(scope, options, &mut hold, true) {
        Ok(o) => o,
        Err(err) => {
            let obj = response_obj(scope);
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let obj = response_obj(scope);
    match fetch_sync_cancellable(&url, &opts, None, Some(&budget)) {
        Ok(resp) => match fetch_response_to_v8(scope, resp) {
            Ok(val) => {
                set_bool(scope, obj, "ok", true);
                set(scope, obj, "value", val.into());
            }
            Err(err) => set_failure(scope, obj, &err),
        },
        Err(err) => set_failure(scope, obj, &FetchBindingError::Fetch(err)),
    }
    obj.into()
}

#[op2]
async fn op_vael_fetch_async(
    state: Rc<RefCell<OpState>>,
    #[scoped] url: FetchStrArg,
    #[scoped] options: FetchOptsArg,
    #[smi] cancel_rid: u32,
) -> FetchOutcome {
    let url_hold = url.hold;
    let url = match url.url {
        Ok(u) => u,
        Err(FetchBindingError::Type(_)) => {
            return FetchOutcome::Err(FetchBindingError::Type("url must be a string"));
        }
        Err(err) => return FetchOutcome::Err(err),
    };
    let opts = match options.opts {
        Ok(o) => o,
        Err(err) => return FetchOutcome::Err(err),
    };
    let (admission, notify, budget) = match state.borrow().try_borrow::<FetchState>() {
        Some(fetch_state) => (
            Arc::clone(&fetch_state.admission),
            Arc::clone(&fetch_state.admission_notify),
            Arc::clone(&fetch_state.budget),
        ),
        None => {
            return FetchOutcome::Err(FetchBindingError::Fetch(FetchError::Io {
                reason: "fetch state is unavailable".to_owned(),
            }));
        }
    };
    // The request bytes were already admitted and reserved against this
    // isolate's budget during `FromV8` parsing (before any copy); verify
    // the hold belongs to this isolate's budget and move it into the
    // blocking worker for the whole request — no re-charge here.
    let request_hold = match options.hold.budget() {
        Some(hold_budget) if Arc::ptr_eq(&hold_budget, &budget) => options.hold,
        _ => {
            return FetchOutcome::Err(FetchBindingError::Fetch(FetchError::Io {
                reason: "fetch state is unavailable".to_owned(),
            }));
        }
    };
    // The URL hold (charged pre-copy in `FetchStrArg::from_v8`) must
    // belong to this isolate's budget too; it moves into the worker
    // alongside the options hold so URL bytes stay charged for the
    // whole request, including any admission-queue wait above.
    let url_hold = match url_hold.budget() {
        Some(hold_budget) if Arc::ptr_eq(&hold_budget, &budget) => url_hold,
        _ => {
            return FetchOutcome::Err(FetchBindingError::Fetch(FetchError::Io {
                reason: "fetch state is unavailable".to_owned(),
            }));
        }
    };
    let permit = match admission.try_acquire_active() {
        Some(permit) => permit,
        None => {
            let queue = match admission.try_enqueue() {
                Ok(queue) => queue,
                Err(err) => return FetchOutcome::Err(FetchBindingError::Fetch(err)),
            };
            let cancel_notify = {
                let borrowed = state.borrow();
                if cancel_rid == 0 {
                    None
                } else {
                    borrowed
                        .resource_table
                        .get::<FetchCancelResource>(cancel_rid)
                        .ok()
                        .map(|res| Arc::clone(&res.notify))
                }
            };
            loop {
                if cancel_rid != 0 {
                    let borrowed = state.borrow();
                    if let Ok(res) = borrowed
                        .resource_table
                        .get::<FetchCancelResource>(cancel_rid)
                        && res.cancel.load(Ordering::Acquire)
                    {
                        return FetchOutcome::Err(FetchBindingError::Fetch(FetchError::Cancelled));
                    }
                }
                let notified = notify.notified();
                if let Some(permit) = admission.try_acquire_active() {
                    drop(queue);
                    break permit;
                }
                if let Some(cancel_notify) = &cancel_notify {
                    tokio::select! {
                        biased;
                        _ = cancel_notify.notified() => {
                            return FetchOutcome::Err(FetchBindingError::Fetch(FetchError::Cancelled));
                        }
                        _ = notified => {}
                    }
                } else {
                    notified.await;
                }
            }
        }
    };
    let cancel = {
        let borrowed = state.borrow();
        if cancel_rid == 0 {
            Arc::new(AtomicBool::new(false))
        } else if let Ok(res) = borrowed
            .resource_table
            .get::<FetchCancelResource>(cancel_rid)
        {
            Arc::clone(&res.cancel)
        } else {
            Arc::new(AtomicBool::new(true))
        }
    };
    let cancel_worker = Arc::clone(&cancel);
    let notify_done = Arc::clone(&notify);
    let join = match spawn_blocking_work(&state, move || {
        let _permit = NotifyOnDrop {
            permit: Some(permit),
            notify: notify_done,
        };
        let _held = request_hold;
        let _url_held = url_hold;
        fetch_sync_cancellable(&url, &opts, Some(&cancel_worker), Some(&budget))
    }) {
        Ok(handle) => handle,
        Err(err) => return FetchOutcome::Err(err),
    };
    match join.await {
        Ok(Ok(resp)) => FetchOutcome::Response(resp),
        Ok(Err(err)) => FetchOutcome::Err(FetchBindingError::Fetch(err)),
        Err(_) => FetchOutcome::Err(FetchBindingError::Fetch(FetchError::Io {
            reason: "fetch worker task panicked or was cancelled".to_owned(),
        })),
    }
}

#[op2]
fn op_vael_fetch_download_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    url: v8::Local<'s, v8::Value>,
    dest_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let byte_budget = state_fetch_budget(state);
    // URL and header/query pair bytes are charged to this isolate's
    // budget BEFORE any copy (see `copy_url_string` /
    // `parse_string_pairs`); the hold lives until the download completes.
    let mut hold = FetchBudgetHold::new(byte_budget.clone());
    let url = match copy_url_string(scope, url, &mut hold) {
        Ok(u) => u,
        Err(err) => {
            let obj = response_obj(scope);
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let dest = match copy_strict_string(scope, dest_path, "destPath must be a string") {
        Ok(d) => PathBuf::from(d),
        Err(err) => {
            let obj = response_obj(scope);
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let (opts, progress_fn) = match parse_download_options(scope, options, true, &mut hold) {
        Ok(pair) => pair,
        Err(err) => {
            let obj = response_obj(scope);
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let _header_hold = &hold;

    let mut caught_exc: Option<v8::Global<v8::Value>> = None;
    let result = if let Some(cb_fn) = progress_fn {
        let mut cb = |p: DownloadProgress| -> Result<(), FetchError> {
            v8::tc_scope!(let tc, scope);
            let p_obj = progress_to_v8(tc, p);
            let _ = p_obj.set_integrity_level(tc, v8::IntegrityLevel::Frozen);
            let undef: v8::Local<'_, v8::Value> = v8::undefined(tc).into();
            let _ = cb_fn.call(tc, undef, &[p_obj.into()]);
            if tc.has_caught() {
                if let Some(exc) = tc.exception() {
                    caught_exc = Some(v8::Global::new(tc, exc));
                }
                return Err(FetchError::Io {
                    reason: "download aborted by onProgress callback".to_owned(),
                });
            }
            Ok(())
        };
        download_sync_cancellable_with_budget(
            &url,
            &dest,
            &opts,
            None,
            byte_budget.as_ref(),
            Some(&mut cb),
        )
    } else {
        download_sync_cancellable_with_budget(&url, &dest, &opts, None, byte_budget.as_ref(), None)
    };

    if let Some(exc_global) = caught_exc {
        let exc = v8::Local::new(scope, exc_global);
        scope.throw_exception(exc);
        return v8::undefined(scope).into();
    }

    let obj = response_obj(scope);
    match result {
        Ok(res) => {
            set_bool(scope, obj, "ok", true);
            let res_v8 = download_result_to_v8(scope, &res);
            set(scope, obj, "value", res_v8.into());
        }
        Err(err) => set_failure(scope, obj, &FetchBindingError::Fetch(err)),
    }
    obj.into()
}

#[op2]
fn op_vael_fetch_download_start<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    url: v8::Local<'s, v8::Value>,
    dest_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let byte_budget = state_fetch_budget(state);
    // URL and header/query pair bytes are charged to this isolate's
    // budget BEFORE any copy during option parsing; the hold moves
    // into the worker.
    let mut hold = FetchBudgetHold::new(byte_budget.clone());
    let url = match copy_url_string(scope, url, &mut hold) {
        Ok(u) => u,
        Err(err) => {
            let obj = response_obj(scope);
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let dest = match copy_strict_string(scope, dest_path, "destPath must be a string") {
        Ok(d) => PathBuf::from(d),
        Err(err) => {
            let obj = response_obj(scope);
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let (opts, progress_fn) = match parse_download_options(scope, options, false, &mut hold) {
        Ok(pair) => pair,
        Err(err) => {
            let obj = response_obj(scope);
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let request_hold = hold;
    let has_progress = progress_fn.is_some();

    let open_downloads = state
        .try_borrow::<FetchState>()
        .map(|s| Arc::clone(&s.open_downloads))
        .unwrap_or_default();
    let prev_open = open_downloads.fetch_add(1, Ordering::Relaxed);
    if prev_open >= MAX_OPEN_DOWNLOADS {
        open_downloads.fetch_sub(1, Ordering::Relaxed);
        let obj = response_obj(scope);
        set_failure(
            scope,
            obj,
            &FetchBindingError::Fetch(FetchError::Io {
                reason: "maximum number of open concurrent downloads exceeded".to_owned(),
            }),
        );
        return obj.into();
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    let worker_finished = Arc::new(AtomicBool::new(false));
    let worker_finished_for_worker = Arc::clone(&worker_finished);
    // ONE absolute deadline anchored at download start, shared by
    // the ack arbitrator AND the download worker (matching Lite):
    // queue delay in `spawn_blocking` can therefore never let
    // staging or network I/O start after the ack deadline expired,
    // and the progress ack wait never holds the worker past it.
    let deadline = Instant::now() + opts.timeout;
    let ack = AckArbitrator::new(deadline);
    let ack_for_worker = Arc::clone(&ack);
    let (progress_tx, progress_rx) =
        mpsc::channel::<ProgressChannelItem>(DOWNLOAD_PROGRESS_CHANNEL_CAP);
    let (result_tx, result_rx) = oneshot::channel::<Result<DownloadResult, FetchError>>();

    let worker = move || {
        // Keep the header/query budget charge alive for the whole download.
        let _request_hold = request_hold;
        let res = if has_progress {
            let mut cb = |p: DownloadProgress| -> Result<(), FetchError> {
                // Fresh arbitration cycle for this progress item
                // (terminal `TimedOut` is never reset).
                ack_for_worker.reset_for_progress();
                let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel::<bool>(1);
                if progress_tx.blocking_send((p, ack_tx)).is_err() {
                    return Err(FetchError::Io {
                        reason: "download cancelled".to_owned(),
                    });
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                let recv = match ack_rx.recv_timeout(remaining) {
                    Ok(v) => AckRecv::Value(v),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => AckRecv::Timeout,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => AckRecv::Disconnected,
                };
                // Serialized resolution under the shared Mutex: a
                // callback recorded strictly before `deadline`
                // wins; otherwise the timeout wins and is returned
                // so `fetch.js` drains `FetchError::Timeout` instead
                // of masking it with a late callback throw.
                match ack_for_worker.resolve_worker(recv) {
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
                                reason: "download aborted by onProgress callback".to_owned(),
                            })
                        }
                    }
                    AckOutcome::TimedOut => {
                        if cancel_worker.load(Ordering::Acquire)
                            && matches!(recv, AckRecv::Disconnected)
                        {
                            Err(FetchError::Io {
                                reason: "download cancelled".to_owned(),
                            })
                        } else {
                            worker_finished_for_worker.store(true, Ordering::Release);
                            Err(FetchError::Timeout {
                                url: redact_url_str(&url),
                            })
                        }
                    }
                }
            };
            download_sync_cancellable_with_budget_and_deadline(
                &url,
                &dest,
                &opts,
                Some(&cancel_worker),
                byte_budget.as_ref(),
                Some(&mut cb),
                Some(deadline),
            )
        } else {
            download_sync_cancellable_with_budget_and_deadline(
                &url,
                &dest,
                &opts,
                Some(&cancel_worker),
                byte_budget.as_ref(),
                None,
                Some(deadline),
            )
        };
        // Terminal: progress still queued in the channel is stale
        // and must not be handed to JS after this result.
        worker_finished_for_worker.store(true, Ordering::Release);
        drop(progress_tx);
        let _ = result_tx.send(res);
    };

    if let Some(driver) = state
        .try_borrow::<FetchState>()
        .and_then(|s| s.driver.clone())
    {
        driver.spawn_blocking(worker);
    } else {
        open_downloads.fetch_sub(1, Ordering::Relaxed);
        let obj = response_obj(scope);
        set_failure(
            scope,
            obj,
            &FetchBindingError::Fetch(FetchError::Io {
                reason: "async download requires a Tokio runtime".to_owned(),
            }),
        );
        return obj.into();
    }

    let rid = state.resource_table.add(DownloadStreamResource {
        progress_rx: AsyncMutex::new(progress_rx),
        pending_ack: AsyncMutex::new(None),
        result_rx: AsyncMutex::new(Some(result_rx)),
        cancel,
        worker_finished,
        ack,
        open_downloads,
    });

    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", true);
    set_number(scope, obj, "id", f64::from(rid));
    obj.into()
}

#[op2]
async fn op_vael_fetch_download_next(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
) -> DownloadNextOutcome {
    let resource = {
        let borrowed = state.borrow();
        let Ok(res) = borrowed.resource_table.get::<DownloadStreamResource>(rid) else {
            return DownloadNextOutcome::Err(FetchBindingError::Fetch(FetchError::Io {
                reason: "download handle is closed".to_owned(),
            }));
        };
        res
    };

    if let Some(prev_ack) = resource.pending_ack.lock().await.take() {
        let _ = prev_ack.send(true);
    }

    let mut progress_rx = resource.progress_rx.lock().await;
    // Gate every drained progress item on the worker-finished flag:
    // once the worker has timed out on a progress ack or finished
    // terminally, queued progress is stale — drop it (acking the
    // sender best-effort) WITHOUT returning it to JS, so no late
    // `onProgress` exception can mask `FetchError::Timeout`.
    if let Ok((progress, ack_tx)) = progress_rx.try_recv() {
        if resource.worker_finished.load(Ordering::Acquire) || resource.ack.check_timed_out() {
            let _ = ack_tx.send(true);
        } else {
            *resource.pending_ack.lock().await = Some(ack_tx);
            return DownloadNextOutcome::Progress(progress);
        }
    } else if let Some((progress, ack_tx)) = progress_rx.recv().await {
        if resource.worker_finished.load(Ordering::Acquire) || resource.ack.check_timed_out() {
            let _ = ack_tx.send(true);
        } else {
            *resource.pending_ack.lock().await = Some(ack_tx);
            return DownloadNextOutcome::Progress(progress);
        }
    }
    drop(progress_rx);

    let mut result_guard = resource.result_rx.lock().await;
    let Some(result_rx) = result_guard.take() else {
        return DownloadNextOutcome::Err(FetchBindingError::Fetch(FetchError::Io {
            reason: "download already completed".to_owned(),
        }));
    };
    match result_rx.await {
        Ok(Ok(res)) => DownloadNextOutcome::Done(res),
        Ok(Err(err)) => DownloadNextOutcome::Err(FetchBindingError::Fetch(err)),
        Err(_) => DownloadNextOutcome::Err(FetchBindingError::Fetch(FetchError::Io {
            reason: "download worker task terminated unexpectedly".to_owned(),
        })),
    }
}

/// Terminal ack-timeout status for `fetch.js`, serialized under
/// the shared ack Mutex: true once the worker has recorded
/// `TimedOut` (or the deadline passed while still `Pending`, in
/// which case this call records it). The JS download loop checks
/// this BEFORE invoking `onProgress` so a stale progress event
/// never invokes the callback late.
#[op2(fast)]
fn op_vael_fetch_download_timed_out(state: &mut OpState, #[smi] rid: ResourceId) -> bool {
    state
        .resource_table
        .get::<DownloadStreamResource>(rid)
        .is_ok_and(|res| res.ack.check_timed_out())
}

/// Post-`onProgress` ack for `fetch.js`: records the callback
/// outcome under the shared Mutex and returns the serialized
/// `timed_out` decision atomically — true when the timeout wins
/// (already `TimedOut`, or now at/after the ack deadline), so JS
/// suppresses any callback exception and drains the worker's
/// `FetchError::Timeout`. When the callback decision is recorded
/// strictly before the deadline, the pending ack sender is
/// released with `ok` and false is returned. No race window
/// exists between the decision and the worker's resolution: both
/// serialize on the same lock.
#[op2(fast)]
fn op_vael_fetch_download_ack(state: &mut OpState, #[smi] rid: ResourceId, ok: bool) -> bool {
    let Ok(res) = state.resource_table.get::<DownloadStreamResource>(rid) else {
        return true;
    };
    if res.ack.record_callback(ok) {
        return true;
    }
    if let Ok(mut guard) = res.pending_ack.try_lock()
        && let Some(tx) = guard.take()
    {
        let _ = tx.send(ok);
    }
    false
}

#[op2(fast)]
fn op_vael_fetch_download_close(state: &mut OpState, #[smi] rid: ResourceId) {
    if let Ok(res) = state.resource_table.take::<DownloadStreamResource>(rid) {
        res.cancel.store(true, Ordering::Release);
        if let Ok(mut guard) = res.pending_ack.try_lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(false);
        }
    }
}

struct FetchCancelResource {
    cancel: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
}

impl Resource for FetchCancelResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::fetch::Cancel".into()
    }
}

#[op2(fast)]
fn op_vael_fetch_cancel_token(state: &mut OpState) -> u32 {
    state.resource_table.add(FetchCancelResource {
        cancel: Arc::new(AtomicBool::new(false)),
        notify: Arc::new(tokio::sync::Notify::new()),
    })
}

#[op2(fast)]
fn op_vael_fetch_cancel(state: &mut OpState, #[smi] rid: ResourceId) {
    if let Ok(res) = state.resource_table.get::<FetchCancelResource>(rid) {
        res.cancel.store(true, Ordering::Release);
        res.notify.notify_waiters();
    }
}

#[op2(fast)]
fn op_vael_fetch_cancel_close(state: &mut OpState, #[smi] rid: ResourceId) {
    let _ = state.resource_table.take::<FetchCancelResource>(rid);
}

#[op2]
fn op_vael_fetch_decode_utf8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    value: v8::Local<'s, v8::Value>,
    charset: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let charset = if charset.is_undefined() || charset.is_null() {
        String::new()
    } else {
        match copy_strict_string(scope, charset, "charset must be a string") {
            Ok(text) => text,
            Err(err) => {
                let obj = response_obj(scope);
                set_failure(scope, obj, &err);
                return obj.into();
            }
        }
    };
    let obj = response_obj(scope);
    let content_type = if charset.is_empty() {
        None
    } else {
        Some(charset)
    };
    // Reserve both the input copy and the worst-case output length against
    // the budget BEFORE copying/decoding, holding both reservations until
    // the copied bytes and decoded text drop at the end of this op.
    let Some(budget) = state_fetch_budget(state) else {
        let obj = response_obj(scope);
        set_failure(
            scope,
            obj,
            &FetchBindingError::Fetch(FetchError::Io {
                reason: "fetch state is unavailable".to_owned(),
            }),
        );
        return obj.into();
    };
    let mut hold = FetchBudgetHold::new(Some(budget));
    let bytes = match read_uint8_array(scope, value, "body must be a Uint8Array", &mut hold, true) {
        Ok(b) => b,
        Err(err) => {
            set_failure(scope, obj, &err);
            return obj.into();
        }
    };
    let worst_output = decode_worst_case_bytes(bytes.len(), content_type.as_deref());
    if let Err(err) = hold.try_grow(worst_output) {
        set_failure(scope, obj, &FetchBindingError::Fetch(err));
        return obj.into();
    }
    match vaeljs_std::fetch::decode_body_text_limited(&bytes, content_type.as_deref(), worst_output)
    {
        Ok(text) => {
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", &text);
        }
        Err(err) => set_failure(scope, obj, &FetchBindingError::Fetch(err)),
    }
    obj.into()
}

#[op2(fast)]
fn op_vael_fetch_is_proxy(value: v8::Local<v8::Value>) -> bool {
    value.is_proxy()
}

deno_core::extension!(
    vaeljs_fetch,
    ops = [
        op_vael_fetch_is_proxy,
        op_vael_fetch_sync,
        op_vael_fetch_async,
        op_vael_fetch_download_sync,
        op_vael_fetch_download_start,
        op_vael_fetch_download_next,
        op_vael_fetch_download_timed_out,
        op_vael_fetch_download_ack,
        op_vael_fetch_download_close,
        op_vael_fetch_decode_utf8,
        op_vael_fetch_cancel_token,
        op_vael_fetch_cancel,
        op_vael_fetch_cancel_close,
    ],
    state = |state| {
        state.put(FetchState::capture());
    },
    docs = "SSRF-guarded HTTP fetch and atomic streaming download ops behind `Vael.getBuiltInModule(\"vael:fetch\")`."
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolate_fetch_budgets_are_independent_on_the_same_thread() {
        // Justification (unit test): two OpStates on this one thread must
        // yield distinct budgets via `state_fetch_budget`, and reserving
        // against one must never touch the other (the removed
        // thread-local budget crossed exactly here).
        let mut state1 = OpState::new(None);
        state1.put(FetchState::capture());
        let mut state2 = OpState::new(None);
        state2.put(FetchState::capture());
        let budget1 = state_fetch_budget(&state1).expect("budget1");
        let budget2 = state_fetch_budget(&state2).expect("budget2");
        assert!(
            !Arc::ptr_eq(&budget1, &budget2),
            "each isolate must own a distinct budget"
        );
        let fresh_remaining = budget2.remaining();
        let reservation = budget1.try_reserve(1024).expect("reserve on budget1");
        assert_eq!(budget1.remaining(), fresh_remaining - 1024);
        assert_eq!(
            budget2.remaining(),
            fresh_remaining,
            "budget2 must be unaffected by budget1 reservations"
        );
        drop(reservation);
        assert_eq!(budget1.remaining(), fresh_remaining);
    }

    #[test]
    fn copy_url_string_caps_before_copy_and_charges_retained_bytes() {
        // Justification (unit test): the pre-copy cap and the budget
        // charge are only observable inside this binding — a JS-level
        // test can see the rejection but not that nothing was charged
        // for the oversized attempt or that retained capacity (not
        // `len()`) is charged for an accepted URL.
        // V8 may post delayed tasks while bootstrapping; enter a
        // current-thread runtime before creating the JsRuntime so the
        // embedder can honor them instead of aborting. `rt`/`_guard`
        // are declared before `runtime`, so `runtime` drops first.
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let _guard = rt.enter();
        let budget = FetchByteBudget::new(1024);
        let mut hold = FetchBudgetHold::new(Some(Arc::clone(&budget)));
        let mut runtime = deno_core::JsRuntime::new(deno_core::RuntimeOptions::default());
        {
            let main_context = runtime.main_context();
            v8::scope!(let scope, runtime.v8_isolate());
            let context_local = v8::Local::new(scope, main_context);
            let scope = &mut v8::ContextScope::new(scope, context_local);
            v8::tc_scope!(let tc, scope);
            let long = v8::String::new(tc, &"x".repeat(MAX_URL_BYTES + 1)).expect("string");
            let err = copy_url_string(tc, long.into(), &mut hold)
                .expect_err("oversized URL must fail before copying");
            assert!(
                matches!(err, FetchBindingError::Fetch(FetchError::InvalidUrl { .. })),
                "oversized URL error: {err:?}"
            );
            assert_eq!(hold.bytes(), 0, "oversized URL must not be charged");
            assert_eq!(budget.remaining(), 1024);

            let short = v8::String::new(tc, "http://127.0.0.1/").expect("string");
            let url = copy_url_string(tc, short.into(), &mut hold).expect("copy url");
            assert_eq!(hold.bytes(), url.capacity().max(16));
            assert_eq!(budget.remaining(), 1024 - hold.bytes());
        }
    }
}
