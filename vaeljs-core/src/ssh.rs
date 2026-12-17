//! V8/`deno_core` op adapter for `vael:ssh`.
//!
//! All engine-neutral SSH session management, mandatory host-key / `known_hosts`
//! verification, credential validation & `Zeroizing` wiping, bounded deadlines,
//! and `VAEL_SSH_*` error codes live in [`vaeljs_std::ssh`]. This module parses
//! V8 JavaScript arguments into pure-Rust `Send` values inside `PinScope`,
//! manages per-connection resources in `OpState::resource_table` with a
//! non-blocking `in_flight` guard and abortive [`ShutdownHandle`], offloads
//! blocking SSH/SFTP I/O for async ops onto a dedicated bounded SSH blocking
//! pool, and builds null-prototype result objects for [`crate::builtins`].

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use deno_core::FromV8;
use deno_core::OpState;
use deno_core::Resource;
use deno_core::ResourceId;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
use vaeljs_std::ssh::{
    AuthConfig, ConnectOptions, Connection, DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_EXEC_TIMEOUT_MS,
    DEFAULT_SFTP_MAX_BYTES, DEFAULT_SFTP_TIMEOUT_MS, ExecOutput, HARD_MAX_SFTP_BYTES, HostTrust,
    MAX_AGENT_SOCKET_BYTES, MAX_COMMAND_BYTES, MAX_CONNECT_TIMEOUT_MS, MAX_EXEC_TIMEOUT_MS,
    MAX_HOST_BYTES, MAX_HOST_KEY_BYTES, MAX_KNOWN_HOSTS_BYTES, MAX_OPEN_CONNECTIONS,
    MAX_OUTPUT_BYTES, MAX_PASSPHRASE_BYTES, MAX_PASSWORD_BYTES, MAX_PRIVATE_KEY_BYTES,
    MAX_SFTP_DIR_ENTRIES, MAX_SFTP_PATH_BYTES, MAX_SFTP_TIMEOUT_MS, MAX_USERNAME_BYTES,
    SftpDirEntry, SftpStat, SftpTransferOptions, SftpTransferResult, ShutdownHandle, SshError,
    Zeroizing, validate_host, validate_username,
};

/// V8 binding-level or core SSH failure carried back to `vael.js` as data.
#[derive(Debug)]
enum BindingError {
    /// Value is not an accepted JavaScript type, reported as `TypeError`.
    Type,
    /// Number is outside the documented range, reported as `RangeError`.
    Range,
    /// Core SSH failure with stable `VAEL_SSH_*` code.
    Ssh(SshError),
}

impl From<SshError> for BindingError {
    fn from(error: SshError) -> Self {
        Self::Ssh(error)
    }
}

fn type_error() -> BindingError {
    BindingError::Type
}

fn range_error() -> BindingError {
    BindingError::Range
}

fn limit_error() -> BindingError {
    BindingError::Ssh(SshError::limit("SSH data exceeds a documented size limit"))
}

fn argument_error() -> BindingError {
    BindingError::Ssh(SshError::argument("an SSH option is invalid"))
}

fn internal_error() -> BindingError {
    BindingError::Ssh(SshError::internal())
}

// ---------------------------------------------------------------------------
// Per-isolate concurrency, slot reservation, and abortive resource lifecycle
// ---------------------------------------------------------------------------

#[derive(Default)]
struct SshCounts {
    open_connections: AtomicUsize,
    pending_jobs: AtomicUsize,
}

struct PendingJobGuard {
    counts: Arc<SshCounts>,
}

impl Drop for PendingJobGuard {
    fn drop(&mut self) {
        self.counts.pending_jobs.fetch_sub(1, Ordering::AcqRel);
    }
}

struct SshBlockingPool(Option<tokio::runtime::Runtime>);

impl SshBlockingPool {
    fn new() -> std::io::Result<Self> {
        tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(64)
            .thread_name("vaeljs-ssh")
            .build()
            .map(|rt| Self(Some(rt)))
    }

    fn handle(&self) -> Option<&tokio::runtime::Handle> {
        self.0.as_ref().map(tokio::runtime::Runtime::handle)
    }
}

impl Drop for SshBlockingPool {
    fn drop(&mut self) {
        if let Some(rt) = self.0.take() {
            rt.shutdown_background();
        }
    }
}

struct SshState {
    pool: Mutex<Option<SshBlockingPool>>,
    counts: Arc<SshCounts>,
    cancelled: Arc<AtomicBool>,
}

impl SshState {
    fn new() -> Self {
        Self {
            pool: Mutex::new(None),
            counts: Arc::new(SshCounts::default()),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    fn spawn_blocking<F, R>(&self, work: F) -> Result<tokio::task::JoinHandle<R>, BindingError>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(BindingError::Ssh(SshError::Closed));
        }
        self.counts
            .pending_jobs
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < MAX_OPEN_CONNECTIONS).then_some(current + 1)
            })
            .map_err(|_| BindingError::Ssh(SshError::Timeout))?;
        let permit = PendingJobGuard {
            counts: Arc::clone(&self.counts),
        };
        let mut guard = self.pool.lock().map_err(|_| internal_error())?;
        if guard.is_none() {
            let pool = SshBlockingPool::new().map_err(|_| internal_error())?;
            *guard = Some(pool);
        }
        let Some(handle) = guard.as_ref().and_then(SshBlockingPool::handle) else {
            return Err(internal_error());
        };
        Ok(handle.spawn_blocking(move || {
            let _permit = permit;
            work()
        }))
    }
}

impl Drop for SshState {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Ok(mut guard) = self.pool.lock() {
            drop(guard.take());
        }
    }
}

fn spawn_blocking_work<F, R>(
    state: &Rc<RefCell<OpState>>,
    work: F,
) -> Result<tokio::task::JoinHandle<R>, BindingError>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let borrowed = state.borrow();
    let Some(ssh_state) = borrowed.try_borrow::<SshState>() else {
        return Err(internal_error());
    };
    ssh_state.spawn_blocking(work)
}

/// RAII reservation against [`MAX_OPEN_CONNECTIONS`] acquired before dialing TCP.
struct SlotReservation {
    counts: Option<Arc<SshCounts>>,
}

impl SlotReservation {
    fn reserve(counts: &Arc<SshCounts>) -> Result<Self, SshError> {
        counts
            .open_connections
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < MAX_OPEN_CONNECTIONS).then_some(current + 1)
            })
            .map_err(|_| SshError::limit("too many open SSH connections"))?;
        Ok(Self {
            counts: Some(Arc::clone(counts)),
        })
    }

    fn disarm(mut self) -> Arc<SshCounts> {
        self.counts
            .take()
            .expect("SlotReservation disarmed more than once")
    }
}

impl Drop for SlotReservation {
    fn drop(&mut self) {
        if let Some(counts) = self.counts.take() {
            counts.open_connections.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

struct SshConnInner {
    conn: Mutex<Option<Connection>>,
    shutdown: ShutdownHandle,
    closed: AtomicBool,
    in_flight: AtomicBool,
    open_slot_held: AtomicBool,
    counts: Arc<SshCounts>,
}

impl SshConnInner {
    fn new(conn: Connection, counts: Arc<SshCounts>) -> Self {
        let shutdown = conn.shutdown_handle();
        Self {
            conn: Mutex::new(Some(conn)),
            shutdown,
            closed: AtomicBool::new(false),
            in_flight: AtomicBool::new(false),
            open_slot_held: AtomicBool::new(true),
            counts,
        }
    }

    /// Marks the connection closed, shuts down the socket immediately,
    /// releases the open-connection slot once, and drops `Connection` if
    /// uncontended.
    fn close_abortive(&self) {
        self.closed.store(true, Ordering::Release);
        self.shutdown.shutdown();
        if self.open_slot_held.swap(false, Ordering::AcqRel) {
            self.counts.open_connections.fetch_sub(1, Ordering::AcqRel);
        }
        if let Ok(mut guard) = self.conn.try_lock() {
            drop(guard.take());
        }
    }
}

struct SshConnectionResource {
    inner: Arc<SshConnInner>,
}

impl Resource for SshConnectionResource {
    fn name(&self) -> Cow<'_, str> {
        "vael::ssh::Connection".into()
    }
}

impl Drop for SshConnectionResource {
    fn drop(&mut self) {
        self.inner.close_abortive();
    }
}

/// Non-blocking RAII gate enforcing one in-flight operation per connection.
struct InFlightGuard {
    inner: Arc<SshConnInner>,
}

impl InFlightGuard {
    fn acquire(inner: &Arc<SshConnInner>) -> Result<Self, (SshError, bool)> {
        if inner
            .in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return if inner.closed.load(Ordering::Acquire) {
                Err((SshError::Closed, true))
            } else {
                Err((SshError::busy(), false))
            };
        }
        let guard = Self {
            inner: Arc::clone(inner),
        };
        if inner.closed.load(Ordering::Acquire) {
            drop(guard);
            return Err((SshError::Closed, true));
        }
        Ok(guard)
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.inner.in_flight.store(false, Ordering::Release);
    }
}

fn acquire_connection_and_guard(
    op_state: &OpState,
    rid: ResourceId,
) -> Result<(Arc<SshConnInner>, InFlightGuard), (SshError, bool)> {
    let Ok(resource) = op_state.resource_table.get::<SshConnectionResource>(rid) else {
        return Err((SshError::Closed, true));
    };
    let inner = Arc::clone(&resource.inner);
    if inner.closed.load(Ordering::Acquire) {
        return Err((SshError::Closed, true));
    }
    let guard = InFlightGuard::acquire(&inner)?;
    Ok((inner, guard))
}

fn remove_closed_resource(op_state: &mut OpState, rid: ResourceId) {
    let _ = op_state.resource_table.take::<SshConnectionResource>(rid);
}

fn close_connection_rid(op_state: &mut OpState, rid: ResourceId) -> bool {
    let Ok(resource) = op_state.resource_table.take::<SshConnectionResource>(rid) else {
        return false;
    };
    resource.inner.close_abortive();
    true
}

struct PanicCloseGuard<'a> {
    inner: &'a Arc<SshConnInner>,
}

