//! Tokio-backed HTTP/2 client and server ops for V8 `node:http2`.
//!
//! The module is optional: it is compiled only with the `node-http2` feature,
//! which implies `node-compat` (the JS module is registered only there). It is
//! never compiled for wasm and uses the pure-Rust [`h2`] crate over [`tokio`]
//! `TcpStream` (h2c) or `tokio_rustls` (TLS with ALPN).
//!
//! It bounds pending handshakes separately from sessions and streams, caps
//! write buffers and read events, and ties receive credit to downstream
//! delivery. It rejects `SharedArrayBuffer` writes at the JS boundary and
//! fails closed on TLS verification or ALPN negotiation.
//!
//! `h2 0.4.21` limitations are reported honestly rather than emulated:
//! `Ping` is always opaque (no custom 8-byte payload), a client session has
//! no post-handshake `settings()` sender, and a client cannot send `GOAWAY`
//! (its connection future owns the codec) or GOAWAY debug data. The QuickJS
//! transport in `vaeljs-lite-core/src/node_http2.rs` implements those on
//! `simoom-h2 0.2.0`.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use deno_core::JsBuffer;
use deno_core::OpState;
use deno_core::op2;
use deno_error::{AdditionalProperties, JsErrorClass, PropertyValue};
use h2::client::{Connection, ResponseFuture, SendRequest};
use h2::{PingPong, SendStream};
use http::header::{HeaderName, HeaderValue};
use http::{HeaderMap, Method, Request, Response, StatusCode, Uri, Version};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{
    Mutex as AsyncMutex, Notify, OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch,
};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::node_net_tls_dns::{
    PemOrArray, ServerAddressInfo, ServerAuthContext, TlsConnectOpts, TlsListenOpts,
    build_http2_tls_server_config, build_tls_client_config, register_accepted_tls_stream,
};

const MAX_OPEN_HTTP2_SERVERS: usize = 64;
const MAX_OPEN_HTTP2_SESSIONS: usize = 128;
// One reserved handshake per listener, plus an isolate-wide shared pool.
const MAX_SHARED_PENDING_HANDSHAKES: usize = 64;
const MAX_PENDING_HANDSHAKES_PER_LISTENER: usize = 16;
const MAX_HTTP1_FALLBACK_CONNECTIONS: usize = 128;
const MAX_SERVER_CONCURRENT_STREAMS: u32 = 256;
const MAX_SERVER_EVENT_BACKLOG: usize = 32;
const MAX_SERVER_STREAM_BACKLOG: usize = 64;
const MAX_OPEN_HTTP2_STREAMS: usize = 4096;
const MAX_HTTP2_HEADERS: usize = 256;
const MAX_HTTP2_HEADER_BYTES: usize = 64 * 1024;
/// Hard bound applied to every decoded response/informational/trailer head.
const MAX_HTTP2_RESPONSE_HEADERS: usize = 256;
const MAX_HTTP2_RESPONSE_HEADER_BYTES: usize = 64 * 1024;
const MAX_LOCAL_HEADER_TABLE_SIZE: u32 = 64 * 1024;
const MAX_LOCAL_HEADER_LIST_SIZE: u32 = 64 * 1024;
const MAX_LOCAL_CONCURRENT_STREAMS: u32 = 100;
const MAX_LOCAL_INITIAL_WINDOW_SIZE: u32 = 65_535;
/// Largest advertised `SETTINGS_MAX_FRAME_SIZE`, matching the Lite cap
/// (NH2-13). Smaller valid caller values are honored on both engines.
const MAX_LOCAL_FRAME_SIZE: u32 = 65_536;
const DEFAULT_LOCAL_FRAME_SIZE: u32 = 16_384;
const MAX_HTTP2_INFORMATIONAL_RESPONSES: usize = 8;
const MAX_HTTP2_WRITE_CHUNK: usize = 16 * 1024 * 1024;
/// Aggregate bytes queued for upload across every stream in one isolate.
const MAX_HTTP2_WRITE_BUDGET: usize = 16 * 1024 * 1024;
/// Per-stream command backpressure (commands may each hold a large budget).
const MAX_HTTP2_COMMAND_BACKLOG: usize = 64;
/// Bound on queued stream events; data is split into bounded slices.
const MAX_HTTP2_EVENT_BACKLOG: usize = 4;
const MAX_HTTP2_DATA_EVENT: usize = 64 * 1024;
/// Finished event queues retained until delivered; JS normally drains them
/// immediately, and `stream_close` removes abandoned ones.
const MAX_FINISHED_HTTP2_STREAMS: usize = 8192;
/// Bound on reserved-but-uncommitted write chunks. Each reservation already
/// consumes part of `MAX_HTTP2_WRITE_BUDGET`, so this only caps bookkeeping.
const MAX_HTTP2_WRITE_RESERVATIONS: usize = 4096;
/// Per-stream cap on simultaneously reserved write chunks.
const MAX_HTTP2_WRITE_RESERVATIONS_PER_STREAM: usize = MAX_HTTP2_COMMAND_BACKLOG;
/// Finished session channels retained only until `session_next` drains the
/// terminal event, or the session is explicitly closed/destroyed. Eviction
/// never launders into a clean end: a missing id is always an error.
const MAX_FINISHED_HTTP2_SESSIONS: usize = 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Bounded grace for h2's connection task to flush queued DATA/END_STREAM
/// frames before a graceful close tears down the transport.
const CLOSE_FLUSH_GRACE: Duration = Duration::from_millis(50);
/// Preserve final response frames after a clean peer shutdown, but do not
/// let an abandoned JS reader hold the connection's permit indefinitely.
const CLOSE_READ_GRACE: Duration = Duration::from_secs(1);

struct StreamEvents {
    data: AsyncMutex<mpsc::Receiver<Http2StreamEvent>>,
    terminal: watch::Receiver<Option<Http2StreamEvent>>,
}

type StreamEventReceiver = Arc<StreamEvents>;

// h2 0.4.21 queues informational heads internally before this wrapper can
// poll them. We poll concurrently with final response delivery and enforce a
// local count/byte ceiling before forwarding each head; the dependency's
// internal queue itself is not flow-controlled by DATA credit.

// ---------------------------------------------------------------------------
// Isolate-wide permits
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum PermitKind {
    Server,
    Session,
    Stream,
}

/// One admission slot. Acquired before allocating or awaiting I/O and released
/// by `Drop` on every terminal path, so failures and cancellations cannot leak
/// capacity.
struct Permit {
    inner: Arc<Http2Inner>,
    kind: PermitKind,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let counter = match self.kind {
            PermitKind::Server => &self.inner.server_permits,
            PermitKind::Session => &self.inner.session_permits,
            PermitKind::Stream => &self.inner.stream_permits,
        };
        counter.fetch_sub(1, Ordering::SeqCst);
    }
}

fn try_acquire(counter: &AtomicUsize, max: usize) -> bool {
    counter
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
            (current < max).then_some(current + 1)
        })
        .is_ok()
}

// ---------------------------------------------------------------------------
// Per-isolate state
// ---------------------------------------------------------------------------

/// Receive-side credit is released only when JS reports that it consumed data.
struct ConsumeState {
    flow: Option<h2::FlowControl>,
    received: u64,
    released: u64,
    eof: bool,
}

type ConsumeRef = Arc<std::sync::Mutex<ConsumeState>>;

fn release_remaining(consume: &ConsumeRef) {
    if let Ok(mut state) = consume.lock() {
        let remaining = state.received.saturating_sub(state.released);
        if let Some(mut flow) = state.flow.take()
            && remaining > 0
            && flow.release_capacity(remaining as usize).is_ok()
        {
            state.released += remaining;
        }
    }
}

fn cleanup_consume(inner: &Http2Inner, session_id: u32, stream_id: u32) {
    if let Ok(mut map) = inner.streams_consume.lock()
        && let Some(consume) = map.remove(&(session_id, stream_id))
    {
        release_remaining(&consume);
    }
}

fn retire_consumed(inner: &Http2Inner, key: (u32, u32)) {
    if let Ok(mut map) = inner.streams_consume.lock()
        && map.get(&key).is_some_and(|consume| {
            let Ok(mut state) = consume.lock() else {
                return false;
            };
            if !state.eof || state.received != state.released {
                return false;
            }
            state.flow = None;
            true
        })
    {
        map.remove(&key);
    }
}

struct Http2Inner {
    next_id: AtomicU32,
    servers: std::sync::Mutex<HashMap<u32, Arc<ServerEntry>>>,
    sessions: std::sync::Mutex<HashMap<u32, SessionSlot>>,
    /// Finished session event channels retained until `session_next` drains the
    /// terminal event. These hold no session permit.
    finished_sessions:
        std::sync::Mutex<HashMap<u32, Arc<AsyncMutex<mpsc::Receiver<Http2SessionEvent>>>>>,
    finished_streams: std::sync::Mutex<HashMap<(u32, u32), StreamEventReceiver>>,
    streams_consume: std::sync::Mutex<HashMap<(u32, u32), ConsumeRef>>,
    write_reservations: std::sync::Mutex<HashMap<u32, WriteReservation>>,
    next_reservation: AtomicU32,
    server_permits: AtomicUsize,
    session_permits: AtomicUsize,
    shared_handshakes: Arc<Semaphore>,
    fallback_connections: Arc<Semaphore>,
    stream_permits: AtomicUsize,
    write_budget: Arc<Semaphore>,
}

/// A write chunk whose bytes have been budgeted but not yet copied or queued.
/// The permit is attached to `SendCmd::Data` on commit; it is dropped when the
/// reservation is cancelled, its stream/session terminates, or it is unused.
struct WriteReservation {
    session_id: u32,
    stream_id: u32,
    len: u32,
    _permit: OwnedSemaphorePermit,
}

impl Default for Http2Inner {
    fn default() -> Self {
        Self {
            next_id: AtomicU32::new(0),
            servers: std::sync::Mutex::new(HashMap::new()),
            sessions: std::sync::Mutex::new(HashMap::new()),
            finished_sessions: std::sync::Mutex::new(HashMap::new()),
            finished_streams: std::sync::Mutex::new(HashMap::new()),
            streams_consume: std::sync::Mutex::new(HashMap::new()),
            write_reservations: std::sync::Mutex::new(HashMap::new()),
            next_reservation: AtomicU32::new(0),
            server_permits: AtomicUsize::new(0),
            session_permits: AtomicUsize::new(0),
            shared_handshakes: Arc::new(Semaphore::new(MAX_SHARED_PENDING_HANDSHAKES)),
            fallback_connections: Arc::new(Semaphore::new(MAX_HTTP1_FALLBACK_CONNECTIONS)),
            stream_permits: AtomicUsize::new(0),
            write_budget: Arc::new(Semaphore::new(MAX_HTTP2_WRITE_BUDGET)),
        }
    }
}

impl Http2Inner {
    fn alloc_id(&self) -> u32 {
        loop {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if id != 0 {
                return id;
            }
        }
    }

    fn acquire_session(self: &Arc<Self>) -> Option<Permit> {
        try_acquire(&self.session_permits, MAX_OPEN_HTTP2_SESSIONS).then(|| Permit {
            inner: Arc::clone(self),
            kind: PermitKind::Session,
        })
    }

    fn acquire_stream(self: &Arc<Self>) -> Option<Permit> {
        try_acquire(&self.stream_permits, MAX_OPEN_HTTP2_STREAMS).then(|| Permit {
            inner: Arc::clone(self),
            kind: PermitKind::Stream,
        })
    }

    fn alloc_reservation(&self) -> u32 {
        loop {
            let id = self
                .next_reservation
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1);
            if id != 0 {
                return id;
            }
        }
    }

    fn drop_stream_reservations(&self, session_id: u32, stream_id: u32) {
        if let Ok(mut reservations) = self.write_reservations.lock() {
            reservations.retain(|_, reservation| {
                reservation.session_id != session_id || reservation.stream_id != stream_id
            });
        }
    }

    fn drop_session_reservations(&self, session_id: u32) {
        if let Ok(mut reservations) = self.write_reservations.lock() {
            reservations.retain(|_, reservation| reservation.session_id != session_id);
        }
    }

    /// Retains a finished session's event channel for a delayed reader. When the
    /// table is full the oldest channel is evicted; a later lookup for any
    /// missing id reports lost terminal state instead of a clean end, so no
    /// eviction marker is needed or can expire.
    fn retain_finished_session(
        &self,
        id: u32,
        events: Arc<AsyncMutex<mpsc::Receiver<Http2SessionEvent>>>,
    ) {
        let Ok(mut finished) = self.finished_sessions.lock() else {
            return;
        };
        if finished.len() >= MAX_FINISHED_HTTP2_SESSIONS
            && let Some(oldest) = finished.keys().copied().min()
        {
            finished.remove(&oldest);
        }
        finished.insert(id, events);
    }

    /// An explicit close/destroy discards a session's terminal state cleanly.
    /// A later lookup then reports missing state, which JS treats as the
    /// expected end of a locally closed session.
    fn forget_finished_session(&self, id: u32) {
        if let Ok(mut finished) = self.finished_sessions.lock() {
            finished.remove(&id);
        }
    }

    fn close_all(&self) {
        if let Ok(mut servers) = self.servers.lock() {
            for (_, entry) in servers.drain() {
                entry.cancel.send_replace(true);
            }
        }
        if let Ok(mut finished) = self.finished_streams.lock() {
            finished.clear();
        }
        if let Ok(mut finished) = self.finished_sessions.lock() {
            finished.clear();
        }
        if let Ok(mut consume) = self.streams_consume.lock() {
            consume.clear();
        }
        if let Ok(mut reservations) = self.write_reservations.lock() {
            reservations.clear();
        }
        if let Ok(mut sessions) = self.sessions.lock() {
            for (_, slot) in sessions.drain() {
                slot.shared.capacity_notify.notify_waiters();
                let _ = slot.shared.cancel.send(true);
                let _ = slot.shared.closed.send_replace(true);
                if let Ok(mut streams) = slot.shared.streams.lock() {
                    streams.clear();
                }
            }
        }
    }
}

struct SessionSlot {
    shared: Arc<SessionShared>,
    _permit: Option<Permit>,
}

struct SessionShared {
    id: u32,
    send: AsyncMutex<Option<SendRequest<Bytes>>>,
    /// Wakes request tasks parked on `poll_ready` capacity (NH2-07) without
    /// holding the session `send` mutex across the wait.
    capacity_notify: Arc<Notify>,
    ping: AsyncMutex<Option<PingPong>>,
    events: Arc<AsyncMutex<mpsc::Receiver<Http2SessionEvent>>>,
    streams: std::sync::Mutex<HashMap<u32, Arc<StreamEntry>>>,
    cancel: watch::Sender<bool>,
    closing: AtomicBool,
    closed: watch::Sender<bool>,
    authority: String,
    scheme: String,
    server_control: Option<mpsc::Sender<ServerControl>>,
}

/// Bridges an `h2` readiness waker to a session `Notify`, so a request task
/// can release the `send` mutex while parked on stream capacity (NH2-07).
struct CapacityWake(Arc<Notify>);

impl std::task::Wake for CapacityWake {
    fn wake(self: Arc<Self>) {
        self.0.notify_waiters();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.notify_waiters();
    }
}

impl SessionShared {
    fn request_close(&self) {
        if self.closing.swap(true, Ordering::SeqCst) {
            return;
        }
        self.maybe_finish_close();
    }

    fn maybe_finish_close(&self) {
        if self.server_control.is_some() || !self.closing.load(Ordering::SeqCst) {
            return;
        }
        let empty = self
            .streams
            .lock()
            .map(|streams| streams.is_empty())
            .unwrap_or(true);
        if empty {
            let _ = self.closed.send_replace(true);
        }
    }
}

/// Per-stream terminal coordination shared by the send and receive drivers.
struct StreamState {
    id: u32,
    session_id: u32,
    session: std::sync::Weak<SessionShared>,
    inner: std::sync::Weak<Http2Inner>,
    cancel: watch::Sender<bool>,
    events: StreamEventReceiver,
    terminal: Option<watch::Sender<Option<Http2StreamEvent>>>,
    request_method: Option<Method>,
    consume: ConsumeRef,
    close_code: AtomicU32,
    suppress_reset: AtomicBool,
    send_done: AtomicBool,
    recv_done: watch::Sender<bool>,
    cleaned: AtomicBool,
    discard_events: AtomicBool,
    _permit: Permit,
}

fn publish_finished(
    finished: &mut HashMap<(u32, u32), StreamEventReceiver>,
    key: (u32, u32),
    events: StreamEventReceiver,
) {
    if finished.len() >= MAX_FINISHED_HTTP2_STREAMS
        && let Some(oldest) = finished.keys().copied().min()
    {
        finished.remove(&oldest);
    }
    finished.insert(key, events);
}

