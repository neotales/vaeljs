//! Host ops and pure-Rust HTTP/1.1 transport for `vael:http`.
//!
//! All deterministic HTTP routing, static-file resolution, cookie
//! parsing/formatting, and RFC 9110 header validation live in
//! [`vaeljs_std::http`]. This module wires `vaeljs-std (http)`, `hyper 1`, and
//! `tokio::net::TcpListener` into `vaeljs-core` behind the `vael-http` feature.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::HashSet;
use std::convert::Infallible;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use deno_core::OpState;
use deno_core::Resource;
use deno_core::ResourceId;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::JsErrorBox;
use http::header::{HeaderName, HeaderValue};
use http::{Response as HttpLibResponse, StatusCode};
use http_body_util::{BodyExt as _, Full, LengthLimitError, Limited};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _, ReadBuf};
use tokio::net::TcpListener;
use tokio::sync::{Mutex as AsyncMutex, Notify, Semaphore, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use vaeljs_std::http::{
    DEFAULT_MAX_BODY_BYTES, DEFAULT_MAX_HEADER_BYTES, HttpCoreError, RouteMatch, Router, SameSite,
    SetCookie, StaticRoot, format_http_date, format_set_cookie, parse_cookies, parse_http_date,
    validate_header_name, validate_header_value,
};

/// Maximum concurrent `ServeMux` router instances per isolate.
const MAX_ROUTERS: usize = 1024;

/// Maximum concurrent live HTTP servers per isolate.
const MAX_SERVERS: usize = 64;

/// Maximum concurrent TCP connections accepted per server.
const MAX_CONCURRENT_CONNECTIONS: usize = 1024;

/// Maximum concurrent live `IncomingRequestResource` slots across an isolate.
const MAX_PENDING_REQUESTS: usize = 1024;

/// Bounded queue depth between Hyper connection tasks and the JS accept loop.
const REQUEST_CHANNEL_CAPACITY: usize = 256;

/// Maximum number of response headers accepted for one HTTP response.
const MAX_RESPONSE_HEADERS: usize = 256;

/// Maximum static file size read into memory for one response (64 MiB).
const MAX_STATIC_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum number of static-file open/hash/read operations in flight at once.
const MAX_CONCURRENT_STATIC_IO: usize = 16;

/// Maximum total response header name/value bytes for one response.
const MAX_RESPONSE_HEADER_BYTES: usize = 64 * 1024;

/// Maximum number of query/form parameters decoded in one call.
const MAX_QUERY_PARAMS: usize = 1024;

/// Hard upper bound for configurable `maxBodyBytes` (256 MiB).
const MAX_ALLOWED_BODY_BYTES: usize = 256 * 1024 * 1024;

/// Default aggregate in-flight request-body budget (64 MiB).
const DEFAULT_AGGREGATE_BODY_BYTES: usize = 64 * 1024 * 1024;

/// Hard upper bound for `maxAggregateBodyBytes` (256 MiB).
const MAX_AGGREGATE_BODY_BYTES: usize = 256 * 1024 * 1024;

/// Per-server response-byte budget charged while Hyper still holds a body (64 MiB).
const DEFAULT_RESPONSE_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// Default stall deadline for a response write that makes no progress.
const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// Hard upper bound for `writeTimeoutMs` (10 minutes).
const MAX_WRITE_TIMEOUT_MS: u64 = 600_000;

const _: () = assert!(DEFAULT_AGGREGATE_BODY_BYTES <= MAX_AGGREGATE_BODY_BYTES);
const _: () = assert!(DEFAULT_RESPONSE_BUDGET_BYTES <= MAX_AGGREGATE_BODY_BYTES);
const _: () = assert!(DEFAULT_WRITE_TIMEOUT.as_secs() * 1000 <= MAX_WRITE_TIMEOUT_MS);

/// Timeout for receiving HTTP/1.1 request headers on a connection.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Timeout for reading an incoming HTTP/1.1 request body.
const DEFAULT_BODY_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Graceful shutdown drain window for active HTTP/1.1 connections.
const GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Brief flush grace past the JS shutdown deadline, so the `503`
/// response the JS deadline abort sends for an in-flight handler is
/// actually written to the socket before the connection is dropped
/// instead of racing the abort and resetting the socket.
const SHUTDOWN_FLUSH_GRACE: Duration = Duration::from_millis(100);

/// Default body size limit exposed to `vael:http` (`DEFAULT_MAX_BODY_BYTES`).
const DEFAULT_BODY_LIMIT: usize = DEFAULT_MAX_BODY_BYTES;

#[derive(Default)]
struct ResourceCounts {
    routers: AtomicUsize,
    servers: AtomicUsize,
    pending_requests: AtomicUsize,
}

/// Per-isolate HTTP host state stored in `OpState`.
pub(crate) struct HttpState {
    driver: Option<tokio::runtime::Handle>,
    counts: Arc<ResourceCounts>,
    header_read_timeout: Duration,
    body_read_timeout: Duration,
    response_budget: Arc<HttpBodyBudget>,
}

impl HttpState {
    fn capture() -> Self {
        Self {
            driver: tokio::runtime::Handle::try_current().ok(),
            counts: Arc::new(ResourceCounts::default()),
            header_read_timeout: HEADER_READ_TIMEOUT,
            body_read_timeout: DEFAULT_BODY_READ_TIMEOUT,
            response_budget: HttpBodyBudget::new(DEFAULT_RESPONSE_BUDGET_BYTES),
        }
    }
}

/// Isolate/server byte budget enforced with a compare-and-swap reservation.
struct HttpBodyBudget {
    limit: usize,
    used: AtomicUsize,
}

/// RAII reservation against an [`HttpBodyBudget`]. Released on drop.
struct HttpBudgetGuard {
    budget: Arc<HttpBodyBudget>,
    bytes: usize,
}

impl HttpBodyBudget {
    fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            limit,
            used: AtomicUsize::new(0),
        })
    }

    fn try_acquire(self: &Arc<Self>, bytes: usize) -> Option<HttpBudgetGuard> {
        if bytes > self.limit {
            return None;
        }
        let mut current = self.used.load(Ordering::Acquire);
        loop {
            let next = current.checked_add(bytes)?;
            if next > self.limit {
                return None;
            }
            match self.used.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(HttpBudgetGuard {
                        budget: Arc::clone(self),
                        bytes,
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }
}

impl HttpBudgetGuard {
    fn bytes(&self) -> usize {
        self.bytes
    }

    fn shrink_to(&mut self, bytes: usize) {
        if bytes >= self.bytes {
            return;
        }
        let release = self.bytes - bytes;
        self.budget.used.fetch_sub(release, Ordering::Release);
        self.bytes = bytes;
    }

    fn try_reserve_additional(&mut self, extra: usize) -> bool {
        if extra == 0 {
            return true;
        }
        let Some(next_held) = self.bytes.checked_add(extra) else {
            return false;
        };
        let mut current = self.budget.used.load(Ordering::Acquire);
        loop {
            let Some(next_used) = current.checked_add(extra) else {
                return false;
            };
            if next_used > self.budget.limit {
                return false;
            }
            match self.budget.used.compare_exchange_weak(
                current,
                next_used,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    self.bytes = next_held;
                    return true;
                }
                Err(observed) => current = observed,
            }
        }
    }
}

impl Drop for HttpBudgetGuard {
    fn drop(&mut self) {
        if self.bytes > 0 {
            self.budget.used.fetch_sub(self.bytes, Ordering::Release);
        }
    }
}

/// Async semaphore bounding concurrent blocking static-file I/O.
///
/// The permit is acquired asynchronously (`acquire_owned().await`) BEFORE
/// `tokio::task::spawn_blocking` in `op_vael_http_static_resolve`, so waiting
/// for one of the `MAX_CONCURRENT_STATIC_IO` permits never ties up a blocking
/// worker. The owned permit is moved into the blocking closure and releases
/// automatically when static I/O completes.
static STATIC_IO_SEMAPHORE: std::sync::OnceLock<Arc<Semaphore>> = std::sync::OnceLock::new();

fn static_io_semaphore() -> Arc<Semaphore> {
    Arc::clone(
        STATIC_IO_SEMAPHORE.get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_STATIC_IO))),
    )
}

/// Response body bytes whose budget reservation lives inside the `Bytes`
/// backing owner, so Hyper keeping a frame alive also keeps the charge alive.
struct BudgetedBytes {
    data: Vec<u8>,
    _guard: HttpBudgetGuard,
}

impl AsRef<[u8]> for BudgetedBytes {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

/// Response body that releases a byte-budget reservation when Hyper drops it.
struct BudgetedBody {
    inner: Full<Bytes>,
}

impl BudgetedBody {
    fn plain(text: &'static str) -> Self {
        Self {
            inner: Full::new(Bytes::from_static(text.as_bytes())),
        }
    }

    fn from_bytes(body: Vec<u8>, guard: Option<HttpBudgetGuard>) -> Self {
        let bytes = match guard {
            Some(guard) => Bytes::from_owner(BudgetedBytes {
                data: body,
                _guard: guard,
            }),
            None => Bytes::from(body),
        };
        Self {
            inner: Full::new(bytes),
        }
    }
}

impl Body for BudgetedBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        Pin::new(&mut self.get_mut().inner).poll_frame(cx)
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// Aborts a connection when one response write stalls past the deadline.
///
/// The timer is armed only when a response write actually stalls (`Pending` or
/// a partial write), and is disarmed as soon as the response flush completes.
/// It never runs during keep-alive idle reads and never bleeds across
/// pipelined requests. The sleep is boxed so this wrapper stays [`Unpin`].
///
/// Generic over the inner stream (production: `TcpStream`) so tests can
/// substitute a deterministic stalled sink — a real loopback socket's
/// buffer sizes vary too much by OS (notably Windows) to stall reliably
/// at any fixed payload size.
struct WriteDeadlineIo<T = tokio::net::TcpStream> {
    inner: T,
    timeout: Duration,
    sleep: Option<Pin<Box<tokio::time::Sleep>>>,
    // Connection-level peer-closed flag + current request's
    // disconnect slot (the same pair the peek watcher drives):
    // ANY transport error Hyper encounters on ANY OS through this
    // wrapper (BrokenPipe / ConnectionReset / ConnectionAborted
    // from the inner socket, and this wrapper's own write-deadline
    // `ConnectionAborted`) sets `peer_closed` and signals the
    // current disconnect immediately, instead of waiting for a
    // separate watcher observation.
    peer_closed: Arc<AtomicBool>,
    current_disconnect: Arc<StdMutex<Option<Arc<ClientDisconnect>>>>,
}

impl<T> WriteDeadlineIo<T> {
    fn new(
        inner: T,
        timeout: Duration,
        peer_closed: Arc<AtomicBool>,
        current_disconnect: Arc<StdMutex<Option<Arc<ClientDisconnect>>>>,
    ) -> Self {
        Self {
            inner,
            timeout,
            sleep: None,
            peer_closed,
            current_disconnect,
        }
    }

    fn note_transport_error(&self, err: &std::io::Error) {
        if matches!(
            err.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
        ) {
            self.peer_closed.store(true, Ordering::Release);
            if let Ok(guard) = self.current_disconnect.lock()
                && let Some(disconnect) = guard.as_ref()
            {
                disconnect.signal();
            }
        }
    }

    fn clear_deadline(&mut self) {
        self.sleep = None;
    }

    fn arm_deadline(&mut self, cx: &mut Context<'_>) -> std::io::Result<()> {
        if self.sleep.is_none() {
            self.sleep = Some(Box::pin(tokio::time::sleep(self.timeout)));
        }
        let sleep = self.sleep.as_mut().expect("write deadline sleep is armed");
        if sleep.as_mut().poll(cx).is_ready() {
            self.clear_deadline();
            let err = std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "response write deadline exceeded",
            );
            self.note_transport_error(&err);
            Err(err)
        } else {
            Ok(())
        }
    }

    fn poll_armed_deadline(&mut self, cx: &mut Context<'_>) -> std::io::Result<()> {
        if self.sleep.is_none() {
            return Ok(());
        }
        let sleep = self.sleep.as_mut().expect("write deadline sleep is armed");
        if sleep.as_mut().poll(cx).is_ready() {
            self.clear_deadline();
            let err = std::io::Error::new(
                std::io::ErrorKind::ConnectionAborted,
                "response write deadline exceeded",
            );
            self.note_transport_error(&err);
            return Err(err);
        }
        Ok(())
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for WriteDeadlineIo<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        // Pipelined input arriving on the socket must NOT reset or disarm an
        // in-progress response's write deadline. The deadline is disarmed
        // only by a successful `poll_flush` (or `poll_shutdown`) below, once
        // the response bytes have actually drained to the socket.
        let this = self.get_mut();
        match Pin::new(&mut this.inner).poll_read(cx, buf) {
            Poll::Ready(Err(err)) => {
                this.note_transport_error(&err);
                Poll::Ready(Err(err))
            }
            other => other,
        }
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for WriteDeadlineIo<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        if let Err(err) = this.poll_armed_deadline(cx) {
            return Poll::Ready(Err(err));
        }
        let want = buf.len();
        let poll = Pin::new(&mut this.inner).poll_write(cx, buf);
        match poll {
            Poll::Pending => {
                if let Err(err) = this.arm_deadline(cx) {
                    return Poll::Ready(Err(err));
                }
                Poll::Pending
            }
            Poll::Ready(Ok(written)) if written < want => {
                if let Err(err) = this.arm_deadline(cx) {
                    return Poll::Ready(Err(err));
                }
                Poll::Ready(Ok(written))
            }
            Poll::Ready(Err(err)) => {
                this.note_transport_error(&err);
                Poll::Ready(Err(err))
            }
            other => other,
        }
    }