impl Drop for PanicCloseGuard<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let mut guard = self
                .inner
                .conn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = None;
            drop(guard);
            self.inner.close_abortive();
        }
    }
}

/// Executes `op` while holding `inner.conn` under `_in_flight`.
///
/// Always drops the `MutexGuard<Option<Connection>>` and any panic-unwind guard
/// before `_in_flight` drops.
fn run_on_connection<R>(
    inner: &Arc<SshConnInner>,
    _in_flight: InFlightGuard,
    op: impl FnOnce(&mut Connection) -> Result<R, SshError>,
) -> Result<R, (SshError, bool)> {
    // Declared after `_in_flight` so it drops before `_in_flight` releases
    // `in_flight = false` if `op` panics.
    let _panic_guard = PanicCloseGuard { inner };
    let Ok(mut guard) = inner.conn.lock() else {
        inner.close_abortive();
        return Err((SshError::Closed, true));
    };
    let Some(conn) = guard.as_mut() else {
        drop(guard);
        inner.close_abortive();
        return Err((SshError::Closed, true));
    };
    let op_res = op(conn);
    let conn_closed = conn.is_closed();
    let abort_closed = inner.closed.load(Ordering::Acquire);
    if conn_closed || abort_closed {
        *guard = None;
    }
    drop(guard);
    let post_abort_closed = inner.closed.load(Ordering::Acquire);
    if post_abort_closed
        && !conn_closed
        && !abort_closed
        && let Ok(mut g) = inner.conn.lock()
    {
        *g = None;
    }
    if conn_closed || abort_closed || post_abort_closed {
        inner.close_abortive();
    }
    match op_res {
        Ok(val) => Ok(val),
        Err(err) => {
            if abort_closed || post_abort_closed {
                Err((SshError::Closed, true))
            } else {
                Err((err, conn_closed))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// JavaScript value handling
// ---------------------------------------------------------------------------

fn response<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Object> {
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

fn set_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    error: BindingError,
) {
    set(scope, object, "ok", v8::Boolean::new(scope, false).into());
    match error {
        BindingError::Type => {
            if let Some(name) = v8::String::new(scope, "TypeError") {
                set(scope, object, "name", name.into());
            }
            if let Some(message) = v8::String::new(scope, "an SSH option has the wrong type") {
                set(scope, object, "message", message.into());
            }
        }
        BindingError::Range => {
            if let Some(name) = v8::String::new(scope, "RangeError") {
                set(scope, object, "name", name.into());
            }
            if let Some(message) =
                v8::String::new(scope, "an SSH option is outside the documented range")
            {
                set(scope, object, "message", message.into());
            }
        }
        BindingError::Ssh(error) => {
            if let Some(name) = v8::String::new(scope, "SshError") {
                set(scope, object, "name", name.into());
            }
            if let Some(code) = v8::String::new(scope, error.code().as_str()) {
                set(scope, object, "code", code.into());
            }
            if let Some(message) = v8::String::new(scope, &error.to_string()) {
                set(scope, object, "message", message.into());
            }
        }
    }
}

fn failure<'s>(scope: &mut v8::PinScope<'s, '_>, error: BindingError) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    set_failure(scope, object, error);
    object.into()
}

fn failure_closed<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    error: BindingError,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    set_failure(scope, object, error);
    set(
        scope,
        object,
        "closed",
        v8::Boolean::new(scope, true).into(),
    );
    object.into()
}

fn error_response<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    error: BindingError,
    closed: bool,
) -> v8::Local<'s, v8::Value> {
    if closed {
        failure_closed(scope, error)
    } else {
        failure(scope, error)
    }
}

fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Option<v8::Local<'s, v8::Uint8Array>> {
    let length = bytes.len();
    if length == 0 {
        let buffer = v8::ArrayBuffer::new(scope, 0);
        return v8::Uint8Array::new(scope, buffer, 0, 0);
    }
    let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
    let store = store.make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, length)
}

/// Read an optional string and copy it, bounding it before the copy.
fn optional_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Option<String>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(type_error());
    };
    Ok(Some(copy_string(scope, string, max)?))
}

/// Encode one V8 string as UTF-8 without silently replacing a lone surrogate.
fn copy_string(
    scope: &v8::PinScope<'_, '_>,
    string: v8::Local<'_, v8::String>,
    max: usize,
) -> Result<String, BindingError> {
    let length = string.utf8_length(scope);
    if length > max {
        return Err(limit_error());
    }
    let capacity = length.checked_add(4).ok_or_else(limit_error)?;
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| limit_error())?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    if written > max {
        return Err(limit_error());
    }
    buffer.truncate(written);
    String::from_utf8(buffer).map_err(|_| argument_error())
}

/// Copy an optional secret string into a zeroizing buffer.
fn optional_secret_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Option<Zeroizing<String>>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(type_error());
    };
    let length = string.utf8_length(scope);
    if length > max {
        return Err(limit_error());
    }
    let capacity = length.checked_add(4).ok_or_else(limit_error)?;
    let mut buffer = Zeroizing::new(Vec::new());
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| limit_error())?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    if written > max {
        return Err(limit_error());
    }
    buffer.truncate(written);
    let text = String::from_utf8(std::mem::take(&mut *buffer)).map_err(|err| {
        // Zeroize rejected secret bytes (e.g., lone-surrogate UTF-8 error).
        drop(Zeroizing::new(err.into_bytes()));
        argument_error()
    })?;
    Ok(Some(Zeroizing::new(text)))
}

/// Copy an optional secret `Uint8Array` into a zeroizing buffer.
fn optional_secret_bytes(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Option<Zeroizing<Vec<u8>>>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(type_error());
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(argument_error());
    };
    if buffer.was_detached() {
        return Err(argument_error());
    }
    if buffer.get_backing_store().is_shared() {
        return Err(type_error());
    }
    let length = view.byte_length();
    if length > max {
        return Err(limit_error());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    bytes.try_reserve_exact(length).map_err(|_| limit_error())?;
    bytes.resize(length, 0);
    if view.copy_contents(&mut bytes) != length {
        return Err(argument_error());
    }
    Ok(Some(bytes))
}

/// Copy an optional `Uint8Array`, bounding it before the copy.
fn optional_bytes(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Option<Vec<u8>>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(type_error());
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(argument_error());
    };
    if buffer.was_detached() {
        return Err(argument_error());
    }
    if buffer.get_backing_store().is_shared() {
        return Err(type_error());
    }
    let length = view.byte_length();
    if length > max {
        return Err(limit_error());
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| limit_error())?;
    bytes.resize(length, 0);
    if view.copy_contents(&mut bytes) != length {
        return Err(argument_error());
    }
    Ok(Some(bytes))
}

fn optional_integer_in_range(
    value: v8::Local<'_, v8::Value>,
    min: u64,
    max: u64,
) -> Result<Option<u64>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(number) = v8::Local::<v8::Number>::try_from(value) else {
        return Err(type_error());
    };
    let value = number.value();
    if !value.is_finite() || value.fract() != 0.0 {
        return Err(range_error());
    }
    if value < min as f64 || value > max as f64 {
        return Err(range_error());
    }
    Ok(Some(value as u64))
}