fn mark_stream_done(state: &Arc<StreamState>, send_done: bool, recv_done: bool) {
    if send_done {
        state.send_done.store(true, Ordering::SeqCst);
    }
    if recv_done {
        state.recv_done.send_replace(true);
    }
    if state.send_done.load(Ordering::SeqCst)
        && *state.recv_done.borrow()
        && !state.cleaned.swap(true, Ordering::SeqCst)
    {
        let session = state.session.upgrade();
        // Publish the buffered event queue before dropping the live entry so a
        // concurrent `stream_next` can never observe neither.
        if let Some(inner) = state.inner.upgrade() {
            // Terminal stream: no reserved write chunk can still be committed.
            inner.drop_stream_reservations(state.session_id, state.id);
            if state
                .terminal
                .as_ref()
                .is_some_and(|terminal| terminal.borrow().is_some())
            {
                cleanup_consume(&inner, state.session_id, state.id);
            }
            if let Ok(mut finished) = inner.finished_streams.lock()
                && !state.discard_events.load(Ordering::SeqCst)
                && !session.as_ref().is_some_and(|session| {
                    session.server_control.is_some() && *session.cancel.borrow()
                })
            {
                publish_finished(
                    &mut finished,
                    (state.session_id, state.id),
                    Arc::clone(&state.events),
                );
            }
        }
        if let Some(session) = session {
            if let Ok(mut streams) = session.streams.lock() {
                streams.remove(&state.id);
            }
            session.maybe_finish_close();
        }
    }
}

struct StreamEntry {
    commands: mpsc::Sender<StreamCommand>,
    state: Arc<StreamState>,
}

/// Per-isolate HTTP/2 session table stored in `OpState`.
#[derive(Default)]
pub(crate) struct NodeHttp2State {
    inner: Arc<Http2Inner>,
}

impl Drop for NodeHttp2State {
    fn drop(&mut self) {
        self.inner.close_all();
    }
}

fn http2_state(state: &Rc<RefCell<OpState>>) -> Arc<Http2Inner> {
    state.borrow().borrow::<NodeHttp2State>().inner.clone()
}

fn session_entry(inner: &Arc<Http2Inner>, id: u32) -> Result<Arc<SessionShared>, Http2OpError> {
    inner
        .sessions
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 session table poisoned"))?
        .get(&id)
        .map(|slot| Arc::clone(&slot.shared))
        .ok_or_else(|| {
            http2_err(
                "ERR_HTTP2_INVALID_SESSION",
                "The session has been destroyed",
            )
        })
}

fn stream_entry(session: &SessionShared, stream_id: u32) -> Result<Arc<StreamEntry>, Http2OpError> {
    session
        .streams
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 stream table poisoned"))?
        .get(&stream_id)
        .cloned()
        .ok_or_else(|| http2_err("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed"))
}

// ---------------------------------------------------------------------------
// Errors and events
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub(crate) struct Http2OpError {
    class: &'static str,
    code: &'static str,
    message: String,
}

impl Http2OpError {
    fn new(class: &'static str, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Http2OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Http2OpError {}

impl JsErrorClass for Http2OpError {
    fn get_class(&self) -> Cow<'static, str> {
        Cow::Borrowed(self.class)
    }

    fn get_message(&self) -> Cow<'static, str> {
        Cow::Owned(self.message.clone())
    }

    fn get_additional_properties(&self) -> AdditionalProperties {
        Box::new(std::iter::once((
            Cow::Borrowed("code"),
            PropertyValue::String(Cow::Borrowed(self.code)),
        )))
    }

    fn get_ref(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
        self
    }
}

fn http2_err(code: &'static str, message: impl Into<String>) -> Http2OpError {
    let class = match code {
        "ERR_INVALID_ARG_TYPE"
        | "ERR_INVALID_ARG_VALUE"
        | "ERR_INVALID_CHAR"
        | "ERR_INVALID_HTTP_TOKEN"
        | "ERR_INVALID_PROTOCOL"
        | "ERR_HTTP2_HEADER_SINGLE_VALUE"
        | "ERR_HTTP2_INVALID_CONNECTION_HEADERS"
        | "ERR_HTTP2_INVALID_HEADER_NAME"
        | "ERR_HTTP2_INVALID_HEADER_VALUE"
        | "ERR_HTTP2_INVALID_PSEUDOHEADER"
        | "ERR_HTTP2_INVALID_SCHEME"
        | "ERR_HTTP2_INVALID_AUTHORITY" => "TypeError",
        "ERR_OUT_OF_RANGE"
        | "ERR_SOCKET_BAD_PORT"
        | "ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH"
        | "ERR_HTTP2_INVALID_SETTING_VALUE" => "RangeError",
        _ => "Error",
    };
    Http2OpError::new(class, code, message)
}

fn h2_error(error: &h2::Error, context: &str) -> Http2OpError {
    let code = if error.is_go_away() {
        "ERR_HTTP2_GOAWAY_SESSION"
    } else {
        "ERR_HTTP2_STREAM_ERROR"
    };
    Http2OpError::new("Error", code, format!("{context}: {error}"))
}

fn io_error(error: &std::io::Error, context: &str) -> Http2OpError {
    let code = match error.kind() {
        std::io::ErrorKind::AddrInUse => "EADDRINUSE",
        std::io::ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
        std::io::ErrorKind::PermissionDenied => "EACCES",
        std::io::ErrorKind::ConnectionRefused => "ECONNREFUSED",
        std::io::ErrorKind::ConnectionReset => "ECONNRESET",
        std::io::ErrorKind::ConnectionAborted => "ECONNABORTED",
        std::io::ErrorKind::NotFound => "ENOENT",
        std::io::ErrorKind::TimedOut => "ETIMEDOUT",
        std::io::ErrorKind::BrokenPipe => "EPIPE",
        std::io::ErrorKind::UnexpectedEof => "ERR_HTTP2_UNEXPECTED_EOF",
        _ => "EIO",
    };
    Http2OpError::new("Error", code, format!("{context}: {error}"))
}

fn tls_handshake_code(error: &std::io::Error) -> &'static str {
    if let Some(rustls::Error::InvalidCertificate(certificate)) = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<rustls::Error>())
    {
        return match certificate {
            rustls::CertificateError::NotValidForName
            | rustls::CertificateError::NotValidForNameContext { .. } => {
                "ERR_TLS_CERT_ALTNAME_INVALID"
            }
            rustls::CertificateError::UnknownIssuer => "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
            rustls::CertificateError::Expired | rustls::CertificateError::ExpiredContext { .. } => {
                "CERT_HAS_EXPIRED"
            }
            _ => "ERR_TLS_HANDSHAKE_FAILED",
        };
    }
    match error.kind() {
        std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted => "ECONNRESET",
        _ if error
            .to_string()
            .to_ascii_lowercase()
            .contains("self-signed") =>
        {
            "DEPTH_ZERO_SELF_SIGNED_CERT"
        }
        _ if error.to_string().to_ascii_lowercase().contains("alert")
            || error.to_string().to_ascii_lowercase().contains("protocol") =>
        {
            "ERR_SSL_PROTOCOL_ERROR"
        }
        _ => "ERR_TLS_HANDSHAKE_FAILED",
    }
}