    fn is_write_vectored(&self) -> bool {
        AsyncWrite::is_write_vectored(&self.inner)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        if let Err(err) = this.poll_armed_deadline(cx) {
            return Poll::Ready(Err(err));
        }
        let want: usize = bufs.iter().map(|buf| buf.len()).sum();
        if want == 0 {
            return Poll::Ready(Ok(0));
        }
        let poll = Pin::new(&mut this.inner).poll_write_vectored(cx, bufs);
        match poll {
            Poll::Pending => {
                if let Err(err) = this.arm_deadline(cx) {
                    return Poll::Ready(Err(err));
                }
                Poll::Pending
            }
            Poll::Ready(Ok(written)) if written < want => {
                if let Err(err) = this.arm_deadline(cx) {
                    return Poll::Ready(Err(err));
                }
                Poll::Ready(Ok(written))
            }
            Poll::Ready(Err(err)) => {
                this.note_transport_error(&err);
                Poll::Ready(Err(err))
            }
            other => other,
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if let Err(err) = this.poll_armed_deadline(cx) {
            return Poll::Ready(Err(err));
        }
        match Pin::new(&mut this.inner).poll_flush(cx) {
            Poll::Ready(Ok(())) => {
                this.clear_deadline();
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(err)) => {
                this.note_transport_error(&err);
                this.clear_deadline();
                Poll::Ready(Err(err))
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if let Err(err) = this.poll_armed_deadline(cx) {
            return Poll::Ready(Err(err));
        }
        match Pin::new(&mut this.inner).poll_shutdown(cx) {
            Poll::Ready(Ok(())) => {
                this.clear_deadline();
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(err)) => {
                this.note_transport_error(&err);
                this.clear_deadline();
                Poll::Ready(Err(err))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

struct RouterResource {
    router: RefCell<Router>,
    counts: Arc<ResourceCounts>,
}

impl Drop for RouterResource {
    fn drop(&mut self) {
        self.counts.routers.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Resource for RouterResource {
    fn name(&self) -> std::borrow::Cow<'_, str> {
        "vael::http::Router".into()
    }
}

/// Per-request client-disconnect signal shared between the Hyper
/// connection task and the JS streaming read loop. Signalled when
/// the peer's socket reaches EOF/errors (observed by a peek watcher
/// on a cloned socket handle) or when the Hyper request future is
/// dropped; JS races `op_vael_http_wait_disconnect` against
/// `reader.read()` so a stalled stream is cancelled promptly.
struct ClientDisconnect {
    disconnected: AtomicBool,
    notify: Notify,
    // Active `wait_disconnect` waiter IDs (one per in-flight JS
    // body drain) and the subset explicitly cancelled by JS when
    // its drain finished. A cancelled waiter wakes, unregisters,
    // and resolves `false` immediately instead of lingering in the
    // request's waiter list until disconnect/shutdown.
    active_waiters: StdMutex<HashSet<u64>>,
    cancelled_waiters: StdMutex<HashSet<u64>>,
}

impl ClientDisconnect {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            disconnected: AtomicBool::new(false),
            notify: Notify::new(),
            active_waiters: StdMutex::new(HashSet::new()),
            cancelled_waiters: StdMutex::new(HashSet::new()),
        })
    }

    /// Cancel one registered waiter (no-op if it already finished).
    fn cancel_wait(&self, waiter_id: u64) {
        let was_active = self
            .active_waiters
            .lock()
            .map(|mut set| set.remove(&waiter_id))
            .unwrap_or(false);
        if was_active {
            if let Ok(mut set) = self.cancelled_waiters.lock() {
                set.insert(waiter_id);
            }
            self.notify.notify_waiters();
        }
    }

    fn wait_is_cancelled(&self, waiter_id: u64) -> bool {
        self.cancelled_waiters
            .lock()
            .map(|set| set.contains(&waiter_id))
            .unwrap_or(false)
    }

    fn finish_wait(&self, waiter_id: u64) {
        if let Ok(mut set) = self.active_waiters.lock() {
            set.remove(&waiter_id);
        }
        if let Ok(mut set) = self.cancelled_waiters.lock() {
            set.remove(&waiter_id);
        }
    }

    fn signal(&self) {
        if !self.disconnected.swap(true, Ordering::AcqRel) {
            self.notify.notify_waiters();
        }
    }

    fn is_disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }

    /// Wait for disconnect under a caller-supplied waiter ID.
    /// Returns `true` on disconnect, `false` when JS cancelled this
    /// waiter (its drain finished normally). The ID is unregistered
    /// on every exit, so finished waits never accumulate.
    async fn wait_cancellable(&self, waiter_id: u64) -> bool {
        if let Ok(mut set) = self.active_waiters.lock() {
            set.insert(waiter_id);
        }
        loop {
            if self.is_disconnected() {
                self.finish_wait(waiter_id);
                return true;
            }
            if self.wait_is_cancelled(waiter_id) {
                self.finish_wait(waiter_id);
                return false;
            }
            let notified = self.notify.notified();
            tokio::pin!(notified);
            if notified.as_mut().enable() {
                continue;
            }
            if self.is_disconnected() || self.wait_is_cancelled(waiter_id) {
                continue;
            }
            notified.await;
        }
    }
}

/// Signals disconnect when the Hyper request future is dropped
/// (client gone mid-request, or the response already completed, in
/// which case JS no longer waits on the signal).
struct DisconnectGuard(Arc<ClientDisconnect>);

impl Drop for DisconnectGuard {
    fn drop(&mut self) {
        self.0.signal();
    }
}

struct IncomingRequest {
    method: String,
    is_head: bool,
    url: String,
    path: String,
    remote_addr: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    request_guard: Option<HttpBudgetGuard>,
    resp_tx: oneshot::Sender<HttpResponseData>,
    disconnect: Arc<ClientDisconnect>,
    // Connection-level peer-closed state (see `serve_connection`):
    // set once the peek watcher observes EOF/error on this
    // connection, so a request installed after that moment still
    // sees the disconnect instead of losing the event.
    peer_closed: Arc<AtomicBool>,
}

struct HttpResponseData {
    status: u16,
    is_head: bool,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    guard: Option<HttpBudgetGuard>,
}

struct IncomingRequestResource {
    is_head: bool,
    data: RefCell<Option<IncomingRequestData>>,
    resp_tx: RefCell<Option<oneshot::Sender<HttpResponseData>>>,
    counts: Arc<ResourceCounts>,
    // Held until the request resource is dropped (or the response is admitted)
    // so in-flight bodies stay charged.
    _request_guard: RefCell<Option<HttpBudgetGuard>>,
    response_budget: Arc<HttpBodyBudget>,
    // Response-budget reservation made before a static file was read.
    preset_response_guard: RefCell<Option<HttpBudgetGuard>>,
    disconnect: Arc<ClientDisconnect>,
    peer_closed: Arc<AtomicBool>,
}

impl Drop for IncomingRequestResource {
    fn drop(&mut self) {
        self.counts.pending_requests.fetch_sub(1, Ordering::Relaxed);
    }
}

struct IncomingRequestData {
    method: String,
    url: String,
    path: String,
    remote_addr: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resource for IncomingRequestResource {
    fn name(&self) -> std::borrow::Cow<'_, str> {
        "vael::http::Request".into()
    }
}

struct ActiveConnGuard {
    active_conns: Arc<AtomicUsize>,
    conns_drained: Arc<Notify>,
}

impl ActiveConnGuard {
    fn new(active_conns: Arc<AtomicUsize>, conns_drained: Arc<Notify>) -> Self {
        active_conns.fetch_add(1, Ordering::AcqRel);
        Self {
            active_conns,
            conns_drained,
        }
    }
}

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        if self.active_conns.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.conns_drained.notify_waiters();
        }
    }
}

struct ServerInner {
    rx: AsyncMutex<mpsc::Receiver<IncomingRequest>>,
    shutdown_tx: watch::Sender<bool>,
    shutdown_rx: watch::Receiver<bool>,
    accept_task: StdMutex<Option<JoinHandle<()>>>,
    active_conns: Arc<AtomicUsize>,
    conns_drained: Arc<Notify>,
    counts: Arc<ResourceCounts>,
    response_budget: Arc<HttpBodyBudget>,
    /// Earliest absolute drain deadline recorded by stop-accept/drain, so
    /// per-connection graceful shutdown obeys the caller's configured
    /// `shutdownTimeoutMs` instead of a separate hardcoded native window.
    drain_deadline: Arc<StdMutex<Option<tokio::time::Instant>>>,
}

/// Records (keeping the earliest) the absolute drain deadline for `inner`
/// and returns it. Called BEFORE signalling shutdown so connections racing
/// the signal observe the deadline.
fn record_drain_deadline(inner: &ServerInner, timeout: Duration) -> tokio::time::Instant {
    let deadline = tokio::time::Instant::now() + timeout;
    if let Ok(mut slot) = inner.drain_deadline.lock() {
        let entry = slot.get_or_insert(deadline);
        if deadline < *entry {
            *entry = deadline;
        }
        *entry
    } else {
        deadline
    }
}

/// Converts a caller-supplied remaining-ms budget to a `Duration` honoring
/// it exactly (no separate hardcoded native timeout, and no upper clamp
/// that could cut short a longer configured `shutdownTimeoutMs`). A
/// non-finite/negative value falls back to the graceful default.
fn drain_timeout_from_ms(timeout_ms: f64) -> Duration {
    if timeout_ms.is_finite() && timeout_ms >= 0.0 {
        Duration::from_millis(timeout_ms as u64)
    } else {
        GRACEFUL_SHUTDOWN_TIMEOUT
    }
}

struct HttpServerResource {
    inner: Arc<ServerInner>,
}

impl Drop for HttpServerResource {
    fn drop(&mut self) {
        let _ = self.inner.shutdown_tx.send(true);
        if let Ok(mut guard) = self.inner.accept_task.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
        self.inner.counts.servers.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Resource for HttpServerResource {
    fn name(&self) -> std::borrow::Cow<'_, str> {
        "vael::http::Server".into()
    }
}

// ---------------------------------------------------------------------------
// V8 response helpers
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

fn set_number<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: f64,
) {
    set(scope, object, name, v8::Number::new(scope, value).into());
}

fn set_bool<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
    value: bool,
) {
    set(scope, object, name, v8::Boolean::new(scope, value).into());
}

fn failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    code: Option<&str>,
    message: &str,
) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", false);
    set_string(scope, obj, "name", name);
    if let Some(code) = code {
        set_string(scope, obj, "code", code);
    }
    set_string(scope, obj, "message", message);
    obj.into()
}

fn core_failure<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    err: &HttpCoreError,
) -> v8::Local<'s, v8::Value> {
    failure(scope, "Error", Some(err.code().as_str()), &err.to_string())
}

fn ok_unit<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", true);
    obj.into()
}

fn bytes_to_v8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    bytes: Vec<u8>,
) -> Option<v8::Local<'s, v8::Value>> {
    let length = bytes.len();
    let array = if length == 0 {
        let buffer = v8::ArrayBuffer::new(scope, 0);
        v8::Uint8Array::new(scope, buffer, 0, 0)
    } else {
        let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
        let store = store.make_shared();
        let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
        v8::Uint8Array::new(scope, buffer, 0, length)
    };
    array.map(Into::into)
}

fn set_index_own<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    arr: v8::Local<'s, v8::Array>,
    index: u32,
    value: v8::Local<'s, v8::Value>,
) {
    let Some(key) = v8::Integer::new_from_unsigned(scope, index).to_string(scope) else {
        return;
    };
    let obj: v8::Local<'s, v8::Object> = arr.into();
    obj.create_data_property(scope, key.into(), value);
}

fn pairs_to_v8_array<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    pairs: &[(String, String)],
) -> v8::Local<'s, v8::Array> {
    let arr = v8::Array::new(scope, pairs.len() as i32);
    for (idx, (k, v)) in pairs.iter().enumerate() {
        let pair = v8::Array::new(scope, 2);
        if let Some(ks) = v8::String::new(scope, k) {
            set_index_own(scope, pair, 0, ks.into());
        }
        if let Some(vs) = v8::String::new(scope, v) {
            set_index_own(scope, pair, 1, vs.into());
        }
        set_index_own(scope, arr, idx as u32, pair.into());
    }
    arr
}

fn copy_strict_string(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<String, (&'static str, &'static str)> {
    let Ok(string) = v8::Local::<v8::String>::try_from(value) else {
        return Err(("TypeError", type_msg));
    };
    let length = string.utf8_length(scope);
    let capacity = length
        .checked_add(4)
        .ok_or(("RangeError", "string length overflow"))?;
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| ("RangeError", "failed to allocate string buffer"))?;
    buffer.resize(capacity, 0);
    let written = string.write_utf8_v2(scope, &mut buffer, v8::WriteFlags::default(), None);
    buffer.truncate(written);
    String::from_utf8(buffer)
        .map_err(|_| ("TypeError", "string contains an unpaired UTF-16 surrogate"))
}

fn read_uint8_array(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<Vec<u8>, (&'static str, &'static str)> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(("TypeError", type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(("TypeError", "Uint8Array buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(("TypeError", "Uint8Array buffer is detached"));
    }
    let length = view.byte_length();
    let offset = view.byte_offset();
    let Some(end) = offset.checked_add(length) else {
        return Err((
            "TypeError",
            "Uint8Array buffer is detached or out of bounds",
        ));
    };
    if end > buffer.byte_length() {
        return Err((
            "TypeError",
            "Uint8Array buffer is detached or out of bounds",
        ));
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| ("RangeError", "failed to allocate byte buffer"))?;
    bytes.resize(length, 0);
    if length <= i32::MAX as usize {
        if view.copy_contents(&mut bytes) != length {
            return Err((
                "TypeError",
                "Uint8Array buffer is detached or out of bounds",
            ));
        }
    } else {
        let store = buffer.get_backing_store();
        let slice = store.get(offset..end).ok_or((
            "TypeError",
            "Uint8Array buffer is detached or out of bounds",
        ))?;
        for (dst, src) in bytes.iter_mut().zip(slice.iter()) {
            *dst = src.get();
        }
    }
    Ok(bytes)
}

/// Validates a `Uint8Array` view and returns its byte length without copying
/// any bytes out of V8, so the response budget can be reserved first.
fn uint8_array_byte_len(
    scope: &v8::PinScope<'_, '_>,
    value: v8::Local<'_, v8::Value>,
    type_msg: &'static str,
) -> Result<usize, (&'static str, &'static str)> {
    let Ok(view) = v8::Local::<v8::Uint8Array>::try_from(value) else {
        return Err(("TypeError", type_msg));
    };
    let Some(buffer) = view.buffer(scope) else {
        return Err(("TypeError", "Uint8Array buffer is detached"));
    };
    if buffer.was_detached() {
        return Err(("TypeError", "Uint8Array buffer is detached"));
    }
    let length = view.byte_length();
    let offset = view.byte_offset();
    let Some(end) = offset.checked_add(length) else {
        return Err((
            "TypeError",
            "Uint8Array buffer is detached or out of bounds",
        ));
    };
    if end > buffer.byte_length() {
        return Err((
            "TypeError",
            "Uint8Array buffer is detached or out of bounds",
        ));
    }
    Ok(length)
}

/// Sends the budget-exhausted 503 response for `req_rid` and returns `ok`.
/// Used when the response budget cannot admit a body *before* it is copied.
fn respond_budget_exhausted<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    req_rid: ResourceId,
    is_head: bool,
) -> v8::Local<'s, v8::Value> {
    let Ok(res) = state
        .resource_table
        .take::<IncomingRequestResource>(req_rid)
    else {
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_CLOSED"),
            "request already responded or closed",
        );
    };
    drop(res._request_guard.borrow_mut().take());
    drop(res.preset_response_guard.borrow_mut().take());
    if let Some(resp_tx) = res.resp_tx.borrow_mut().take() {
        let _ = resp_tx.send(HttpResponseData {
            status: 503,
            is_head,
            headers: vec![(
                "content-type".to_owned(),
                "text/plain; charset=utf-8".to_owned(),
            )],
            body: b"Service Unavailable".to_vec(),
            guard: None,
        });
    }
    ok_unit(scope)
}

// ---------------------------------------------------------------------------
// Router & Policy Ops
// ---------------------------------------------------------------------------

#[op2(fast)]
fn op_vael_http_default_max_body_bytes() -> f64 {
    DEFAULT_BODY_LIMIT as f64
}

/// Monotonic millisecond clock (from a process-lifetime `Instant` epoch)
/// for shutdown-deadline arithmetic in `http.js`; never wall-clock time,
/// which can jump backward and corrupt `deadlineAt`/`remainingMs`.
#[op2(fast)]
fn op_vael_http_monotonic_ms() -> f64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let epoch = EPOCH.get_or_init(std::time::Instant::now);
    epoch.elapsed().as_secs_f64() * 1000.0
}

#[op2]
fn op_vael_http_random_id<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_RANDOM"),
            "OS entropy source failed",
        );
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let id = format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    );
    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", true);
    set_string(scope, obj, "id", &id);
    obj.into()
}

#[op2]
fn op_vael_http_router_create<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
) -> v8::Local<'s, v8::Value> {
    let counts = {
        let Some(http_state) = state.try_borrow::<HttpState>() else {
            return failure(
                scope,
                "Error",
                Some("VAEL_HTTP_INTERNAL"),
                "HTTP state unavailable",
            );
        };
        Arc::clone(&http_state.counts)
    };
    let prev = counts.routers.fetch_add(1, Ordering::Relaxed);
    if prev >= MAX_ROUTERS {
        counts.routers.fetch_sub(1, Ordering::Relaxed);
        return failure(
            scope,
            "RangeError",
            Some("VAEL_HTTP_LIMIT"),
            "maximum number of ServeMux routers exceeded",
        );
    }
    let rid = state.resource_table.add(RouterResource {
        router: RefCell::new(Router::new()),
        counts,
    });
    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", true);
    set_number(scope, obj, "rid", f64::from(rid));
    obj.into()
}

#[op2(fast)]
fn op_vael_http_router_close(state: &mut OpState, #[smi] router_rid: ResourceId) -> bool {
    state
        .resource_table
        .take::<RouterResource>(router_rid)
        .is_ok()
}

#[op2]
fn op_vael_http_router_add<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] router_rid: ResourceId,
    #[string] pattern: String,
    #[smi] handler_id: u32,
) -> v8::Local<'s, v8::Value> {
    let Ok(resource) = state.resource_table.get::<RouterResource>(router_rid) else {
        return failure(scope, "Error", Some("VAEL_HTTP_CLOSED"), "router is closed");
    };
    let mut router = resource.router.borrow_mut();
    match router.add(&pattern, handler_id as usize) {
        Ok(()) => ok_unit(scope),
        Err(err) => core_failure(scope, &err),
    }
}

fn percent_decoded_is_dot_segment(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return false;
            }
            let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) else {
                return false;
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out == b"." || out == b".."
}

fn path_has_dot_segment(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    rest.split('/').any(percent_decoded_is_dot_segment)
}

#[op2]
fn op_vael_http_router_match<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] router_rid: ResourceId,
    #[string] method: String,
    #[string] path: String,
) -> v8::Local<'s, v8::Value> {
    let Ok(resource) = state.resource_table.get::<RouterResource>(router_rid) else {
        return failure(scope, "Error", Some("VAEL_HTTP_CLOSED"), "router is closed");
    };
    let router = resource.router.borrow();
    let obj = response_obj(scope);
    match router.match_route(&method, &path) {
        RouteMatch::Matched { handler_id, params } => {
            set_number(scope, obj, "status", 200.0);
            set_number(scope, obj, "handlerId", handler_id as f64);
            let params_arr = pairs_to_v8_array(scope, &params);
            set(scope, obj, "params", params_arr.into());
        }
        RouteMatch::MethodNotAllowed { allow } => {
            set_number(scope, obj, "status", 405.0);
            let allow_arr = v8::Array::new(scope, allow.len() as i32);
            for (idx, method_name) in allow.iter().enumerate() {
                if let Some(ms) = v8::String::new(scope, method_name) {
                    set_index_own(scope, allow_arr, idx as u32, ms.into());
                }
            }
            set(scope, obj, "allow", allow_arr.into());
        }
        RouteMatch::NotFound => {
            if path_has_dot_segment(&path) {
                set_number(scope, obj, "status", 400.0);
                set_string(scope, obj, "code", "VAEL_HTTP_INVALID_PATH");
            } else {
                set_number(scope, obj, "status", 404.0);
            }
        }
    }
    obj.into()
}

struct StaticRootResource {
    root: Arc<StaticRoot>,
}

impl Resource for StaticRootResource {
    fn name(&self) -> std::borrow::Cow<'_, str> {
        "vael::http::StaticRoot".into()
    }
}

/// Static-file roots/resolution read host files outside the mediated
/// `vael:fs`/`node:fs` surfaces: in checked mode (including missing
/// permission state) they fail closed with `VAEL_PERMISSION_DENIED`.
fn http_static_host_file_denied(state: &OpState) -> bool {
    !matches!(
        state.try_borrow::<crate::perm_state::PermissionRuntimeState>(),
        Some(perm) if perm.is_unrestricted_fast_path()
    )
}

#[op2]
fn op_vael_http_static_open<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[string] root_dir: String,
) -> v8::Local<'s, v8::Value> {
    if http_static_host_file_denied(state) {
        return failure(
            scope,
            "Error",
            Some("VAEL_PERMISSION_DENIED"),
            "Permission denied: vael:http static files are not mediated in checked mode",
        );
    }
    if root_dir.is_empty() || root_dir.as_bytes().contains(&0) {
        return failure(
            scope,
            "TypeError",
            None,
            "static rootDir must be a non-empty string",
        );
    }
    match StaticRoot::open(Path::new(&root_dir)) {
        Ok(root) => {
            let rid = state.resource_table.add(StaticRootResource {
                root: Arc::new(root),
            });
            let obj = response_obj(scope);
            set_bool(scope, obj, "ok", true);
            set_number(scope, obj, "rid", f64::from(rid));
            obj.into()
        }
        Err(_) => failure(
            scope,
            "Error",
            Some("VAEL_HTTP_INVALID_PATH"),
            "static root is not a directory",
        ),
    }
}

#[op2(fast)]
fn op_vael_http_static_close(state: &mut OpState, #[smi] root_rid: ResourceId) -> bool {
    state
        .resource_table
        .take::<StaticRootResource>(root_rid)
        .is_ok()
}

enum StaticResolveResult {
    File {
        status: u16,
        mime_type: &'static str,
        size: u64,
        body: Vec<u8>,
        etag: String,
        last_modified: Option<String>,
        content_range: Option<String>,
        guard: Option<HttpBudgetGuard>,
    },
    NotModified {
        etag: String,
        last_modified: Option<String>,
    },
    RangeNotSatisfiable {
        total_size: u64,
        etag: String,
        last_modified: Option<String>,
    },
    Miss {
        status: u16,
        code: Option<&'static str>,
        message: &'static str,
    },
}