fn optional_bool(value: v8::Local<'_, v8::Value>) -> Result<Option<bool>, BindingError> {
    if value.is_undefined() {
        return Ok(None);
    }
    let Ok(flag) = v8::Local::<v8::Boolean>::try_from(value) else {
        return Err(type_error());
    };
    Ok(Some(flag.is_true()))
}

fn required_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<String, BindingError> {
    optional_string(scope, value, max)?.ok_or_else(type_error)
}

fn require_string_value<'s>(
    value: v8::Local<'s, v8::Value>,
) -> Result<v8::Local<'s, v8::String>, BindingError> {
    v8::Local::<v8::String>::try_from(value).map_err(|_| type_error())
}

enum RawPath {
    Value(String),
    TooLong,
}

fn read_raw_path(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<RawPath, BindingError> {
    let string = require_string_value(value)?;
    if string.utf8_length(scope) > MAX_SFTP_PATH_BYTES {
        return Ok(RawPath::TooLong);
    }
    match copy_string(scope, string, MAX_SFTP_PATH_BYTES) {
        Ok(path) => Ok(RawPath::Value(path)),
        Err(BindingError::Ssh(SshError::Limit { .. })) => Ok(RawPath::TooLong),
        Err(err) => Err(err),
    }
}

fn validate_remote_path(raw: RawPath) -> Result<String, BindingError> {
    const MSG: &str = "remotePath must be a non-empty path of at most 4096 bytes without NUL bytes";
    match raw {
        RawPath::TooLong => Err(BindingError::Ssh(SshError::argument(MSG))),
        RawPath::Value(path) if path.is_empty() || path.as_bytes().contains(&0) => {
            Err(BindingError::Ssh(SshError::argument(MSG)))
        }
        RawPath::Value(path) => Ok(path),
    }
}

fn validate_local_path(raw: RawPath) -> Result<String, BindingError> {
    match raw {
        RawPath::TooLong => Err(limit_error()),
        RawPath::Value(path) if path.is_empty() || path.as_bytes().contains(&0) => {
            Err(BindingError::Ssh(SshError::argument(
                "localPath must be a non-empty path without NUL bytes",
            )))
        }
        RawPath::Value(path) => Ok(path),
    }
}

enum RawCommand {
    Bytes(Vec<u8>),
    TooLong,
}

fn read_raw_command(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
) -> Result<RawCommand, BindingError> {
    if let Ok(string) = v8::Local::<v8::String>::try_from(value) {
        if string.utf8_length(scope) > MAX_COMMAND_BYTES {
            return Ok(RawCommand::TooLong);
        }
        return match copy_string(scope, string, MAX_COMMAND_BYTES) {
            Ok(s) => Ok(RawCommand::Bytes(s.into_bytes())),
            Err(BindingError::Ssh(SshError::Limit { .. })) => Ok(RawCommand::TooLong),
            Err(err) => Err(err),
        };
    }
    match copy_bytes(scope, value, MAX_COMMAND_BYTES) {
        Ok(bytes) => Ok(RawCommand::Bytes(bytes)),
        Err(BindingError::Ssh(SshError::Limit { .. })) => Ok(RawCommand::TooLong),
        Err(err) => Err(err),
    }
}

fn copy_bytes(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    max: usize,
) -> Result<Vec<u8>, BindingError> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(type_error());
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(type_error());
    };
    if buffer.was_detached() {
        return Err(type_error());
    }
    if buffer.get_backing_store().is_shared() {
        return Err(type_error());
    }
    let length = view.byte_length();
    if length > max {
        return Err(limit_error());
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(|_| limit_error())?;
    bytes.resize(length, 0);
    if view.copy_contents(&mut bytes) != length {
        return Err(type_error());
    }
    Ok(bytes)
}

fn validate_command(raw: RawCommand) -> Result<Vec<u8>, BindingError> {
    match raw {
        RawCommand::TooLong => Err(limit_error()),
        RawCommand::Bytes(bytes) => Ok(bytes),
    }
}

fn plain_object_prototype<'s>(
    scope: &v8::PinScope<'s, '_>,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let object = v8::Object::new(scope);
    object.get_prototype(scope).ok_or_else(type_error)
}

fn own_descriptor_field<'s>(
    scope: &v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Result<Option<v8::Local<'s, v8::Value>>, BindingError> {
    let Some(key) = v8::String::new(scope, name) else {
        return Err(type_error());
    };
    let key: v8::Local<'s, v8::Name> = key.into();
    match object.has_own_property(scope, key) {
        Some(true) => object
            .get(scope, key.into())
            .map(Some)
            .ok_or_else(type_error),
        Some(false) => Ok(None),
        None => Err(type_error()),
    }
}

fn own_descriptor_boolean(
    scope: &v8::PinScope<'_, '_>,
    object: v8::Local<'_, v8::Object>,
    name: &str,
) -> Result<bool, BindingError> {
    let Some(value) = own_descriptor_field(scope, object, name)? else {
        return Err(type_error());
    };
    if !value.is_boolean() {
        return Err(type_error());
    }
    Ok(value.boolean_value(scope))
}

/// Validates a plain object without consulting inherited properties, getters,
/// or Proxy traps, and passes each own enumerable data key/value pair to
/// `on_field`.
fn parse_plain_object<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    mut on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingError>,
) -> Result<(), BindingError> {
    if !value.is_object() || value.is_proxy() || value.is_array() || value.is_function() {
        return Err(type_error());
    }
    let object = v8::Local::<v8::Object>::try_from(value).map_err(|_| type_error())?;
    let Some(prototype) = object.get_prototype(scope) else {
        return Err(type_error());
    };
    if !prototype.is_null() && prototype != plain_object_prototype(scope)? {
        return Err(type_error());
    }

    let args = v8::GetPropertyNamesArgs {
        mode: v8::KeyCollectionMode::OwnOnly,
        property_filter: v8::PropertyFilter::ALL_PROPERTIES,
        index_filter: v8::IndexFilter::IncludeIndices,
        key_conversion: v8::KeyConversionMode::ConvertToString,
    };
    let Some(names) = object.get_own_property_names(scope, args) else {
        return Err(type_error());
    };

    for index in 0..names.length() {
        let Some(name_value) = names.get_index(scope, index) else {
            return Err(type_error());
        };
        if name_value.is_symbol() {
            return Err(type_error());
        }
        let Ok(name) = v8::Local::<v8::Name>::try_from(name_value) else {
            return Err(type_error());
        };
        let Some(descriptor_value) = object.get_own_property_descriptor(scope, name) else {
            return Err(type_error());
        };
        let Ok(descriptor) = v8::Local::<v8::Object>::try_from(descriptor_value) else {
            return Err(type_error());
        };
        if !own_descriptor_boolean(scope, descriptor, "enumerable")? {
            return Err(type_error());
        }
        if own_descriptor_field(scope, descriptor, "get")?.is_some()
            || own_descriptor_field(scope, descriptor, "set")?.is_some()
        {
            return Err(type_error());
        }
        let Ok(key_str) = v8::Local::<v8::String>::try_from(name_value) else {
            return Err(type_error());
        };
        let key = key_str.to_rust_string_lossy(scope);
        let Some(field_value) = own_descriptor_field(scope, descriptor, "value")? else {
            return Err(type_error());
        };
        on_field(scope, &key, field_value)?;
    }
    Ok(())
}

fn parse_optional_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
    on_field: impl FnMut(
        &v8::PinScope<'s, '_>,
        &str,
        v8::Local<'s, v8::Value>,
    ) -> Result<(), BindingError>,
) -> Result<(), BindingError> {
    if value.is_undefined() {
        return Ok(());
    }
    parse_plain_object(scope, value, on_field)
}

fn freeze_object<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
) -> Result<(), BindingError> {
    if object.set_integrity_level(scope, v8::IntegrityLevel::Frozen) != Some(true) {
        return Err(internal_error());
    }
    Ok(())
}

fn opt_u32<'s>(scope: &mut v8::PinScope<'s, '_>, value: Option<u32>) -> v8::Local<'s, v8::Value> {
    match value {
        Some(n) => v8::Number::new(scope, f64::from(n)).into(),
        None => v8::null(scope).into(),
    }
}

const MAX_SAFE_INTEGER_U64: u64 = 9_007_199_254_740_991;