fn session_transport_error(error: &h2::Error) -> (String, String) {
    if let Some(io) = error.get_io() {
        let code = match io.kind() {
            std::io::ErrorKind::ConnectionReset => "ECONNRESET",
            std::io::ErrorKind::ConnectionAborted => "ECONNABORTED",
            std::io::ErrorKind::BrokenPipe => "EPIPE",
            std::io::ErrorKind::TimedOut => "ETIMEDOUT",
            _ => "ERR_HTTP2_STREAM_ERROR",
        };
        (code.to_owned(), io.to_string())
    } else {
        ("ERR_HTTP2_STREAM_ERROR".to_owned(), error.to_string())
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Http2SessionEvent {
    Stream {
        id: u32,
        headers: Vec<(String, String)>,
        flags: u8,
        #[serde(rename = "peerMaxConcurrentStreams")]
        peer_max_concurrent_streams: u32,
    },
    Goaway {
        code: u32,
        /// h2 does not expose the received GOAWAY last-stream id; serialized as
        /// `null` rather than fabricating a value.
        #[serde(rename = "lastStreamId")]
        last_stream_id: Option<u32>,
    },
    Error {
        code: String,
        message: String,
    },
    Close {
        drained: bool,
    },
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum Http2StreamEvent {
    Headers {
        status: u16,
        headers: Vec<(String, String)>,
        informational: bool,
    },
    Response {
        status: u16,
        headers: Vec<(String, String)>,
    },
    Data {
        data: Vec<u8>,
    },
    Trailers {
        headers: Vec<(String, String)>,
    },
    End,
    Reset {
        code: u32,
    },
    Error {
        code: String,
        message: String,
        reason: Option<u32>,
    },
}

enum StreamCommand {
    Respond(Response<()>, bool, Option<u64>),
    /// 1xx informational response; the final response follows on the same
    /// stream (RFC 9113 §8.1, `h2::server::SendResponse::send_informational`).
    Informational(Response<()>),
    Write {
        data: Vec<u8>,
        budget: OwnedSemaphorePermit,
    },
    Finish {
        trailers: Option<HeaderMap>,
        reply: Option<oneshot::Sender<Result<(), Http2OpError>>>,
    },
}

// ---------------------------------------------------------------------------
// Options and session info
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Http2Settings {
    #[serde(default)]
    header_table_size: Option<u32>,
    #[serde(default)]
    enable_push: Option<bool>,
    #[serde(default)]
    initial_window_size: Option<u32>,
    #[serde(default)]
    max_frame_size: Option<u32>,
    #[serde(default)]
    max_concurrent_streams: Option<u32>,
    #[serde(default)]
    max_header_list_size: Option<u32>,
    #[serde(default)]
    enable_connect_protocol: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Http2ConnectOpts {
    #[serde(default)]
    protocol: Option<String>,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    servername: Option<String>,
    #[serde(default)]
    reject_unauthorized: Option<bool>,
    #[serde(default)]
    ca: Option<PemOrArray>,
    #[serde(default)]
    cert: Option<PemOrArray>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    min_version: Option<String>,
    #[serde(default)]
    max_version: Option<String>,
    #[serde(default)]
    settings: Option<Http2Settings>,
    #[serde(default)]
    create_connection: Option<serde_json::Value>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Http2SessionInfo {
    id: u32,
    authority: String,
    scheme: String,
    encrypted: bool,
    alpn_protocol: Option<String>,
    protocol: Option<String>,
    remote_address: Option<String>,
    remote_port: Option<u16>,
    local_address: Option<String>,
    local_port: Option<u16>,
}

struct Authority {
    scheme: String,
    host: String,
    port: u16,
    authority: String,
    secure: bool,
}

fn strip_ipv6_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(host)
}

fn normalize_scheme(value: &str) -> String {
    value.trim_end_matches(':').to_ascii_lowercase()
}

fn validate_scheme(scheme: &str) -> Result<(), Http2OpError> {
    if scheme == "http" || scheme == "https" {
        return Ok(());
    }
    Err(http2_err(
        "ERR_INVALID_PROTOCOL",
        format!("Unsupported protocol: {scheme}"),
    ))
}

/// Parses one authority string once, rejecting scheme/option conflicts and
/// opaque `scheme:` forms that are not real URLs or bare `host[:port]`.
fn parse_authority(raw: &str, opts: &Http2ConnectOpts) -> Result<Authority, Http2OpError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(http2_err(
            "ERR_INVALID_ARG_VALUE",
            "The authority must be a non-empty URL or host:port",
        ));
    }
    // Other single-label host:port forms are interpreted as hosts, not URLs.
    let lower = trimmed.to_ascii_lowercase();
    if !trimmed.contains("://") && (lower.starts_with("http:") || lower.starts_with("https:")) {
        return Err(http2_err(
            "ERR_INVALID_PROTOCOL",
            "HTTP authority requires ://",
        ));
    }

    let option_scheme = opts
        .protocol
        .as_deref()
        .map(normalize_scheme)
        .filter(|value| !value.is_empty());

    let (explicit_scheme, host, url_port) =
        if trimmed.contains("://") {
            let url = url::Url::parse(trimmed)
                .map_err(|_| http2_err("ERR_INVALID_ARG_VALUE", "Invalid authority URL"))?;
            let scheme = normalize_scheme(url.scheme());
            if scheme.is_empty() {
                return Err(http2_err(
                    "ERR_INVALID_PROTOCOL",
                    "Authority URL has no scheme",
                ));
            }
            let host = url
                .host_str()
                .ok_or_else(|| http2_err("ERR_INVALID_ARG_VALUE", "Authority URL has no host"))?
                .to_owned();
            (Some(scheme), host, url.port())
        } else {
            // Bare grammar: host[:port], with bracketed IPv6 allowed.
            let (host, port_text) = if let Some(rest) = trimmed.strip_prefix('[') {
                let close = rest.find(']').ok_or_else(|| {
                    http2_err("ERR_INVALID_ARG_VALUE", "Unterminated IPv6 authority")
                })?;
                let host = &rest[..close];
                let after = &rest[close + 1..];
                let port =
                    if after.is_empty() {
                        None
                    } else {
                        Some(after.strip_prefix(':').ok_or_else(|| {
                            http2_err("ERR_INVALID_ARG_VALUE", "Invalid authority")
                        })?)
                    };
                (host, port)
            } else {
                match trimmed.rsplit_once(':') {
                    Some((host, port))
                        if !host.contains(':') && port.chars().all(|c| c.is_ascii_digit()) =>
                    {
                        (host, Some(port))
                    }
                    Some(_) => {
                        return Err(http2_err(
                            "ERR_INVALID_ARG_VALUE",
                            "Invalid authority; expected a URL or host:port",
                        ));
                    }
                    None => (trimmed, None),
                }
            };
            if host.is_empty() {
                return Err(http2_err(
                    "ERR_INVALID_ARG_VALUE",
                    "The authority must include a host",
                ));
            }
            let port = match port_text {
                Some(text) => Some(text.parse::<u16>().map_err(|_| {
                    http2_err("ERR_SOCKET_BAD_PORT", "Port should be > 0 and < 65536")
                })?),
                None => None,
            };
            (None, host.to_owned(), port)
        };

    let scheme = match (explicit_scheme.as_deref(), option_scheme.as_deref()) {
        (Some(url_scheme), Some(opt)) if url_scheme != opt => {
            return Err(http2_err(
                "ERR_INVALID_PROTOCOL",
                format!("The URL scheme ({url_scheme}) conflicts with the protocol option ({opt})"),
            ));
        }
        (Some(url_scheme), _) => url_scheme.to_owned(),
        (None, Some(opt)) => opt.to_owned(),
        (None, None) => "http".to_owned(),
    };
    validate_scheme(&scheme)?;

    let secure = scheme == "https";
    let default_port = if secure { 443 } else { 80 };
    let url_host = host;
    let host = opts.host.clone().unwrap_or(url_host);
    let port = opts.port.or(url_port).unwrap_or(default_port);
    if port == 0 {
        return Err(http2_err(
            "ERR_SOCKET_BAD_PORT",
            "Port should be > 0 and < 65536",
        ));
    }
    let host_for_authority = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.clone()
    };
    let authority = if port == default_port {
        host_for_authority
    } else {
        format!("{host_for_authority}:{port}")
    };
    Ok(Authority {
        scheme,
        host: strip_ipv6_brackets(&host).to_owned(),
        port,
        authority,
        secure,
    })
}

// ---------------------------------------------------------------------------
// Connection driver
// ---------------------------------------------------------------------------

trait Http2Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Http2Io for T {}

async fn wait_cancel(cancel: &mut watch::Receiver<bool>) {
    if *cancel.borrow() {
        return;
    }
    let _ = cancel.changed().await;
}

/// Applies a defense-in-depth cap to an already-decoded header list. The
/// builder's `max_header_list_size` also configures h2's local decoder via
/// `codec.set_max_recv_header_list_size` (h2 0.4.21 `client.rs`); this check
/// additionally bounds the map before it is copied into JS-owned values.
fn collect_headers_bounded(
    headers: &http::HeaderMap,
) -> Result<Vec<(String, String)>, Http2OpError> {
    let mut out = Vec::new();
    let mut total = 0usize;
    for (name, value) in headers.iter() {
        if out.len() >= MAX_HTTP2_RESPONSE_HEADERS {
            return Err(http2_err(
                "ERR_HTTP2_HEADER_LIST_SIZE",
                "too many HTTP/2 response headers",
            ));
        }
        // NH2-12: non-UTF-8 (obs-text) values fail the stream closed on
        // both engines instead of being dropped here and lossily converted
        // on Lite. Callers already reset / emit a terminal error on `Err`.
        let Ok(value) = value.to_str() else {
            return Err(http2_err(
                "ERR_HTTP2_INVALID_HEADER_VALUE",
                "Non-UTF-8 HTTP/2 header value",
            ));
        };
        total += name.as_str().len() + value.len();
        if total > MAX_HTTP2_RESPONSE_HEADER_BYTES {
            return Err(http2_err(
                "ERR_HTTP2_HEADER_LIST_SIZE",
                "HTTP/2 response headers exceed 64 KiB",
            ));
        }
        out.push((name.as_str().to_owned(), value.to_owned()));
    }
    Ok(out)
}

async fn drive_session(
    inner: Arc<Http2Inner>,
    shared: Arc<SessionShared>,
    connection: Connection<Box<dyn Http2Io>, Bytes>,
    events: mpsc::Sender<Http2SessionEvent>,
    mut cancel: watch::Receiver<bool>,
) {
    let result = tokio::select! {
        _ = wait_cancel(&mut cancel) => None,
        result = connection => Some(result),
    };
    let drained = if matches!(result, Some(Ok(()))) {
        // h2 may have already read the final DATA/END_STREAM when its
        // connection future completes. Let the stream drivers publish that
        // data before cancellation tears down their receive handles.
        shared.request_close();
        let mut closed = shared.closed.subscribe();
        tokio::select! {
            biased;
            _ = wait_cancel(&mut cancel) => false,
            result = tokio::time::timeout(CLOSE_READ_GRACE, wait_cancel(&mut closed)) => result.is_ok(),
        }
    } else {
        false
    };
    // `None` means an explicit local close/destroy; `Some` is peer/transport
    // termination. Only the latter must survive the removal of the live slot so
    // an undelivered terminal event is never lost.
    let terminated_remotely = result.is_some() && !*cancel.borrow();
    finish_session(
        &inner,
        &shared,
        events,
        result,
        terminated_remotely,
        drained,
    );
}

fn finish_session(
    inner: &Http2Inner,
    shared: &Arc<SessionShared>,
    events: mpsc::Sender<Http2SessionEvent>,
    result: Option<Result<(), h2::Error>>,
    retain_events: bool,
    drained: bool,
) {
    match result {
        Some(Ok(())) => {}
        Some(Err(error)) => {
            if error.is_go_away() && error.is_remote() {
                let code = error.reason().map(u32::from).unwrap_or(0);
                let _ = events.try_send(Http2SessionEvent::Goaway {
                    code,
                    last_stream_id: None,
                });
            } else {
                let (code, message) = session_transport_error(&error);
                let _ = events.try_send(Http2SessionEvent::Error { code, message });
            }
        }
        None => {}
    }
    let _ = shared.closed.send_replace(true);
    // Wake any stream driver or write-budget waiter still parked on this
    // session: the transport is gone, so no further write can be delivered.
    // Capacity waiters must also wake so a parked `op_node_http2_request`
    // re-checks the (now cancelled) session instead of deadlocking (NH2-07).
    shared.capacity_notify.notify_waiters();
    let _ = shared.cancel.send(true);
    if retain_events {
        // Retain the bounded event channel (never the permit) so a delayed
        // `session_next` can still read GOAWAY/Error/Close.
        inner.retain_finished_session(shared.id, Arc::clone(&shared.events));
    }
    // Dropping the `SessionSlot` releases the session permit immediately even
    // though the terminal event remains readable above.
    if let Ok(mut sessions) = inner.sessions.lock()
        && sessions
            .get(&shared.id)
            .map(|slot| Arc::ptr_eq(&slot.shared, shared))
            .unwrap_or(false)
    {
        sessions.remove(&shared.id);
    }
    inner.drop_session_reservations(shared.id);
    let _ = events.try_send(Http2SessionEvent::Close { drained });
}

async fn emit_stream_event(
    events: &mpsc::Sender<Http2StreamEvent>,
    event: Http2StreamEvent,
    cancel: &mut watch::Receiver<bool>,
    session_cancel: &mut watch::Receiver<bool>,
) -> bool {
    tokio::select! {
        _ = wait_cancel(cancel) => false,
        _ = wait_cancel(session_cancel) => false,
        result = events.send(event) => result.is_ok(),
    }
}

enum SendOutcome {
    Sent,
    Cancelled,
    Closed,
    Error(h2::Error),
}

async fn send_all(
    send: &mut SendStream<Bytes>,
    data: &[u8],
    cancel: &mut watch::Receiver<bool>,
    session_cancel: &mut watch::Receiver<bool>,
) -> SendOutcome {
    let mut offset = 0;
    send.reserve_capacity(data.len());
    while offset < data.len() {
        let capacity = send.capacity();
        if capacity == 0 {
            tokio::select! {
                _ = wait_cancel(cancel) => return SendOutcome::Cancelled,
                _ = wait_cancel(session_cancel) => return SendOutcome::Cancelled,
                polled = std::future::poll_fn(|cx| send.poll_capacity(cx)) => {
                    match polled {
                        Some(Ok(_)) => continue,
                        Some(Err(error)) => return SendOutcome::Error(error),
                        None => return SendOutcome::Closed,
                    }
                }
            }
        }
        let take = capacity.min(data.len() - offset);
        if let Err(error) =
            send.send_data(Bytes::copy_from_slice(&data[offset..offset + take]), false)
        {
            return SendOutcome::Error(error);
        }
        offset += take;
    }
    send.reserve_capacity(0);
    SendOutcome::Sent
}

struct SendConfig {
    end_stream: bool,
    expected_length: Option<u64>,
    server: bool,
}

async fn drive_send(
    mut send: SendStream<Bytes>,
    mut commands: mpsc::Receiver<StreamCommand>,
    events: mpsc::Sender<Http2StreamEvent>,
    state: Arc<StreamState>,
    mut cancel: watch::Receiver<bool>,
    mut session_cancel: watch::Receiver<bool>,
    config: SendConfig,
) {
    let mut sent: u64 = 0;

    if config.end_stream {
        if config.server {
            watch_response_reset(&mut send, &events, &state, &mut cancel, &mut session_cancel)
                .await;
            reset_cancelled_send(&mut send, &state, &cancel, &session_cancel);
        }
        mark_stream_done(&state, true, false);
        return;
    }

    loop {
        tokio::select! {
            biased;
            _ = wait_cancel(&mut cancel) => break,
            _ = wait_cancel(&mut session_cancel) => break,
            reset = std::future::poll_fn(|cx| send.poll_reset(cx)), if config.server => {
                let event = match reset {
                    Ok(reason) => Http2StreamEvent::Reset { code: u32::from(reason) },
                    Err(error) => reset_event(&error),
                };
                emit_terminal_and_cancel(&events, &state, event, &mut cancel, &mut session_cancel).await;
                break;
            }
            command = commands.recv() => match command {
                // A late 1xx after the final head is a protocol misuse; ignore
                // it rather than poisoning a response already in flight.
                Some(StreamCommand::Informational(_)) | Some(StreamCommand::Respond(..)) => {}
                Some(StreamCommand::Write { data, budget }) => {
                    if let Some(expected) = config.expected_length
                        && sent + data.len() as u64 > expected
                    {
                        let event = length_error(config.server, "exceeds the declared content-length");
                        if config.server {
                            send.send_reset(h2::Reason::PROTOCOL_ERROR);
                        }
                        emit_terminal_and_cancel(&events, &state, event, &mut cancel, &mut session_cancel).await;
                        break;
                    }
                    match send_all(&mut send, &data, &mut cancel, &mut session_cancel).await {
                        SendOutcome::Sent => {
                            sent += data.len() as u64;
                            drop(budget);
                        }
                        SendOutcome::Cancelled => break,
                        SendOutcome::Closed => {
                            // h2's capacity poll can return None on a peer reset;
                            // it does not carry the reset reason.
                            if config.server {
                                watch_response_reset(&mut send, &events, &state, &mut cancel, &mut session_cancel).await;
                            }
                            break;
                        }
                        SendOutcome::Error(error) => {
                            if config.server {
                                emit_terminal_and_cancel(
                                    &events, &state, reset_event(&error), &mut cancel, &mut session_cancel,
                                ).await;
                                break;
                            }
                            let _ = emit_stream_event(
                                &events,
                                Http2StreamEvent::Error {
                                    code: "ERR_HTTP2_STREAM_ERROR".to_owned(),
                                    message: error.to_string(),
                                    reason: error.reason().map(u32::from),
                                },
                                &mut cancel,
                                &mut session_cancel,
                            ).await;
                            state.suppress_reset.store(true, Ordering::SeqCst);
                            let _ = state.cancel.send(true);
                            break;
                        }
                    }
                }
                Some(StreamCommand::Finish { trailers, reply }) => {
                    if let Some(expected) = config.expected_length
                        && sent != expected
                    {
                        let event = length_error(config.server, "length does not match content-length");
                        if config.server {
                            send.send_reset(h2::Reason::PROTOCOL_ERROR);
                        }
                        if let Some(reply) = reply {
                            let _ = reply.send(Err(http2_err("ERR_HTTP2_STREAM_ERROR",
                                "response body length does not match content-length")));
                        }
                        emit_terminal_and_cancel(&events, &state, event, &mut cancel, &mut session_cancel).await;
                        break;
                    }
                    let result = match trailers {
                        Some(headers) => send.send_trailers(headers),
                        None => send.send_data(Bytes::new(), true),
                    };
                    if let Some(reply) = reply {
                        let _ = reply.send(result.as_ref().map(|_| ())
                            .map_err(|err| h2_error(err, "HTTP/2 response end failed")));
                    }
                    if config.server {
                        if let Err(error) = result {
                            emit_terminal_and_cancel(&events, &state, reset_event(&error), &mut cancel, &mut session_cancel).await;
                        } else {
                            watch_response_reset(&mut send, &events, &state, &mut cancel, &mut session_cancel).await;
                        }
                    } else if let Err(error) = result {
                        let _ = emit_stream_event(
                            &events,
                            Http2StreamEvent::Error {
                                code: "ERR_HTTP2_STREAM_ERROR".to_owned(),
                                message: error.to_string(),
                                reason: error.reason().map(u32::from),
                            },
                            &mut cancel,
                            &mut session_cancel,
                        ).await;
                    }
                    break;
                }
                None => break,
            }
        }
    }

    reset_cancelled_send(&mut send, &state, &cancel, &session_cancel);
    mark_stream_done(&state, true, false);
}

fn reset_cancelled_send(
    send: &mut SendStream<Bytes>,
    state: &StreamState,
    cancel: &watch::Receiver<bool>,
    session_cancel: &watch::Receiver<bool>,
) {
    if !state.suppress_reset.load(Ordering::SeqCst) {
        if *cancel.borrow() {
            send.send_reset(h2::Reason::from(state.close_code.load(Ordering::SeqCst)));
        } else if *session_cancel.borrow() {
            send.send_reset(h2::Reason::CANCEL);
        }
    }
}

fn length_error(server: bool, detail: &str) -> Http2StreamEvent {
    let side = if server { "response" } else { "request" };
    Http2StreamEvent::Error {
        code: "ERR_HTTP2_STREAM_ERROR".to_owned(),
        message: format!("{side} body {detail}"),
        reason: server.then(|| u32::from(h2::Reason::PROTOCOL_ERROR)),
    }
}

async fn watch_response_reset(
    send: &mut SendStream<Bytes>,
    events: &mpsc::Sender<Http2StreamEvent>,
    state: &Arc<StreamState>,
    cancel: &mut watch::Receiver<bool>,
    session_cancel: &mut watch::Receiver<bool>,
) {
    let mut recv_done = state.recv_done.subscribe();
    tokio::select! {
        biased;
        _ = wait_cancel(cancel) => {}
        _ = wait_cancel(session_cancel) => {}
        _ = wait_cancel(&mut recv_done) => {}
        reset = std::future::poll_fn(|cx| send.poll_reset(cx)) => {
            let event = match reset {
                Ok(reason) => Http2StreamEvent::Reset { code: u32::from(reason) },
                Err(error) => reset_event(&error),
            };
            emit_terminal_and_cancel(events, state, event, cancel, session_cancel).await;
        }
    }
}

fn reset_event(error: &h2::Error) -> Http2StreamEvent {
    if let Some(reason) = error.reason() {
        return Http2StreamEvent::Reset {
            code: u32::from(reason),
        };
    }
    Http2StreamEvent::Error {
        code: "ERR_HTTP2_STREAM_ERROR".to_owned(),
        message: error.to_string(),
        reason: None,
    }
}

async fn emit_terminal_and_cancel(
    events: &mpsc::Sender<Http2StreamEvent>,
    state: &Arc<StreamState>,
    event: Http2StreamEvent,
    cancel: &mut watch::Receiver<bool>,
    session_cancel: &mut watch::Receiver<bool>,
) {
    let event = if let Some(terminal) = &state.terminal {
        publish_terminal(terminal, event);
        None
    } else {
        Some(event)
    };
    if let Some(event) = event {
        let _ = emit_stream_event(events, event, cancel, session_cancel).await;
    }
    state.suppress_reset.store(true, Ordering::SeqCst);
    state.cancel.send_replace(true);
}

fn publish_terminal(terminal: &watch::Sender<Option<Http2StreamEvent>>, event: Http2StreamEvent) {
    // Retain the first terminal event without waiting for space behind DATA.
    terminal.send_if_modified(|slot| {
        if slot.is_some() {
            return false;
        }
        *slot = Some(event);
        true
    });
}

async fn drive_recv(
    mut response: ResponseFuture,
    events: mpsc::Sender<Http2StreamEvent>,
    state: Arc<StreamState>,
    mut cancel: watch::Receiver<bool>,
    mut session_cancel: watch::Receiver<bool>,
) {
    let mut informational_count = 0usize;
    loop {
        let informational = std::future::poll_fn(|cx| response.poll_informational(cx));
        tokio::select! {
            biased;
            _ = wait_cancel(&mut cancel) => {
                mark_stream_done(&state, false, true);
                return;
            }
            _ = wait_cancel(&mut session_cancel) => {
                mark_stream_done(&state, false, true);
                return;
            }
            info = informational => {
                match info {
                    Some(Ok(response)) => {
                        // Defensive post-dequeue cap. h2 0.4.21 enqueues 1xx
                        // heads into an unbounded `pending_recv` queue
                        // (proto/streams/recv.rs); bounding that enqueue itself
                        // requires a backend/fork change.
                        informational_count += 1;
                        if informational_count > MAX_HTTP2_INFORMATIONAL_RESPONSES {
                            emit_terminal_and_cancel(
                                &events,
                                &state,
                                Http2StreamEvent::Error {
                                    code: "ERR_HTTP2_HEADER_LIST_SIZE".to_owned(),
                                    message: "too many informational responses".to_owned(),
                                    reason: None,
                                },
                                &mut cancel,
                                &mut session_cancel,
                            ).await;
                            mark_stream_done(&state, false, true);
                            return;
                        }
                        let status = response.status().as_u16();
                        let headers = match collect_headers_bounded(response.headers()) {
                            Ok(headers) => headers,
                            Err(error) => {
                                emit_terminal_and_cancel(
                                    &events,
                                    &state,
                                    Http2StreamEvent::Error {
                                        code: error.code.to_owned(),
                                        message: error.message,
                                        reason: None,
                                    },
                                    &mut cancel,
                                    &mut session_cancel,
                                ).await;
                                mark_stream_done(&state, false, true);
                                return;
                            }
                        };
                        let event = Http2StreamEvent::Headers {
                            status,
                            headers,
                            informational: true,
                        };
                        if !emit_stream_event(&events, event, &mut cancel, &mut session_cancel).await {
                            mark_stream_done(&state, false, true);
                            return;
                        }
                    }
                    Some(Err(error)) => {
                        emit_terminal_and_cancel(
                            &events,
                            &state,
                            reset_event(&error),
                            &mut cancel,
                            &mut session_cancel,
                        ).await;
                        mark_stream_done(&state, false, true);
                        return;
                    }
                    None => break,
                }
            }
        }
    }

    let response = tokio::select! {
        biased;
        _ = wait_cancel(&mut cancel) => {
            mark_stream_done(&state, false, true);
            return;
        }
        _ = wait_cancel(&mut session_cancel) => {
            mark_stream_done(&state, false, true);
            return;
        }
        response = response => match response {
            Ok(response) => response,
            Err(error) => {
                emit_terminal_and_cancel(
                    &events,
                    &state,
                    reset_event(&error),
                    &mut cancel,
                    &mut session_cancel,
                ).await;
                mark_stream_done(&state, false, true);
                return;
            }
        }
    };
    let (parts, body) = response.into_parts();
    let status = parts.status.as_u16();
    let headers = match collect_headers_bounded(&parts.headers) {
        Ok(headers) => headers,
        Err(error) => {
            emit_terminal_and_cancel(
                &events,
                &state,
                Http2StreamEvent::Error {
                    code: error.code.to_owned(),
                    message: error.message,
                    reason: None,
                },
                &mut cancel,
                &mut session_cancel,
            )
            .await;
            mark_stream_done(&state, false, true);
            return;
        }
    };
    if !emit_stream_event(
        &events,
        Http2StreamEvent::Response { status, headers },
        &mut cancel,
        &mut session_cancel,
    )
    .await
    {
        mark_stream_done(&state, false, true);
        return;
    }

    drive_body(body, events, state, cancel, session_cancel).await;
}

async fn drive_body(
    mut body: h2::RecvStream,
    events: mpsc::Sender<Http2StreamEvent>,
    state: Arc<StreamState>,
    mut cancel: watch::Receiver<bool>,
    mut session_cancel: watch::Receiver<bool>,
) {
    if let Ok(mut consume) = state.consume.lock() {
        consume.flow = Some(body.flow_control().clone());
    }
    loop {
        tokio::select! {
            biased;
            _ = wait_cancel(&mut cancel) => {
                mark_stream_done(&state, false, true);
                return;
            }
            _ = wait_cancel(&mut session_cancel) => {
                mark_stream_done(&state, false, true);
                return;
            }
            data = body.data() => {
                match data {
                    Some(Ok(chunk)) => {
                        let len = chunk.len();
                        if let Ok(mut consume) = state.consume.lock() {
                            consume.received += len as u64;
                        }
                        let mut sent_ok = true;
                        for slice in chunk.chunks(MAX_HTTP2_DATA_EVENT) {
                            let event = Http2StreamEvent::Data { data: slice.to_vec() };
                            if !emit_stream_event(&events, event, &mut cancel, &mut session_cancel).await {
                                sent_ok = false;
                                break;
                            }
                        }
                        if !sent_ok {
                            mark_stream_done(&state, false, true);
                            return;
                        }
                    }
                    Some(Err(error)) => {
                        emit_terminal_and_cancel(
                            &events,
                            &state,
                            reset_event(&error),
                            &mut cancel,
                            &mut session_cancel,
                        ).await;
                        mark_stream_done(&state, false, true);
                        return;
                    }
                    None => break,
                }
            }
        }
    }

    let trailers = tokio::select! {
        biased;
        _ = wait_cancel(&mut cancel) => {
            mark_stream_done(&state, false, true);
            return;
        }
        _ = wait_cancel(&mut session_cancel) => {
            mark_stream_done(&state, false, true);
            return;
        }
        trailers = body.trailers() => trailers,
    };
    match trailers {
        Ok(Some(trailers)) => {
            let headers = match validate_trailer_names(&trailers)
                .and_then(|()| collect_headers_bounded(&trailers))
            {
                Ok(headers) => headers,
                Err(error) => {
                    let event = Http2StreamEvent::Error {
                        code: error.code.to_owned(),
                        message: error.message,
                        reason: Some(u32::from(h2::Reason::PROTOCOL_ERROR)),
                    };
                    if let Some(terminal) = &state.terminal {
                        state
                            .close_code
                            .store(u32::from(h2::Reason::PROTOCOL_ERROR), Ordering::SeqCst);
                        publish_terminal(terminal, event);
                        state.cancel.send_replace(true);
                    } else {
                        emit_terminal_and_cancel(
                            &events,
                            &state,
                            event,
                            &mut cancel,
                            &mut session_cancel,
                        )
                        .await;
                    }
                    mark_stream_done(&state, false, true);
                    return;
                }
            };
            if !headers.is_empty()
                && !emit_stream_event(
                    &events,
                    Http2StreamEvent::Trailers { headers },
                    &mut cancel,
                    &mut session_cancel,
                )
                .await
            {
                mark_stream_done(&state, false, true);
                return;
            }
        }
        Ok(None) => {}
        Err(error) => {
            emit_terminal_and_cancel(
                &events,
                &state,
                reset_event(&error),
                &mut cancel,
                &mut session_cancel,
            )
            .await;
            mark_stream_done(&state, false, true);
            return;
        }
    }
    if state.terminal.is_some() {
        if let Ok(mut consume) = state.consume.lock() {
            consume.eof = true;
        }
        if let Some(inner) = state.inner.upgrade() {
            retire_consumed(&inner, (state.session_id, state.id));
        }
    }
    let _ = emit_stream_event(
        &events,
        Http2StreamEvent::End,
        &mut cancel,
        &mut session_cancel,
    )
    .await;
    mark_stream_done(&state, false, true);
}

// ---------------------------------------------------------------------------
// Ops
// ---------------------------------------------------------------------------

fn apply_settings(
    builder: &mut h2::client::Builder,
    settings: &Http2Settings,
) -> Result<(), Http2OpError> {
    builder.header_table_size(
        settings
            .header_table_size
            .unwrap_or(MAX_LOCAL_HEADER_TABLE_SIZE)
            .min(MAX_LOCAL_HEADER_TABLE_SIZE),
    );
    if let Some(value) = settings.enable_push {
        builder.enable_push(value);
    }
    if let Some(value) = settings.initial_window_size
        && value > 2_147_483_647
    {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_SETTING_VALUE",
            "initialWindowSize exceeds 2147483647",
        ));
    }
    builder.initial_window_size(
        settings
            .initial_window_size
            .unwrap_or(MAX_LOCAL_INITIAL_WINDOW_SIZE)
            .min(MAX_LOCAL_INITIAL_WINDOW_SIZE),
    );
    if let Some(value) = settings.max_frame_size
        && !(16_384..=16_777_215).contains(&value)
    {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_SETTING_VALUE",
            "maxFrameSize must be between 16384 and 16777215",
        ));
    }
    builder.max_frame_size(
        settings
            .max_frame_size
            .unwrap_or(DEFAULT_LOCAL_FRAME_SIZE)
            .min(MAX_LOCAL_FRAME_SIZE),
    );
    builder.max_concurrent_streams(
        settings
            .max_concurrent_streams
            .unwrap_or(MAX_LOCAL_CONCURRENT_STREAMS)
            .min(MAX_LOCAL_CONCURRENT_STREAMS),
    );
    // h2 0.4.21's client handshake applies this to the local decoder via
    // `codec.set_max_recv_header_list_size` (client.rs), so it bounds decoding,
    // not only the advertised SETTINGS value.
    builder.max_header_list_size(
        settings
            .max_header_list_size
            .unwrap_or(MAX_LOCAL_HEADER_LIST_SIZE)
            .min(MAX_LOCAL_HEADER_LIST_SIZE),
    );
    if settings.enable_connect_protocol == Some(true) {
        // The h2 client builder has no SETTINGS_ENABLE_CONNECT_PROTOCOL
        // switch; per-request `:protocol` extended CONNECT works, and
        // servers advertise the setting through their own builder.
        return Err(http2_err(
            "ERR_NOT_IMPLEMENTED",
            "enableConnectProtocol is not supported by the Phase 1 HTTP/2 client",
        ));
    }
    Ok(())
}