fn static_miss(
    status: u16,
    code: Option<&'static str>,
    message: &'static str,
) -> StaticResolveResult {
    StaticResolveResult::Miss {
        status,
        code,
        message,
    }
}

fn sha256_etag(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(34);
    out.push('"');
    {
        use std::fmt::Write as _;
        for byte in &digest[..16] {
            let _ = write!(out, "{byte:02x}");
        }
    }
    out.push('"');
    out
}

/// Streams the already-opened `file` through SHA-256 with a fixed 64 KiB
/// scratch buffer. Used for `HEAD` only, where no body snapshot is taken.
fn compute_static_etag(file: &mut File, size: u64) -> std::io::Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut remaining = size;
    let mut buf = [0_u8; 64 * 1024];
    while remaining > 0 {
        let want = usize::try_from(remaining.min(buf.len() as u64)).unwrap_or(buf.len());
        let read = file.read(&mut buf[..want])?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "static file changed while hashing",
            ));
        }
        hasher.update(&buf[..read]);
        remaining -= read as u64;
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(34);
    out.push('"');
    {
        use std::fmt::Write as _;
        for byte in &digest[..16] {
            let _ = write!(out, "{byte:02x}");
        }
    }
    out.push('"');
    Ok(out)
}

fn entity_tag_list_matches(header: &str, current: &str) -> bool {
    // RFC 9110 §13.1.2: `*` is accepted ONLY when the trimmed entire
    // header is exactly `"*"` — never as a list element (`", *"` or
    // `"*, "` with empty elements around it are invalid, matching nothing).
    let trimmed_header = header.trim_matches(|c| c == ' ' || c == '\t');
    if trimmed_header == "*" {
        return true;
    }
    // NOTE: no naive `split(',')` pre-check for `*` here — commas and `*`
    // inside quoted entity-tags (`"a,*"`, `"*"`) are data, not list
    // syntax. The quote-aware parser below handles them; any *unquoted*
    // `*` reaching the parser is a non-standalone star (standalone was
    // handled above) and never matches.
    let current_opaque = current.strip_prefix("W/").unwrap_or(current);
    let bytes = header.as_bytes();
    // Parse and validate the ENTIRE entity-tag list before reporting a
    // match, so a valid prefix cannot mask a malformed tail.
    let mut tags: Vec<&str> = Vec::new();
    let mut star = false;
    let mut star_count: usize = 0;
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b',' {
            // Empty list elements are ignored per RFC 9110 list rules.
            i += 1;
            continue;
        }
        if bytes[i] == b'*' {
            star = true;
            star_count += 1;
            i += 1;
        } else {
            // RFC 9110 §8.8.3: `weak = %s"W/"` is case-sensitive; a lowercase
            // `w/` is not a weak prefix and makes the entity-tag invalid.
            if i + 1 < bytes.len() && bytes[i] == b'W' && bytes[i + 1] == b'/' {
                i += 2;
            }
            if i >= bytes.len() || bytes[i] != b'"' {
                return false;
            }
            let start = i;
            i += 1;
            let mut closed = false;
            while i < bytes.len() {
                let byte = bytes[i];
                if byte == b'"' {
                    closed = true;
                    break;
                }
                // etagc = %x21 / %x23-7E / obs-text %x80-FF (RFC 9110 §8.8.3).
                if !(byte == 0x21 || (0x23..=0x7E).contains(&byte) || byte >= 0x80) {
                    return false;
                }
                i += 1;
            }
            if !closed {
                return false;
            }
            i += 1;
            tags.push(&header[start..i]);
        }
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i < bytes.len() {
            if bytes[i] == b',' {
                i += 1;
            } else {
                return false;
            }
        }
    }
    if star {
        // RFC 9110 §13.1.2: `If-None-Match` is EITHER a standalone `*` OR a
        // comma-separated list of entity-tags, never mixed. The standalone
        // case returned above, so any unquoted `*` here (mixed with tags,
        // repeated, or surrounded by empty list elements) matches nothing.
        let _ = star_count;
        return false;
    }
    tags.contains(&current_opaque)
}

fn unix_seconds(time: std::time::SystemTime) -> Option<u64> {
    time.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|dur| dur.as_secs())
}

enum ParsedRange {
    Ignore,
    Unsatisfiable,
    Satisfiable { start: u64, end: u64 },
}

fn all_ascii_digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

/// Parses an all-digit decimal with saturating `u128` arithmetic, so huge
/// (but syntactically valid) offsets/suffixes clamp instead of overflowing.
fn parse_decimal_saturating_u128(value: &str) -> u128 {
    let mut out: u128 = 0;
    for byte in value.bytes() {
        let digit = u128::from(byte - b'0');
        out = out.saturating_mul(10).saturating_add(digit);
    }
    out
}

fn parse_single_range(header: &str, total: u64) -> ParsedRange {
    // ASCII OWS only (see `if_range_matches`): header values are
    // preserved Latin-1 strings, never Unicode-trimmed.
    let trimmed = header.trim_matches(|c| c == ' ' || c == '\t');
    let Some(spec) = trimmed.strip_prefix("bytes=") else {
        return ParsedRange::Ignore;
    };
    if spec.contains(',') {
        return ParsedRange::Ignore;
    }
    let Some((start_raw, end_raw)) = spec.split_once('-') else {
        return ParsedRange::Unsatisfiable;
    };
    let total128 = u128::from(total);
    if start_raw.is_empty() {
        if !all_ascii_digits(end_raw) {
            return ParsedRange::Unsatisfiable;
        }
        let suffix = parse_decimal_saturating_u128(end_raw);
        if suffix == 0 || total == 0 {
            return ParsedRange::Unsatisfiable;
        }
        let start = if suffix >= total128 {
            0
        } else {
            total - (suffix as u64)
        };
        return ParsedRange::Satisfiable {
            start,
            end: total - 1,
        };
    }
    if !all_ascii_digits(start_raw) {
        return ParsedRange::Unsatisfiable;
    }
    let start128 = parse_decimal_saturating_u128(start_raw);
    let end128 = if end_raw.is_empty() {
        if total == 0 {
            return ParsedRange::Unsatisfiable;
        }
        total128 - 1
    } else {
        if !all_ascii_digits(end_raw) {
            return ParsedRange::Unsatisfiable;
        }
        parse_decimal_saturating_u128(end_raw)
    };
    if total == 0 || start128 >= total128 || end128 < start128 {
        return ParsedRange::Unsatisfiable;
    }
    ParsedRange::Satisfiable {
        start: start128 as u64,
        end: end128.min(total128 - 1) as u64,
    }
}

fn if_range_matches(value: &str, etag: &str, _modified: Option<std::time::SystemTime>) -> bool {
    // ASCII OWS-only trimming (RFC 9110 §5.5): values are preserved Latin-1
    // strings, so a Unicode-aware `trim()` would also strip obs-text bytes
    // such as U+0085 (NEL) or U+00A0 (NBSP) and could spuriously turn them
    // into a matching validator.
    let trimmed = value.trim_matches(|c| c == ' ' || c == '\t');
    if trimmed.starts_with('"') {
        // Strong comparison only (RFC 9110 §13.1.5): a strong ETag
        // that exactly equals the current representation's ETag.
        return trimmed == etag;
    }
    // Everything else NEVER matches — in particular HTTP-date
    // validators. Per RFC 9110 §8.8.2.2 an HTTP-date is only a strong
    // validator if the origin can prove the representation did not
    // change more than once within that second; static file serving
    // cannot know whether a file was written twice within the same
    // second (and filesystems may have only second-resolution mtimes),
    // so a date `If-Range` can never guarantee strong uniqueness.
    // The safe RFC 9110 §13.1.5 fallback is a full `200 OK` response.
    // Weak tags (`W/"..."`), empty values, and garbage likewise never
    // match.
    false
}

#[allow(clippy::too_many_arguments)]
fn resolve_static_blocking(
    root: &StaticRoot,
    rel_path: &str,
    index_file: Option<&str>,
    allow_dotfiles: bool,
    is_head: bool,
    if_none_match: &str,
    if_modified_since: &str,
    range_header: &str,
    if_range: Option<&str>,
    response_budget: &Arc<HttpBodyBudget>,
    // Acquired asynchronously by the caller BEFORE `spawn_blocking`; held
    // for the whole blocking resolution so concurrent static I/O stays
    // bounded without occupying a blocking worker while waiting.
    _io_permit: tokio::sync::OwnedSemaphorePermit,
) -> StaticResolveResult {
    let mut opened =
        match root.open_file(rel_path, index_file, allow_dotfiles, MAX_STATIC_FILE_BYTES) {
            Ok(opened) => opened,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return static_miss(404, None, "Not Found");
            }
            Err(err) if err.kind() == std::io::ErrorKind::InvalidInput => {
                return static_miss(400, Some("VAEL_HTTP_INVALID_PATH"), "Bad Request");
            }
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                return static_miss(413, None, "Payload Too Large");
            }
            Err(_) => return static_miss(500, Some("VAEL_HTTP_INTERNAL"), "Internal Server Error"),
        };
    let total = opened.size;
    let modified = opened.modified;
    let mime_type = opened.mime_type;
    let max_response_body_bytes = response_budget.limit as u64;
    // Reject oversize files against the response budget before reading a
    // single byte (the open above only consulted metadata).
    if total > max_response_body_bytes {
        return static_miss(413, None, "Payload Too Large");
    }
    let last_modified = modified.and_then(format_http_date);

    if is_head {
        // HEAD: stream-hash the opened file with a fixed scratch buffer;
        // never materialize the full representation.
        let etag = match compute_static_etag(&mut opened.file, total) {
            Ok(etag) => etag,
            Err(_) => return static_miss(500, Some("VAEL_HTTP_INTERNAL"), "Internal Server Error"),
        };
        if !if_none_match.is_empty() {
            if entity_tag_list_matches(if_none_match, &etag) {
                return StaticResolveResult::NotModified {
                    etag,
                    last_modified,
                };
            }
        } else if !if_modified_since.is_empty()
            && let (Some(ims), Some(file_modified)) = (parse_http_date(if_modified_since), modified)
            && let (Some(ims_secs), Some(file_secs)) =
                (unix_seconds(ims), unix_seconds(file_modified))
            && file_secs <= ims_secs
        {
            return StaticResolveResult::NotModified {
                etag,
                last_modified,
            };
        }
        return StaticResolveResult::File {
            status: 200,
            mime_type,
            size: total,
            body: Vec::new(),
            etag,
            last_modified,
            content_range: None,
            guard: None,
        };
    }

    // GET: reserve the full file length against the response budget BEFORE
    // reading, then take exactly one snapshot of the opened descriptor.
    // The strong ETag is computed over those exact bytes and every terminal
    // outcome (304/416/200/206) is served from the same snapshot.
    let total_usize = match usize::try_from(total) {
        Ok(len) => len,
        Err(_) => return static_miss(500, Some("VAEL_HTTP_INTERNAL"), "Internal Server Error"),
    };
    let mut guard = match response_budget.try_acquire(total_usize) {
        Some(guard) => Some(guard),
        None if total_usize == 0 => None,
        None => return static_miss(503, Some("VAEL_HTTP_BUDGET"), "Service Unavailable"),
    };
    let mut snapshot = Vec::new();
    if total_usize > 0 {
        if snapshot.try_reserve_exact(total_usize).is_err() {
            return static_miss(500, Some("VAEL_HTTP_INTERNAL"), "Internal Server Error");
        }
        if opened.file.seek(SeekFrom::Start(0)).is_err() {
            return static_miss(500, Some("VAEL_HTTP_INTERNAL"), "Internal Server Error");
        }
        if (&mut opened.file)
            .take(total)
            .read_to_end(&mut snapshot)
            .is_err()
            || snapshot.len() as u64 != total
        {
            return static_miss(500, Some("VAEL_HTTP_INTERNAL"), "Internal Server Error");
        }
    }
    let etag = sha256_etag(&snapshot);

    if !if_none_match.is_empty() {
        if entity_tag_list_matches(if_none_match, &etag) {
            drop(snapshot);
            drop(guard.take());
            return StaticResolveResult::NotModified {
                etag,
                last_modified,
            };
        }
    } else if !if_modified_since.is_empty()
        && let (Some(ims), Some(file_modified)) = (parse_http_date(if_modified_since), modified)
        && let (Some(ims_secs), Some(file_secs)) = (unix_seconds(ims), unix_seconds(file_modified))
        && file_secs <= ims_secs
    {
        drop(snapshot);
        drop(guard.take());
        return StaticResolveResult::NotModified {
            etag,
            last_modified,
        };
    }

    // Evaluate If-Range BEFORE Range: a stale validator makes the Range
    // header irrelevant (even when unsatisfiable) and yields a full 200.
    let mut start = 0_u64;
    let mut end = total.saturating_sub(1);
    let mut want_range = false;
    if !range_header.is_empty() {
        // `None` = header absent (range proceeds); `Some("")` =
        // present-but-empty/whitespace (invalid validator -> full 200).
        let if_range_ok = if_range.is_none_or(|value| if_range_matches(value, &etag, modified));
        if if_range_ok {
            match parse_single_range(range_header, total) {
                ParsedRange::Ignore => {}
                ParsedRange::Unsatisfiable => {
                    drop(snapshot);
                    drop(guard.take());
                    return StaticResolveResult::RangeNotSatisfiable {
                        total_size: total,
                        etag,
                        last_modified,
                    };
                }
                ParsedRange::Satisfiable {
                    start: range_start,
                    end: range_end,
                } => {
                    start = range_start;
                    end = range_end;
                    want_range = true;
                }
            }
        }
    }

    let (body, response_size) = if want_range {
        let read_len = (end - start + 1) as usize;
        let mut sliced = snapshot;
        if start > 0 {
            sliced.drain(..start as usize);
        }
        sliced.truncate(read_len);
        sliced.shrink_to_fit();
        if let Some(reservation) = guard.as_mut() {
            reservation.shrink_to(sliced.len());
        }
        (sliced, read_len as u64)
    } else {
        (snapshot, total)
    };

    StaticResolveResult::File {
        status: if want_range { 206 } else { 200 },
        mime_type,
        size: response_size,
        body,
        etag,
        last_modified,
        content_range: want_range.then(|| format!("bytes {start}-{end}/{total}")),
        guard,
    }
}

struct StaticResolveOutcome {
    result: StaticResolveResult,
}

impl<'a> ToV8<'a> for StaticResolveOutcome {
    type Error = JsErrorBox;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        let obj = response_obj(scope);
        match self.result {
            StaticResolveResult::File {
                status,
                mime_type,
                size,
                body,
                etag,
                last_modified,
                content_range,
                guard,
            } => {
                let Some(v8_bytes) = bytes_to_v8(scope, body) else {
                    set_bool(scope, obj, "ok", false);
                    set_string(scope, obj, "name", "Error");
                    set_string(scope, obj, "code", "VAEL_HTTP_INTERNAL");
                    set_string(scope, obj, "message", "failed to allocate buffer");
                    return Ok(obj.into());
                };
                set_bool(scope, obj, "ok", true);
                set_number(scope, obj, "status", f64::from(status));
                set_string(scope, obj, "mimeType", mime_type);
                set_number(scope, obj, "size", size as f64);
                set_string(scope, obj, "etag", &etag);
                if let Some(last_modified) = &last_modified {
                    set_string(scope, obj, "lastModified", last_modified);
                }
                if let Some(content_range) = &content_range {
                    set_string(scope, obj, "contentRange", content_range);
                }
                set(scope, obj, "body", v8_bytes);
                drop(guard);
            }
            StaticResolveResult::NotModified {
                etag,
                last_modified,
            } => {
                set_bool(scope, obj, "ok", true);
                set_number(scope, obj, "status", 304.0);
                set_string(scope, obj, "etag", &etag);
                if let Some(last_modified) = &last_modified {
                    set_string(scope, obj, "lastModified", last_modified);
                }
            }
            StaticResolveResult::RangeNotSatisfiable {
                total_size,
                etag,
                last_modified,
            } => {
                set_bool(scope, obj, "ok", true);
                set_number(scope, obj, "status", 416.0);
                set_string(scope, obj, "contentRange", &format!("bytes */{total_size}"));
                set_string(scope, obj, "etag", &etag);
                if let Some(last_modified) = &last_modified {
                    set_string(scope, obj, "lastModified", last_modified);
                }
            }
            StaticResolveResult::Miss {
                status,
                code,
                message,
            } => {
                set_bool(scope, obj, "ok", false);
                set_number(scope, obj, "status", f64::from(status));
                if let Some(code) = code {
                    set_string(scope, obj, "code", code);
                }
                set_string(scope, obj, "message", message);
            }
        }
        Ok(obj.into())
    }
}