fn stat_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    stat: &SftpStat,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    if stat.size > MAX_SAFE_INTEGER_U64 {
        return Err(limit_error());
    }
    let object = response(scope);
    set(
        scope,
        object,
        "size",
        v8::Number::new(scope, stat.size as f64).into(),
    );
    set(
        scope,
        object,
        "isFile",
        v8::Boolean::new(scope, stat.is_file).into(),
    );
    set(
        scope,
        object,
        "isDir",
        v8::Boolean::new(scope, stat.is_dir).into(),
    );
    set(
        scope,
        object,
        "isSymlink",
        v8::Boolean::new(scope, stat.is_symlink).into(),
    );
    let permissions = opt_u32(scope, stat.permissions);
    let uid = opt_u32(scope, stat.uid);
    let gid = opt_u32(scope, stat.gid);
    let atime = opt_u32(scope, stat.atime);
    let mtime = opt_u32(scope, stat.mtime);
    set(scope, object, "permissions", permissions);
    set(scope, object, "uid", uid);
    set(scope, object, "gid", gid);
    set(scope, object, "atime", atime);
    set(scope, object, "mtime", mtime);
    freeze_object(scope, object)?;
    Ok(object.into())
}

fn dir_entries_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    entries: &[SftpDirEntry],
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        let item = response(scope);
        let name = v8::String::new(scope, &entry.name).ok_or_else(internal_error)?;
        let long_name = v8::String::new(scope, &entry.long_name).ok_or_else(internal_error)?;
        set(scope, item, "name", name.into());
        set(scope, item, "longName", long_name.into());
        let stat = stat_to_v8(scope, &entry.stat)?;
        set(scope, item, "stat", stat);
        freeze_object(scope, item)?;
        items.push(item.into());
    }
    let array = v8::Array::new_with_elements(scope, &items);
    freeze_object(scope, array.into())?;
    Ok(array.into())
}

fn transfer_result_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    result: SftpTransferResult,
) -> Result<v8::Local<'s, v8::Value>, BindingError> {
    let object = response(scope);
    set(
        scope,
        object,
        "bytesTransferred",
        v8::Number::new(scope, result.bytes_transferred as f64).into(),
    );
    freeze_object(scope, object)?;
    Ok(object.into())
}

fn ok_unit<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
    object.into()
}

fn ok_value<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let object = response(scope);
    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
    set(scope, object, "value", value);
    object.into()
}

fn exec_ok_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    output: ExecOutput,
    on_alloc_fail: impl FnOnce(),
) -> v8::Local<'s, v8::Value> {
    let Some(stdout) = bytes_to_v8(scope, output.stdout) else {
        on_alloc_fail();
        return failure_closed(scope, limit_error());
    };
    let Some(stderr) = bytes_to_v8(scope, output.stderr) else {
        on_alloc_fail();
        return failure_closed(scope, limit_error());
    };
    let object = response(scope);
    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
    set(scope, object, "stdout", stdout.into());
    set(scope, object, "stderr", stderr.into());
    set(
        scope,
        object,
        "status",
        v8::Number::new(scope, f64::from(output.status)).into(),
    );
    match output
        .signal
        .as_deref()
        .and_then(|signal| v8::String::new(scope, signal))
    {
        Some(signal) => set(scope, object, "signal", signal.into()),
        None => set(scope, object, "signal", v8::null(scope).into()),
    }
    object.into()
}

#[derive(Default)]
struct ConnectRawFields<'s> {
    host: Option<v8::Local<'s, v8::Value>>,
    port: Option<v8::Local<'s, v8::Value>>,
    username: Option<v8::Local<'s, v8::Value>>,
    password: Option<v8::Local<'s, v8::Value>>,
    private_key: Option<v8::Local<'s, v8::Value>>,
    agent: Option<v8::Local<'s, v8::Value>>,
    agent_socket: Option<v8::Local<'s, v8::Value>>,
    passphrase: Option<v8::Local<'s, v8::Value>>,
    host_key: Option<v8::Local<'s, v8::Value>>,
    known_hosts: Option<v8::Local<'s, v8::Value>>,
    connect_timeout_ms: Option<v8::Local<'s, v8::Value>>,
    exec_timeout_ms: Option<v8::Local<'s, v8::Value>>,
    sftp_timeout_ms: Option<v8::Local<'s, v8::Value>>,
}

fn parse_connect_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    options: v8::Local<'s, v8::Value>,
) -> Result<ConnectOptions, BindingError> {
    let mut fields = ConnectRawFields::default();
    parse_plain_object(scope, options, |_scope, key, val| {
        match key {
            "host" => fields.host = Some(val),
            "port" => fields.port = Some(val),
            "username" => fields.username = Some(val),
            "password" => fields.password = Some(val),
            "privateKey" => fields.private_key = Some(val),
            "agent" => fields.agent = Some(val),
            "agentSocket" => fields.agent_socket = Some(val),
            "passphrase" => fields.passphrase = Some(val),
            "hostKey" => fields.host_key = Some(val),
            "knownHosts" => fields.known_hosts = Some(val),
            "connectTimeoutMs" => fields.connect_timeout_ms = Some(val),
            "execTimeoutMs" => fields.exec_timeout_ms = Some(val),
            "sftpTimeoutMs" => fields.sftp_timeout_ms = Some(val),
            _ => return Err(type_error()),
        }
        Ok(())
    })?;

    let host = required_string(scope, fields.host.ok_or_else(type_error)?, MAX_HOST_BYTES)?;
    validate_host(&host)?;
    let port = match fields.port {
        Some(v) => optional_integer_in_range(v, 1, 65_535)?,
        None => None,
    }
    .unwrap_or(22) as u16;
    let username = required_string(
        scope,
        fields.username.ok_or_else(type_error)?,
        MAX_USERNAME_BYTES,
    )?;
    validate_username(&username)?;

    let password = match fields.password {
        Some(v) => optional_secret_string(scope, v, MAX_PASSWORD_BYTES)?,
        None => None,
    };
    let private_key = match fields.private_key {
        Some(v) => optional_secret_bytes(scope, v, MAX_PRIVATE_KEY_BYTES)?,
        None => None,
    };
    let agent = match fields.agent {
        Some(v) => optional_bool(v)?,
        None => None,
    };
    let agent_socket = match fields.agent_socket {
        Some(v) => optional_string(scope, v, MAX_AGENT_SOCKET_BYTES)?,
        None => None,
    };
    let passphrase = match fields.passphrase {
        Some(v) => optional_secret_string(scope, v, MAX_PASSPHRASE_BYTES)?,
        None => None,
    };
    if agent == Some(false) && agent_socket.is_some() {
        return Err(SshError::AuthMethod.into());
    }
    let auth = AuthConfig::from_parts_with_agent_socket(
        password,
        private_key,
        agent.unwrap_or(false),
        agent_socket,
        passphrase,
    )?;

    let known_hosts = match fields.known_hosts {
        Some(v) => optional_string(scope, v, MAX_KNOWN_HOSTS_BYTES)?,
        None => None,
    };
    let trust = match fields.host_key {
        Some(v) if v.is_string() => {
            if known_hosts.is_some() {
                return Err(SshError::HostKeyRequired.into());
            }
            let text = required_string(scope, v, MAX_HOST_KEY_BYTES)?;
            HostTrust::host_key_text(&text)?
        }
        Some(v) => {
            let host_key = optional_bytes(scope, v, MAX_HOST_KEY_BYTES)?;
            HostTrust::from_parts(host_key.as_deref(), known_hosts.as_deref())?
        }
        None => HostTrust::from_parts(None, known_hosts.as_deref())?,
    };

    let connect_timeout = Duration::from_millis(
        match fields.connect_timeout_ms {
            Some(v) => optional_integer_in_range(v, 1, MAX_CONNECT_TIMEOUT_MS)?,
            None => None,
        }
        .unwrap_or(DEFAULT_CONNECT_TIMEOUT_MS),
    );
    let exec_timeout = Duration::from_millis(
        match fields.exec_timeout_ms {
            Some(v) => optional_integer_in_range(v, 1, MAX_EXEC_TIMEOUT_MS)?,
            None => None,
        }
        .unwrap_or(DEFAULT_EXEC_TIMEOUT_MS),
    );
    let sftp_timeout = Duration::from_millis(
        match fields.sftp_timeout_ms {
            Some(v) => optional_integer_in_range(v, 1, MAX_SFTP_TIMEOUT_MS)?,
            None => None,
        }
        .unwrap_or(DEFAULT_SFTP_TIMEOUT_MS),
    );

    Ok(ConnectOptions::new(host, port, username, auth, trust)
        .with_connect_timeout(connect_timeout)
        .with_exec_timeout(exec_timeout)
        .with_sftp_timeout(sftp_timeout)
        .with_connect_deadline(std::time::Instant::now() + connect_timeout))
}