#[op2]
#[serde]
pub(crate) async fn op_node_http2_connect(
    state: Rc<RefCell<OpState>>,
    #[string] authority: String,
    #[serde] opts: Http2ConnectOpts,
) -> Result<Http2SessionInfo, Http2OpError> {
    let inner = http2_state(&state);
    if opts.create_connection.is_some() {
        return Err(http2_err(
            "ERR_NOT_IMPLEMENTED",
            "node:http2 connect() does not support createConnection() yet",
        ));
    }
    // Reserve before any DNS/TCP/TLS work so a burst of connects cannot all
    // observe an empty table.
    let session_permit = inner.acquire_session().ok_or_else(|| {
        http2_err(
            "ERR_HTTP2_SESSION_LIMIT",
            "maximum open HTTP/2 sessions reached",
        )
    })?;
    let parsed = parse_authority(&authority, &opts)?;

    let tcp = tokio::time::timeout(
        CONNECT_TIMEOUT,
        TcpStream::connect((parsed.host.as_str(), parsed.port)),
    )
    .await
    .map_err(|_| http2_err("ETIMEDOUT", "HTTP/2 TCP connect timed out"))?
    .map_err(|error| io_error(&error, "HTTP/2 TCP connect failed"))?;
    let _ = tcp.set_nodelay(true);
    let local = tcp.local_addr().ok();
    let peer = tcp.peer_addr().ok();

    let (io, alpn_protocol, protocol): (Box<dyn Http2Io>, Option<String>, Option<String>) =
        if parsed.secure {
            // `TlsConnectOpts` implements `Drop` (secret zeroization), so
            // struct-update syntax moving fields out of a default temp is
            // rejected (E0509); build via `Default` + assignment instead.
            let mut tls_opts = TlsConnectOpts::default();
            tls_opts.servername = opts.servername.clone();
            tls_opts.reject_unauthorized = opts.reject_unauthorized;
            tls_opts.ca = opts.ca;
            tls_opts.cert = opts.cert;
            tls_opts.key = opts.key;
            tls_opts.alpn_protocols = Some(vec!["h2".to_owned()]);
            tls_opts.min_version = opts.min_version;
            tls_opts.max_version = opts.max_version;
            let config = build_tls_client_config(&tls_opts)
                .map_err(|error| http2_err(error.code(), error.message().to_owned()))?;
            let sni = opts
                .servername
                .clone()
                .unwrap_or_else(|| parsed.host.clone());
            let server_name = rustls::pki_types::ServerName::try_from(sni)
                .map_err(|_| http2_err("ERR_INVALID_ARG_VALUE", "Invalid TLS servername"))?;
            let connector = TlsConnector::from(config);
            let stream = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
                .await
                .map_err(|_| http2_err("ETIMEDOUT", "HTTP/2 TLS handshake timed out"))?
                .map_err(|error| {
                    http2_err(
                        tls_handshake_code(&error),
                        format!("HTTP/2 TLS handshake failed: {error}"),
                    )
                })?;
            let (_, connection) = stream.get_ref();
            let alpn = connection
                .alpn_protocol()
                .and_then(|value| std::str::from_utf8(value).ok())
                .map(str::to_owned);
            if alpn.as_deref() != Some("h2") {
                // No application bytes (the h2 preface) have been written yet.
                return Err(http2_err(
                    "ERR_HTTP2_NEGOTIATION_FAILED",
                    format!(
                        "TLS peer did not negotiate the \"h2\" ALPN protocol (got {})",
                        alpn.as_deref().unwrap_or("none")
                    ),
                ));
            }
            let protocol = connection.protocol_version().map(|version| match version {
                rustls::ProtocolVersion::TLSv1_2 => "TLSv1.2".to_owned(),
                rustls::ProtocolVersion::TLSv1_3 => "TLSv1.3".to_owned(),
                _ => "TLS".to_owned(),
            });
            (Box::new(stream), alpn, protocol)
        } else {
            (Box::new(tcp), None, None)
        };

    let mut builder = h2::client::Builder::new();
    apply_settings(
        &mut builder,
        opts.settings.as_ref().unwrap_or(&Http2Settings::default()),
    )?;

    let (send, mut connection) = builder
        .handshake::<_, Bytes>(io)
        .await
        .map_err(|error| h2_error(&error, "HTTP/2 handshake failed"))?;
    let ping = connection.ping_pong();
    let (cancel, cancel_rx) = watch::channel(false);
    let (event_tx, event_rx) = mpsc::channel(MAX_HTTP2_EVENT_BACKLOG);
    let (closed, _closed_rx) = watch::channel(false);

    let id = inner.alloc_id();
    let shared = Arc::new(SessionShared {
        id,
        send: AsyncMutex::new(Some(send)),
        capacity_notify: Arc::new(Notify::new()),
        ping: AsyncMutex::new(ping),
        events: Arc::new(AsyncMutex::new(event_rx)),
        streams: std::sync::Mutex::new(HashMap::new()),
        cancel,
        closing: AtomicBool::new(false),
        closed,
        authority: parsed.authority.clone(),
        scheme: parsed.scheme.clone(),
        server_control: None,
    });
    let slot = SessionSlot {
        shared: Arc::clone(&shared),
        _permit: Some(session_permit),
    };
    inner
        .sessions
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 session table poisoned"))?
        .insert(id, slot);
    tokio::spawn(drive_session(
        Arc::clone(&inner),
        shared,
        connection,
        event_tx,
        cancel_rx,
    ));

    let (remote_address, remote_port) = peer
        .map(|addr| (Some(addr.ip().to_string()), Some(addr.port())))
        .unwrap_or((None, None));
    let (local_address, local_port) = local
        .map(|addr| (Some(addr.ip().to_string()), Some(addr.port())))
        .unwrap_or((None, None));

    Ok(Http2SessionInfo {
        id,
        authority: parsed.authority,
        scheme: parsed.scheme,
        encrypted: parsed.secure,
        alpn_protocol,
        protocol,
        remote_address,
        remote_port,
        local_address,
        local_port,
    })
}

/// Resolves the retained terminal-event channel for a session that is no longer
/// live. `Err` reports terminal state that is missing or was evicted before
/// delivery, so an undelivered session can never look like a clean end.
fn retained_finished_session(
    inner: &Arc<Http2Inner>,
    session_id: u32,
) -> Result<Arc<AsyncMutex<mpsc::Receiver<Http2SessionEvent>>>, Http2OpError> {
    inner
        .finished_sessions
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 session table poisoned"))?
        .get(&session_id)
        .cloned()
        .ok_or_else(|| {
            http2_err(
                "ERR_HTTP2_SESSION_ERROR",
                "HTTP/2 session terminal state was lost or evicted",
            )
        })
}

#[op2]
#[serde]
pub(crate) async fn op_node_http2_session_next(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
) -> Result<Option<Http2SessionEvent>, Http2OpError> {
    let inner = http2_state(&state);
    let entry = match session_entry(&inner, session_id) {
        Ok(entry) => entry,
        Err(_) => {
            // The live slot is gone. If the session terminated remotely, its
            // terminal event channel is retained until drained here; any other
            // missing id is lost terminal state and fails closed.
            let events = retained_finished_session(&inner, session_id)?;
            let mut receiver = events.lock().await;
            let event = receiver.recv().await;
            if matches!(event, None | Some(Http2SessionEvent::Close { .. })) {
                // The retained queue is exhausted only after every terminal
                // event was delivered, so the channel can be dropped now.
                if let Ok(mut finished) = inner.finished_sessions.lock() {
                    finished.remove(&session_id);
                }
            }
            return Ok(event);
        }
    };
    let mut receiver = entry.events.lock().await;
    let event = receiver.recv().await;
    if matches!(event, None | Some(Http2SessionEvent::Close { .. })) {
        inner.forget_finished_session(session_id);
    }
    Ok(event)
}

#[op2]
pub(crate) async fn op_node_http2_session_ping(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    #[buffer] payload: JsBuffer,
) -> Result<u32, Http2OpError> {
    if payload.len() != 8 || payload.iter().any(|byte| *byte != 0) {
        // `h2 0.4.21` has no payload-carrying `Ping` constructor: PINGs are
        // always `Ping::opaque()` and the eight payload bytes are generated by
        // the codec. Accepting non-zero caller data here would silently drop
        // it, so the JS layer rejects it before this op.
        return Err(http2_err(
            "ERR_NOT_IMPLEMENTED",
            "h2 0.4.21 cannot carry a custom PING payload",
        ));
    }
    let inner = http2_state(&state);
    let entry = session_entry(&inner, session_id)?;
    let started = Instant::now();
    let mut ping = entry.ping.lock().await;
    let handle = ping
        .as_mut()
        .ok_or_else(|| http2_err("ERR_HTTP2_PING_CANCEL", "PING is no longer available"))?;
    handle
        .ping(h2::Ping::opaque())
        .await
        .map_err(|error| h2_error(&error, "HTTP/2 PING failed"))?;
    Ok(u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX))
}

/// Gracefully drains the session: new streams are refused, active streams run
/// to completion, then the connection is cancelled and the entry reclaimed.
///
/// The drain has no timeout. It ends only when every active stream has reached
/// its terminal state, or when the caller explicitly destroys the session
/// (`cancel`), in which case the teardown below completes the close.
#[op2]
pub(crate) async fn op_node_http2_session_close(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
) -> Result<(), Http2OpError> {
    let inner = http2_state(&state);
    let entry = session_entry(&inner, session_id)?;
    if let Some(control) = &entry.server_control {
        let mut closed = entry.closed.subscribe();
        if !entry.closing.swap(true, Ordering::SeqCst) {
            let _ = control.send(ServerControl::Goaway(0)).await;
        }
        wait_cancel(&mut closed).await;
        return Ok(());
    }
    entry.request_close();
    let mut closed = entry.closed.subscribe();
    // `cancel` is only sent by an explicit `session.destroy()` (or isolate
    // teardown); peer/transport termination sets `closed` instead.
    let mut cancel = entry.cancel.subscribe();
    if !*closed.borrow() && !*cancel.borrow() {
        tokio::select! {
            _ = wait_cancel(&mut cancel) => {}
            _ = closed.changed() => {}
        }
    }
    // All streams have handed END_STREAM to h2. Let the connection driver drain
    // queued frames before dropping the transport.
    tokio::time::sleep(CLOSE_FLUSH_GRACE).await;
    // The driver normally removes the slot; reclaim it here if the peer already
    // went away or the caller destroyed the session mid-drain.
    if let Ok(mut sessions) = inner.sessions.lock()
        && sessions
            .get(&session_id)
            .map(|slot| Arc::ptr_eq(&slot.shared, &entry))
            .unwrap_or(false)
    {
        sessions.remove(&session_id);
    }
    entry.capacity_notify.notify_waiters();
    let _ = entry.cancel.send(true);
    let _ = entry.closed.send_replace(true);
    if let Ok(mut streams) = entry.streams.lock() {
        streams.clear();
    }
    inner.drop_session_reservations(session_id);
    inner.forget_finished_session(session_id);
    Ok(())
}