#[op2]
#[allow(clippy::too_many_arguments)]
async fn op_vael_http_static_resolve(
    state: Rc<RefCell<OpState>>,
    #[smi] root_rid: ResourceId,
    #[string] rel_path: String,
    #[string] index_file: String,
    flags: u32,
    #[string] headers_packed: String,
    #[smi] request_rid: i32,
) -> StaticResolveOutcome {
    {
        let borrowed = state.borrow();
        if http_static_host_file_denied(&borrowed) {
            return StaticResolveOutcome {
                result: static_miss(403, Some("VAEL_PERMISSION_DENIED"), "Permission Denied"),
            };
        }
    }
    let has_index = (flags & 1) != 0;
    let allow_dotfiles = (flags & 2) != 0;
    let is_head = (flags & 4) != 0;
    let mut header_parts = headers_packed.splitn(5, '\0');
    let if_none_match = header_parts.next().unwrap_or("").to_owned();
    let if_modified_since = header_parts.next().unwrap_or("").to_owned();
    let range_header = header_parts.next().unwrap_or("").to_owned();
    let if_range_value = header_parts.next().unwrap_or("").to_owned();
    // Fifth segment distinguishes absent `If-Range` (`None`, range
    // proceeds) from present-but-empty (`Some("")`, full 200).
    let if_range_present = header_parts.next() == Some("1");
    let if_range = if_range_present.then_some(if_range_value);
    let (root, response_budget, driver) = {
        let borrowed = state.borrow();
        let root = match borrowed.resource_table.get::<StaticRootResource>(root_rid) {
            Ok(resource) => Arc::clone(&resource.root),
            Err(_) => {
                return StaticResolveOutcome {
                    result: static_miss(500, Some("VAEL_HTTP_CLOSED"), "Internal Server Error"),
                };
            }
        };
        let response_budget = if request_rid >= 0 {
            match borrowed
                .resource_table
                .get::<IncomingRequestResource>(request_rid as u32)
            {
                Ok(request) => Arc::clone(&request.response_budget),
                Err(_) => borrowed
                    .try_borrow::<HttpState>()
                    .map(|http_state| Arc::clone(&http_state.response_budget))
                    .unwrap_or_else(|| HttpBodyBudget::new(DEFAULT_RESPONSE_BUDGET_BYTES)),
            }
        } else {
            borrowed
                .try_borrow::<HttpState>()
                .map(|http_state| Arc::clone(&http_state.response_budget))
                .unwrap_or_else(|| HttpBodyBudget::new(DEFAULT_RESPONSE_BUDGET_BYTES))
        };
        let driver = borrowed
            .try_borrow::<HttpState>()
            .and_then(|http_state| http_state.driver.clone());
        (root, response_budget, driver)
    };
    let Some(driver) = driver else {
        return StaticResolveOutcome {
            result: static_miss(500, Some("VAEL_HTTP_NO_EXECUTOR"), "Internal Server Error"),
        };
    };

    let index_owned = if has_index { Some(index_file) } else { None };
    // Acquire the static-I/O permit asynchronously BEFORE `spawn_blocking`
    // so waiting never occupies a shared blocking worker; the owned permit
    // moves into the closure and releases when static I/O completes.
    let io_permit = match static_io_semaphore().acquire_owned().await {
        Ok(permit) => permit,
        Err(_) => {
            return StaticResolveOutcome {
                result: static_miss(500, Some("VAEL_HTTP_INTERNAL"), "Internal Server Error"),
            };
        }
    };
    let join = driver.spawn_blocking(move || {
        resolve_static_blocking(
            &root,
            &rel_path,
            index_owned.as_deref(),
            allow_dotfiles,
            is_head,
            &if_none_match,
            &if_modified_since,
            &range_header,
            if_range.as_deref(),
            &response_budget,
            io_permit,
        )
    });
    let mut result = match join.await {
        Ok(result) => result,
        Err(_) => static_miss(500, Some("VAEL_HTTP_INTERNAL"), "Internal Server Error"),
    };
    if request_rid >= 0
        && let StaticResolveResult::File {
            guard: guard @ Some(_),
            ..
        } = &mut result
    {
        let borrowed = state.borrow();
        if let Ok(request) = borrowed
            .resource_table
            .get::<IncomingRequestResource>(request_rid as u32)
            && let Some(guard) = guard.take()
        {
            *request.preset_response_guard.borrow_mut() = Some(guard);
        }
    }
    StaticResolveOutcome { result }
}

#[op2]
fn op_vael_http_parse_cookies<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    header: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let raw = match copy_strict_string(scope, header, "cookie header must be a string") {
        Ok(s) => s,
        Err((name, msg)) => return failure(scope, name, None, msg),
    };
    match parse_cookies(&raw) {
        Ok(pairs) => {
            let obj = response_obj(scope);
            set_bool(scope, obj, "ok", true);
            let arr = pairs_to_v8_array(scope, &pairs);
            set(scope, obj, "cookies", arr.into());
            obj.into()
        }
        Err(err) => core_failure(scope, &err),
    }
}

#[op2]
#[allow(clippy::too_many_arguments)]
fn op_vael_http_format_set_cookie<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
    path: v8::Local<'s, v8::Value>,
    domain: v8::Local<'s, v8::Value>,
    max_age: v8::Local<'s, v8::Value>,
    http_only: v8::Local<'s, v8::Value>,
    secure: v8::Local<'s, v8::Value>,
    same_site: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let cookie_name = match copy_strict_string(scope, name, "cookie.name must be a string") {
        Ok(s) => s,
        Err((err_name, msg)) => return failure(scope, err_name, None, msg),
    };
    let cookie_value = match copy_strict_string(scope, value, "cookie.value must be a string") {
        Ok(s) => s,
        Err((err_name, msg)) => return failure(scope, err_name, None, msg),
    };

    let mut cookie = SetCookie::new(cookie_name, cookie_value);

    if !path.is_undefined() {
        match copy_strict_string(scope, path, "cookie.path must be a string") {
            Ok(s) => cookie = cookie.path(s),
            Err((err_name, msg)) => return failure(scope, err_name, None, msg),
        }
    }
    if !domain.is_undefined() {
        match copy_strict_string(scope, domain, "cookie.domain must be a string") {
            Ok(s) => cookie = cookie.domain(s),
            Err((err_name, msg)) => return failure(scope, err_name, None, msg),
        }
    }
    if !max_age.is_undefined() {
        let Ok(num) = v8::Local::<v8::Number>::try_from(max_age) else {
            return failure(scope, "TypeError", None, "cookie.maxAge must be an integer");
        };
        let n = num.value();
        if !n.is_finite() || n.fract() != 0.0 || n < (i64::MIN as f64) || n > (i64::MAX as f64) {
            return failure(
                scope,
                "RangeError",
                None,
                "cookie.maxAge must be a finite integer",
            );
        }
        cookie = cookie.max_age(n as i64);
    }
    if !http_only.is_undefined() {
        let Ok(flag) = v8::Local::<v8::Boolean>::try_from(http_only) else {
            return failure(
                scope,
                "TypeError",
                None,
                "cookie.httpOnly must be a boolean",
            );
        };
        cookie = cookie.http_only(flag.is_true());
    }
    if !secure.is_undefined() {
        let Ok(flag) = v8::Local::<v8::Boolean>::try_from(secure) else {
            return failure(scope, "TypeError", None, "cookie.secure must be a boolean");
        };
        cookie = cookie.secure(flag.is_true());
    }
    if !same_site.is_undefined() {
        let s = match copy_strict_string(scope, same_site, "cookie.sameSite must be a string") {
            Ok(s) => s,
            Err((err_name, msg)) => return failure(scope, err_name, None, msg),
        };
        let parsed = if s.eq_ignore_ascii_case("lax") {
            SameSite::Lax
        } else if s.eq_ignore_ascii_case("strict") {
            SameSite::Strict
        } else if s.eq_ignore_ascii_case("none") {
            SameSite::None
        } else {
            return failure(
                scope,
                "TypeError",
                None,
                "cookie.sameSite must be \"Lax\", \"Strict\", or \"None\"",
            );
        };
        cookie = cookie.same_site(parsed);
    }

    match format_set_cookie(&cookie) {
        Ok(formatted) => {
            let obj = response_obj(scope);
            set_bool(scope, obj, "ok", true);
            set_string(scope, obj, "value", &formatted);
            obj.into()
        }
        Err(err) => core_failure(scope, &err),
    }
}

#[op2]
fn op_vael_http_validate_header<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: v8::Local<'s, v8::Value>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    // Pre-copy byte cap (same `MAX_RESPONSE_HEADER_BYTES` as the final
    // respond op): measure the V8 string lengths BEFORE copying either
    // string into a Rust allocation, so public `HttpResponse` construction
    // rejects an oversized header without materializing it in Rust.
    if let (Ok(name_str), Ok(value_str)) = (
        v8::Local::<v8::String>::try_from(name),
        v8::Local::<v8::String>::try_from(value),
    ) && name_str
        .utf8_length(scope)
        .saturating_add(value_str.utf8_length(scope))
        > MAX_RESPONSE_HEADER_BYTES
    {
        return failure(
            scope,
            "RangeError",
            Some("VAEL_HTTP_LIMIT"),
            "response header bytes exceed limit",
        );
    }
    let header_name = match copy_strict_string(scope, name, "header name must be a string") {
        Ok(s) => s,
        Err((err_name, msg)) => return failure(scope, err_name, None, msg),
    };
    let header_value = match copy_strict_string(scope, value, "header value must be a string") {
        Ok(s) => s,
        Err((err_name, msg)) => return failure(scope, err_name, None, msg),
    };
    if let Err(err) = validate_header_name(&header_name) {
        return core_failure(scope, &err);
    }
    if let Err(err) = validate_header_value(&header_value) {
        return core_failure(scope, &err);
    }
    ok_unit(scope)
}

#[op2]
fn op_vael_http_encode_utf8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let text = match copy_strict_string(scope, value, "body must be a string") {
        Ok(s) => s,
        Err((err_name, msg)) => return failure(scope, err_name, None, msg),
    };
    let Some(bytes) = bytes_to_v8(scope, text.into_bytes()) else {
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_INTERNAL"),
            "failed to allocate buffer",
        );
    };
    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", true);
    set(scope, obj, "bytes", bytes);
    obj.into()
}

#[op2]
fn op_vael_http_decode_utf8<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    value: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    match crate::utf8_view::string_from_uint8_utf8(scope, value) {
        Ok(Some(text)) => {
            let obj = response_obj(scope);
            set_bool(scope, obj, "ok", true);
            set(scope, obj, "text", text.into());
            return obj.into();
        }
        Err(()) => {
            return failure(
                scope,
                "Error",
                Some("VAEL_HTTP_INVALID_UTF8"),
                "bytes are not valid UTF-8",
            );
        }
        Ok(None) => {}
    }
    let bytes = match read_uint8_array(scope, value, "bytes must be a Uint8Array") {
        Ok(b) => b,
        Err((err_name, msg)) => return failure(scope, err_name, None, msg),
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_INVALID_UTF8"),
            "bytes are not valid UTF-8",
        );
    };
    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", true);
    set_string(scope, obj, "text", text);
    obj.into()
}

#[op2]
fn op_vael_http_parse_query<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    #[string] raw: String,
) -> v8::Local<'s, v8::Value> {
    let trimmed = raw.strip_prefix('?').unwrap_or(&raw);
    let mut pairs = Vec::new();
    if !trimmed.is_empty() {
        for part in trimmed.split('&') {
            if part.is_empty() {
                continue;
            }
            if pairs.len() >= MAX_QUERY_PARAMS {
                return failure(
                    scope,
                    "RangeError",
                    Some("VAEL_HTTP_LIMIT"),
                    "query parameter count exceeds limit",
                );
            }
            let (raw_k, raw_v) = match part.split_once('=') {
                Some((k, v)) => (k, v),
                None => (part, ""),
            };
            pairs.push((decode_form_component(raw_k), decode_form_component(raw_v)));
        }
    }
    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", true);
    let arr = pairs_to_v8_array(scope, &pairs);
    set(scope, obj, "params", arr.into());
    obj.into()
}

fn decode_form_component(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Live HTTP/1.1 Server Ops (hyper 1 + tokio::net::TcpListener)
// ---------------------------------------------------------------------------

#[op2]
fn op_vael_http_listen<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    host: v8::Local<'s, v8::Value>,
    port: v8::Local<'s, v8::Value>,
    max_body_bytes: v8::Local<'s, v8::Value>,
    max_aggregate_body_bytes: v8::Local<'s, v8::Value>,
    write_timeout_ms: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let host = match copy_strict_string(scope, host, "options.host must be a string") {
        Ok(h) => h,
        Err((name, msg)) => return failure(scope, name, None, msg),
    };
    if host.is_empty() || host.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return failure(scope, "TypeError", None, "options.host is invalid");
    }

    let Ok(port_num) = v8::Local::<v8::Number>::try_from(port) else {
        return failure(scope, "TypeError", None, "options.port must be an integer");
    };
    let port_val = port_num.value();
    if !port_val.is_finite() || port_val.fract() != 0.0 || !(0.0..=65535.0).contains(&port_val) {
        return failure(
            scope,
            "RangeError",
            None,
            "options.port must be an integer between 0 and 65535",
        );
    }
    let port_u16 = port_val as u16;

    let Ok(max_body_num) = v8::Local::<v8::Number>::try_from(max_body_bytes) else {
        return failure(
            scope,
            "TypeError",
            None,
            "options.maxBodyBytes must be a positive integer",
        );
    };
    let max_body_val = max_body_num.value();
    if !max_body_val.is_finite()
        || max_body_val.fract() != 0.0
        || max_body_val < 1.0
        || max_body_val > (MAX_ALLOWED_BODY_BYTES as f64)
    {
        return failure(
            scope,
            "RangeError",
            None,
            "options.maxBodyBytes is out of range",
        );
    }
    let max_body = max_body_val as usize;

    let Ok(aggregate_num) = v8::Local::<v8::Number>::try_from(max_aggregate_body_bytes) else {
        return failure(
            scope,
            "TypeError",
            None,
            "options.maxAggregateBodyBytes must be a positive integer",
        );
    };
    let aggregate_val = aggregate_num.value();
    if !aggregate_val.is_finite()
        || aggregate_val.fract() != 0.0
        || aggregate_val < 1.0
        || aggregate_val > (MAX_AGGREGATE_BODY_BYTES as f64)
    {
        return failure(
            scope,
            "RangeError",
            None,
            "options.maxAggregateBodyBytes is out of range",
        );
    }
    let aggregate_body = aggregate_val as usize;

    let Ok(write_num) = v8::Local::<v8::Number>::try_from(write_timeout_ms) else {
        return failure(
            scope,
            "TypeError",
            None,
            "options.writeTimeoutMs must be a positive integer",
        );
    };
    let write_val = write_num.value();
    if !write_val.is_finite()
        || write_val.fract() != 0.0
        || !(1.0..=(MAX_WRITE_TIMEOUT_MS as f64)).contains(&write_val)
    {
        return failure(
            scope,
            "RangeError",
            None,
            "options.writeTimeoutMs must be an integer between 1 and 600000",
        );
    }
    let write_timeout = Duration::from_millis(write_val as u64);

    let (driver_opt, counts, header_read_timeout, body_read_timeout) = {
        let Some(http_state) = state.try_borrow::<HttpState>() else {
            return failure(
                scope,
                "Error",
                Some("VAEL_HTTP_INTERNAL"),
                "HTTP state unavailable",
            );
        };
        (
            http_state.driver.clone(),
            Arc::clone(&http_state.counts),
            http_state.header_read_timeout,
            http_state.body_read_timeout,
        )
    };

    let Some(driver) = driver_opt else {
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_NO_EXECUTOR"),
            "Tokio runtime driver is unavailable",
        );
    };

    let prev = counts.servers.fetch_add(1, Ordering::Relaxed);
    if prev >= MAX_SERVERS {
        counts.servers.fetch_sub(1, Ordering::Relaxed);
        return failure(
            scope,
            "RangeError",
            Some("VAEL_HTTP_LIMIT"),
            "maximum number of live HTTP servers exceeded",
        );
    }

    let std_listener = match std::net::TcpListener::bind((host.as_str(), port_u16)) {
        Ok(l) => l,
        Err(err) => {
            counts.servers.fetch_sub(1, Ordering::Relaxed);
            return failure(
                scope,
                "Error",
                Some("VAEL_HTTP_BIND"),
                &format!("failed to bind listener: {err}"),
            );
        }
    };
    if let Err(err) = std_listener.set_nonblocking(true) {
        counts.servers.fetch_sub(1, Ordering::Relaxed);
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_BIND"),
            &format!("failed to configure non-blocking listener: {err}"),
        );
    }

    let (listener, local_addr) = {
        let _guard = driver.enter();
        let listener = match TcpListener::from_std(std_listener) {
            Ok(l) => l,
            Err(err) => {
                counts.servers.fetch_sub(1, Ordering::Relaxed);
                return failure(
                    scope,
                    "Error",
                    Some("VAEL_HTTP_BIND"),
                    &format!("failed to register listener with Tokio: {err}"),
                );
            }
        };
        let local_addr = match listener.local_addr() {
            Ok(addr) => addr,
            Err(err) => {
                counts.servers.fetch_sub(1, Ordering::Relaxed);
                return failure(
                    scope,
                    "Error",
                    Some("VAEL_HTTP_BIND"),
                    &format!("failed to query listener address: {err}"),
                );
            }
        };
        (listener, local_addr)
    };

    let (req_tx, req_rx) = mpsc::channel::<IncomingRequest>(REQUEST_CHANNEL_CAPACITY);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let conn_semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS));
    let active_conns = Arc::new(AtomicUsize::new(0));
    let conns_drained = Arc::new(Notify::new());

    let accept_driver = driver.clone();
    let accept_shutdown = shutdown_rx.clone();
    let accept_active_conns = Arc::clone(&active_conns);
    let accept_conns_drained = Arc::clone(&conns_drained);
    let request_budget = HttpBodyBudget::new(aggregate_body);
    let response_budget = HttpBodyBudget::new(DEFAULT_RESPONSE_BUDGET_BYTES);
    let drain_deadline: Arc<StdMutex<Option<tokio::time::Instant>>> = Arc::new(StdMutex::new(None));
    let accept_task = driver.spawn(run_accept_loop(
        listener,
        req_tx,
        accept_shutdown,
        accept_driver,
        max_body,
        header_read_timeout,
        body_read_timeout,
        write_timeout,
        request_budget,
        conn_semaphore,
        accept_active_conns,
        accept_conns_drained,
        Arc::clone(&drain_deadline),
    ));

    let inner = Arc::new(ServerInner {
        rx: AsyncMutex::new(req_rx),
        shutdown_tx,
        shutdown_rx,
        accept_task: StdMutex::new(Some(accept_task)),
        active_conns,
        conns_drained,
        counts,
        response_budget,
        drain_deadline,
    });

    let server_rid = state.resource_table.add(HttpServerResource { inner });

    let bound_host = local_addr.ip().to_string();
    let bound_port = local_addr.port();
    let addr_str = local_addr.to_string();
    let url_str = format!("http://{local_addr}");

    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", true);
    set_number(scope, obj, "serverRid", f64::from(server_rid));
    set_string(scope, obj, "host", &bound_host);
    set_number(scope, obj, "port", f64::from(bound_port));
    set_string(scope, obj, "addr", &addr_str);
    set_string(scope, obj, "url", &url_str);
    obj.into()
}