fn parse_read_dir_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    options: v8::Local<'s, v8::Value>,
) -> Result<Option<usize>, BindingError> {
    let mut max_entries_val = None;
    parse_optional_options(scope, options, |_scope, key, val| match key {
        "maxEntries" => {
            max_entries_val = Some(val);
            Ok(())
        }
        _ => Err(type_error()),
    })?;
    match max_entries_val {
        Some(v) => {
            Ok(optional_integer_in_range(v, 1, MAX_SFTP_DIR_ENTRIES as u64)?.map(|n| n as usize))
        }
        None => Ok(None),
    }
}

fn parse_mkdir_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    options: v8::Local<'s, v8::Value>,
) -> Result<Option<u32>, BindingError> {
    let mut mode_val = None;
    parse_optional_options(scope, options, |_scope, key, val| match key {
        "mode" => {
            mode_val = Some(val);
            Ok(())
        }
        _ => Err(type_error()),
    })?;
    match mode_val {
        Some(v) => Ok(optional_integer_in_range(v, 0, 0o7777)?.map(|n| n as u32)),
        None => Ok(None),
    }
}

fn parse_upload_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    options: v8::Local<'s, v8::Value>,
) -> Result<SftpTransferOptions, BindingError> {
    let mut max_bytes_val = None;
    let mut overwrite_val = None;
    let mut mode_val = None;
    let mut follow_symlinks_val = None;
    parse_optional_options(scope, options, |_scope, key, val| {
        match key {
            "maxBytes" => max_bytes_val = Some(val),
            "overwrite" => overwrite_val = Some(val),
            "mode" => mode_val = Some(val),
            "followSymlinks" => follow_symlinks_val = Some(val),
            _ => return Err(type_error()),
        }
        Ok(())
    })?;
    Ok(SftpTransferOptions {
        max_bytes: match max_bytes_val {
            Some(v) => optional_integer_in_range(v, 1, HARD_MAX_SFTP_BYTES)?,
            None => None,
        }
        .unwrap_or(DEFAULT_SFTP_MAX_BYTES),
        overwrite: match overwrite_val {
            Some(v) => optional_bool(v)?,
            None => None,
        }
        .unwrap_or(true),
        mode: match mode_val {
            Some(v) => optional_integer_in_range(v, 0, 0o7777)?.map(|n| n as u32),
            None => None,
        },
        follow_symlinks: match follow_symlinks_val {
            Some(v) => optional_bool(v)?,
            None => None,
        }
        .unwrap_or(false),
    })
}

fn parse_download_options<'s>(
    scope: &v8::PinScope<'s, '_>,
    options: v8::Local<'s, v8::Value>,
) -> Result<SftpTransferOptions, BindingError> {
    let mut max_bytes_val = None;
    let mut overwrite_val = None;
    let mut mode_val = None;
    let mut follow_symlinks_val = None;
    parse_optional_options(scope, options, |_scope, key, val| {
        match key {
            "maxBytes" => max_bytes_val = Some(val),
            "overwrite" => overwrite_val = Some(val),
            "mode" => mode_val = Some(val),
            "followSymlinks" => follow_symlinks_val = Some(val),
            _ => return Err(type_error()),
        }
        Ok(())
    })?;
    #[cfg(not(unix))]
    if mode_val.is_some() {
        return Err(BindingError::Ssh(vaeljs_std::ssh::SshError::argument(
            "mode is not applied to downloads on this platform",
        )));
    }
    Ok(SftpTransferOptions {
        max_bytes: match max_bytes_val {
            Some(v) => optional_integer_in_range(v, 1, HARD_MAX_SFTP_BYTES)?,
            None => None,
        }
        .unwrap_or(DEFAULT_SFTP_MAX_BYTES),
        overwrite: match overwrite_val {
            Some(v) => optional_bool(v)?,
            None => None,
        }
        .unwrap_or(true),
        mode: match mode_val {
            Some(v) => optional_integer_in_range(v, 0, 0o7777)?.map(|n| n as u32),
            None => None,
        },
        follow_symlinks: match follow_symlinks_val {
            Some(v) => optional_bool(v)?,
            None => None,
        }
        .unwrap_or(false),
    })
}

// ---------------------------------------------------------------------------
// FromV8 / ToV8 types for async ops
// ---------------------------------------------------------------------------

struct SshConnectOptionsArg(Result<ConnectOptions, BindingError>);

enum MemoryTransfer {
    Read {
        max_bytes: u64,
        text: bool,
        follow_symlinks: bool,
    },
    Write {
        bytes: Vec<u8>,
        options: vaeljs_std::ssh::SftpWriteOptions,
    },
}

impl MemoryTransfer {
    fn parse<'s>(
        scope: &v8::PinScope<'s, '_>,
        request: v8::Local<'s, v8::Value>,
    ) -> Result<Self, BindingError> {
        use vaeljs_std::ssh::{MAX_TRANSFER_BYTES, SftpWriteOptions};
        // The facade constructs this private tuple with own data properties.
        let request = v8::Local::<v8::Array>::try_from(request).map_err(|_| type_error())?;
        let options = request.get_index(scope, 0).ok_or_else(type_error)?;
        let text = request
            .get_index(scope, 1)
            .is_some_and(|value| value.is_true());
        let write = request.length() == 3;
        let mut parsed = SftpWriteOptions::default();
        let mut follow_symlinks = false;
        parse_optional_options(scope, options, |_, key, value| {
            match key {
                "maxBytes" => {
                    parsed.max_bytes = optional_integer_in_range(value, 1, MAX_TRANSFER_BYTES)?
                        .unwrap_or(MAX_TRANSFER_BYTES)
                }
                "overwrite" if write => parsed.overwrite = optional_bool(value)?.unwrap_or(true),
                "mode" if write => {
                    parsed.mode = optional_integer_in_range(value, 0, 0o7777)?.map(|m| m as u32)
                }
                "followSymlinks" if !write => {
                    follow_symlinks = optional_bool(value)?.unwrap_or(false)
                }
                _ => return Err(type_error()),
            }
            Ok(())
        })?;
        if !write {
            return Ok(Self::Read {
                max_bytes: parsed.max_bytes,
                text,
                follow_symlinks,
            });
        }
        let data = request.get_index(scope, 2).ok_or_else(type_error)?;
        let max = parsed.max_bytes as usize;
        let bytes = if text {
            let string = v8::Local::<v8::String>::try_from(data).map_err(|_| type_error())?;
            copy_string(scope, string, max)?.into_bytes()
        } else {
            copy_bytes(scope, data, max)?
        };
        Ok(Self::Write {
            bytes,
            options: parsed,
        })
    }

    fn run(self, conn: &mut Connection, path: &str) -> Result<MemoryOutput, SshError> {
        match self {
            Self::Read {
                max_bytes,
                text: true,
                follow_symlinks,
            } => conn
                .sftp_read_text_file(path, max_bytes, follow_symlinks)
                .map(MemoryOutput::Text),
            Self::Read {
                max_bytes,
                text: false,
                follow_symlinks,
            } => conn
                .sftp_read_file(path, max_bytes, follow_symlinks)
                .map(MemoryOutput::Bytes),
            Self::Write { bytes, options } => conn
                .sftp_write_file(path, &bytes, &options)
                .map(|()| MemoryOutput::Unit),
        }
    }
}

enum MemoryOutput {
    Bytes(Vec<u8>),
    Text(String),
    Unit,
}

impl MemoryOutput {
    fn response<'s>(self, scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
        let value = match self {
            Self::Unit => return ok_unit(scope),
            Self::Bytes(bytes) => bytes_to_v8(scope, bytes).map(Into::into),
            Self::Text(text) => v8::String::new(scope, &text).map(Into::into),
        };
        match value {
            Some(value) => ok_value(scope, value),
            None => failure(scope, limit_error()),
        }
    }
}

struct SshMemoryTransferArg(Result<MemoryTransfer, BindingError>);

impl<'a> FromV8<'a> for SshMemoryTransferArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(MemoryTransfer::parse(scope, value)))
    }
}

impl<'a> FromV8<'a> for SshConnectOptionsArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_connect_options(scope, value)))
    }
}

struct SshCommandArg(Result<RawCommand, BindingError>);

impl<'a> FromV8<'a> for SshCommandArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(read_raw_command(scope, value)))
    }
}

struct SshPathArg(Result<RawPath, BindingError>);

impl<'a> FromV8<'a> for SshPathArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(read_raw_path(scope, value)))
    }
}

struct SshReadDirOptsArg(Result<Option<usize>, BindingError>);

impl<'a> FromV8<'a> for SshReadDirOptsArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_read_dir_options(scope, value)))
    }
}

struct SshMkdirOptsArg(Result<Option<u32>, BindingError>);