#[op2]
pub(crate) async fn op_node_http2_session_destroy(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
) -> Result<(), Http2OpError> {
    let inner = http2_state(&state);
    let entry = match inner
        .sessions
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 session table poisoned"))?
        .remove(&session_id)
    {
        Some(slot) => slot.shared,
        None => {
            return Err(http2_err(
                "ERR_HTTP2_INVALID_SESSION",
                "The session has been destroyed",
            ));
        }
    };
    // Wake parked capacity waiters (NH2-07): the session is destroyed, so
    // `op_node_http2_request` must fail fast instead of deadlocking.
    entry.capacity_notify.notify_waiters();
    let _ = entry.cancel.send(true);
    let _ = entry.closed.send_replace(true);
    if let Ok(mut streams) = entry.streams.lock() {
        streams.clear();
    }
    inner.drop_session_reservations(session_id);
    inner.forget_finished_session(session_id);
    if let Ok(mut finished) = inner.finished_streams.lock() {
        finished.retain(|(session, _), _| *session != session_id);
    }
    if let Ok(mut consume) = inner.streams_consume.lock() {
        consume.retain(|(session, _), _| *session != session_id);
    }
    Ok(())
}

fn validate_request_headers(headers: &[(String, String)]) -> Result<(), Http2OpError> {
    if headers.len() > MAX_HTTP2_HEADERS {
        return Err(http2_err(
            "ERR_HTTP2_HEADER_LIST_SIZE",
            "too many HTTP/2 request headers",
        ));
    }
    let total_bytes: usize = headers
        .iter()
        .map(|(name, value)| name.len() + value.len())
        .sum();
    if total_bytes > MAX_HTTP2_HEADER_BYTES {
        return Err(http2_err(
            "ERR_HTTP2_HEADER_LIST_SIZE",
            "HTTP/2 request headers exceed 64 KiB",
        ));
    }
    Ok(())
}

fn build_header_value(
    name: &str,
    value: &str,
    sensitive: &std::collections::HashSet<String>,
) -> Result<HeaderValue, Http2OpError> {
    let mut header_value = HeaderValue::from_str(value).map_err(|_| {
        http2_err(
            "ERR_HTTP2_INVALID_HEADER_VALUE",
            format!("Invalid HTTP/2 header value for {name}"),
        )
    })?;
    if sensitive.contains(name) {
        header_value.set_sensitive(true);
    }
    Ok(header_value)
}

fn reject_edge_whitespace(value: &str) -> Result<(), Http2OpError> {
    if value.starts_with(' ')
        || value.starts_with('\t')
        || value.ends_with(' ')
        || value.ends_with('\t')
    {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_HEADER_VALUE",
            "HTTP/2 header values must not begin or end with whitespace",
        ));
    }
    Ok(())
}

/// Sends one request on `entry`, parking without the session `send` mutex
/// while the peer has no stream capacity (NH2-07).
///
/// The capacity `Notify` is created, pinned, and enabled BEFORE
/// `poll_ready` runs, so a readiness wake racing the poll can never be
/// lost. While parked, session cancellation (destroy/finish) races the
/// notify in a `tokio::select!`, so a destroyed session wakes the waiter
/// promptly with `ERR_HTTP2_INVALID_SESSION` instead of deadlocking.
async fn send_request_when_ready(
    entry: &SessionShared,
    request: Request<()>,
    end_stream: bool,
) -> Result<(ResponseFuture, SendStream<Bytes>), Http2OpError> {
    let mut cancel = entry.cancel.subscribe();
    loop {
        // Register the capacity wakeup before polling readiness: pinning
        // and enabling first closes the lost-wakeup window where h2
        // wakes the capacity waker between `poll_ready` returning
        // Pending and the waiter registering on the `Notify`.
        let notified = entry.capacity_notify.notified();
        tokio::pin!(notified);
        let _ = notified.as_mut().enable();
        // Scope the guard and poll context so they are dropped before
        // the park await below (keeps this future `Send`).
        let parked = {
            let mut guard = entry.send.lock().await;
            let stored = guard.as_mut().ok_or_else(|| {
                http2_err(
                    "ERR_HTTP2_INVALID_SESSION",
                    "The session has been destroyed",
                )
            })?;
            let waker =
                std::task::Waker::from(Arc::new(CapacityWake(Arc::clone(&entry.capacity_notify))));
            let mut cx = std::task::Context::from_waker(&waker);
            match stored.poll_ready(&mut cx) {
                std::task::Poll::Ready(Ok(())) => {
                    return stored
                        .send_request(request, end_stream)
                        .map_err(|error| h2_error(&error, "HTTP/2 request failed"));
                }
                std::task::Poll::Ready(Err(error)) => {
                    return Err(h2_error(&error, "HTTP/2 session closed"));
                }
                std::task::Poll::Pending => true,
            }
        };
        if parked {
            tokio::select! {
                biased;
                _ = wait_cancel(&mut cancel) => {
                    return Err(http2_err(
                        "ERR_HTTP2_INVALID_SESSION",
                        "The session has been destroyed",
                    ));
                }
                _ = &mut notified => {}
            }
        }
    }
}

#[op2]
pub(crate) async fn op_node_http2_request(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    #[serde] headers: Vec<(String, String)>,
    #[serde] sensitive: Vec<String>,
    end_stream: bool,
) -> Result<u32, Http2OpError> {
    validate_request_headers(&headers)?;
    if sensitive.iter().any(|name| name.starts_with(':')) {
        return Err(http2_err(
            "ERR_INVALID_ARG_VALUE",
            "Pseudo-headers cannot be marked sensitive",
        ));
    }

    let inner = http2_state(&state);
    let entry = session_entry(&inner, session_id)?;
    let stream_permit = inner
        .acquire_stream()
        .ok_or_else(|| http2_err("EMFILE", "maximum open HTTP/2 streams reached"))?;

    let sensitive: std::collections::HashSet<String> = sensitive
        .into_iter()
        .map(|name| name.to_ascii_lowercase())
        .collect();

    let mut method = Method::GET;
    let mut path: Option<String> = None;
    let mut scheme_override: Option<String> = None;
    let mut authority_override: Option<String> = None;
    let mut protocol: Option<String> = None;
    let mut host_header: Option<String> = None;
    let mut content_length: Option<u64> = None;
    let mut regular: Vec<(String, String)> = Vec::new();
    for (name, value) in headers {
        match name.as_str() {
            ":method" => {
                method = Method::from_bytes(value.as_bytes()).map_err(|_| {
                    http2_err("ERR_HTTP2_INVALID_HEADER_VALUE", "Invalid :method value")
                })?;
            }
            ":path" => path = Some(value),
            ":scheme" => scheme_override = Some(value),
            ":authority" => authority_override = Some(value),
            ":status" => {
                return Err(http2_err(
                    "ERR_HTTP2_INVALID_PSEUDOHEADER",
                    ":status is a response-only pseudo-header",
                ));
            }
            ":protocol" => {
                if protocol.replace(value).is_some() {
                    return Err(http2_err(
                        "ERR_HTTP2_HEADER_SINGLE_VALUE",
                        "The \":protocol\" pseudo-header must have a single value",
                    ));
                }
            }
            _ if name.starts_with(':') => {
                return Err(http2_err(
                    "ERR_HTTP2_INVALID_PSEUDOHEADER",
                    format!("Unknown HTTP/2 pseudo-header: {name}"),
                ));
            }
            _ => {
                reject_edge_whitespace(&value)?;
                let lower = name.to_ascii_lowercase();
                if lower == "host" {
                    if host_header.replace(value.clone()).is_some() {
                        return Err(http2_err(
                            "ERR_HTTP2_HEADER_SINGLE_VALUE",
                            "The \"host\" header must only have a single value",
                        ));
                    }
                } else if lower == "content-length" {
                    let parsed = value.parse::<u64>().map_err(|_| {
                        http2_err(
                            "ERR_HTTP2_INVALID_HEADER_VALUE",
                            "Invalid content-length value",
                        )
                    })?;
                    if content_length.replace(parsed).is_some() {
                        return Err(http2_err(
                            "ERR_HTTP2_HEADER_SINGLE_VALUE",
                            "The \"content-length\" header must only have a single value",
                        ));
                    }
                }
                regular.push((lower, value));
            }
        }
    }

    if method == Method::CONNECT && protocol.is_none() {
        return Err(http2_err(
            "ERR_NOT_IMPLEMENTED",
            "HTTP/2 CONNECT tunnels are not supported; use RFC 8441 extended CONNECT with :protocol",
        ));
    }
    if protocol.is_some() && method != Method::CONNECT {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_PSEUDOHEADER",
            "The \":protocol\" pseudo-header requires \":method\": \"CONNECT\"",
        ));
    }
    let scheme = scheme_override.unwrap_or_else(|| entry.scheme.clone());
    if scheme != entry.scheme {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_SCHEME",
            "Per-request :scheme must match the session scheme",
        ));
    }
    let authority = authority_override.unwrap_or_else(|| entry.authority.clone());
    if authority != entry.authority {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_AUTHORITY",
            "Per-request :authority must match the session authority",
        ));
    }
    if let Some(host) = host_header.as_deref()
        && host != authority
        && host != entry.authority
    {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_HEADER_VALUE",
            "The Host header conflicts with :authority",
        ));
    }

    let path = path.unwrap_or_else(|| "/".to_owned());
    let uri_text = if path.starts_with('/') {
        format!("{scheme}://{authority}{path}")
    } else if path == "*" && method == Method::OPTIONS {
        "*".to_owned()
    } else {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_HEADER_VALUE",
            "HTTP/2 :path must be origin-form (or \"*\" for OPTIONS)",
        ));
    };
    let uri = Uri::try_from(uri_text.as_str())
        .map_err(|_| http2_err("ERR_HTTP2_INVALID_HEADER_VALUE", "Invalid :path value"))?;
    if end_stream && content_length.is_some_and(|length| length != 0) {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_HEADER_VALUE",
            "A request with content-length must not set endStream before sending a body",
        ));
    }
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .version(Version::HTTP_2);
    for (name, value) in regular {
        let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
            http2_err(
                "ERR_HTTP2_INVALID_HEADER_NAME",
                format!("Invalid HTTP/2 header name: {name}"),
            )
        })?;
        let header_value = build_header_value(&name, &value, &sensitive)?;
        builder = builder.header(header_name, header_value);
    }
    let mut request = builder
        .body(())
        .map_err(|error| http2_err("ERR_HTTP2_INVALID_HEADER_VALUE", error.to_string()))?;
    if let Some(protocol) = protocol.as_deref() {
        request
            .extensions_mut()
            .insert(h2::ext::Protocol::from(protocol));
    }

    // NH2-07: park on peer stream capacity without holding the session
    // `send` mutex (see `send_request_when_ready`).
    let (response, send_stream) = send_request_when_ready(&entry, request, end_stream).await?;
    let stream_id = u32::from(send_stream.stream_id());

    let (state, command_rx, event_tx) =
        register_stream(&inner, &entry, stream_id, stream_permit, None)?;
    let stream_cancel_rx = state.cancel.subscribe();
    tokio::spawn(drive_send(
        send_stream,
        command_rx,
        event_tx.clone(),
        Arc::clone(&state),
        stream_cancel_rx.clone(),
        entry.cancel.subscribe(),
        SendConfig {
            end_stream,
            expected_length: content_length,
            server: false,
        },
    ));
    tokio::spawn(drive_recv(
        response,
        event_tx,
        state,
        stream_cancel_rx,
        entry.cancel.subscribe(),
    ));
    Ok(stream_id)
}

type StreamDriverParts = (
    Arc<StreamState>,
    mpsc::Receiver<StreamCommand>,
    mpsc::Sender<Http2StreamEvent>,
);

fn register_stream(
    inner: &Arc<Http2Inner>,
    entry: &Arc<SessionShared>,
    stream_id: u32,
    stream_permit: Permit,
    request_method: Option<Method>,
) -> Result<StreamDriverParts, Http2OpError> {
    let session_id = entry.id;
    let (command_tx, command_rx) = mpsc::channel(MAX_HTTP2_COMMAND_BACKLOG);
    let (event_tx, event_rx) = mpsc::channel(MAX_HTTP2_EVENT_BACKLOG);
    let (stream_cancel, _) = watch::channel(false);
    let (terminal_tx, terminal_rx) = watch::channel(None);
    let events = Arc::new(StreamEvents {
        data: AsyncMutex::new(event_rx),
        terminal: terminal_rx,
    });
    let consume: ConsumeRef = Arc::new(std::sync::Mutex::new(ConsumeState {
        flow: None,
        received: 0,
        released: 0,
        eof: false,
    }));
    inner
        .streams_consume
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 consume table poisoned"))?
        .insert((session_id, stream_id), Arc::clone(&consume));
    let state = Arc::new(StreamState {
        id: stream_id,
        session_id,
        session: Arc::downgrade(entry),
        inner: Arc::downgrade(inner),
        cancel: stream_cancel,
        events: Arc::clone(&events),
        terminal: entry.server_control.is_some().then_some(terminal_tx),
        request_method,
        consume,
        close_code: AtomicU32::new(8),
        suppress_reset: AtomicBool::new(false),
        send_done: AtomicBool::new(false),
        recv_done: watch::channel(false).0,
        cleaned: AtomicBool::new(false),
        discard_events: AtomicBool::new(false),
        _permit: stream_permit,
    });
    let stream_entry = Arc::new(StreamEntry {
        commands: command_tx,
        state: Arc::clone(&state),
    });
    entry
        .streams
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 stream table poisoned"))?
        .insert(stream_id, stream_entry);

    Ok((state, command_rx, event_tx))
}

fn stream_events(
    inner: &Arc<Http2Inner>,
    session_id: u32,
    stream_id: u32,
) -> Result<(StreamEventReceiver, bool), Http2OpError> {
    let session = session_entry(inner, session_id).ok();
    let server = session
        .as_ref()
        .is_some_and(|entry| entry.server_control.is_some());
    let live = session.as_ref().and_then(|session| {
        stream_entry(session, stream_id)
            .ok()
            .map(|entry| Arc::clone(&entry.state.events))
    });
    let finish_key = (session_id, stream_id);
    let events = match live {
        Some(events) => events,
        None => match inner
            .finished_streams
            .lock()
            .map_err(|_| http2_err("EIO", "HTTP/2 stream table poisoned"))?
            .get(&finish_key)
            .cloned()
        {
            Some(events) => events,
            None => {
                return Err(http2_err(
                    "ERR_HTTP2_STREAM_CANCEL",
                    "HTTP/2 stream state was already discarded",
                ));
            }
        },
    };
    Ok((events, server))
}

async fn stream_next_impl(
    inner: &Arc<Http2Inner>,
    session_id: u32,
    stream_id: u32,
) -> Result<Http2StreamEvent, Http2OpError> {
    let (events, server) = stream_events(inner, session_id, stream_id)?;
    let mut receiver = events.data.lock().await;
    let event = receiver.recv().await.ok_or_else(|| {
        http2_err(
            "ERR_HTTP2_STREAM_CANCEL",
            "HTTP/2 stream event queue terminated without an explicit END_STREAM",
        )
    })?;
    if (matches!(
        event,
        Http2StreamEvent::Reset { .. } | Http2StreamEvent::Error { .. }
    ) || (!server && matches!(event, Http2StreamEvent::End)))
        && let Ok(mut finished) = inner.finished_streams.lock()
    {
        finished.remove(&(session_id, stream_id));
    }
    Ok(event)
}

#[op2]
#[serde]
pub(crate) async fn op_node_http2_server_stream_terminal(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
) -> Result<Option<Http2StreamEvent>, Http2OpError> {
    let (events, _) = stream_events(&http2_state(&state), session_id, stream_id)?;
    let mut terminal = events.terminal.clone();
    loop {
        if let Some(event) = terminal.borrow_and_update().clone() {
            return Ok(Some(event));
        }
        if terminal.changed().await.is_err() {
            return Ok(None);
        }
    }
}

#[op2]
#[serde]
pub(crate) async fn op_node_http2_stream_next(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
) -> Result<Option<Http2StreamEvent>, Http2OpError> {
    let inner = http2_state(&state);
    Ok(Some(stream_next_impl(&inner, session_id, stream_id).await?))
}

/// Reserves isolate-wide write budget for `len` bytes before the caller copies
/// or encodes anything. Waits cancellably on both the stream and its session,
/// and keeps the acquired permit in a bounded map until committed or cancelled.
#[op2]
pub(crate) async fn op_node_http2_stream_write_reserve(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
    len: u32,
) -> Result<u32, Http2OpError> {
    if u64::from(len) > MAX_HTTP2_WRITE_CHUNK as u64 {
        return Err(http2_err(
            "ERR_OUT_OF_RANGE",
            "HTTP/2 write chunk exceeds 16 MiB limit",
        ));
    }
    let inner = http2_state(&state);
    let session = session_entry(&inner, session_id)?;
    let entry = stream_entry(&session, stream_id)?;
    {
        let reservations = inner
            .write_reservations
            .lock()
            .map_err(|_| http2_err("EIO", "HTTP/2 write reservation table poisoned"))?;
        if reservations.len() >= MAX_HTTP2_WRITE_RESERVATIONS {
            return Err(http2_err(
                "ERR_HTTP2_STREAM_ERROR",
                "too many outstanding HTTP/2 write reservations",
            ));
        }
        let per_stream = reservations
            .values()
            .filter(|reservation| {
                reservation.session_id == session_id && reservation.stream_id == stream_id
            })
            .count();
        if per_stream >= MAX_HTTP2_WRITE_RESERVATIONS_PER_STREAM {
            return Err(http2_err(
                "ERR_HTTP2_STREAM_ERROR",
                "too many outstanding HTTP/2 write reservations for the stream",
            ));
        }
    }
    let mut stream_cancel = entry.state.cancel.subscribe();
    let mut session_cancel = session.cancel.subscribe();
    let permit = tokio::select! {
        _ = wait_cancel(&mut stream_cancel) => {
            return Err(http2_err(
                "ERR_HTTP2_INVALID_STREAM",
                "The stream has been destroyed",
            ));
        }
        _ = wait_cancel(&mut session_cancel) => {
            return Err(http2_err(
                "ERR_HTTP2_INVALID_SESSION",
                "The session has been destroyed",
            ));
        }
        permit = Arc::clone(&inner.write_budget).acquire_many_owned(len) => permit.map_err(|_| {
            http2_err(
                "ERR_HTTP2_INVALID_SESSION",
                "The session has been destroyed",
            )
        })?,
    };
    // `select!` may resolve the permit in the same tick a cancellation fires.
    if *stream_cancel.borrow() || *session_cancel.borrow() {
        drop(permit);
        return Err(http2_err(
            "ERR_HTTP2_INVALID_STREAM",
            "The stream has been destroyed",
        ));
    }
    let reservation_id = inner.alloc_reservation();
    inner
        .write_reservations
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 write reservation table poisoned"))?
        .insert(
            reservation_id,
            WriteReservation {
                session_id,
                stream_id,
                len,
                _permit: permit,
            },
        );
    Ok(reservation_id)
}