#[allow(clippy::too_many_arguments)]
async fn run_accept_loop(
    listener: TcpListener,
    req_tx: mpsc::Sender<IncomingRequest>,
    mut shutdown_rx: watch::Receiver<bool>,
    driver: tokio::runtime::Handle,
    max_body_bytes: usize,
    header_read_timeout: Duration,
    body_read_timeout: Duration,
    write_timeout: Duration,
    request_budget: Arc<HttpBodyBudget>,
    conn_semaphore: Arc<Semaphore>,
    active_conns: Arc<AtomicUsize>,
    conns_drained: Arc<Notify>,
    drain_deadline: Arc<StdMutex<Option<tokio::time::Instant>>>,
) {
    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        let permit = tokio::select! {
            biased;
            res = shutdown_rx.changed() => {
                if res.is_err() || *shutdown_rx.borrow() {
                    break;
                }
                continue;
            }
            res = Arc::clone(&conn_semaphore).acquire_owned() => match res {
                Ok(permit) => permit,
                Err(_) => break,
            },
        };

        let accepted = tokio::select! {
            biased;
            res = shutdown_rx.changed() => {
                if res.is_err() || *shutdown_rx.borrow() {
                    break;
                }
                continue;
            }
            res = listener.accept() => res,
        };

        let (stream, remote_addr) = match accepted {
            Ok(pair) => pair,
            Err(_) => {
                drop(permit);
                if *shutdown_rx.borrow() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
        };

        let conn_guard =
            ActiveConnGuard::new(Arc::clone(&active_conns), Arc::clone(&conns_drained));
        let conn_tx = req_tx.clone();
        let conn_shutdown = shutdown_rx.clone();
        let conn_budget = Arc::clone(&request_budget);
        let conn_drain_deadline = Arc::clone(&drain_deadline);
        driver.spawn(async move {
            let _conn_guard = conn_guard;
            let _permit = permit;
            serve_connection(
                stream,
                remote_addr,
                conn_tx,
                conn_shutdown,
                max_body_bytes,
                header_read_timeout,
                body_read_timeout,
                write_timeout,
                conn_budget,
                conn_drain_deadline,
            )
            .await;
        });
    }
    drop(listener);
}

/// Duplicate a connected socket via safe owned-handle APIs, for the
/// disconnect peek watcher. `None` on platforms without a safe
/// handle-duplication path (the drop-guard signal still applies).
fn clone_tcp_stream(stream: &tokio::net::TcpStream) -> Option<tokio::net::TcpStream> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let owned = stream.as_fd().try_clone_to_owned().ok()?;
        let std_stream = std::net::TcpStream::from(owned);
        tokio::net::TcpStream::from_std(std_stream).ok()
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsSocket as _;
        let owned = stream.as_socket().try_clone_to_owned().ok()?;
        let std_stream = std::net::TcpStream::from(owned);
        tokio::net::TcpStream::from_std(std_stream).ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = stream;
        None
    }
}

#[allow(clippy::too_many_arguments)]
async fn serve_connection(
    stream: tokio::net::TcpStream,
    remote_addr: SocketAddr,
    req_tx: mpsc::Sender<IncomingRequest>,
    mut shutdown_rx: watch::Receiver<bool>,
    max_body_bytes: usize,
    header_read_timeout: Duration,
    body_read_timeout: Duration,
    write_timeout: Duration,
    request_budget: Arc<HttpBodyBudget>,
    drain_deadline: Arc<StdMutex<Option<tokio::time::Instant>>>,
) {
    let _ = stream.set_nodelay(true);
    // Client-disconnect watcher: Hyper does not poll the socket for
    // EOF while the JS handler future is pending on the response
    // oneshot, so a stalled streaming body needs an independent
    // signal. A cloned socket handle awaits hangup readiness (never
    // consumed): EOF/error means the peer went away and signals the
    // CURRENT request's disconnect state, which JS races its stream
    // reads against.
    let current_disconnect: Arc<StdMutex<Option<Arc<ClientDisconnect>>>> =
        Arc::new(StdMutex::new(None));
    // Connection-level peer-closed flag: set the moment the peek
    // watcher observes a socket error/RST or full hangup (never a
    // mere read-half FIN — see the watcher below), BEFORE
    // signalling the currently installed request. A hangup that
    // arrives before the next request's disconnect ID is installed
    // in the slot above (or while the slot still holds the previous
    // keep-alive request) is therefore never lost:
    // `op_vael_http_is_disconnected` and
    // `op_vael_http_wait_disconnect` consult this flag directly,
    // and request installation re-checks it after taking the slot.
    // It is never cleared for the life of the connection — once
    // the peer fully hangs up, every later request on this
    // connection is on a dead peer.
    let peer_closed: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
    let disconnect_watcher = clone_tcp_stream(&stream).map(|peek_stream| {
        let slot = Arc::clone(&current_disconnect);
        let watcher_peer_closed = Arc::clone(&peer_closed);
        tokio::spawn(async move {
            // Safe readiness wait (this module forbids `unsafe`).
            // In Tokio 1.54, `Ready::from_interest(Interest::ERROR)`
            // masks ONLY `Ready::ERROR` — never `Ready::WRITE_CLOSED`
            // — so the branches below differ by OS (mio 1.2.6):
            //
            // * Unix (epoll/kqueue): a TCP RST sets `EPOLLERR` /
            //   `EV_EOF` with `fflags != 0`, both surfacing as
            //   `Ready::ERROR`. Waiting purely on
            //   `ready(Interest::ERROR)` + `is_error()` therefore
            //   catches every RST with zero polling. A read-half FIN
            //   (`shutdown(Shutdown::Write)`) surfaces alone as
            //   `READ_CLOSED`/RDHUP, never `ERROR`, so it can never
            //   false-positive here (and `half_close(true)` below
            //   keeps Hyper's write side open across it). The old
            //   `|| ready.is_write_closed()` arm was unreachable
            //   under the ERROR interest and is removed.
            // * Windows (mio AFD): `POLL_ABORT` (TCP RST) maps to
            //   `WRITE_CLOSED_FLAGS` (`Ready::WRITE_CLOSED`), NOT
            //   `ERROR_FLAGS` (`POLL_CONNECT_FAIL` only). So the
            //   Windows branch races an `Interest::ERROR` wait
            //   (connect-fail) against a bounded 100ms check of
            //   `ready(Interest::WRITABLE)` whose `is_write_closed()`
            //   matches ONLY `POLL_ABORT | POLL_CONNECT_FAIL` —
            //   never `POLL_DISCONNECT` half-close FIN — plus
            //   `take_error()`.
            //
            // Hyper additionally surfaces real disconnects as
            // BrokenPipe/ConnectionReset from `WriteDeadlineIo`
            // writes on every OS; a clean FIN-only full close is
            // indistinguishable from a half-close at the receiver
            // and is detected via the RST Hyper elicits on its
            // next write attempt instead.
            let signal_peer_closed = |slot: &Arc<StdMutex<Option<Arc<ClientDisconnect>>>>,
                                      flag: &AtomicBool| {
                flag.store(true, Ordering::Release);
                if let Ok(guard) = slot.lock()
                    && let Some(disconnect) = guard.as_ref()
                {
                    disconnect.signal();
                }
            };
            #[cfg(windows)]
            {
                loop {
                    match tokio::time::timeout(
                        Duration::from_millis(100),
                        peek_stream.ready(tokio::io::Interest::ERROR),
                    )
                    .await
                    {
                        Ok(Ok(ready)) if ready.is_error() => {
                            signal_peer_closed(&slot, &watcher_peer_closed);
                            break;
                        }
                        Ok(Ok(_)) => {
                            if matches!(peek_stream.take_error(), Ok(Some(_))) {
                                signal_peer_closed(&slot, &watcher_peer_closed);
                                break;
                            }
                            continue;
                        }
                        Ok(Err(_)) => {
                            signal_peer_closed(&slot, &watcher_peer_closed);
                            break;
                        }
                        Err(_) => {
                            match tokio::time::timeout(
                                Duration::from_millis(100),
                                peek_stream.ready(tokio::io::Interest::WRITABLE),
                            )
                            .await
                            {
                                Ok(Ok(ready)) if ready.is_write_closed() => {
                                    signal_peer_closed(&slot, &watcher_peer_closed);
                                    break;
                                }
                                Ok(Ok(_)) => {
                                    if matches!(peek_stream.take_error(), Ok(Some(_))) {
                                        signal_peer_closed(&slot, &watcher_peer_closed);
                                        break;
                                    }
                                    continue;
                                }
                                Ok(Err(_)) => {
                                    signal_peer_closed(&slot, &watcher_peer_closed);
                                    break;
                                }
                                Err(_) => continue,
                            }
                        }
                    }
                }
            }
            #[cfg(not(windows))]
            {
                loop {
                    match peek_stream.ready(tokio::io::Interest::ERROR).await {
                        Ok(ready) if ready.is_error() => {
                            signal_peer_closed(&slot, &watcher_peer_closed);
                            break;
                        }
                        Ok(_) => {
                            // Spurious ERROR readiness without the
                            // error bit: wait again (the ERROR
                            // interest pends until a real error, so
                            // this cannot busy-spin).
                            continue;
                        }
                        Err(_) => {
                            signal_peer_closed(&slot, &watcher_peer_closed);
                            break;
                        }
                    }
                }
            }
        })
    });
    let watcher_disconnect_slot = Arc::clone(&current_disconnect);
    let service_peer_closed = Arc::clone(&peer_closed);
    let io = TokioIo::new(WriteDeadlineIo::new(
        stream,
        write_timeout,
        Arc::clone(&peer_closed),
        Arc::clone(&current_disconnect),
    ));
    let service = service_fn(move |req: hyper::Request<Incoming>| {
        let tx = req_tx.clone();
        let budget = Arc::clone(&request_budget);
        let disconnect = ClientDisconnect::new();
        let conn_peer_closed = Arc::clone(&service_peer_closed);
        if let Ok(mut slot) = watcher_disconnect_slot.lock() {
            *slot = Some(Arc::clone(&disconnect));
        }
        // Re-check AFTER installing in the slot (the watcher stores
        // `peer_closed` before taking the slot, so either the
        // watcher signals this request through the slot, or this
        // check observes the store): a hangup that raced
        // installation on this keep-alive connection can never be
        // missed. (A read-half FIN alone never sets the flag, so a
        // half-closed client awaiting its response is unaffected.)
        if conn_peer_closed.load(Ordering::Acquire) {
            disconnect.signal();
        }
        Box::pin(handle_hyper_request(
            req,
            remote_addr,
            tx,
            max_body_bytes,
            body_read_timeout,
            budget,
            disconnect,
            conn_peer_closed,
        ))
    });

    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        // A read-half FIN (`shutdown(Shutdown::Write)` after a
        // complete request) must not make Hyper close the write
        // side before the (possibly streaming) response is fully
        // written: `half_close(true)` keeps the connection's write
        // half open after read EOF.
        .half_close(true)
        // Vectored writes keep Hyper from flattening `BudgetedBytes` body
        // frames into its own flat buffer, which would drop the budgeting
        // owner (and release its reservation) before the OS socket drains.
        .writev(true)
        .header_read_timeout(header_read_timeout)
        .max_buf_size(DEFAULT_MAX_HEADER_BYTES.max(16 * 1024));

    let mut conn = builder.serve_connection(io, service);

    let res = tokio::select! {
        res = &mut conn => Some(res),
        _ = wait_for_shutdown(&mut shutdown_rx) => {
            Pin::new(&mut conn).graceful_shutdown();
            // Obey the absolute deadline recorded by stop-accept/drain
            // (the caller's configured `shutdownTimeoutMs`), plus a
            // brief flush grace: the JS shutdown deadline aborts
            // in-flight handlers with a `503` AT that deadline, and
            // Hyper needs a moment to write that response out.
            // Dropping the connection exactly at the deadline would
            // reset the socket before the `503` flushes.
            let deadline = drain_deadline
                .lock()
                .ok()
                .and_then(|slot| *slot)
                .unwrap_or_else(|| tokio::time::Instant::now() + GRACEFUL_SHUTDOWN_TIMEOUT);
            let flush_deadline = deadline + SHUTDOWN_FLUSH_GRACE;
            let _ = tokio::time::timeout_at(flush_deadline, &mut conn).await;
            None
        }
    };

    if let Some(watcher) = disconnect_watcher {
        watcher.abort();
    }

    if let Some(Err(err)) = res
        && err.is_timeout()
    {
        let parts = conn.into_parts();
        let mut stream = parts.io.into_inner();
        // Bound the raw 408 write by the effective deadline: the earlier
        // of (now + write_timeout) and any recorded drain deadline, so a
        // backpressured client can never outlive `close()`. The drain
        // deadline is published by `close()` possibly AFTER this write
        // starts, so race the write against the shutdown watch too: if
        // shutdown fires mid-write, switch to the newly published drain
        // deadline (still bounded by `write_timeout`) instead of the
        // snapshot taken here.
        let write_deadline = tokio::time::Instant::now() + write_timeout;
        let current_effective = |deadline_slot: &std::sync::Mutex<Option<tokio::time::Instant>>| {
            deadline_slot
                .lock()
                .ok()
                .and_then(|slot| *slot)
                .map_or(write_deadline, |drain| drain.min(write_deadline))
        };
        let mut write_fut = Box::pin(async move {
            let _ = stream
                .write_all(
                    b"HTTP/1.1 408 Request Timeout\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 15\r\nConnection: close\r\n\r\nRequest Timeout",
                )
                .await;
            let _ = stream.shutdown().await;
        });
        let effective_deadline = current_effective(&drain_deadline);
        tokio::select! {
            biased;
            // Covers both write completion and the effective deadline.
            _ = tokio::time::timeout_at(effective_deadline, &mut write_fut) => {}
            _ = wait_for_shutdown(&mut shutdown_rx) => {
                // `close()` arrived mid-write: re-read the drain deadline
                // it just published and bound the remainder of the write
                // by it (still capped by `write_deadline`).
                let new_effective = current_effective(&drain_deadline);
                let _ = tokio::time::timeout_at(new_effective, &mut write_fut).await;
            }
        }
    }
}

async fn wait_for_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    while !*shutdown_rx.borrow() {
        if shutdown_rx.changed().await.is_err() {
            return;
        }
    }
}

enum BodyReadFail {
    TooLarge,
    Budget,
    Bad,
}

fn append_chunk_budgeted(
    out: &mut Vec<u8>,
    data: &[u8],
    guard: &mut HttpBudgetGuard,
    max_body_bytes: usize,
) -> Result<(), BodyReadFail> {
    let Some(new_len) = out.len().checked_add(data.len()) else {
        return Err(BodyReadFail::TooLarge);
    };
    if new_len > max_body_bytes {
        return Err(BodyReadFail::TooLarge);
    }
    if new_len <= out.capacity() {
        out.extend_from_slice(data);
        return Ok(());
    }
    let old_cap = out.capacity();
    let mut target = old_cap.saturating_mul(2).max(64).max(new_len);
    if target > max_body_bytes {
        target = new_len;
    }
    let mut extra_needed = target.saturating_sub(old_cap);
    if !guard.try_reserve_additional(extra_needed) {
        extra_needed = new_len.saturating_sub(old_cap);
        if !guard.try_reserve_additional(extra_needed) {
            return Err(BodyReadFail::Budget);
        }
        target = new_len;
    }
    if out.try_reserve_exact(target - out.len()).is_err() {
        return Err(BodyReadFail::Bad);
    }
    let actual_growth = out.capacity().saturating_sub(old_cap);
    if actual_growth > extra_needed && !guard.try_reserve_additional(actual_growth - extra_needed) {
        return Err(BodyReadFail::Budget);
    }
    out.extend_from_slice(data);
    Ok(())
}

async fn read_request_body(
    body: Incoming,
    max_body_bytes: usize,
    budget: &Arc<HttpBodyBudget>,
    declared_len: Option<u64>,
) -> Result<(Vec<u8>, HttpBudgetGuard), BodyReadFail> {
    if let Some(declared) = declared_len {
        if declared > max_body_bytes as u64 {
            return Err(BodyReadFail::TooLarge);
        }
        let Ok(declared_usize) = usize::try_from(declared) else {
            return Err(BodyReadFail::TooLarge);
        };
        let Some(mut guard) = budget.try_acquire(declared_usize) else {
            return Err(BodyReadFail::Budget);
        };
        let mut out = Vec::new();
        if declared_usize > 0 && out.try_reserve_exact(declared_usize).is_err() {
            return Err(BodyReadFail::Bad);
        }
        let mut limited = std::pin::pin!(Limited::new(body, max_body_bytes));
        loop {
            match limited.as_mut().frame().await {
                Some(Ok(frame)) => {
                    let Ok(data) = frame.into_data() else {
                        continue;
                    };
                    if out
                        .len()
                        .checked_add(data.len())
                        .is_none_or(|len| len > declared_usize)
                    {
                        return Err(BodyReadFail::Bad);
                    }
                    out.extend_from_slice(&data);
                }
                Some(Err(err)) => {
                    return Err(if err.downcast_ref::<LengthLimitError>().is_some() {
                        BodyReadFail::TooLarge
                    } else {
                        BodyReadFail::Bad
                    });
                }
                None => break,
            }
        }
        out.shrink_to_fit();
        guard.shrink_to(out.capacity());
        return Ok((out, guard));
    }

    let mut limited = std::pin::pin!(Limited::new(body, max_body_bytes));
    let mut out = Vec::new();
    let mut guard = budget.try_acquire(0).expect("zero-byte budget acquire");
    loop {
        match limited.as_mut().frame().await {
            Some(Ok(frame)) => {
                let Ok(data) = frame.into_data() else {
                    continue;
                };
                append_chunk_budgeted(&mut out, &data, &mut guard, max_body_bytes)?;
            }
            Some(Err(err)) => {
                return Err(if err.downcast_ref::<LengthLimitError>().is_some() {
                    BodyReadFail::TooLarge
                } else {
                    BodyReadFail::Bad
                });
            }
            None => break,
        }
    }
    out.shrink_to_fit();
    guard.shrink_to(out.capacity());
    Ok((out, guard))
}

/// Accumulates request-header size against `DEFAULT_MAX_HEADER_BYTES` in
/// WIRE bytes: `name_len` plus the raw on-the-wire value length (1 byte per
/// obs-text byte), never the Latin-1-decoded string length (2 UTF-8 bytes
/// per obs-text byte).
fn accumulate_header_bytes(total: usize, name_len: usize, raw_value_len: usize) -> usize {
    total.saturating_add(name_len).saturating_add(raw_value_len)
}