impl<'a> FromV8<'a> for SshMkdirOptsArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_mkdir_options(scope, value)))
    }
}

struct SshUploadOptsArg(Result<SftpTransferOptions, BindingError>);

impl<'a> FromV8<'a> for SshUploadOptsArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_upload_options(scope, value)))
    }
}

struct SshDownloadOptsArg(Result<SftpTransferOptions, BindingError>);

impl<'a> FromV8<'a> for SshDownloadOptsArg {
    type Error = JsErrorBox;

    fn from_v8<'i>(
        scope: &mut v8::PinScope<'a, 'i>,
        value: v8::Local<'a, v8::Value>,
    ) -> Result<Self, Self::Error> {
        Ok(Self(parse_download_options(scope, value)))
    }
}

enum SshOpOutcome {
    Unit,
    Memory(MemoryOutput),
    Connect(ResourceId),
    Exec(ExecOutput, Arc<SshConnInner>),
    Stat(SftpStat),
    ReadDir(Vec<SftpDirEntry>),
    Transfer(SftpTransferResult),
    Err { error: BindingError, closed: bool },
}

impl SshOpOutcome {
    fn from_conn_err(err: SshError, closed: bool) -> Self {
        Self::Err {
            error: err.into(),
            closed,
        }
    }

    fn err(error: BindingError, closed: bool) -> Self {
        Self::Err { error, closed }
    }
}

impl<'a> ToV8<'a> for SshOpOutcome {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let value = match self {
            Self::Unit => ok_unit(scope),
            Self::Memory(result) => result.response(scope),
            Self::Connect(rid) => {
                let object = response(scope);
                set(scope, object, "ok", v8::Boolean::new(scope, true).into());
                set(
                    scope,
                    object,
                    "id",
                    v8::Number::new(scope, f64::from(rid)).into(),
                );
                object.into()
            }
            Self::Exec(output, inner) => exec_ok_to_v8(scope, output, || {
                inner.close_abortive();
            }),
            Self::Stat(stat) => match stat_to_v8(scope, &stat) {
                Ok(val) => ok_value(scope, val),
                Err(error) => failure(scope, error),
            },
            Self::ReadDir(entries) => match dir_entries_to_v8(scope, &entries) {
                Ok(val) => ok_value(scope, val),
                Err(error) => failure(scope, error),
            },
            Self::Transfer(res) => match transfer_result_to_v8(scope, res) {
                Ok(val) => ok_value(scope, val),
                Err(error) => failure(scope, error),
            },
            Self::Err { error, closed } => error_response(scope, error, closed),
        };
        Ok(value)
    }
}

// ---------------------------------------------------------------------------
// Shared async & sync SFTP execution helpers
// ---------------------------------------------------------------------------

async fn run_async_conn_op<R, F, M>(
    state: Rc<RefCell<OpState>>,
    rid: ResourceId,
    kind: vaeljs_std::ssh::QueuedOp,
    pre_check: impl FnOnce() -> Result<F, BindingError>,
    map_ok: M,
) -> SshOpOutcome
where
    R: Send + 'static,
    F: FnOnce(&mut Connection) -> Result<R, SshError> + Send + 'static,
    M: FnOnce(R, &Arc<SshConnInner>) -> SshOpOutcome,
{
    let (inner, in_flight) = {
        let borrowed = state.borrow();
        match acquire_connection_and_guard(&borrowed, rid) {
            Ok(pair) => pair,
            Err((err, closed)) => return SshOpOutcome::from_conn_err(err, closed),
        }
    };
    let work = match pre_check() {
        Ok(work) => work,
        Err(err) => {
            drop(in_flight);
            return SshOpOutcome::err(err, false);
        }
    };
    let worker_inner = Arc::clone(&inner);
    let enqueued = std::time::Instant::now();
    let deadline = {
        let guard = inner.conn.lock().unwrap_or_else(|err| err.into_inner());
        guard
            .as_ref()
            .map(|conn| conn.deadline_from(enqueued, kind))
            .unwrap_or(enqueued)
    };
    let join = match spawn_blocking_work(&state, move || {
        run_on_connection(&worker_inner, in_flight, move |conn| {
            conn.note_enqueued(enqueued);
            conn.set_operation_deadline(deadline);
            work(conn)
        })
    }) {
        Ok(h) => h,
        Err(err) => {
            return SshOpOutcome::err(err, false);
        }
    };
    let join = tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), join);
    match join.await {
        Ok(Ok(Ok(val))) => {
            if inner.closed.load(Ordering::Acquire) {
                remove_closed_resource(&mut state.borrow_mut(), rid);
            }
            map_ok(val, &inner)
        }
        Ok(Ok(Err((err, closed)))) => {
            if closed {
                remove_closed_resource(&mut state.borrow_mut(), rid);
            }
            SshOpOutcome::from_conn_err(err, closed)
        }
        Ok(Err(_)) => {
            inner.close_abortive();
            remove_closed_resource(&mut state.borrow_mut(), rid);
            SshOpOutcome::err(internal_error(), true)
        }
        Err(_) => {
            inner.close_abortive();
            remove_closed_resource(&mut state.borrow_mut(), rid);
            SshOpOutcome::from_conn_err(SshError::Timeout, true)
        }
    }
}

fn run_sync_conn_op<'s, A, R>(
    scope: &mut v8::PinScope<'s, '_>,
    op_state: &mut OpState,
    rid: ResourceId,
    pre_check: impl FnOnce() -> Result<A, BindingError>,
    work: impl FnOnce(&mut Connection, A) -> Result<R, SshError>,
    to_v8: impl FnOnce(
        &mut v8::PinScope<'s, '_>,
        R,
        &Arc<SshConnInner>,
        &mut OpState,
    ) -> v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let (inner, in_flight) = match acquire_connection_and_guard(op_state, rid) {
        Ok(pair) => pair,
        Err((err, closed)) => return error_response(scope, err.into(), closed),
    };
    let validated = match pre_check() {
        Ok(val) => val,
        Err(err) => {
            drop(in_flight);
            return failure(scope, err);
        }
    };
    match run_on_connection(&inner, in_flight, |conn| work(conn, validated)) {
        Ok(val) => {
            if inner.closed.load(Ordering::Acquire) {
                remove_closed_resource(op_state, rid);
            }
            to_v8(scope, val, &inner, op_state)
        }
        Err((err, closed)) => {
            if closed {
                remove_closed_resource(op_state, rid);
            }
            error_response(scope, err.into(), closed)
        }
    }
}

// ---------------------------------------------------------------------------
// Ops
// ---------------------------------------------------------------------------

#[op2]
async fn op_vael_ssh_connect(
    state: Rc<RefCell<OpState>>,
    #[scoped] options: SshConnectOptionsArg,
) -> SshOpOutcome {
    let options = match options.0 {
        Ok(opts) => opts,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    let (counts, cancelled) = {
        let borrowed = state.borrow();
        let Some(ssh_state) = borrowed.try_borrow::<SshState>() else {
            return SshOpOutcome::err(internal_error(), false);
        };
        (
            Arc::clone(&ssh_state.counts),
            Arc::clone(&ssh_state.cancelled),
        )
    };
    let reservation = match SlotReservation::reserve(&counts) {
        Ok(res) => res,
        Err(err) => return SshOpOutcome::from_conn_err(err, false),
    };
    let cancelled_for_worker = Arc::clone(&cancelled);
    let join = match spawn_blocking_work(&state, move || {
        vaeljs_std::ssh::connect_with_cancel(options, &cancelled_for_worker)
    }) {
        Ok(h) => h,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    match join.await {
        Ok(Ok(conn)) => {
            if cancelled.load(Ordering::Acquire) {
                return SshOpOutcome::from_conn_err(SshError::Closed, true);
            }
            let counts = reservation.disarm();
            let inner = Arc::new(SshConnInner::new(conn, counts));
            let rid = state
                .borrow_mut()
                .resource_table
                .add(SshConnectionResource { inner });
            SshOpOutcome::Connect(rid)
        }
        Ok(Err(err)) => SshOpOutcome::from_conn_err(err, false),
        Err(_) => SshOpOutcome::err(internal_error(), false),
    }
}

#[op2]
fn op_vael_ssh_connect_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let options = match parse_connect_options(scope, options) {
        Ok(options) => options,
        Err(error) => return failure(scope, error),
    };
    let Some(ssh_state) = op_state.try_borrow::<SshState>() else {
        return failure(scope, internal_error());
    };
    let counts = Arc::clone(&ssh_state.counts);
    let reservation = match SlotReservation::reserve(&counts) {
        Ok(res) => res,
        Err(error) => return failure(scope, error.into()),
    };
    let conn = match vaeljs_std::ssh::connect(options) {
        Ok(conn) => conn,
        Err(error) => return failure(scope, error.into()),
    };
    let counts = reservation.disarm();
    let inner = Arc::new(SshConnInner::new(conn, counts));
    let rid = op_state.resource_table.add(SshConnectionResource { inner });

    let object = response(scope);
    set(scope, object, "ok", v8::Boolean::new(scope, true).into());
    set(
        scope,
        object,
        "id",
        v8::Number::new(scope, f64::from(rid)).into(),
    );
    object.into()
}

#[op2]
async fn op_vael_ssh_exec(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] command: SshCommandArg,
) -> SshOpOutcome {
    let raw_cmd = match command.0 {
        Ok(cmd) => cmd,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    run_async_conn_op(
        state,
        rid,
        vaeljs_std::ssh::QueuedOp::Exec,
        move || {
            let cmd = validate_command(raw_cmd)?;
            Ok(move |conn: &mut Connection| conn.exec(&cmd))
        },
        |output, inner| SshOpOutcome::Exec(output, Arc::clone(inner)),
    )
    .await
}

#[op2]
fn op_vael_ssh_exec_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] rid: ResourceId,
    command: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let raw_cmd = match read_raw_command(scope, command) {
        Ok(cmd) => cmd,
        Err(error) => return failure(scope, error),
    };
    run_sync_conn_op(
        scope,
        op_state,
        rid,
        || validate_command(raw_cmd),
        |conn, cmd| conn.exec(&cmd),
        |scope, output, inner, op_state| {
            exec_ok_to_v8(scope, output, || {
                inner.close_abortive();
                remove_closed_resource(op_state, rid);
            })
        },
    )
}