/// Releases a reservation that will never be committed (encoding failure,
/// stream destruction while the caller was converting the chunk, etc.). The
/// reservation is removed only when it belongs to the given session and stream,
/// so a substituted id cannot free another exchange's budget.
#[op2]
pub(crate) async fn op_node_http2_stream_write_cancel(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
    reservation_id: u32,
) -> Result<(), Http2OpError> {
    let inner = http2_state(&state);
    if let Ok(mut reservations) = inner.write_reservations.lock() {
        let owned = reservations
            .get(&reservation_id)
            .is_some_and(|entry| entry.session_id == session_id && entry.stream_id == stream_id);
        if owned {
            reservations.remove(&reservation_id);
        }
    }
    Ok(())
}

/// Commits a reserved chunk. The permit acquired by `write_reserve` is attached
/// to the queued command, so no copy happens before budget admission and the
/// budget stays charged until h2 accepts the bytes.
#[op2]
pub(crate) async fn op_node_http2_stream_write(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
    reservation_id: u32,
    #[buffer] data: JsBuffer,
) -> Result<u32, Http2OpError> {
    let inner = http2_state(&state);
    let session = session_entry(&inner, session_id)?;
    let entry = stream_entry(&session, stream_id)?;
    // Take ownership first so every error path frees the reserved budget.
    let reservation = inner
        .write_reservations
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 write reservation table poisoned"))?
        .remove(&reservation_id)
        .ok_or_else(|| {
            http2_err(
                "ERR_HTTP2_INVALID_STREAM",
                "HTTP/2 write reservation was already released",
            )
        })?;
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    if reservation.session_id != session_id
        || reservation.stream_id != stream_id
        || reservation.len != len
    {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_STREAM",
            "HTTP/2 write reservation does not match the stream or chunk length",
        ));
    }
    // Copy only now that the isolate-wide write budget is held by this call.
    let data = data.to_vec();
    entry
        .commands
        .send(StreamCommand::Write {
            data,
            budget: reservation._permit,
        })
        .await
        .map_err(|_| http2_err("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed"))?;
    Ok(len)
}

#[op2]
pub(crate) async fn op_node_http2_stream_end(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
) -> Result<(), Http2OpError> {
    let inner = http2_state(&state);
    let session = session_entry(&inner, session_id)?;
    let entry = stream_entry(&session, stream_id)?;
    finish_stream(&entry, None, session.server_control.is_some()).await
}

async fn finish_stream(
    entry: &StreamEntry,
    trailers: Option<HeaderMap>,
    confirm: bool,
) -> Result<(), Http2OpError> {
    let (reply, completion) = if confirm {
        let (reply, completion) = oneshot::channel();
        (Some(reply), Some(completion))
    } else {
        (None, None)
    };
    let destroyed = || http2_err("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed");
    entry
        .commands
        .send(StreamCommand::Finish { trailers, reply })
        .await
        .map_err(|_| destroyed())?;
    if let Some(completion) = completion {
        completion.await.map_err(|_| destroyed())??;
    }
    Ok(())
}

#[op2]
pub(crate) async fn op_node_http2_stream_close(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
    code: u32,
) -> Result<(), Http2OpError> {
    let inner = http2_state(&state);
    if let Ok(session) = session_entry(&inner, session_id)
        && let Ok(entry) = stream_entry(&session, stream_id)
    {
        entry.state.discard_events.store(true, Ordering::SeqCst);
        entry.state.close_code.store(code, Ordering::SeqCst);
        let _ = entry.state.cancel.send(true);
    }
    cleanup_consume(&inner, session_id, stream_id);
    inner.drop_stream_reservations(session_id, stream_id);
    if let Ok(mut finished) = inner.finished_streams.lock() {
        finished.remove(&(session_id, stream_id));
    }
    Ok(())
}

#[op2]
pub(crate) async fn op_node_http2_stream_consume(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
    bytes: u32,
) -> Result<(), Http2OpError> {
    if bytes == 0 {
        return Ok(());
    }
    let inner = http2_state(&state);
    let consume = inner
        .streams_consume
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 consume table poisoned"))?
        .get(&(session_id, stream_id))
        .cloned()
        .ok_or_else(|| http2_err("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed"))?;
    let mut consume = consume
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 consume state poisoned"))?;
    if u64::from(bytes) > consume.received.saturating_sub(consume.released) {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_STREAM",
            "Consumed bytes exceed received bytes",
        ));
    }
    let flow = consume
        .flow
        .as_mut()
        .ok_or_else(|| http2_err("ERR_HTTP2_INVALID_STREAM", "Flow control is not ready"))?;
    flow.release_capacity(bytes as usize)
        .map_err(|error| h2_error(&error, "HTTP/2 receive credit release failed"))?;
    consume.released += u64::from(bytes);
    let drained = consume.eof && consume.received == consume.released;
    drop(consume);
    if drained {
        retire_consumed(&inner, (session_id, stream_id));
    }
    Ok(())
}