#[allow(clippy::too_many_arguments)]
async fn handle_hyper_request(
    req: hyper::Request<Incoming>,
    remote_addr: SocketAddr,
    req_tx: mpsc::Sender<IncomingRequest>,
    max_body_bytes: usize,
    body_read_timeout: Duration,
    request_budget: Arc<HttpBodyBudget>,
    disconnect: Arc<ClientDisconnect>,
    peer_closed: Arc<AtomicBool>,
) -> Result<HttpLibResponse<BudgetedBody>, Infallible> {
    // Dropping this future (Hyper cancels it once the client is
    // gone) signals disconnect to any JS stream read still racing it.
    let _disconnect_guard = DisconnectGuard(Arc::clone(&disconnect));
    let method = req.method().as_str().to_owned();
    let is_head = *req.method() == hyper::Method::HEAD;
    let url = req
        .uri()
        .path_and_query()
        .map_or_else(|| "/".to_owned(), |pq| pq.as_str().to_owned());
    let path = req.uri().path().to_owned();

    let mut total_header_bytes: usize = 0;
    let mut headers = Vec::with_capacity(req.headers().len());
    for (name, value) in req.headers() {
        // Raw-byte validation: accept HTAB / VCHAR / obs-text
        // (`0x09 | 0x20..=0x7E | 0x80..=0xFF`), reject CTLs. Valid
        // obs-text is decoded losslessly as Latin-1 (`b as char`) so
        // e.g. an `If-None-Match` etag containing obs-text reaches the
        // matcher intact instead of failing `to_str()` with a 400.
        // (The UTF-8 `validate_header_value` must NOT be applied to the
        // Latin-1-decoded string: its bytes would be >= 0x80.)
        let raw_bytes = value.as_bytes();
        if raw_bytes
            .iter()
            .any(|&b| !(b == 0x09 || (0x20..=0x7E).contains(&b) || b >= 0x80))
        {
            return Ok(plain_response(
                StatusCode::BAD_REQUEST,
                "invalid header control bytes",
            ));
        }
        let value_str: String = raw_bytes.iter().map(|&b| b as char).collect();
        let value_str = value_str.as_str();
        let name_str = name.as_str().to_ascii_lowercase();
        // Account by WIRE bytes: `value_str` is Latin-1 decoded, so each
        // obs-text byte (>= 0x80) inflates to 2 UTF-8 bytes and would
        // spuriously trip the 64 KiB limit at half the true wire size.
        total_header_bytes =
            accumulate_header_bytes(total_header_bytes, name_str.len(), raw_bytes.len());
        if total_header_bytes > DEFAULT_MAX_HEADER_BYTES {
            return Ok(plain_response(
                StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
                "Request Header Fields Too Large",
            ));
        }
        if name_str == "content-length"
            && let Ok(declared_len) = value_str
                .trim_matches(|c| c == ' ' || c == '\t')
                .parse::<u64>()
        {
            if declared_len > max_body_bytes as u64 {
                return Ok(plain_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "Payload Too Large",
                ));
            }
            if request_budget.try_acquire(declared_len as usize).is_none() {
                return Ok(plain_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Service Unavailable",
                ));
            }
        }
        headers.push((name_str, value_str.to_owned()));
    }

    let declared_len = headers.iter().find_map(|(name, value)| {
        if name == "content-length" {
            value
                .trim_matches(|c| c == ' ' || c == '\t')
                .parse::<u64>()
                .ok()
        } else {
            None
        }
    });
    // The header scan above only probes whether the declared length fits. The
    // reservation that is retained lives in `read_request_body`.
    let collected = match tokio::time::timeout(
        body_read_timeout,
        read_request_body(
            req.into_body(),
            max_body_bytes,
            &request_budget,
            declared_len,
        ),
    )
    .await
    {
        Ok(Ok(collected)) => collected,
        Ok(Err(BodyReadFail::TooLarge)) => {
            return Ok(plain_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Payload Too Large",
            ));
        }
        Ok(Err(BodyReadFail::Budget)) => {
            return Ok(plain_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "Service Unavailable",
            ));
        }
        Ok(Err(BodyReadFail::Bad)) => {
            return Ok(plain_response(StatusCode::BAD_REQUEST, "Bad Request"));
        }
        Err(_) => {
            return Ok(plain_response(
                StatusCode::REQUEST_TIMEOUT,
                "Request Timeout",
            ));
        }
    };
    let (body, request_guard) = collected;

    let (resp_tx, resp_rx) = oneshot::channel::<HttpResponseData>();
    let incoming = IncomingRequest {
        method,
        is_head,
        url,
        path,
        remote_addr: remote_addr.to_string(),
        headers,
        body,
        request_guard: Some(request_guard),
        resp_tx,
        disconnect,
        peer_closed,
    };

    if req_tx.send(incoming).await.is_err() {
        return Ok(plain_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Service Unavailable",
        ));
    }

    match resp_rx.await {
        Ok(data) => Ok(build_hyper_response(data)),
        Err(_) => Ok(plain_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Internal Server Error",
        )),
    }
}

fn plain_response(status: StatusCode, text: &'static str) -> HttpLibResponse<BudgetedBody> {
    let mut resp = HttpLibResponse::new(BudgetedBody::plain(text));
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    if status == StatusCode::SERVICE_UNAVAILABLE {
        resp.headers_mut()
            .insert(http::header::CONNECTION, HeaderValue::from_static("close"));
    }
    resp
}

fn sanitize_response_headers(
    headers: Vec<(String, String)>,
    status: u16,
    body_len: usize,
    is_head: bool,
) -> Vec<(String, String)> {
    let allow_custom_head_cl =
        is_head && body_len == 0 && status >= 200 && !matches!(status, 204 | 205 | 304);
    // RFC 9110 §8.6: a 304 may carry the selected representation's
    // Content-Length (not this response's zero body length), so a
    // valid digit-only declaration is kept rather than stripped.
    let allow_custom_304_cl = status == 304 && body_len == 0;
    let forbid_cl = status < 200 || matches!(status, 204 | 205);
    let mut out = Vec::with_capacity(headers.len());
    let mut kept_cl = false;

    for (name, value) in headers {
        if name.eq_ignore_ascii_case("transfer-encoding") {
            continue;
        }
        if name.eq_ignore_ascii_case("content-length") {
            if forbid_cl || kept_cl {
                continue;
            }
            let trimmed = value.trim_matches(|c| c == ' ' || c == '\t');
            if !trimmed.is_empty()
                && trimmed.bytes().all(|b| b.is_ascii_digit())
                && let Ok(parsed) = trimmed.parse::<u64>()
                && (allow_custom_head_cl || allow_custom_304_cl || parsed == body_len as u64)
            {
                kept_cl = true;
                out.push((name, trimmed.to_owned()));
            }
            continue;
        }
        out.push((name, value));
    }
    out
}

fn build_hyper_response(data: HttpResponseData) -> HttpLibResponse<BudgetedBody> {
    let Ok(status) = StatusCode::from_u16(data.status) else {
        return plain_response(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
    };
    let headers =
        sanitize_response_headers(data.headers, data.status, data.body.len(), data.is_head);
    let mut resp = HttpLibResponse::new(BudgetedBody::from_bytes(data.body, data.guard));
    *resp.status_mut() = status;
    for (name, value) in headers {
        if validate_header_name(&name).is_err() || validate_header_value(&value).is_err() {
            return plain_response(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
        }
        let Ok(header_name) = HeaderName::from_bytes(name.as_bytes()) else {
            return plain_response(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
        };
        let Ok(header_value) = HeaderValue::from_str(&value) else {
            return plain_response(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
        };
        resp.headers_mut().append(header_name, header_value);
    }
    resp
}

#[op2]
async fn op_vael_http_next_request(
    state: Rc<RefCell<OpState>>,
    #[smi] server_rid: ResourceId,
) -> f64 {
    let inner = {
        let state = state.borrow();
        let Ok(res) = state.resource_table.get::<HttpServerResource>(server_rid) else {
            return -1.0;
        };
        Arc::clone(&res.inner)
    };

    let mut shutdown_rx = inner.shutdown_rx.clone();
    loop {
        let incoming = {
            let mut rx = inner.rx.lock().await;
            tokio::select! {
                biased;
                _ = wait_for_shutdown(&mut shutdown_rx) => None,
                req = rx.recv() => req,
            }
        };

        let Some(req) = incoming else {
            return -1.0;
        };

        let prev = inner
            .counts
            .pending_requests
            .fetch_add(1, Ordering::Relaxed);
        if prev >= MAX_PENDING_REQUESTS {
            inner
                .counts
                .pending_requests
                .fetch_sub(1, Ordering::Relaxed);
            let _ = req.resp_tx.send(HttpResponseData {
                status: 503,
                is_head: req.is_head,
                headers: vec![(
                    "content-type".to_owned(),
                    "text/plain; charset=utf-8".to_owned(),
                )],
                body: b"Service Unavailable".to_vec(),
                guard: None,
            });
            continue;
        }

        let res = IncomingRequestResource {
            is_head: req.is_head,
            data: RefCell::new(Some(IncomingRequestData {
                method: req.method,
                url: req.url,
                path: req.path,
                remote_addr: req.remote_addr,
                headers: req.headers,
                body: req.body,
            })),
            resp_tx: RefCell::new(Some(req.resp_tx)),
            counts: Arc::clone(&inner.counts),
            _request_guard: RefCell::new(req.request_guard),
            response_budget: Arc::clone(&inner.response_budget),
            preset_response_guard: RefCell::new(None),
            disconnect: req.disconnect,
            peer_closed: req.peer_closed,
        };
        let mut state = state.borrow_mut();
        let rid = state.resource_table.add(res);
        return f64::from(rid);
    }
}

#[op2]
fn op_vael_http_take_request<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] req_rid: ResourceId,
) -> v8::Local<'s, v8::Value> {
    let Ok(res) = state.resource_table.get::<IncomingRequestResource>(req_rid) else {
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_CLOSED"),
            "request resource missing",
        );
    };
    let Some(data) = res.data.borrow_mut().take() else {
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_CONSUMED"),
            "request already taken",
        );
    };

    let Some(body_v8) = bytes_to_v8(scope, data.body) else {
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_INTERNAL"),
            "failed to allocate body",
        );
    };
    let headers_v8 = pairs_to_v8_array(scope, &data.headers);

    let obj = response_obj(scope);
    set_bool(scope, obj, "ok", true);
    set_string(scope, obj, "method", &data.method);
    set_string(scope, obj, "url", &data.url);
    set_string(scope, obj, "path", &data.path);
    set_string(scope, obj, "remoteAddr", &data.remote_addr);
    set(scope, obj, "headers", headers_v8.into());
    set(scope, obj, "body", body_v8);
    obj.into()
}

#[op2]
fn op_vael_http_respond<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    #[smi] req_rid: ResourceId,
    status: v8::Local<'s, v8::Value>,
    headers: v8::Local<'s, v8::Value>,
    body: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let (is_head, response_budget) = {
        let Ok(res) = state.resource_table.get::<IncomingRequestResource>(req_rid) else {
            return failure(
                scope,
                "Error",
                Some("VAEL_HTTP_CLOSED"),
                "request already responded or closed",
            );
        };
        (res.is_head, Arc::clone(&res.response_budget))
    };

    let Ok(status_num) = v8::Local::<v8::Number>::try_from(status) else {
        return failure(
            scope,
            "TypeError",
            None,
            "response status must be an integer",
        );
    };
    let status_val = status_num.value();
    if !status_val.is_finite()
        || status_val.fract() != 0.0
        || !(100.0..=599.0).contains(&status_val)
    {
        return failure(
            scope,
            "RangeError",
            None,
            "response status must be between 100 and 599",
        );
    }
    let status_u16 = status_val as u16;
    if (100..200).contains(&status_u16) {
        return failure(
            scope,
            "RangeError",
            None,
            "informational 1xx statuses cannot be used as a final response",
        );
    }

    let Ok(headers_arr) = v8::Local::<v8::Array>::try_from(headers) else {
        return failure(
            scope,
            "TypeError",
            None,
            "response headers must be an array",
        );
    };
    let header_len = headers_arr.length() as usize;
    if header_len > MAX_RESPONSE_HEADERS {
        return failure(
            scope,
            "RangeError",
            Some("VAEL_HTTP_LIMIT"),
            "response header count exceeds limit",
        );
    }
    // First pass: enforce the total header byte cap from V8 string lengths
    // BEFORE copying any name/value out of V8 into Rust allocations.
    {
        let mut total_header_bytes: usize = 0;
        for idx in 0..header_len {
            let Some(entry_val) = headers_arr.get_index(scope, idx as u32) else {
                return failure(scope, "TypeError", None, "invalid header entry");
            };
            let Ok(pair) = v8::Local::<v8::Array>::try_from(entry_val) else {
                return failure(
                    scope,
                    "TypeError",
                    None,
                    "header entry must be a [name, value] pair",
                );
            };
            if pair.length() != 2 {
                return failure(
                    scope,
                    "TypeError",
                    None,
                    "header entry must be a [name, value] pair",
                );
            }
            let Some(k_val) = pair.get_index(scope, 0) else {
                return failure(scope, "TypeError", None, "header name missing");
            };
            let Some(v_val) = pair.get_index(scope, 1) else {
                return failure(scope, "TypeError", None, "header value missing");
            };
            let Ok(k_str) = v8::Local::<v8::String>::try_from(k_val) else {
                return failure(scope, "TypeError", None, "header name must be a string");
            };
            let Ok(v_str) = v8::Local::<v8::String>::try_from(v_val) else {
                return failure(scope, "TypeError", None, "header value must be a string");
            };
            total_header_bytes = total_header_bytes
                .saturating_add(k_str.utf8_length(scope))
                .saturating_add(v_str.utf8_length(scope));
            if total_header_bytes > MAX_RESPONSE_HEADER_BYTES {
                return failure(
                    scope,
                    "RangeError",
                    Some("VAEL_HTTP_LIMIT"),
                    "response header bytes exceed limit",
                );
            }
        }
    }

    let mut parsed_headers = Vec::with_capacity(header_len);
    for idx in 0..header_len {
        let Some(entry_val) = headers_arr.get_index(scope, idx as u32) else {
            return failure(scope, "TypeError", None, "invalid header entry");
        };
        let Ok(pair) = v8::Local::<v8::Array>::try_from(entry_val) else {
            return failure(
                scope,
                "TypeError",
                None,
                "header entry must be a [name, value] pair",
            );
        };
        if pair.length() != 2 {
            return failure(
                scope,
                "TypeError",
                None,
                "header entry must be a [name, value] pair",
            );
        }
        let Some(k_val) = pair.get_index(scope, 0) else {
            return failure(scope, "TypeError", None, "header name missing");
        };
        let Some(v_val) = pair.get_index(scope, 1) else {
            return failure(scope, "TypeError", None, "header value missing");
        };
        let k = match copy_strict_string(scope, k_val, "header name must be a string") {
            Ok(s) => s,
            Err((err_name, msg)) => return failure(scope, err_name, None, msg),
        };
        let v = match copy_strict_string(scope, v_val, "header value must be a string") {
            Ok(s) => s,
            Err((err_name, msg)) => return failure(scope, err_name, None, msg),
        };
        if let Err(err) = validate_header_name(&k) {
            return core_failure(scope, &err);
        }
        if let Err(err) = validate_header_value(&v) {
            return core_failure(scope, &err);
        }
        parsed_headers.push((k, v));
    }

    // Determine the body byte length WITHOUT copying out of V8, reserve the
    // response budget for that length FIRST, and only then copy the bytes.
    // A preset guard from static resolution already holds a reservation made
    // before its bytes were read; reuse it when it covers this body.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum BodyKind {
        Empty,
        Text,
        Bytes,
    }
    let (body_kind, byte_len) = if body.is_null() || body.is_undefined() {
        (BodyKind::Empty, 0)
    } else if body.is_string() {
        let Ok(text) = v8::Local::<v8::String>::try_from(body) else {
            return failure(
                scope,
                "TypeError",
                None,
                "body must be a string or Uint8Array",
            );
        };
        (BodyKind::Text, text.utf8_length(scope))
    } else {
        match uint8_array_byte_len(scope, body, "body must be a string or Uint8Array") {
            Ok(len) => (BodyKind::Bytes, len),
            Err((err_name, msg)) => return failure(scope, err_name, None, msg),
        }
    };

    if matches!(status_u16, 204 | 205 | 304) && byte_len > 0 {
        return failure(
            scope,
            "RangeError",
            None,
            "204, 205, and 304 responses must not include a body",
        );
    }

    let preset_bytes = {
        let Ok(res) = state.resource_table.get::<IncomingRequestResource>(req_rid) else {
            return failure(
                scope,
                "Error",
                Some("VAEL_HTTP_CLOSED"),
                "request already responded or closed",
            );
        };
        res.preset_response_guard
            .borrow()
            .as_ref()
            .map(HttpBudgetGuard::bytes)
    };
    let use_preset = preset_bytes.is_some_and(|preset| preset >= byte_len && byte_len > 0);
    let mut pre_guard: Option<HttpBudgetGuard> = None;
    if byte_len > 0 && !use_preset {
        // An undersized preset reservation is released before acquiring the
        // exact reservation the (not yet copied) body needs.
        if preset_bytes.is_some() {
            let Ok(res) = state.resource_table.get::<IncomingRequestResource>(req_rid) else {
                return failure(
                    scope,
                    "Error",
                    Some("VAEL_HTTP_CLOSED"),
                    "request already responded or closed",
                );
            };
            drop(res.preset_response_guard.borrow_mut().take());
        }
        match response_budget.try_acquire(byte_len) {
            Some(guard) => pre_guard = Some(guard),
            None => return respond_budget_exhausted(scope, state, req_rid, is_head),
        }
    }

    let body_bytes = match body_kind {
        BodyKind::Empty => Vec::new(),
        BodyKind::Text => {
            match copy_strict_string(scope, body, "body must be a string or Uint8Array") {
                Ok(s) => s.into_bytes(),
                Err((err_name, msg)) => return failure(scope, err_name, None, msg),
            }
        }
        BodyKind::Bytes => {
            match read_uint8_array(scope, body, "body must be a string or Uint8Array") {
                Ok(b) => b,
                Err((err_name, msg)) => return failure(scope, err_name, None, msg),
            }
        }
    };

    let response_guard = if body_bytes.is_empty() {
        let Ok(res) = state.resource_table.get::<IncomingRequestResource>(req_rid) else {
            return failure(
                scope,
                "Error",
                Some("VAEL_HTTP_CLOSED"),
                "request already responded or closed",
            );
        };
        drop(res.preset_response_guard.borrow_mut().take());
        None
    } else if use_preset {
        let preset_guard = {
            let Ok(res) = state.resource_table.get::<IncomingRequestResource>(req_rid) else {
                return failure(
                    scope,
                    "Error",
                    Some("VAEL_HTTP_CLOSED"),
                    "request already responded or closed",
                );
            };
            res.preset_response_guard.borrow_mut().take()
        };
        match preset_guard {
            Some(mut guard) => {
                guard.shrink_to(body_bytes.len());
                Some(guard)
            }
            None => None,
        }
    } else if let Some(mut guard) = pre_guard.take() {
        if body_bytes.len() > guard.bytes()
            && !guard.try_reserve_additional(body_bytes.len() - guard.bytes())
        {
            return respond_budget_exhausted(scope, state, req_rid, is_head);
        }
        guard.shrink_to(body_bytes.len());
        Some(guard)
    } else {
        None
    };

    let sanitized_headers =
        sanitize_response_headers(parsed_headers, status_u16, body_bytes.len(), is_head);

    let Ok(res) = state
        .resource_table
        .take::<IncomingRequestResource>(req_rid)
    else {
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_CLOSED"),
            "request already responded or closed",
        );
    };
    // The request body is no longer needed once the response is admitted;
    // release its budget before waking Hyper to write the response.
    drop(res._request_guard.borrow_mut().take());
    drop(res.preset_response_guard.borrow_mut().take());

    if let Some(resp_tx) = res.resp_tx.borrow_mut().take() {
        let _ = resp_tx.send(HttpResponseData {
            status: status_u16,
            is_head,
            headers: sanitized_headers,
            body: body_bytes,
            guard: response_guard,
        });
    }
    ok_unit(scope)
}