#[op2]
fn op_vael_ssh_decode_output<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let bytes = match copy_bytes(scope, value, MAX_OUTPUT_BYTES) {
        Ok(bytes) => bytes,
        Err(err) => return failure(scope, err),
    };
    match v8::String::new(scope, &String::from_utf8_lossy(&bytes)) {
        Some(text) => ok_value(scope, text.into()),
        None => failure(scope, limit_error()),
    }
}

#[op2]
async fn op_vael_ssh_close(state: Rc<RefCell<OpState>>, #[smi] rid: ResourceId) -> bool {
    close_connection_rid(&mut state.borrow_mut(), rid)
}

#[op2(fast)]
fn op_vael_ssh_close_sync(op_state: &mut OpState, #[smi] rid: ResourceId) -> bool {
    close_connection_rid(op_state, rid)
}

#[op2(fast)]
fn op_vael_ssh_is_closed(op_state: &mut OpState, #[smi] rid: ResourceId) -> bool {
    let Ok(resource) = op_state.resource_table.get::<SshConnectionResource>(rid) else {
        return true;
    };
    resource.inner.closed.load(Ordering::Acquire)
}

#[op2]
async fn op_vael_ssh_sftp_stat(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] remote_path: SshPathArg,
) -> SshOpOutcome {
    let raw_remote = match remote_path.0 {
        Ok(p) => p,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    run_async_conn_op(
        state,
        rid,
        vaeljs_std::ssh::QueuedOp::SftpMetadata,
        move || {
            let path = validate_remote_path(raw_remote)?;
            Ok(move |conn: &mut Connection| conn.sftp_stat(&path))
        },
        |stat, _| SshOpOutcome::Stat(stat),
    )
    .await
}

#[op2]
fn op_vael_ssh_sftp_stat_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] rid: ResourceId,
    remote_path: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let raw_remote = match read_raw_path(scope, remote_path) {
        Ok(p) => p,
        Err(err) => return failure(scope, err),
    };
    run_sync_conn_op(
        scope,
        op_state,
        rid,
        || validate_remote_path(raw_remote),
        |conn, path| conn.sftp_stat(&path),
        |scope, stat, _, _| match stat_to_v8(scope, &stat) {
            Ok(val) => ok_value(scope, val),
            Err(err) => failure(scope, err),
        },
    )
}

#[op2]
async fn op_vael_ssh_sftp_read_dir(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] remote_path: SshPathArg,
    #[scoped] options: SshReadDirOptsArg,
) -> SshOpOutcome {
    let raw_remote = match remote_path.0 {
        Ok(p) => p,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    let max_entries = match options.0 {
        Ok(opts) => opts,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    run_async_conn_op(
        state,
        rid,
        vaeljs_std::ssh::QueuedOp::SftpMetadata,
        move || {
            let path = validate_remote_path(raw_remote)?;
            Ok(move |conn: &mut Connection| conn.sftp_read_dir(&path, max_entries))
        },
        |entries, _| SshOpOutcome::ReadDir(entries),
    )
    .await
}

#[op2]
fn op_vael_ssh_sftp_read_dir_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] rid: ResourceId,
    remote_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let parsed = (|| {
        let raw_remote = read_raw_path(scope, remote_path)?;
        let max_entries = parse_read_dir_options(scope, options)?;
        Ok((raw_remote, max_entries))
    })();
    let (raw_remote, max_entries) = match parsed {
        Ok(pair) => pair,
        Err(err) => return failure(scope, err),
    };
    run_sync_conn_op(
        scope,
        op_state,
        rid,
        || validate_remote_path(raw_remote),
        |conn, path| conn.sftp_read_dir(&path, max_entries),
        |scope, entries, _, _| match dir_entries_to_v8(scope, &entries) {
            Ok(val) => ok_value(scope, val),
            Err(err) => failure(scope, err),
        },
    )
}

#[op2]
async fn op_vael_ssh_sftp_mkdir(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] remote_path: SshPathArg,
    #[scoped] options: SshMkdirOptsArg,
) -> SshOpOutcome {
    let raw_remote = match remote_path.0 {
        Ok(p) => p,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    let mode = match options.0 {
        Ok(m) => m,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    run_async_conn_op(
        state,
        rid,
        vaeljs_std::ssh::QueuedOp::SftpMetadata,
        move || {
            let path = validate_remote_path(raw_remote)?;
            Ok(move |conn: &mut Connection| conn.sftp_mkdir(&path, mode))
        },
        |(), _| SshOpOutcome::Unit,
    )
    .await
}

#[op2]
fn op_vael_ssh_sftp_mkdir_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] rid: ResourceId,
    remote_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let parsed = (|| {
        let raw_remote = read_raw_path(scope, remote_path)?;
        let mode = parse_mkdir_options(scope, options)?;
        Ok((raw_remote, mode))
    })();
    let (raw_remote, mode) = match parsed {
        Ok(pair) => pair,
        Err(err) => return failure(scope, err),
    };
    run_sync_conn_op(
        scope,
        op_state,
        rid,
        || validate_remote_path(raw_remote),
        |conn, path| conn.sftp_mkdir(&path, mode),
        |scope, (), _, _| ok_unit(scope),
    )
}

#[op2]
async fn op_vael_ssh_sftp_remove(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] remote_path: SshPathArg,
) -> SshOpOutcome {
    let raw_remote = match remote_path.0 {
        Ok(p) => p,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    run_async_conn_op(
        state,
        rid,
        vaeljs_std::ssh::QueuedOp::SftpMetadata,
        move || {
            let path = validate_remote_path(raw_remote)?;
            Ok(move |conn: &mut Connection| conn.sftp_remove(&path))
        },
        |(), _| SshOpOutcome::Unit,
    )
    .await
}

#[op2]
fn op_vael_ssh_sftp_remove_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] rid: ResourceId,
    remote_path: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let raw_remote = match read_raw_path(scope, remote_path) {
        Ok(p) => p,
        Err(err) => return failure(scope, err),
    };
    run_sync_conn_op(
        scope,
        op_state,
        rid,
        || validate_remote_path(raw_remote),
        |conn, path| conn.sftp_remove(&path),
        |scope, (), _, _| ok_unit(scope),
    )
}

#[op2]
async fn op_vael_ssh_sftp_rmdir(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] remote_path: SshPathArg,
) -> SshOpOutcome {
    let raw_remote = match remote_path.0 {
        Ok(p) => p,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    run_async_conn_op(
        state,
        rid,
        vaeljs_std::ssh::QueuedOp::SftpMetadata,
        move || {
            let path = validate_remote_path(raw_remote)?;
            Ok(move |conn: &mut Connection| conn.sftp_rmdir(&path))
        },
        |(), _| SshOpOutcome::Unit,
    )
    .await
}

#[op2]
fn op_vael_ssh_sftp_rmdir_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] rid: ResourceId,
    remote_path: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let raw_remote = match read_raw_path(scope, remote_path) {
        Ok(p) => p,
        Err(err) => return failure(scope, err),
    };
    run_sync_conn_op(
        scope,
        op_state,
        rid,
        || validate_remote_path(raw_remote),
        |conn, path| conn.sftp_rmdir(&path),
        |scope, (), _, _| ok_unit(scope),
    )
}