#[op2]
pub(crate) async fn op_node_http2_stream_release(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
) -> Result<(), Http2OpError> {
    let inner = http2_state(&state);
    if let Ok(session) = session_entry(&inner, session_id)
        && let Ok(entry) = stream_entry(&session, stream_id)
    {
        entry.state.discard_events.store(true, Ordering::SeqCst);
    }
    cleanup_consume(&inner, session_id, stream_id);
    if let Ok(mut finished) = inner.finished_streams.lock() {
        finished.remove(&(session_id, stream_id));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Server listener, connection driver, and response head
// ---------------------------------------------------------------------------

struct ServerEntry {
    events: AsyncMutex<mpsc::Receiver<Accepted>>,
    cancel: watch::Sender<bool>,
    done: watch::Receiver<bool>,
}

enum Accepted {
    Session(Http2SessionInfo),
    // Keep ownership of the transport (and its admission slot) in the queue
    // until JS actually accepts it. Closing the queue drops undelivered TLS.
    Http1(
        Box<tokio_rustls::server::TlsStream<TcpStream>>,
        OwnedSemaphorePermit,
        Option<Arc<ServerAuthContext>>,
        Option<Vec<u8>>,
    ),
    Error(Http2OpError, bool, bool),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub(crate) enum ServerEvent {
    Session {
        info: Http2SessionInfo,
    },
    Http1 {
        id: u32,
    },
    Error {
        code: &'static str,
        message: String,
        tls: bool,
        fatal: bool,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServerInfo {
    id: u32,
    address: ServerAddressInfo,
    settings: Http2Settings,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ServerOptions {
    settings: Http2Settings,
    tls: Option<TlsListenOpts>,
    allow_http1: bool,
}

enum ServerControl {
    Goaway(u32),
    Window(u32, oneshot::Sender<Result<(), Http2OpError>>),
}

fn configure_server(settings: &mut Http2Settings) -> h2::server::Builder {
    let mut builder = h2::server::Builder::new();
    let table = settings
        .header_table_size
        .unwrap_or(4096)
        .min(MAX_LOCAL_HEADER_TABLE_SIZE);
    let window = settings
        .initial_window_size
        .unwrap_or(MAX_LOCAL_INITIAL_WINDOW_SIZE)
        .min(MAX_LOCAL_INITIAL_WINDOW_SIZE);
    let concurrency = settings
        .max_concurrent_streams
        .unwrap_or(MAX_LOCAL_CONCURRENT_STREAMS)
        .min(MAX_SERVER_CONCURRENT_STREAMS);
    let headers = settings
        .max_header_list_size
        .unwrap_or(MAX_LOCAL_HEADER_LIST_SIZE)
        .min(MAX_LOCAL_HEADER_LIST_SIZE);
    let frame_size = settings
        .max_frame_size
        .unwrap_or(DEFAULT_LOCAL_FRAME_SIZE)
        .min(MAX_LOCAL_FRAME_SIZE);
    builder
        .header_table_size(table)
        .initial_window_size(window)
        .max_concurrent_streams(concurrency)
        .max_header_list_size(headers)
        .max_frame_size(frame_size)
        .max_send_buffer_size(MAX_HTTP2_DATA_EVENT);
    // ENABLE_PUSH is a client-only SETTINGS field. Never call push_request.
    if settings.enable_connect_protocol == Some(true) {
        builder.enable_connect_protocol();
    }
    *settings = Http2Settings {
        enable_connect_protocol: Some(settings.enable_connect_protocol.unwrap_or(false)),
        header_table_size: Some(table),
        initial_window_size: Some(window),
        max_concurrent_streams: Some(concurrency),
        max_header_list_size: Some(headers),
        max_frame_size: Some(frame_size),
        enable_push: Some(false),
    };
    builder
}

#[op2]
#[serde]
pub(crate) async fn op_node_http2_server_listen(
    state: Rc<RefCell<OpState>>,
    #[string] host: String,
    port: u16,
    #[serde] mut options: ServerOptions,
) -> Result<ServerInfo, Http2OpError> {
    let inner = http2_state(&state);
    if !try_acquire(&inner.server_permits, MAX_OPEN_HTTP2_SERVERS) {
        return Err(http2_err("EMFILE", "maximum open HTTP/2 servers reached"));
    }
    let permit = Permit {
        inner: Arc::clone(&inner),
        kind: PermitKind::Server,
    };
    let builder = configure_server(&mut options.settings);
    let (tls, tls_server_auth, tls_own_leaf_der) = if let Some(opts) = options.tls {
        let (config, server_auth, own_leaf_der) =
            build_http2_tls_server_config(opts, options.allow_http1)
                .map_err(|err| http2_err(err.code(), err.message().to_owned()))?;
        (
            Some(TlsAcceptor::from(Arc::new(config))),
            server_auth,
            own_leaf_der,
        )
    } else {
        (None, None, None)
    };
    let listener = TcpListener::bind((host.as_str(), port))
        .await
        .map_err(|err| io_error(&err, "HTTP/2 listen failed"))?;
    let address = listener
        .local_addr()
        .map_err(|err| io_error(&err, "HTTP/2 local address unavailable"))?
        .into();
    let id = inner.alloc_id();
    let (cancel, cancel_rx) = watch::channel(false);
    let (done_tx, done) = watch::channel(false);
    let (tx, rx) = mpsc::channel(MAX_SERVER_EVENT_BACKLOG);
    let entry = Arc::new(ServerEntry {
        events: AsyncMutex::new(rx),
        cancel,
        done,
    });
    inner
        .servers
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 server table poisoned"))?
        .insert(id, entry);
    let config = ServerConfig {
        builder,
        tls,
        allow_http1: options.allow_http1,
        tls_server_auth,
        tls_own_leaf_der,
    };
    tokio::spawn(async move {
        drive_listener(listener, config, tx, cancel_rx, &inner).await;
        drop(permit);
        done_tx.send_replace(true);
    });
    Ok(ServerInfo {
        id,
        address,
        settings: options.settings,
    })
}

struct ServerConfig {
    builder: h2::server::Builder,
    tls: Option<TlsAcceptor>,
    allow_http1: bool,
    // C1-R2: auth context + own leaf for the HTTP/1.1 fallback socket.
    tls_server_auth: Option<Arc<ServerAuthContext>>,
    tls_own_leaf_der: Option<Vec<u8>>,
}

async fn drive_listener(
    listener: TcpListener,
    config: ServerConfig,
    events: mpsc::Sender<Accepted>,
    mut cancel: watch::Receiver<bool>,
    inner: &Arc<Http2Inner>,
) {
    let config = Arc::new(config);
    let listener_handshakes = Arc::new(Semaphore::new(MAX_PENDING_HANDSHAKES_PER_LISTENER));
    let reserved_handshake = Arc::new(Semaphore::new(1));
    let mut connections = tokio::task::JoinSet::new();
    let (child_cancel, child_rx) = watch::channel(false);
    loop {
        tokio::select! {
            biased;
            _ = wait_cancel(&mut cancel) => break,
            _ = connections.join_next(), if !connections.is_empty() => {}
            incoming = listener.accept() => match incoming {
                Ok((tcp, _)) => {
                    let Ok(listener_permit) = Arc::clone(&listener_handshakes).try_acquire_owned() else { continue };
                    let Ok(isolate_permit) = Arc::clone(&reserved_handshake).try_acquire_owned()
                        .or_else(|_| Arc::clone(&inner.shared_handshakes).try_acquire_owned()) else { continue };
                    let pending = PendingHandshake {
                        deadline: tokio::time::Instant::now() + CONNECT_TIMEOUT,
                        _permits: (listener_permit, isolate_permit),
                    };
                    connections.spawn(drive_accepted(tcp, Arc::clone(&config), events.clone(), child_rx.clone(), Arc::clone(inner), pending));
                }
                Err(err) => {
                    let _ = events.try_send(Accepted::Error(io_error(&err, "HTTP/2 accept failed"), false, true));
                    break;
                }
            }
        }
    }
    drop(listener);
    child_cancel.send_replace(true);
    drop(events);
    while connections.join_next().await.is_some() {}
}

struct PendingHandshake {
    deadline: tokio::time::Instant,
    _permits: (OwnedSemaphorePermit, OwnedSemaphorePermit),
}

async fn drive_accepted(
    tcp: TcpStream,
    config: Arc<ServerConfig>,
    accepted: mpsc::Sender<Accepted>,
    mut cancel: watch::Receiver<bool>,
    inner: Arc<Http2Inner>,
    pending: PendingHandshake,
) {
    let local = tcp.local_addr().ok();
    let remote = tcp.peer_addr().ok();
    let encrypted = config.tls.is_some();
    let _ = tcp.set_nodelay(true);
    let mut protocol = None;
    let io: Box<dyn Http2Io> = if let Some(tls) = &config.tls {
        let result = tokio::select! {
            biased;
            _ = wait_cancel(&mut cancel) => return,
            result = tokio::time::timeout_at(pending.deadline, tls.accept(tcp)) => result,
        };
        let mut tls = match result {
            Ok(Ok(tls)) => tls,
            failure => {
                let error = match failure {
                    Ok(Err(err))
                        if err
                            .get_ref()
                            .is_some_and(|source| source.is::<rustls::Error>()) =>
                    {
                        http2_err(
                            tls_handshake_code(&err),
                            format!("HTTP/2 TLS handshake failed: {err}"),
                        )
                    }
                    Ok(Err(err)) => io_error(&err, "HTTP/2 TLS handshake I/O failed"),
                    Err(_) => http2_err("ETIMEDOUT", "HTTP/2 TLS handshake timed out"),
                    Ok(Ok(_)) => unreachable!(),
                };
                let _ = accepted.try_send(Accepted::Error(error, true, false));
                return;
            }
        };
        let conn = tls.get_ref().1;
        match conn.alpn_protocol() {
            Some(b"h2") => {}
            Some(b"http/1.1") | None if config.allow_http1 => {
                if let Ok(permit) = Arc::clone(&inner.fallback_connections).try_acquire_owned() {
                    let _ = accepted.try_send(Accepted::Http1(
                        Box::new(tls),
                        permit,
                        config.tls_server_auth.clone(),
                        config.tls_own_leaf_der.clone(),
                    ));
                }
                return;
            }
            _ => {
                // Shut down TLS without interpreting application bytes.
                tokio::select! {
                    biased;
                    _ = wait_cancel(&mut cancel) => {}
                    _ = tokio::time::timeout(CLOSE_FLUSH_GRACE, tls.shutdown()) => {}
                }
                return;
            }
        }
        protocol = conn.protocol_version().map(|version| match version {
            rustls::ProtocolVersion::TLSv1_2 => "TLSv1.2".into(),
            rustls::ProtocolVersion::TLSv1_3 => "TLSv1.3".into(),
            _ => "TLS".into(),
        });
        Box::new(tls)
    } else {
        Box::new(tcp)
    };
    let mut connection = tokio::select! {
        biased;
        _ = wait_cancel(&mut cancel) => return,
        result = tokio::time::timeout_at(pending.deadline, config.builder.handshake::<_, Bytes>(io)) => match result {
            Ok(Ok(connection)) => connection,
            failure => {
                let error = match failure {
                    Ok(Err(err)) => match err.get_io() {
                        Some(io) => io_error(io, "HTTP/2 preface I/O failed"),
                        None => http2_err("ERR_HTTP2_SESSION_ERROR", format!("HTTP/2 preface failed: {err}")),
                    },
                    Err(_) => http2_err("ETIMEDOUT", "HTTP/2 preface timed out"),
                    Ok(Ok(_)) => unreachable!(),
                };
                let _ = accepted.try_send(Accepted::Error(error, false, false));
                return;
            }
        },
    };
    drop(pending);
    let (Some(permit), Ok(delivery)) = (inner.acquire_session(), accepted.try_reserve()) else {
        return;
    };
    let id = inner.alloc_id();
    let scheme = if encrypted { "https" } else { "http" }.to_owned();
    let (event_tx, event_rx) = mpsc::channel(MAX_SERVER_STREAM_BACKLOG);
    let (control, control_rx) = mpsc::channel(2);
    let shared = Arc::new(SessionShared {
        id,
        send: AsyncMutex::new(None),
        capacity_notify: Arc::new(Notify::new()),
        ping: AsyncMutex::new(connection.ping_pong()),
        events: Arc::new(AsyncMutex::new(event_rx)),
        streams: Default::default(),
        cancel: watch::channel(false).0,
        closing: AtomicBool::new(false),
        closed: watch::channel(false).0,
        authority: String::new(),
        scheme: scheme.clone(),
        server_control: Some(control),
    });
    if let Ok(mut sessions) = inner.sessions.lock() {
        if *cancel.borrow() {
            return;
        }
        sessions.insert(
            id,
            SessionSlot {
                shared: Arc::clone(&shared),
                _permit: None,
            },
        );
    } else {
        return;
    }
    delivery.send(Accepted::Session(Http2SessionInfo {
        id,
        authority: String::new(),
        scheme,
        encrypted,
        alpn_protocol: Some(if encrypted { "h2" } else { "h2c" }.into()),
        protocol,
        remote_address: remote.map(|addr| addr.ip().to_string()),
        remote_port: remote.map(|addr| addr.port()),
        local_address: local.map(|addr| addr.ip().to_string()),
        local_port: local.map(|addr| addr.port()),
    }));
    drop(accepted);
    drive_server_session(inner, shared, connection, event_tx, control_rx, cancel).await;
    drop(permit);
}

async fn drive_server_session(
    inner: Arc<Http2Inner>,
    shared: Arc<SessionShared>,
    mut connection: h2::server::Connection<Box<dyn Http2Io>, Bytes>,
    events: mpsc::Sender<Http2SessionEvent>,
    mut control: mpsc::Receiver<ServerControl>,
    mut server_cancel: watch::Receiver<bool>,
) {
    let mut cancel = shared.cancel.subscribe();
    let mut streams = tokio::task::JoinSet::new();
    let result = loop {
        tokio::select! {
            biased;
            _ = wait_cancel(&mut server_cancel) => break None,
            _ = wait_cancel(&mut cancel) => break None,
            command = control.recv() => match command {
                Some(ServerControl::Goaway(0)) => connection.graceful_shutdown(),
                Some(ServerControl::Goaway(code)) => connection.abrupt_shutdown(h2::Reason::from(code)),
                Some(ServerControl::Window(size, reply)) => {
                    let _ = reply.send(connection.set_initial_window_size(size)
                        .map_err(|err| h2_error(&err, "HTTP/2 SETTINGS update failed")));
                }
                None => break None,
            },
            _ = streams.join_next(), if !streams.is_empty() => {}
            incoming = connection.accept() => match incoming {
                Some(Ok((request, mut respond))) => {
                    if shared.closing.load(Ordering::SeqCst) {
                        respond.send_reset(h2::Reason::REFUSED_STREAM);
                        continue;
                    }
                    let peer_limit = u32::try_from(connection.max_concurrent_send_streams()).unwrap_or(u32::MAX);
                    accept_request(&inner, &shared, &events, &mut streams, request, respond, peer_limit);
                }
                Some(Err(error)) => break Some(Err(error)),
                None => break Some(Ok(())),
            },
        }
    };
    drop(connection);
    finish_session(
        &inner,
        &shared,
        events,
        result,
        !*server_cancel.borrow() && !*cancel.borrow(),
        false,
    );
    while streams.join_next().await.is_some() {}
    // All server-side consumers are tied to this session's pump; once it
    // closes they cannot consume already-buffered DATA or terminal events.
    if let Ok(mut finished) = inner.finished_streams.lock() {
        finished.retain(|(session, _), _| *session != shared.id);
    }
    if let Ok(mut consume) = inner.streams_consume.lock() {
        consume.retain(|(session, _), _| *session != shared.id);
    }
}

fn accept_request(
    inner: &Arc<Http2Inner>,
    shared: &Arc<SessionShared>,
    events: &mpsc::Sender<Http2SessionEvent>,
    streams: &mut tokio::task::JoinSet<()>,
    request: Request<h2::RecvStream>,
    mut respond: h2::server::SendResponse<Bytes>,
    peer_max_concurrent_streams: u32,
) {
    // Keep room to deliver terminal events even if JS is behind on requests.
    if events.capacity() <= 2 {
        respond.send_reset(h2::Reason::REFUSED_STREAM);
        return;
    }
    let (Ok(delivery), Some(permit)) = (events.try_reserve(), inner.acquire_stream()) else {
        respond.send_reset(h2::Reason::REFUSED_STREAM);
        return;
    };
    let (parts, body) = request.into_parts();
    if !valid_request_routing(&parts) {
        respond.send_reset(h2::Reason::PROTOCOL_ERROR);
        return;
    }
    let flags = u8::from(body.is_end_stream());
    let Ok(regular) = collect_headers_bounded(&parts.headers) else {
        respond.send_reset(h2::Reason::PROTOCOL_ERROR);
        return;
    };
    let mut headers = Vec::with_capacity(regular.len() + 5);
    headers.push((":method".into(), parts.method.as_str().into()));
    if let Some(path) = parts.uri.path_and_query() {
        headers.push((":path".into(), path.as_str().into()));
    }
    if let Some(authority) = parts.uri.authority() {
        headers.push((":authority".into(), authority.as_str().into()));
    }
    if let Some(scheme) = parts.uri.scheme_str() {
        headers.push((":scheme".into(), scheme.into()));
    }
    if let Some(protocol) = parts.extensions.get::<h2::ext::Protocol>() {
        headers.push((":protocol".into(), protocol.as_str().into()));
    }
    headers.extend(regular);
    if validate_request_headers(&headers).is_err() {
        respond.send_reset(h2::Reason::PROTOCOL_ERROR);
        return;
    }
    let id = u32::from(respond.stream_id());
    let Ok((state, commands, stream_events)) =
        register_stream(inner, shared, id, permit, Some(parts.method))
    else {
        respond.send_reset(h2::Reason::INTERNAL_ERROR);
        return;
    };
    streams.spawn(drive_body(
        body,
        stream_events.clone(),
        Arc::clone(&state),
        state.cancel.subscribe(),
        shared.cancel.subscribe(),
    ));
    streams.spawn(drive_response(
        respond,
        commands,
        stream_events,
        state,
        shared.cancel.subscribe(),
    ));
    delivery.send(Http2SessionEvent::Stream {
        id,
        headers,
        flags,
        peer_max_concurrent_streams,
    });
}

fn valid_request_routing(parts: &http::request::Parts) -> bool {
    let authority = parts.uri.authority().map(http::uri::Authority::as_str);
    if authority.is_some_and(|authority| authority.contains(['@', ','])) {
        return false;
    }
    let mut hosts = parts.headers.get_all(http::header::HOST).iter();
    if let Some(host) = hosts.next() {
        let Ok(host) = host.to_str() else {
            return false;
        };
        if hosts.next().is_some()
            || host.contains(['@', ','])
            || host.parse::<http::uri::Authority>().is_err()
            || authority.is_some_and(|authority| !authority.eq_ignore_ascii_case(host))
        {
            return false;
        }
    }
    parts
        .extensions
        .get::<h2::ext::Protocol>()
        .is_none_or(|protocol| HeaderName::from_bytes(protocol.as_str().as_bytes()).is_ok())
}

async fn drive_response(
    mut respond: h2::server::SendResponse<Bytes>,
    mut commands: mpsc::Receiver<StreamCommand>,
    events: mpsc::Sender<Http2StreamEvent>,
    state: Arc<StreamState>,
    mut session_cancel: watch::Receiver<bool>,
) {
    let mut cancel = state.cancel.subscribe();
    loop {
        let command = tokio::select! {
            biased;
            _ = wait_cancel(&mut session_cancel) => {
                mark_stream_done(&state, true, false);
                return;
            }
            _ = wait_cancel(&mut cancel) => {
                if !state.suppress_reset.load(Ordering::SeqCst) {
                    respond.send_reset(h2::Reason::from(state.close_code.load(Ordering::SeqCst)));
                }
                mark_stream_done(&state, true, false);
                return;
            }
            reset = std::future::poll_fn(|cx| respond.poll_reset(cx)) => {
                let event = match reset {
                    Ok(reason) => Http2StreamEvent::Reset { code: u32::from(reason) },
                    Err(error) => reset_event(&error),
                };
                emit_terminal_and_cancel(&events, &state, event, &mut cancel, &mut session_cancel).await;
                return;
            }
            command = commands.recv() => command,
        };
        match command {
            Some(StreamCommand::Informational(head)) => {
                if let Err(err) = respond.send_informational(head) {
                    emit_terminal_and_cancel(
                        &events,
                        &state,
                        reset_event(&err),
                        &mut cancel,
                        &mut session_cancel,
                    )
                    .await;
                    mark_stream_done(&state, true, false);
                    return;
                }
                continue;
            }
            Some(StreamCommand::Respond(head, end_stream, expected_length)) => {
                match respond.send_response(head, end_stream) {
                    Ok(send) => {
                        drive_send(
                            send,
                            commands,
                            events,
                            state,
                            cancel,
                            session_cancel,
                            SendConfig {
                                end_stream,
                                expected_length,
                                server: true,
                            },
                        )
                        .await;
                    }
                    Err(err) => {
                        emit_terminal_and_cancel(
                            &events,
                            &state,
                            reset_event(&err),
                            &mut cancel,
                            &mut session_cancel,
                        )
                        .await;
                        mark_stream_done(&state, true, false);
                    }
                }
                return;
            }
            _ => {
                mark_stream_done(&state, true, false);
                return;
            }
        }
    }
}

#[op2]
#[serde]
pub(crate) async fn op_node_http2_server_next(
    state: Rc<RefCell<OpState>>,
    id: u32,
) -> Result<Option<ServerEvent>, Http2OpError> {
    let inner = http2_state(&state);
    let entry = inner
        .servers
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 server table poisoned"))?
        .get(&id)
        .cloned();
    let Some(entry) = entry else { return Ok(None) };
    let mut events = entry.events.lock().await;
    let mut cancel = entry.cancel.subscribe();
    loop {
        let event = tokio::select! {
            biased;
            _ = wait_cancel(&mut cancel) => None,
            event = events.recv() => event,
        };
        return Ok(match event {
            Some(Accepted::Session(info)) => Some(ServerEvent::Session { info }),
            Some(Accepted::Http1(tls, permit, server_auth, own_leaf_der)) => {
                match register_accepted_tls_stream(&state, *tls, permit, server_auth, own_leaf_der)
                {
                    Ok(id) => Some(ServerEvent::Http1 { id }),
                    Err(err) if err.code() == "EMFILE" => continue,
                    Err(err) => return Err(http2_err(err.code(), err.message().to_owned())),
                }
            }
            Some(Accepted::Error(err, tls, fatal)) => Some(ServerEvent::Error {
                code: err.code,
                message: err.message,
                tls,
                fatal,
            }),
            None => None,
        });
    }
}

#[op2]
pub(crate) async fn op_node_http2_server_close(
    state: Rc<RefCell<OpState>>,
    id: u32,
) -> Result<(), Http2OpError> {
    let inner = http2_state(&state);
    let entry = inner
        .servers
        .lock()
        .map_err(|_| http2_err("EIO", "HTTP/2 server table poisoned"))?
        .remove(&id);
    if let Some(entry) = entry {
        entry.cancel.send_replace(true);
        wait_cancel(&mut entry.done.clone()).await;
    }
    Ok(())
}

#[op2]
pub(crate) async fn op_node_http2_server_goaway(
    state: Rc<RefCell<OpState>>,
    id: u32,
    code: u32,
) -> Result<(), Http2OpError> {
    let entry = session_entry(&http2_state(&state), id)?;
    let control = entry
        .server_control
        .as_ref()
        .ok_or_else(|| http2_err("ERR_HTTP2_INVALID_SESSION", "Not a server session"))?;
    entry.closing.store(true, Ordering::SeqCst);
    control
        .send(ServerControl::Goaway(code))
        .await
        .map_err(|_| {
            http2_err(
                "ERR_HTTP2_INVALID_SESSION",
                "The session has been destroyed",
            )
        })
}

#[op2]
pub(crate) async fn op_node_http2_server_window(
    state: Rc<RefCell<OpState>>,
    id: u32,
    size: u32,
) -> Result<(), Http2OpError> {
    let entry = session_entry(&http2_state(&state), id)?;
    let control = entry
        .server_control
        .as_ref()
        .ok_or_else(|| http2_err("ERR_HTTP2_INVALID_SESSION", "Not a server session"))?;
    let (tx, rx) = oneshot::channel();
    control
        .send(ServerControl::Window(
            size.min(MAX_LOCAL_INITIAL_WINDOW_SIZE),
            tx,
        ))
        .await
        .map_err(|_| {
            http2_err(
                "ERR_HTTP2_INVALID_SESSION",
                "The session has been destroyed",
            )
        })?;
    rx.await.map_err(|_| {
        http2_err(
            "ERR_HTTP2_INVALID_SESSION",
            "The session has been destroyed",
        )
    })?
}

fn response_headers(pairs: Vec<(String, String)>) -> Result<HeaderMap, Http2OpError> {
    validate_request_headers(&pairs)?;
    let mut result = HeaderMap::new();
    for (name, value) in pairs {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
            http2_err(
                "ERR_HTTP2_INVALID_HEADER_NAME",
                "Invalid HTTP/2 response header name",
            )
        })?;
        if matches!(
            name.as_str(),
            "connection"
                | "keep-alive"
                | "proxy-connection"
                | "transfer-encoding"
                | "upgrade"
                | "te"
        ) {
            return Err(http2_err(
                "ERR_HTTP2_INVALID_CONNECTION_HEADERS",
                "Connection-specific HTTP/2 response header",
            ));
        }
        reject_edge_whitespace(&value)?;
        let value = HeaderValue::from_str(&value).map_err(|_| {
            http2_err(
                "ERR_HTTP2_INVALID_HEADER_VALUE",
                "Invalid HTTP/2 response header value",
            )
        })?;
        result.append(name, value);
    }
    Ok(result)
}

fn response_content_length(headers: &HeaderMap) -> Result<Option<u64>, Http2OpError> {
    let mut values = headers.get_all(http::header::CONTENT_LENGTH).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(http2_err(
            "ERR_HTTP2_HEADER_SINGLE_VALUE",
            "The \"content-length\" header must only have a single value",
        ));
    }
    value
        .to_str()
        .ok()
        .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|value| value.parse().ok())
        .map(Some)
        .ok_or_else(|| {
            http2_err(
                "ERR_HTTP2_INVALID_HEADER_VALUE",
                "Invalid content-length value",
            )
        })
}

fn validate_trailer_names(headers: &HeaderMap) -> Result<(), Http2OpError> {
    if headers.keys().any(|name| {
        matches!(
            name.as_str(),
            "content-length" | "transfer-encoding" | "host" | "trailer" | "te"
        )
    }) {
        return Err(http2_err(
            "ERR_HTTP2_INVALID_HEADER_VALUE",
            "Framing or routing header in HTTP/2 trailers",
        ));
    }
    Ok(())
}

#[op2]
pub(crate) fn op_node_http2_server_respond(
    state: &mut OpState,
    session_id: u32,
    stream_id: u32,
    status: u16,
    #[serde] pairs: Vec<(String, String)>,
    end_stream: bool,
) -> Result<(), Http2OpError> {
    let inner = &state.borrow::<NodeHttp2State>().inner;
    let session = session_entry(inner, session_id)?;
    let entry = stream_entry(&session, stream_id)?;
    let status = StatusCode::from_u16(status)
        .ok()
        .filter(|status| (200..=599).contains(&status.as_u16()))
        .ok_or_else(|| http2_err("ERR_HTTP2_STATUS_INVALID", "Invalid HTTP/2 response status"))?;
    let mut response = Response::new(());
    *response.status_mut() = status;
    *response.headers_mut() = response_headers(pairs)?;
    let declared_length = response_content_length(response.headers())?;
    let method = entry.state.request_method.as_ref();
    let exempt = method == Some(&Method::HEAD)
        || (method == Some(&Method::CONNECT) && status.is_success())
        || status.is_informational()
        || matches!(status.as_u16(), 204 | 304);
    let expected_length = if exempt { None } else { declared_length };
    if end_stream && expected_length.is_some_and(|length| length != 0) {
        return Err(http2_err(
            "ERR_HTTP2_STREAM_ERROR",
            "An ended response must not declare a nonzero content-length",
        ));
    }
    entry
        .commands
        .try_send(StreamCommand::Respond(
            response,
            end_stream,
            expected_length,
        ))
        .map_err(|_| {
            http2_err(
                "ERR_HTTP2_INVALID_STREAM",
                "HTTP/2 response is no longer available",
            )
        })
}

#[op2]
pub(crate) async fn op_node_http2_server_informational(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
    status: u16,
    #[serde] pairs: Vec<(String, String)>,
) -> Result<(), Http2OpError> {
    let session = session_entry(&http2_state(&state), session_id)?;
    let entry = stream_entry(&session, stream_id)?;
    let status = StatusCode::from_u16(status)
        .ok()
        .filter(|status| (100..200).contains(&status.as_u16()) && status.as_u16() != 101)
        .ok_or_else(|| {
            http2_err(
                "ERR_HTTP2_STATUS_INVALID",
                "Informational HTTP/2 responses use 100..=199 (101 is forbidden)",
            )
        })?;
    let mut response = Response::new(());
    *response.status_mut() = status;
    *response.headers_mut() = response_headers(pairs)?;
    entry
        .commands
        .try_send(StreamCommand::Informational(response))
        .map_err(|_| {
            http2_err(
                "ERR_HTTP2_INVALID_STREAM",
                "HTTP/2 informational response is no longer available",
            )
        })
}

#[op2]
pub(crate) async fn op_node_http2_server_trailers(
    state: Rc<RefCell<OpState>>,
    session_id: u32,
    stream_id: u32,
    #[serde] pairs: Vec<(String, String)>,
) -> Result<(), Http2OpError> {
    let session = session_entry(&http2_state(&state), session_id)?;
    let entry = stream_entry(&session, stream_id)?;
    let headers = response_headers(pairs)?;
    validate_trailer_names(&headers)?;
    finish_stream(&entry, Some(headers), true).await
}

deno_core::extension!(
    vaeljs_node_http2,
    ops = [
        op_node_http2_connect,
        op_node_http2_session_next,
        op_node_http2_session_ping,
        op_node_http2_session_close,
        op_node_http2_session_destroy,
        op_node_http2_request,
        op_node_http2_stream_next,
        op_node_http2_server_stream_terminal,
        op_node_http2_stream_write_reserve,
        op_node_http2_stream_write,
        op_node_http2_stream_write_cancel,
        op_node_http2_stream_end,
        op_node_http2_stream_close,
        op_node_http2_stream_consume,
        op_node_http2_stream_release,
        op_node_http2_server_listen,
        op_node_http2_server_next,
        op_node_http2_server_close,
        op_node_http2_server_goaway,
        op_node_http2_server_window,
        op_node_http2_server_respond,
        op_node_http2_server_informational,
        op_node_http2_server_trailers,
    ],
    state = |state| {
        state.put(NodeHttp2State::default());
    },
    docs = "Private host ops for the optional V8 `node:http2` module."
);

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn request_routing_accepts_a_single_agreeing_host() {
        let (mut parts, ()) = Request::builder()
            .uri("https://example.test:8443/")
            .header("host", "EXAMPLE.test:8443")
            .body(())
            .unwrap()
            .into_parts();
        assert!(valid_request_routing(&parts));
        parts
            .headers
            .append("host", HeaderValue::from_static("example.test:8443"));
        assert!(!valid_request_routing(&parts));
        parts
            .headers
            .insert("host", HeaderValue::from_static("other.test"));
        assert!(!valid_request_routing(&parts));
    }

    #[test]
    fn extended_connect_protocol_must_be_a_token() {
        let (mut parts, ()) = Request::builder()
            .method(Method::CONNECT)
            .uri("https://example.test/")
            .body(())
            .unwrap()
            .into_parts();
        parts
            .extensions
            .insert(h2::ext::Protocol::from_static("websocket"));
        assert!(valid_request_routing(&parts));
        parts
            .extensions
            .insert(h2::ext::Protocol::from_static("two words"));
        assert!(!valid_request_routing(&parts));
    }

    #[test]
    fn trailers_cannot_add_framing_or_routing_information() {
        for name in [
            "content-length",
            "transfer-encoding",
            "host",
            "trailer",
            "te",
        ] {
            let mut trailers = HeaderMap::new();
            trailers.insert(name, HeaderValue::from_static("value"));
            assert!(validate_trailer_names(&trailers).is_err());
        }
        assert!(response_headers(vec![(":status".to_owned(), "200".to_owned())]).is_err());
    }
    async fn advertised_settings(settings: Http2Settings) -> std::collections::HashMap<u16, u32> {
        let (client, mut peer) = tokio::io::duplex(4096);
        let mut builder = h2::client::Builder::new();
        apply_settings(&mut builder, &settings).expect("valid settings");
        let (_send, connection) = builder
            .handshake::<_, Bytes>(client)
            .await
            .expect("handshake");
        let driver = tokio::spawn(connection);
        let mut preface = [0; 24];
        peer.read_exact(&mut preface).await.expect("preface");
        assert_eq!(&preface, b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n");
        let mut header = [0; 9];
        peer.read_exact(&mut header).await.expect("frame header");
        assert_eq!(header[3], 4);
        let len =
            (usize::from(header[0]) << 16) | (usize::from(header[1]) << 8) | usize::from(header[2]);
        let mut payload = vec![0; len];
        peer.read_exact(&mut payload)
            .await
            .expect("settings payload");
        driver.abort();
        payload
            .as_chunks::<6>()
            .0
            .iter()
            .map(|entry| {
                (
                    u16::from_be_bytes([entry[0], entry[1]]),
                    u32::from_be_bytes([entry[2], entry[3], entry[4], entry[5]]),
                )
            })
            .collect()
    }

    #[test]
    fn non_utf8_header_value_is_rejected_not_dropped() {
        // NH2-12: obs-text values fail closed with
        // ERR_HTTP2_INVALID_HEADER_VALUE (matching Lite) instead of being
        // silently omitted from the header map.
        let mut headers = http::HeaderMap::new();
        headers.append(
            http::header::HeaderName::from_static("x-obs-text"),
            http::header::HeaderValue::from_bytes(&[0x80, 0xff]).expect("obs-text value"),
        );
        let error =
            collect_headers_bounded(&headers).expect_err("non-UTF-8 header value must be rejected");
        assert!(
            format!("{error:?}").contains("ERR_HTTP2_INVALID_HEADER_VALUE"),
            "expected ERR_HTTP2_INVALID_HEADER_VALUE, got {error:?}"
        );
    }

    #[tokio::test]
    async fn inbound_settings_are_bounded_on_the_wire() {
        for (settings, expected) in [
            (
                Http2Settings::default(),
                [65_536, 100, 65_535, 16_384, 65_536],
            ),
            (
                Http2Settings {
                    header_table_size: Some(u32::MAX),
                    max_concurrent_streams: Some(u32::MAX),
                    initial_window_size: Some(2_147_483_647),
                    max_frame_size: Some(16_777_215),
                    max_header_list_size: Some(u32::MAX),
                    ..Default::default()
                },
                // NH2-13: caller frame size is honored up to the shared
                // 65,536 cap on both engines (16,777,215 clamps to it).
                [65_536, 100, 65_535, 65_536, 65_536],
            ),
            (
                Http2Settings {
                    header_table_size: Some(1024),
                    max_concurrent_streams: Some(10),
                    initial_window_size: Some(2048),
                    max_frame_size: Some(16_384),
                    max_header_list_size: Some(4096),
                    ..Default::default()
                },
                [1024, 10, 2048, 16_384, 4096],
            ),
            (
                // NH2-13: a caller value under the cap is honored as-is.
                Http2Settings {
                    max_frame_size: Some(32_768),
                    ..Default::default()
                },
                [65_536, 100, 65_535, 32_768, 65_536],
            ),
        ] {
            let actual = advertised_settings(settings).await;
            for (id, value) in [1, 3, 4, 5, 6].into_iter().zip(expected) {
                assert_eq!(actual.get(&id), Some(&value), "setting {id}");
            }
        }
    }

    #[tokio::test]
    async fn finished_stream_queue_eviction_is_bounded() {
        let (_tx, rx) = mpsc::channel(1);
        let events = Arc::new(StreamEvents {
            data: AsyncMutex::new(rx),
            terminal: watch::channel(None).1,
        });
        let mut finished = HashMap::new();
        for index in 0..=MAX_FINISHED_HTTP2_STREAMS {
            publish_finished(&mut finished, (1, index as u32), Arc::clone(&events));
        }
        assert_eq!(finished.len(), MAX_FINISHED_HTTP2_STREAMS);
        assert!(
            !finished.contains_key(&(1, 0)),
            "oldest entry was not evicted"
        );
        assert!(
            finished.contains_key(&(1, MAX_FINISHED_HTTP2_STREAMS as u32)),
            "newest entry was not retained"
        );
    }

    #[tokio::test]
    async fn missing_finished_stream_is_an_error_not_clean_eof() {
        let inner = Arc::new(Http2Inner::default());
        let error = stream_next_impl(&inner, 7, 9)
            .await
            .expect_err("a discarded finished stream must not look like clean EOF");
        assert_eq!(error.code, "ERR_HTTP2_STREAM_CANCEL");
    }

    #[tokio::test]
    async fn evicted_finished_session_reports_lost_terminal_state() {
        let inner = Arc::new(Http2Inner::default());
        // 2,500 inserts are more than two full table generations (2 x 1,024), so
        // an eviction marker that itself aged out would let session #1 look like
        // a clean end.
        let total = 2_500u32;
        assert!(total as usize > MAX_FINISHED_HTTP2_SESSIONS * 2);
        for id in 1..=total {
            let (_tx, rx) = mpsc::channel(1);
            inner.retain_finished_session(id, Arc::new(AsyncMutex::new(rx)));
        }
        assert_eq!(
            inner.finished_sessions.lock().expect("finished").len(),
            MAX_FINISHED_HTTP2_SESSIONS,
            "finished session table was not bounded"
        );
        let error = retained_finished_session(&inner, 1)
            .expect_err("a delayed reader of evicted session state must not look like a clean end");
        assert_eq!(error.code, "ERR_HTTP2_SESSION_ERROR");
        assert!(
            retained_finished_session(&inner, total).is_ok(),
            "a retained session must still resolve"
        );
        // An explicit close/destroy forgets the id; the lookup then fails closed
        // and JS treats that as the expected end of a locally closed session.
        inner.forget_finished_session(total);
        let error = retained_finished_session(&inner, total)
            .expect_err("an explicitly closed session must not resolve to clean EOF");
        assert_eq!(error.code, "ERR_HTTP2_SESSION_ERROR");
    }

    #[tokio::test]
    async fn write_budget_is_isolate_wide_and_reusable() {
        let inner = Arc::new(Http2Inner::default());
        let held = Arc::clone(&inner.write_budget)
            .acquire_many_owned(MAX_HTTP2_WRITE_BUDGET as u32)
            .await
            .expect("write budget");
        let blocked = tokio::time::timeout(
            Duration::from_millis(20),
            Arc::clone(&inner.write_budget).acquire_many_owned(1),
        )
        .await;
        assert!(blocked.is_err(), "write budget admitted a concurrent write");
        drop(held);
        let acquired = tokio::time::timeout(
            Duration::from_millis(100),
            Arc::clone(&inner.write_budget).acquire_many_owned(1),
        )
        .await;
        assert!(acquired.is_ok(), "write budget was not reusable");
    }

    #[tokio::test]
    async fn capacity_waiter_parks_and_wakes_on_session_destroy() {
        // NH2-07: with the peer advertising MAX_CONCURRENT_STREAMS=1 and
        // one stream already open, a second request parks in
        // `send_request_when_ready` without the session `send` mutex and
        // without a lost wakeup. A bare capacity notify re-parks it (the
        // window is still full); session cancellation (destroy) then
        // wakes it promptly with ERR_HTTP2_INVALID_SESSION instead of
        // deadlocking.
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let mut server_builder = h2::server::Builder::new();
        server_builder.max_concurrent_streams(1);
        let (client, server) = tokio::join!(
            h2::client::Builder::new().handshake::<_, Bytes>(client_io),
            server_builder.handshake::<_, Bytes>(server_io),
        );
        let (send_request, mut client_connection) = client.expect("client handshake");
        let ping = client_connection.ping_pong();
        let server_connection = server.expect("server handshake");
        let client_task = tokio::spawn(client_connection);
        // `h2::server::Connection` is driven by accepting streams; hold
        // each accepted stream open so the client's first stream keeps
        // occupying the peer's single concurrent slot.
        let server_task = tokio::spawn(async move {
            let mut connection = server_connection;
            let mut held = Vec::new();
            while let Some(Ok((request, send_response))) = connection.accept().await {
                held.push((request, send_response));
            }
            held.len()
        });

        let (_event_tx, event_rx) = mpsc::channel(1);
        let (cancel_tx, _cancel_rx_keepalive) = watch::channel(false);
        let (closed_tx, _closed_rx_keepalive) = watch::channel(false);
        let entry = Arc::new(SessionShared {
            id: 1,
            send: AsyncMutex::new(Some(send_request)),
            capacity_notify: Arc::new(Notify::new()),
            ping: AsyncMutex::new(ping),
            events: Arc::new(AsyncMutex::new(event_rx)),
            streams: std::sync::Mutex::new(HashMap::new()),
            cancel: cancel_tx,
            closing: AtomicBool::new(false),
            closed: closed_tx,
            authority: "127.0.0.1".to_owned(),
            scheme: "http".to_owned(),
            server_control: None,
        });

        let request = |path: &str| {
            Request::builder()
                .method(Method::GET)
                .uri(format!("http://127.0.0.1{path}"))
                .version(Version::HTTP_2)
                .body(())
                .expect("request")
        };

        // First stream fills the peer's single concurrent slot. Its send
        // half stays open so the slot remains occupied.
        let (_response, first_stream) = tokio::time::timeout(
            Duration::from_secs(2),
            send_request_when_ready(&entry, request("/first"), false),
        )
        .await
        .expect("first request must not park")
        .expect("first request must succeed");

        // Let the client consume the server SETTINGS (max_concurrent=1).
        // h2 admits one over-capacity stream as pending-open; the NEXT
        // poll_ready is the one that parks, so send a second stream to
        // become that pending-open stream.
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (_response2, second_stream) = tokio::time::timeout(
            Duration::from_secs(2),
            send_request_when_ready(&entry, request("/second"), false),
        )
        .await
        .expect("second request must not park")
        .expect("second request becomes the pending-open stream");
        tokio::time::sleep(Duration::from_millis(50)).await;

        let waiter_entry = Arc::clone(&entry);
        let mut waiter = tokio::spawn(async move {
            match send_request_when_ready(&waiter_entry, request("/third"), true).await {
                Ok(_) => "sent".to_owned(),
                Err(error) => format!("{error:?}"),
            }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        match tokio::time::timeout(Duration::ZERO, &mut waiter).await {
            Ok(Ok(outcome)) => {
                panic!("second request must park on peer capacity, finished: {outcome}")
            }
            Ok(Err(join_error)) => panic!("second request task failed: {join_error}"),
            Err(_elapsed) => {}
        }

        // A capacity notify alone must not lose the waiter or admit it
        // early: the window is still full, so it re-parks.
        entry.capacity_notify.notify_waiters();
        tokio::time::sleep(Duration::from_millis(50)).await;
        match tokio::time::timeout(Duration::ZERO, &mut waiter).await {
            Ok(Ok(outcome)) => panic!("notify must re-park, finished: {outcome}"),
            Ok(Err(join_error)) => panic!("second request task failed: {join_error}"),
            Err(_elapsed) => {}
        }

        // Session destroy (cancel + notify, as in
        // `op_node_http2_session_destroy`) wakes the parked waiter with
        // ERR_HTTP2_INVALID_SESSION instead of deadlocking.
        entry.capacity_notify.notify_waiters();
        let _ = entry.cancel.send(true);
        let outcome = tokio::time::timeout(Duration::from_secs(2), &mut waiter)
            .await
            .expect("destroy must wake the parked capacity waiter")
            .expect("capacity waiter task");
        assert!(
            outcome.contains("ERR_HTTP2_INVALID_SESSION"),
            "destroyed session must fail the waiter with ERR_HTTP2_INVALID_SESSION, got {outcome}"
        );

        drop(second_stream);
        drop(first_stream);
        client_task.abort();
        server_task.abort();
    }

    #[test]
    fn sensitive_header_values_are_marked() {
        let mut sensitive = std::collections::HashSet::new();
        sensitive.insert("authorization".to_owned());
        let value = build_header_value("authorization", "Bearer token", &sensitive)
            .expect("valid header value");
        assert!(value.is_sensitive());
        let value =
            build_header_value("x-public", "value", &sensitive).expect("valid header value");
        assert!(!value.is_sensitive());
    }
}