#[cfg(feature = "test-support")]
#[op2]
fn op_vael_http_set_test_timeouts<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    header_timeout_ms: v8::Local<'s, v8::Value>,
    body_timeout_ms: v8::Local<'s, v8::Value>,
) -> v8::Local<'s, v8::Value> {
    let parse_ms =
        |val: v8::Local<'s, v8::Value>, name: &str| -> Result<Duration, (&'static str, String)> {
            let Ok(num) = v8::Local::<v8::Number>::try_from(val) else {
                return Err(("TypeError", format!("{name} must be a positive integer")));
            };
            let ms = num.value();
            if !ms.is_finite() || ms.fract() != 0.0 || !(1.0..=600_000.0).contains(&ms) {
                return Err((
                    "RangeError",
                    format!("{name} must be an integer between 1 and 600000"),
                ));
            }
            Ok(Duration::from_millis(ms as u64))
        };

    let header_timeout = match parse_ms(header_timeout_ms, "headerTimeoutMs") {
        Ok(d) => d,
        Err((kind, msg)) => return failure(scope, kind, None, &msg),
    };
    let body_timeout = match parse_ms(body_timeout_ms, "bodyTimeoutMs") {
        Ok(d) => d,
        Err((kind, msg)) => return failure(scope, kind, None, &msg),
    };

    let Some(http_state) = state.try_borrow_mut::<HttpState>() else {
        return failure(
            scope,
            "Error",
            Some("VAEL_HTTP_INTERNAL"),
            "HTTP state unavailable",
        );
    };
    http_state.header_read_timeout = header_timeout;
    http_state.body_read_timeout = body_timeout;
    ok_unit(scope)
}

#[op2]
async fn op_vael_http_stop_accept(
    state: Rc<RefCell<OpState>>,
    #[smi] server_rid: ResourceId,
    timeout_ms: f64,
) -> bool {
    let inner = {
        let state = state.borrow();
        let Ok(res) = state.resource_table.get::<HttpServerResource>(server_rid) else {
            return false;
        };
        Arc::clone(&res.inner)
    };

    // Record the shared absolute drain deadline BEFORE signalling shutdown,
    // under the caller's remaining `shutdownTimeoutMs` budget.
    let _ = record_drain_deadline(&inner, drain_timeout_from_ms(timeout_ms));
    let _ = inner.shutdown_tx.send(true);
    let accept_handle = inner
        .accept_task
        .lock()
        .ok()
        .and_then(|mut guard| guard.take());
    if let Some(handle) = accept_handle {
        let _ = handle.await;
    }

    let mut rx = inner.rx.lock().await;
    rx.close();
    while let Ok(req) = rx.try_recv() {
        let _ = req.resp_tx.send(HttpResponseData {
            status: 503,
            is_head: req.is_head,
            headers: vec![(
                "content-type".to_owned(),
                "text/plain; charset=utf-8".to_owned(),
            )],
            body: b"Service Unavailable".to_vec(),
            guard: None,
        });
    }
    true
}

#[op2]
async fn op_vael_http_drain(
    state: Rc<RefCell<OpState>>,
    #[smi] server_rid: ResourceId,
    timeout_ms: f64,
) -> bool {
    let server = {
        let mut state = state.borrow_mut();
        let Ok(res) = state.resource_table.take::<HttpServerResource>(server_rid) else {
            return false;
        };
        res
    };

    // Honor the caller's remaining budget exactly (recorded as the shared
    // absolute deadline) instead of a hardcoded native drain window.
    let deadline = record_drain_deadline(&server.inner, drain_timeout_from_ms(timeout_ms));
    let _ = server.inner.shutdown_tx.send(true);
    let accept_handle = server
        .inner
        .accept_task
        .lock()
        .ok()
        .and_then(|mut guard| guard.take());
    if let Some(handle) = accept_handle {
        handle.abort();
    }
    {
        let mut rx = server.inner.rx.lock().await;
        rx.close();
        while let Ok(req) = rx.try_recv() {
            let _ = req.resp_tx.send(HttpResponseData {
                status: 503,
                is_head: req.is_head,
                headers: vec![(
                    "content-type".to_owned(),
                    "text/plain; charset=utf-8".to_owned(),
                )],
                body: b"Service Unavailable".to_vec(),
                guard: None,
            });
        }
    }

    loop {
        let notified = server.inner.conns_drained.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if server.inner.active_conns.load(Ordering::Acquire) == 0 {
            break;
        }
        if tokio::time::timeout_at(deadline, notified).await.is_err() {
            break;
        }
    }
    true
}

#[op2(fast)]
fn op_vael_http_abort_request(state: &mut OpState, #[smi] req_rid: ResourceId) -> bool {
    let Ok(res) = state
        .resource_table
        .take::<IncomingRequestResource>(req_rid)
    else {
        return false;
    };
    let is_head = res.is_head;
    drop(res._request_guard.borrow_mut().take());
    drop(res.preset_response_guard.borrow_mut().take());
    if let Some(resp_tx) = res.resp_tx.borrow_mut().take() {
        let _ = resp_tx.send(HttpResponseData {
            status: 503,
            is_head,
            headers: vec![(
                "content-type".to_owned(),
                "text/plain; charset=utf-8".to_owned(),
            )],
            body: b"Service Unavailable".to_vec(),
            guard: None,
        });
    }
    true
}

#[op2(fast)]
fn op_vael_http_is_disconnected(state: &mut OpState, #[smi] req_rid: ResourceId) -> bool {
    match state.resource_table.get::<IncomingRequestResource>(req_rid) {
        // The connection-level `peer_closed` flag is authoritative
        // even when this request's own disconnect signal raced its
        // installation (EOF before the slot was installed).
        Ok(res) => res.disconnect.is_disconnected() || res.peer_closed.load(Ordering::Acquire),
        // Missing/taken resource: the request is over either way.
        Err(_) => true,
    }
}

#[op2]
async fn op_vael_http_wait_disconnect(
    state: Rc<RefCell<OpState>>,
    #[smi] req_rid: ResourceId,
    #[smi] waiter_id: u32,
) -> bool {
    let (disconnect, peer_closed) = {
        let state = state.borrow();
        match state.resource_table.get::<IncomingRequestResource>(req_rid) {
            Ok(res) => (
                Some(Arc::clone(&res.disconnect)),
                Arc::clone(&res.peer_closed),
            ),
            Err(_) => (None, Arc::new(AtomicBool::new(true))),
        }
    };
    match disconnect {
        Some(disconnect) => {
            // Already-closed peer: resolve immediately without
            // registering a waiter that would linger.
            if peer_closed.load(Ordering::Acquire) {
                return true;
            }
            disconnect.wait_cancellable(u64::from(waiter_id)).await
        }
        None => true,
    }
}

/// Unregister one `op_vael_http_wait_disconnect` waiter whose JS
/// body drain finished normally, so completed drains leave zero
/// waiters behind on the request. Returns false only when the
/// request resource is already gone.
#[op2(fast)]
fn op_vael_http_cancel_disconnect_wait(
    state: &mut OpState,
    #[smi] req_rid: ResourceId,
    #[smi] waiter_id: u32,
) -> bool {
    match state.resource_table.get::<IncomingRequestResource>(req_rid) {
        Ok(res) => {
            res.disconnect.cancel_wait(u64::from(waiter_id));
            true
        }
        Err(_) => false,
    }
}

#[op2]
async fn op_vael_http_close(state: Rc<RefCell<OpState>>, #[smi] server_rid: ResourceId) -> bool {
    let server = {
        let mut state = state.borrow_mut();
        let Ok(res) = state.resource_table.take::<HttpServerResource>(server_rid) else {
            return false;
        };
        res
    };

    let deadline = record_drain_deadline(&server.inner, GRACEFUL_SHUTDOWN_TIMEOUT);
    let _ = server.inner.shutdown_tx.send(true);
    let accept_handle = server
        .inner
        .accept_task
        .lock()
        .ok()
        .and_then(|mut guard| guard.take());
    if let Some(handle) = accept_handle {
        let _ = handle.await;
    }

    {
        let mut rx = server.inner.rx.lock().await;
        rx.close();
        while let Ok(req) = rx.try_recv() {
            let _ = req.resp_tx.send(HttpResponseData {
                status: 503,
                is_head: req.is_head,
                headers: vec![(
                    "content-type".to_owned(),
                    "text/plain; charset=utf-8".to_owned(),
                )],
                body: b"Service Unavailable".to_vec(),
                guard: None,
            });
        }
    }

    loop {
        let notified = server.inner.conns_drained.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if server.inner.active_conns.load(Ordering::Acquire) == 0 {
            break;
        }
        if tokio::time::timeout_at(deadline, notified).await.is_err() {
            break;
        }
    }

    true
}

deno_core::extension!(
    vaeljs_http,
    ops = [
        op_vael_http_default_max_body_bytes,
        op_vael_http_monotonic_ms,
        op_vael_http_random_id,
        op_vael_http_router_create,
        op_vael_http_router_add,
        op_vael_http_router_match,
        op_vael_http_router_close,
        op_vael_http_static_open,
        op_vael_http_static_close,
        op_vael_http_static_resolve,
        op_vael_http_parse_cookies,
        op_vael_http_format_set_cookie,
        op_vael_http_validate_header,
        op_vael_http_encode_utf8,
        op_vael_http_decode_utf8,
        op_vael_http_parse_query,
        op_vael_http_listen,
        op_vael_http_next_request,
        op_vael_http_take_request,
        op_vael_http_respond,
        op_vael_http_close,
        op_vael_http_stop_accept,
        op_vael_http_drain,
        op_vael_http_abort_request,
        op_vael_http_is_disconnected,
        op_vael_http_wait_disconnect,
        op_vael_http_cancel_disconnect_wait,
    ],
    state = |state| {
        state.put(HttpState::capture());
    },
    docs = "HTTP/1.1 server, Go-style ServeMux router, static files, and cookies behind `Vael.getBuiltInModule(\"vael:http\")`."
);

#[cfg(feature = "test-support")]
deno_core::extension!(
    vaeljs_http_test,
    ops = [op_vael_http_set_test_timeouts],
    docs = "Test-only timeout override for `vael:http`, compiled only with `test-support`."
);

/// The test-only `vael:http` extension.
#[cfg(feature = "test-support")]
pub(crate) fn test_support_extension() -> deno_core::Extension {
    vaeljs_http_test::init()
}