#[op2]
async fn op_vael_ssh_sftp_upload(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] local_path: SshPathArg,
    #[scoped] remote_path: SshPathArg,
    #[scoped] options: SshUploadOptsArg,
) -> SshOpOutcome {
    let raw_local = match local_path.0 {
        Ok(p) => p,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    let raw_remote = match remote_path.0 {
        Ok(p) => p,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    let opts = match options.0 {
        Ok(o) => o,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    run_async_conn_op(
        state,
        rid,
        vaeljs_std::ssh::QueuedOp::SftpTransfer,
        move || {
            let local = validate_local_path(raw_local)?;
            let remote = validate_remote_path(raw_remote)?;
            Ok(move |conn: &mut Connection| conn.sftp_upload(Path::new(&local), &remote, &opts))
        },
        |res, _| SshOpOutcome::Transfer(res),
    )
    .await
}

#[op2]
fn op_vael_ssh_sftp_upload_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] rid: ResourceId,
    local_path: v8::Local<'s, v8::Value>,
    remote_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let parsed = (|| {
        let raw_local = read_raw_path(scope, local_path)?;
        let raw_remote = read_raw_path(scope, remote_path)?;
        let opts = parse_upload_options(scope, options)?;
        Ok((raw_local, raw_remote, opts))
    })();
    let (raw_local, raw_remote, opts) = match parsed {
        Ok(tuple) => tuple,
        Err(err) => return failure(scope, err),
    };
    run_sync_conn_op(
        scope,
        op_state,
        rid,
        || {
            let local = validate_local_path(raw_local)?;
            let remote = validate_remote_path(raw_remote)?;
            Ok((local, remote))
        },
        |conn, (local, remote)| conn.sftp_upload(Path::new(&local), &remote, &opts),
        |scope, res, _, _| match transfer_result_to_v8(scope, res) {
            Ok(val) => ok_value(scope, val),
            Err(err) => failure(scope, err),
        },
    )
}

#[op2]
async fn op_vael_ssh_sftp_download(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] remote_path: SshPathArg,
    #[scoped] local_path: SshPathArg,
    #[scoped] options: SshDownloadOptsArg,
) -> SshOpOutcome {
    let raw_remote = match remote_path.0 {
        Ok(p) => p,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    let raw_local = match local_path.0 {
        Ok(p) => p,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    let opts = match options.0 {
        Ok(o) => o,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    run_async_conn_op(
        state,
        rid,
        vaeljs_std::ssh::QueuedOp::SftpTransfer,
        move || {
            let remote = validate_remote_path(raw_remote)?;
            let local = validate_local_path(raw_local)?;
            Ok(move |conn: &mut Connection| conn.sftp_download(&remote, Path::new(&local), &opts))
        },
        |res, _| SshOpOutcome::Transfer(res),
    )
    .await
}

#[op2]
fn op_vael_ssh_sftp_download_sync<'s, 'i>(
    scope: &mut v8::PinScope<'s, 'i>,
    op_state: &mut OpState,
    #[smi] rid: ResourceId,
    remote_path: v8::Local<'s, v8::Value>,
    local_path: v8::Local<'s, v8::Value>,
    options: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let parsed = (|| {
        let raw_remote = read_raw_path(scope, remote_path)?;
        let raw_local = read_raw_path(scope, local_path)?;
        let opts = parse_download_options(scope, options)?;
        Ok((raw_remote, raw_local, opts))
    })();
    let (raw_remote, raw_local, opts) = match parsed {
        Ok(tuple) => tuple,
        Err(err) => return failure(scope, err),
    };
    run_sync_conn_op(
        scope,
        op_state,
        rid,
        || {
            let remote = validate_remote_path(raw_remote)?;
            let local = validate_local_path(raw_local)?;
            Ok((remote, local))
        },
        |conn, (remote, local)| conn.sftp_download(&remote, Path::new(&local), &opts),
        |scope, res, _, _| match transfer_result_to_v8(scope, res) {
            Ok(val) => ok_value(scope, val),
            Err(err) => failure(scope, err),
        },
    )
}

#[op2]
async fn op_vael_ssh_sftp_memory(
    state: Rc<RefCell<OpState>>,
    #[smi] rid: ResourceId,
    #[scoped] path: SshPathArg,
    #[scoped] request: SshMemoryTransferArg,
) -> SshOpOutcome {
    // In-memory transfers validate before acquiring a connection, as in Lite.
    let (path, transfer) = match path
        .0
        .and_then(validate_remote_path)
        .and_then(|path| Ok((path, request.0?)))
    {
        Ok(args) => args,
        Err(err) => return SshOpOutcome::err(err, false),
    };
    run_async_conn_op(
        state,
        rid,
        vaeljs_std::ssh::QueuedOp::SftpTransfer,
        move || Ok(move |conn: &mut Connection| transfer.run(conn, &path)),
        |result, _| SshOpOutcome::Memory(result),
    )
    .await
}

#[op2]
fn op_vael_ssh_sftp_memory_sync<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] rid: ResourceId,
    path: v8::Local<'s, v8::Value>,
    request: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let parsed = match read_raw_path(scope, path)
        .and_then(validate_remote_path)
        .and_then(|path| Ok((path, MemoryTransfer::parse(scope, request)?)))
    {
        Ok(args) => args,
        Err(err) => return failure(scope, err),
    };
    run_sync_conn_op(
        scope,
        state,
        rid,
        || Ok(parsed),
        |conn, (path, transfer)| transfer.run(conn, &path),
        |scope, result, _, _| result.response(scope),
    )
}

deno_core::extension!(
    vaeljs_ssh,
    ops = [
        op_vael_ssh_connect,
        op_vael_ssh_connect_sync,
        op_vael_ssh_exec,
        op_vael_ssh_exec_sync,
        op_vael_ssh_decode_output,
        op_vael_ssh_close,
        op_vael_ssh_close_sync,
        op_vael_ssh_is_closed,
        op_vael_ssh_sftp_stat,
        op_vael_ssh_sftp_memory,
        op_vael_ssh_sftp_memory_sync,
        op_vael_ssh_sftp_stat_sync,
        op_vael_ssh_sftp_read_dir,
        op_vael_ssh_sftp_read_dir_sync,
        op_vael_ssh_sftp_mkdir,
        op_vael_ssh_sftp_mkdir_sync,
        op_vael_ssh_sftp_remove,
        op_vael_ssh_sftp_remove_sync,
        op_vael_ssh_sftp_rmdir,
        op_vael_ssh_sftp_rmdir_sync,
        op_vael_ssh_sftp_upload,
        op_vael_ssh_sftp_upload_sync,
        op_vael_ssh_sftp_download,
        op_vael_ssh_sftp_download_sync,
    ],
    state = |state| state.put(SshState::new()),
    docs = "Async-first and synchronous SSH command execution and SFTP behind `Vael.getBuiltInModule(\"vael:ssh\")`."
);

#[cfg(test)]
mod tests {
    use super::*;
    use vaeljs_std::ssh::SshErrorCode;

    // Unit test (unreasonable fixture): covering 1024 concurrent slots through the
    // public API requires 1024 live SSH sockets.
    #[test]
    fn slot_reservation_enforces_max_open_connections_and_rolls_back_on_drop() {
        let counts = Arc::new(SshCounts::default());
        let mut held = Vec::with_capacity(MAX_OPEN_CONNECTIONS);
        for _ in 0..MAX_OPEN_CONNECTIONS {
            held.push(SlotReservation::reserve(&counts).expect("slot available"));
        }
        assert_eq!(
            counts.open_connections.load(Ordering::Acquire),
            MAX_OPEN_CONNECTIONS
        );

        let overflow = match SlotReservation::reserve(&counts) {
            Ok(_) => panic!("expected MAX_OPEN_CONNECTIONS limit"),
            Err(err) => err,
        };
        assert_eq!(overflow.code(), SshErrorCode::Limit);

        // Dropping one reservation frees one slot immediately.
        held.pop();
        assert_eq!(
            counts.open_connections.load(Ordering::Acquire),
            MAX_OPEN_CONNECTIONS - 1
        );
        let reacquired = SlotReservation::reserve(&counts).expect("freed slot reacquirable");
        drop(reacquired);
        drop(held);
        assert_eq!(counts.open_connections.load(Ordering::Acquire), 0);
    }
}