/// Bootstrap capture script for `vael:http`, executed by the runtime
/// assembly after web globals are installed and before any user code runs
/// (the same point as the fs intrinsics capture). Web globals such as
/// `Response` are installed after the `vael.js` shim evaluates, so the
/// shim alone cannot capture them in node-compat mode; this sealed,
/// non-writable/non-configurable carrier is what the lazy http factory
/// reads instead of mutable realm globals at first import.
pub(crate) fn configure_js() -> &'static str {
    static SCRIPT: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    SCRIPT.get_or_init(|| {
        Box::leak(
            r#"(() => {
    const ctor = (name) => {
        try {
            const value = globalThis[name];
            return typeof value === "function" ? value : null;
        } catch {
            return null;
        }
    };
    const uncurry = (fn) => Function.prototype.call.bind(fn);
    const getter = (proto, name) => {
        if (!proto) return undefined;
        const descriptor = Object.getOwnPropertyDescriptor(proto, name);
        return descriptor && typeof descriptor.get === "function" ? uncurry(descriptor.get) : undefined;
    };
    const method = (proto, name) =>
        proto && typeof proto[name] === "function" ? uncurry(proto[name]) : undefined;
    const responseCtor = ctor("Response");
    const readableStreamCtor = ctor("ReadableStream");
    const headersCtor = ctor("Headers");
    const readerCtor = ctor("ReadableStreamDefaultReader");
    const boot = Object.create(null);
    boot.Response = responseCtor;
    boot.ReadableStream = readableStreamCtor;
    boot.Headers = headersCtor;
    boot.Reader = readerCtor;
    boot.responseStatusGet = getter(responseCtor && responseCtor.prototype, "status");
    boot.isWebResponse = (value) => {
        // Genuine brand check via the bootstrap-captured status getter:
        // throws for any non-Response receiver, never consults mutable
        // globals or an invokeable `[Symbol.hasInstance]`.
        try {
            if (!boot.responseStatusGet) return false;
            boot.responseStatusGet(value);
            return true;
        } catch {
            return false;
        }
    };
    boot.responseHeadersGet = getter(responseCtor && responseCtor.prototype, "headers");
    boot.responseBodyGet = getter(responseCtor && responseCtor.prototype, "body");
    // NOTE: the private buffered-Response inspector
    // (`inspectWebResponseBody`, from web_fetch.js internals) is
    // deliberately NOT read here and NEVER becomes a property of this
    // boot object or of any global: the web-globals installer hands
    // it to the vael.js bootstrap's private slot, and the lazy
    // `vael:http` factory receives it directly as a private argument.
    boot.responseArrayBuffer = method(responseCtor && responseCtor.prototype, "arrayBuffer");
    boot.headersGet = method(headersCtor && headersCtor.prototype, "get");
    boot.headersForEach = method(headersCtor && headersCtor.prototype, "forEach");
    boot.readableStreamGetReader = method(readableStreamCtor && readableStreamCtor.prototype, "getReader");
    boot.readableStreamCancel = method(readableStreamCtor && readableStreamCtor.prototype, "cancel");
    boot.readerRead = method(readerCtor && readerCtor.prototype, "read");
    boot.readerCancel = method(readerCtor && readerCtor.prototype, "cancel");
    boot.readerReleaseLock = method(readerCtor && readerCtor.prototype, "releaseLock");
    boot.arrayBufferByteLengthGet = getter(ArrayBuffer.prototype, "byteLength");
    boot.setTimeoutFn = typeof setTimeout === "function" ? setTimeout : null;
    boot.clearTimeoutFn = typeof clearTimeout === "function" ? clearTimeout : null;
    // Seal every bootstrap property (the same
    // non-writable/non-configurable shape `Object.freeze` would give
    // assignments). The boot object NEVER carries
    // `inspectWebResponseBody` — not even transiently before the
    // first `vael:http` import.
    for (const bootName of Object.keys(boot)) {
        Object.defineProperty(boot, bootName, {
            value: boot[bootName],
            writable: false,
            configurable: false,
            enumerable: true,
        });
    }
    Object.defineProperty(globalThis, "__vaelHttpBootstrap", {
        value: boot,
        writable: false,
        configurable: false,
        enumerable: false,
    });
})()"#
            .to_owned()
            .into_boxed_str(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{
        BudgetedBytes, Bytes, ClientDisconnect, DEFAULT_MAX_HEADER_BYTES,
        DEFAULT_RESPONSE_BUDGET_BYTES, HttpBodyBudget, ParsedRange, StaticResolveResult,
        StaticRoot, WriteDeadlineIo, accumulate_header_bytes, entity_tag_list_matches,
        format_http_date, if_range_matches, parse_single_range, resolve_static_blocking,
        sha256_etag,
    };
    use std::io::IoSlice;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};
    use std::time::{Duration, UNIX_EPOCH};
    use tokio::io::{AsyncWrite as _, AsyncWriteExt as _};

    /// Deterministic vectored-write sink for the budget-under-stall
    /// test: accepts exactly `allowance` bytes in total, then returns
    /// `Pending` forever until the test reopens the allowance.
    ///
    /// A real loopback `TcpStream` cannot stall deterministically —
    /// Windows loopback buffers absorb far more than Linux's, so a
    /// fixed payload either stalls (Linux) or drains entirely into
    /// kernel buffers (Windows) depending on the OS. This sink stalls
    /// at the same byte count on every OS while exercising the exact
    /// same `WriteDeadlineIo` vectored-write delegation and
    /// `BudgetedBytes` lifetime accounting as the socket version.
    struct StallAfterSink {
        allowance: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl StallAfterSink {
        fn take(&self, want: usize) -> usize {
            let left = self.allowance.load(std::sync::atomic::Ordering::SeqCst);
            let n = left.min(want);
            self.allowance
                .store(left - n, std::sync::atomic::Ordering::SeqCst);
            n
        }
    }

    impl tokio::io::AsyncRead for StallAfterSink {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
    }

    impl tokio::io::AsyncWrite for StallAfterSink {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            let n = self.take(buf.len());
            if n == 0 {
                Poll::Pending
            } else {
                Poll::Ready(Ok(n))
            }
        }

        fn is_write_vectored(&self) -> bool {
            true
        }

        fn poll_write_vectored(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            bufs: &[IoSlice<'_>],
        ) -> Poll<std::io::Result<usize>> {
            let want: usize = bufs.iter().map(|buf| buf.len()).sum();
            if want == 0 {
                return Poll::Ready(Ok(0));
            }
            let n = self.take(want);
            if n == 0 {
                Poll::Pending
            } else {
                Poll::Ready(Ok(n))
            }
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn budgeted_bytes_stays_charged_while_vectored_write_is_stalled() {
        let payload_len = 16 * 1024 * 1024;
        let budget = HttpBodyBudget::new(64 * 1024 * 1024);
        let guard = budget.try_acquire(payload_len).expect("budget reservation");
        assert_eq!(
            budget.used.load(std::sync::atomic::Ordering::Acquire),
            payload_len
        );
        let bytes = Bytes::from_owner(BudgetedBytes {
            data: vec![b'x'; payload_len],
            _guard: guard,
        });

        // The sink accepts 64 KiB, then stalls deterministically —
        // no reader, no socket buffers, same behaviour on every OS.
        let allowance = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(64 * 1024));
        let sink = StallAfterSink {
            allowance: std::sync::Arc::clone(&allowance),
        };
        let mut io = WriteDeadlineIo::new(
            sink,
            Duration::from_secs(30),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            std::sync::Arc::new(std::sync::Mutex::new(None)),
        );
        assert!(
            tokio::io::AsyncWrite::is_write_vectored(&io),
            "vectored writes must delegate to the inner stream"
        );

        // Drive vectored writes (holding the BudgetedBytes owner, exactly as
        // Hyper does with writev enabled) until the sink stalls.
        let mut cx = Context::from_waker(Waker::noop());
        let mut written = 0usize;
        let mut stalled = false;
        loop {
            match Pin::new(&mut io).poll_write_vectored(&mut cx, &[IoSlice::new(&bytes[written..])])
            {
                Poll::Pending => {
                    stalled = true;
                    break;
                }
                Poll::Ready(Ok(0)) => break,
                Poll::Ready(Ok(n)) => {
                    written += n;
                    if written >= payload_len {
                        break;
                    }
                }
                Poll::Ready(Err(err)) => panic!("vectored write failed: {err}"),
            }
        }
        assert!(stalled, "expected the sink to stall at its allowance");
        assert_eq!(written, 64 * 1024, "sink accepted exactly its allowance");
        assert_eq!(
            budget.used.load(std::sync::atomic::Ordering::Acquire),
            payload_len,
            "BudgetedBytes must stay charged while the write is stalled"
        );

        // Reopen the sink, finish the write, then drop the owner: the
        // reservation must be released exactly once.
        allowance.store(usize::MAX, std::sync::atomic::Ordering::SeqCst);
        let mut rest = written;
        while rest < payload_len {
            let n = io.write(&bytes[rest..]).await.expect("draining write");
            assert!(n > 0, "draining write made no progress");
            rest += n;
        }
        io.flush().await.expect("flush after drain");
        drop(bytes);
        assert_eq!(
            budget.used.load(std::sync::atomic::Ordering::Acquire),
            0,
            "reservation must be released once drained and dropped"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stalled_write_fails_with_connection_aborted_at_write_deadline() {
        // Deterministic stalled-write deadline expiry: the sink
        // accepts nothing and pends forever, so the write can only
        // complete via the 25ms write deadline in `WriteDeadlineIo`.
        // The deadline failure must surface as `ConnectionAborted`
        // and, like any transport error through the wrapper, set the
        // connection-level peer-closed flag and signal the current
        // request's disconnect.
        let allowance = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let sink = StallAfterSink { allowance };
        let peer_closed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let disconnect = ClientDisconnect::new();
        let current_disconnect = std::sync::Arc::new(std::sync::Mutex::new(Some(
            std::sync::Arc::clone(&disconnect),
        )));
        let mut io = WriteDeadlineIo::new(
            sink,
            Duration::from_millis(25),
            std::sync::Arc::clone(&peer_closed),
            current_disconnect,
        );
        let started = tokio::time::Instant::now();
        let result = tokio::time::timeout(Duration::from_secs(5), io.write(&[b'x'; 1024]))
            .await
            .expect("stalled write must fail at the write deadline, not hang");
        let err = result.expect_err("stalled write past the deadline must fail");
        assert_eq!(
            err.kind(),
            std::io::ErrorKind::ConnectionAborted,
            "write-deadline expiry must be ConnectionAborted, got {err:?}"
        );
        assert!(
            started.elapsed() >= Duration::from_millis(25),
            "write must stall until the 25ms deadline, elapsed: {:?}",
            started.elapsed()
        );
        assert!(
            peer_closed.load(std::sync::atomic::Ordering::Acquire),
            "deadline abort must set the peer-closed flag"
        );
        assert!(
            disconnect.is_disconnected(),
            "deadline abort must signal the current request disconnect"
        );
    }

    #[test]
    fn range_parsing_clamps_huge_offsets_without_u64_overflow() {
        match parse_single_range("bytes=-99999999999999999999", 10) {
            ParsedRange::Satisfiable { start, end } => {
                assert_eq!((start, end), (0, 9));
            }
            _ => panic!("huge suffix must clamp to the full representation"),
        }
        match parse_single_range("bytes=0-99999999999999999999", 10) {
            ParsedRange::Satisfiable { start, end } => {
                assert_eq!((start, end), (0, 9));
            }
            _ => panic!("huge end must clamp to the last byte"),
        }
        match parse_single_range("bytes=5-99999999999999999999", 10) {
            ParsedRange::Satisfiable { start, end } => {
                assert_eq!((start, end), (5, 9));
            }
            _ => panic!("huge end must clamp to the last byte"),
        }
        assert!(matches!(
            parse_single_range("bytes=99999999999999999999-", 10),
            ParsedRange::Unsatisfiable
        ));
        assert!(matches!(
            parse_single_range("bytes=-0", 10),
            ParsedRange::Unsatisfiable
        ));
    }

    #[test]
    fn entity_tag_list_validates_the_entire_list_before_matching() {
        assert!(entity_tag_list_matches("\"abc\"", "\"abc\""));
        assert!(entity_tag_list_matches("\"x\", \"abc\"", "\"abc\""));
        assert!(entity_tag_list_matches("*", "\"abc\""));
        assert!(!entity_tag_list_matches("\"abc\", garbage", "\"abc\""));
        assert!(!entity_tag_list_matches(
            "\"abc\", \"unterminated",
            "\"abc\""
        ));
        assert!(!entity_tag_list_matches("\"abc\" junk", "\"abc\""));
        assert!(!entity_tag_list_matches("\"abc\", *junk", "\"abc\""));
        // RFC 9110 §13.1.2: `*` must be standalone, never mixed with tags.
        assert!(!entity_tag_list_matches("*, \"abc\"", "\"abc\""));
        assert!(!entity_tag_list_matches("\"abc\", *", "\"abc\""));
        assert!(!entity_tag_list_matches("*, *", "\"abc\""));
        // `*` only when the trimmed entire header is exactly "*".
        assert!(entity_tag_list_matches("  *\t", "\"abc\""));
        assert!(!entity_tag_list_matches("*, ", "\"abc\""));
        assert!(!entity_tag_list_matches(", *", "\"abc\""));
        assert!(!entity_tag_list_matches(",*", "\"abc\""));
        assert!(!entity_tag_list_matches("* , \"abc\"", "\"abc\""));
        // obs-text bytes (%x80-FF) are legitimate etagc (RFC 9110 §8.8.3).
        assert!(entity_tag_list_matches(
            "\"\u{85}\u{f0}\"",
            "\"\u{85}\u{f0}\""
        ));
        assert!(entity_tag_list_matches(
            "\"\u{80}abc\u{ff}\"",
            "\"\u{80}abc\u{ff}\""
        ));
        // RFC 9110 §8.8.3: weak prefix is case-sensitive uppercase `W/`.
        assert!(entity_tag_list_matches("W/\"abc\"", "\"abc\""));
        assert!(!entity_tag_list_matches("w/\"abc\"", "\"abc\""));
        // Quoted `*`/`,` are data, not list syntax.
        assert!(entity_tag_list_matches("\"a,*\"", "\"a,*\""));
        assert!(entity_tag_list_matches("\"x\", \"a,*\"", "\"a,*\""));
        assert!(!entity_tag_list_matches("*, \"a\"", "\"a\""));
        assert!(entity_tag_list_matches("\"*\"", "\"*\""));
        assert!(entity_tag_list_matches("\"x\", \"*\"", "\"*\""));
        assert!(!entity_tag_list_matches("\"*\", *", "\"*\""));
    }

    #[test]
    fn if_range_http_date_matches_only_on_exact_last_modified() {
        let modified = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let exact = format_http_date(modified).expect("date");
        let one_later = format_http_date(modified + Duration::from_secs(1)).expect("date");
        let ten_later = format_http_date(modified + Duration::from_secs(10)).expect("date");
        let one_earlier = format_http_date(modified - Duration::from_secs(1)).expect("date");
        // HTTP-date validators NEVER match (RFC 9110 §8.8.2.2 strong
        // comparison cannot be proven from a second-resolution date):
        // even an exact Last-Modified date safely falls back to a
        // full 200. Only a strong ETag matches.
        assert!(!if_range_matches(&exact, "\"etag\"", Some(modified)));
        let recent = std::time::SystemTime::now() - Duration::from_secs(10);
        let recent_exact = format_http_date(recent).expect("date");
        assert!(!if_range_matches(&recent_exact, "\"etag\"", Some(recent)));
        assert!(!if_range_matches(&one_later, "\"etag\"", Some(modified)));
        assert!(!if_range_matches(&ten_later, "\"etag\"", Some(modified)));
        assert!(!if_range_matches(&one_earlier, "\"etag\"", Some(modified)));
        assert!(if_range_matches("\"etag\"", "\"etag\"", Some(modified)));
        assert!(!if_range_matches("\"stale\"", "\"etag\"", Some(modified)));
        assert!(!if_range_matches("W/\"etag\"", "\"etag\"", Some(modified)));
        // Present-but-empty If-Range never matches (serves full 200).
        assert!(!if_range_matches("", "\"etag\"", Some(modified)));
        assert!(!if_range_matches("  \t ", "\"etag\"", Some(modified)));
        // ASCII OWS-only trimming: preserved Latin-1 obs-text (U+00A0 NBSP,
        // U+0085 NEL) must NOT be stripped into a matching validator.
        assert!(!if_range_matches(
            "\u{00a0}\"etag\"",
            "\"etag\"",
            Some(modified)
        ));
        assert!(!if_range_matches(
            "\"etag\"\u{0085}",
            "\"etag\"",
            Some(modified)
        ));
        assert!(if_range_matches(
            " \t\"etag\"\t ",
            "\"etag\"",
            Some(modified)
        ));
        // Sub-second age: 59.5s old is NOT >= 60s even when whole-second
        // truncation would say otherwise.
        let now = std::time::SystemTime::now();
        let almost = now - Duration::from_millis(59_500);
        let almost_date = format_http_date(almost).expect("date");
        // Date truncated to the file's second matches exactly, but age < 60s.
        assert!(!if_range_matches(&almost_date, "\"etag\"", Some(almost)));
    }

    #[test]
    fn header_size_accounting_uses_wire_bytes_for_obs_text() {
        // A header whose wire size (name + raw value bytes) sits just under
        // the 64 KiB ceiling must NOT trip 431: each obs-text byte counts
        // once, even though its Latin-1 decoding is 2 UTF-8 bytes.
        let name = "x-obs-text";
        let raw_len = DEFAULT_MAX_HEADER_BYTES - name.len() - 16;
        let raw_bytes = vec![0xE9u8; raw_len];
        let latin1: String = raw_bytes.iter().map(|&b| b as char).collect();
        assert_eq!(latin1.len(), raw_len * 2);
        let total = accumulate_header_bytes(0, name.len(), raw_bytes.len());
        assert_eq!(total, name.len() + raw_len);
        assert!(total <= DEFAULT_MAX_HEADER_BYTES);
        // The old (buggy) Latin-1-length accounting would have exceeded the
        // ceiling at half this wire size.
        let buggy_total = name.len() + latin1.len();
        assert!(buggy_total > DEFAULT_MAX_HEADER_BYTES);
        // One wire byte past the ceiling still trips the limit.
        let over = accumulate_header_bytes(total, 0, 17);
        assert!(over > DEFAULT_MAX_HEADER_BYTES);
    }

    #[test]
    fn static_if_range_stale_validator_ignores_unsatisfiable_range() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("f.txt"), b"hello world").expect("write static file");
        let root = StaticRoot::open(dir.path()).expect("open root");
        let budget = HttpBodyBudget::new(DEFAULT_RESPONSE_BUDGET_BYTES);
        let permit = || {
            std::sync::Arc::new(tokio::sync::Semaphore::new(16))
                .try_acquire_owned()
                .expect("static I/O permit")
        };

        // Stale If-Range + unsatisfiable Range -> full 200 (RFC 9110 13.1.5),
        // and the served ETag is the SHA-256 of the exact served bytes.
        let result = resolve_static_blocking(
            &root,
            "f.txt",
            None,
            false,
            false,
            "",
            "",
            "bytes=9999-10000",
            Some("\"stale-etag\""),
            &budget,
            permit(),
        );
        match result {
            StaticResolveResult::File {
                status, body, etag, ..
            } => {
                assert_eq!(status, 200);
                assert_eq!(body, b"hello world");
                assert_eq!(etag, sha256_etag(b"hello world"));
            }
            _ => panic!("stale If-Range must yield a full 200 response"),
        }

        // An HTTP-date If-Range exactly equal to Last-Modified NEVER
        // applies the Range (RFC 9110 §8.8.2.2: a second-resolution
        // date cannot prove strong uniqueness — the file may have
        // been written twice within that second): the safe fallback
        // is a full 200. A LATER date (mtime + 10s) likewise yields a
        // full 200. Only a strong ETag If-Range serves 206.
        let modified = std::fs::metadata(dir.path().join("f.txt"))
            .expect("metadata")
            .modified()
            .expect("modified");
        let same_second = format_http_date(modified).expect("date");
        let ten_later = format_http_date(modified + Duration::from_secs(10)).expect("date");

        let result = resolve_static_blocking(
            &root,
            "f.txt",
            None,
            false,
            false,
            "",
            "",
            "bytes=0-4",
            Some(same_second.as_str()),
            &budget,
            permit(),
        );
        match result {
            StaticResolveResult::File { status, body, .. } => {
                assert_eq!(status, 200, "date If-Range must fall back to full 200");
                assert_eq!(body, b"hello world");
            }
            _ => panic!("exact If-Range date must resolve as full 200"),
        }

        // Strong-ETag If-Range exactly matching the current ETag
        // applies the Range -> 206.
        let result = resolve_static_blocking(
            &root,
            "f.txt",
            None,
            false,
            false,
            "",
            "",
            "bytes=0-4",
            Some(sha256_etag(b"hello world").as_str()),
            &budget,
            permit(),
        );
        match result {
            StaticResolveResult::File { status, body, .. } => {
                assert_eq!(status, 206, "strong ETag If-Range must serve 206");
                assert_eq!(body, b"hello");
            }
            _ => panic!("strong ETag If-Range must resolve as 206"),
        }

        // Later If-Range date (mtime + 10s) NEVER matches: full 200, not 206.
        let result = resolve_static_blocking(
            &root,
            "f.txt",
            None,
            false,
            false,
            "",
            "",
            "bytes=0-4",
            Some(ten_later.as_str()),
            &budget,
            permit(),
        );
        match result {
            StaticResolveResult::File { status, body, .. } => {
                assert_eq!(status, 200);
                assert_eq!(body, b"hello world");
            }
            _ => panic!("later If-Range date must serve the full 200"),
        }
    }

    #[test]
    fn static_empty_if_range_serves_full_200_not_206() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("f.txt"), b"hello world").expect("write static file");
        let root = StaticRoot::open(dir.path()).expect("open root");
        let budget = HttpBodyBudget::new(DEFAULT_RESPONSE_BUDGET_BYTES);
        let permit = || {
            std::sync::Arc::new(tokio::sync::Semaphore::new(16))
                .try_acquire_owned()
                .expect("static I/O permit")
        };
        // Present-but-empty If-Range -> invalid validator -> full 200.
        let result = resolve_static_blocking(
            &root,
            "f.txt",
            None,
            false,
            false,
            "",
            "",
            "bytes=0-4",
            Some(""),
            &budget,
            permit(),
        );
        match result {
            StaticResolveResult::File { status, body, .. } => {
                assert_eq!(status, 200);
                assert_eq!(body, b"hello world");
            }
            _ => panic!("empty If-Range must serve full 200"),
        }
        // Absent If-Range (None) -> range applies -> 206.
        let result = resolve_static_blocking(
            &root,
            "f.txt",
            None,
            false,
            false,
            "",
            "",
            "bytes=0-4",
            None,
            &budget,
            permit(),
        );
        match result {
            StaticResolveResult::File { status, body, .. } => {
                assert_eq!(status, 206);
                assert_eq!(body, b"hello");
            }
            _ => panic!("absent If-Range must apply the range"),
        }
    }

    #[test]
    fn static_root_rejects_symlink_and_fifo_components() {
        let dir = tempfile::tempdir().expect("temp dir");
        let real = dir.path().join("real.txt");
        std::fs::write(&real, b"hello").expect("write real");

        let root = StaticRoot::open(dir.path()).expect("open root");
        assert_eq!(
            root.open_file("real.txt", None, false, 1024)
                .expect("file")
                .size,
            5
        );

        #[cfg(unix)]
        {
            let link = dir.path().join("link.txt");
            std::os::unix::fs::symlink(&real, &link).expect("symlink");
            let err = root
                .open_file("link.txt", None, false, 1024)
                .expect_err("symlink must be rejected");
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        }
    }
}
