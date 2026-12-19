//! Zero-Tokio `node:http2` transport for QuickJS (native targets only).
//!
//! The module implements the host contract documented in
//! `vaeljs-node-core/src/helpers.rs`, driving the sans-io
//! [`simoom_h2::Connection`] over blocking `std::net::TcpStream` sockets and
//! `rustls` ALPN on one background thread per session. It never links `tokio`
//! or `hyper`, and keeps the shared `#![forbid(unsafe_code)]` guarantee.
//!
//! Bounds mirror the V8 transport: sessions, streams, write chunks, aggregate
//! write reservations, header blocks, and per-stream event backlogs are all
//! capped. `simoom-h2` additionally applies its own RFC 9113 DoS budgets
//! (Rapid Reset, MadeYouReset, CONTINUATION, empty frames, PING floods) and
//! answers abuse with `GOAWAY(ENHANCE_YOUR_CALM)`.
//!
//! Server Push is intentionally absent: `simoom-h2` fixes
//! `SETTINGS_ENABLE_PUSH` to `0`, so `pushAllowed` stays `false` and
//! `pushStream()` throws `ERR_HTTP2_PUSH_DISABLED`. Post-handshake SETTINGS
//! mutation is limited to what `simoom-h2 0.2.0` exposes; updates beyond the
//! startup `initialWindowSize` are reported honestly as `ERR_NOT_IMPLEMENTED`.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rquickjs::function::Rest;
use rquickjs::{Array, Ctx, FromJs, Function, Object, Promise, TypedArray, Value};
use serde_json::{Value as Json, json};
use simoom_h2::{Config, Connection, ErrorCode, Event};

use crate::native::with_uint8_array_bytes_non_shared;
use crate::node_net_tls_dns::http2_bridge;
use crate::reactor::{
    ByteReservation, CompletionConverter, CompletionQueue, HostReactor, JsOutcome,
    MAX_COMPLETION_QUEUE_BYTES, OpId,
};

const MAX_SESSIONS: usize = 128;
const MAX_SERVERS: usize = 64;
const MAX_STREAMS: usize = 4096;
const MAX_STREAM_EVENTS: usize = 256;
const MAX_SESSION_EVENTS: usize = 64;
/// Per-session byte budget for queued session events (NH2-04). Header-list
/// events are excluded from the DATA byte budget, so without this charge a
/// stalled JS pump could retain up to 256 x 64 KiB of header JSON per
/// session (x128 sessions). The count cap above mirrors the V8 backlog; this
/// byte cap bounds the aggregate even when every queued event is a maximum
/// size header list.
const MAX_SESSION_EVENT_BYTES: usize = 1024 * 1024;
const MAX_SERVER_EVENTS: usize = 256;
const MAX_HEADERS: usize = 256;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_WRITE_CHUNK: usize = 16 * 1024 * 1024;
const MAX_WRITE_BUDGET: usize = 16 * 1024 * 1024;
const MAX_RESERVATIONS: usize = 4096;
const MAX_SERVER_CONCURRENT_STREAMS: u32 = 256;
const MAX_LOCAL_CONCURRENT_STREAMS: u32 = 100;
const MAX_LOCAL_INITIAL_WINDOW_SIZE: u32 = 65_535;
const MAX_LOCAL_FRAME_SIZE: u32 = 65_536;
const MAX_LOCAL_HEADER_TABLE_SIZE: u32 = 64 * 1024;
const MAX_LOCAL_HEADER_LIST_SIZE: u32 = 64 * 1024;
const MAX_DEFERRED_REQUESTS: usize = 64;
const MAX_WRITE_WAITERS: usize = 1024;
const MAX_PENDING_HANDSHAKES: u32 = 64;
const MAX_PENDING_ACCEPTS: u32 = 64;
const MAX_HTTP1_FALLBACK_CONNECTIONS: usize = 128;
const IO_TIMEOUT: Duration = Duration::from_millis(2);
/// Read timeout used only when a session is completely idle (no streams, no
/// queued commands, no pending output/writes, nothing deferred, no PING in
/// flight). A blocking socket read returns as soon as bytes arrive, so the
/// long timeout costs no inbound latency; it only bounds how often an idle
/// driver thread wakes to poll commands/timers. Active sessions keep the
/// 2 ms command-poll latency above (NH2-05). The accept loop uses its own
/// poll cadence for the same reason.
const IDLE_IO_TIMEOUT: Duration = Duration::from_millis(50);
const ACCEPT_POLL_TIMEOUT: Duration = Duration::from_millis(10);
const CLOSE_DRAIN_BUDGET: Duration = Duration::from_millis(50);
const CLOSE_DRAIN_MAX_BYTES: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const TLS_TIMEOUT: Duration = Duration::from_secs(10);
const PREFACE_TIMEOUT: Duration = Duration::from_secs(10);
const DEFERRED_TIMEOUT: Duration = Duration::from_secs(10);

type H2Result<T> = std::result::Result<T, H2Err>;
type HeaderPairs = Vec<(String, String)>;
type DeferredRequest = (OpId, HeaderPairs, bool, Option<u64>);
type ClientConnection = (
    Transport,
    bool,
    Option<String>,
    Option<String>,
    Option<std::net::SocketAddr>,
    Option<std::net::SocketAddr>,
);

#[derive(Clone, Debug)]
struct H2Err {
    code: &'static str,
    message: String,
}

impl H2Err {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn kind(&self) -> Option<&'static str> {
        match self.code {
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
            | "ERR_HTTP2_INVALID_PATH"
            | "ERR_HTTP2_INVALID_SCHEME"
            | "ERR_HTTP2_INVALID_AUTHORITY" => Some("TypeError"),
            "ERR_OUT_OF_RANGE"
            | "ERR_SOCKET_BAD_PORT"
            | "ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH"
            | "ERR_HTTP2_INVALID_SETTING_VALUE"
            | "ERR_HTTP2_PING_LENGTH" => Some("RangeError"),
            _ => None,
        }
    }
}

fn throw(ctx: &Ctx<'_>, error: H2Err) -> rquickjs::Error {
    crate::node_compat::throw_with_code(ctx, error.kind(), Some(error.code), &error.message)
}

fn error_value<'js>(ctx: &Ctx<'js>, error: &H2Err) -> rquickjs::Result<Value<'js>> {
    let exception = rquickjs::Exception::from_message(ctx.clone(), &error.message)?;
    let _ = exception.as_object().set("code", error.code);
    Ok(exception.into_object().into_value())
}

fn io_error(error: &io::Error, context: &str) -> H2Err {
    let code = match error.kind() {
        io::ErrorKind::AddrInUse => "EADDRINUSE",
        io::ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
        io::ErrorKind::PermissionDenied => "EACCES",
        io::ErrorKind::ConnectionRefused => "ECONNREFUSED",
        io::ErrorKind::ConnectionReset => "ECONNRESET",
        io::ErrorKind::ConnectionAborted => "ECONNABORTED",
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "ETIMEDOUT",
        io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected => "EPIPE",
        io::ErrorKind::NotFound => "ENOTFOUND",
        _ => "EIO",
    };
    H2Err::new(code, format!("{context}: {error}"))
}

fn tls_error(error: &io::Error, context: &str) -> H2Err {
    if let Some(rustls::Error::InvalidCertificate(certificate)) = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<rustls::Error>())
    {
        let code = match certificate {
            rustls::CertificateError::NotValidForName
            | rustls::CertificateError::NotValidForNameContext { .. } => {
                "ERR_TLS_CERT_ALTNAME_INVALID"
            }
            rustls::CertificateError::UnknownIssuer => "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
            rustls::CertificateError::Expired | rustls::CertificateError::ExpiredContext { .. } => {
                "CERT_HAS_EXPIRED"
            }
            _ => "ERR_TLS_CERT_INVALID",
        };
        return H2Err::new(code, format!("{context}: {error}"));
    }
    io_error(error, context)
}

fn simoom_error(error: simoom_h2::Error) -> H2Err {
    let code = match error {
        simoom_h2::Error::GoingAway | simoom_h2::Error::ConnectionClosed => {
            "ERR_HTTP2_GOAWAY_SESSION"
        }
        simoom_h2::Error::HeaderListTooLarge => "ERR_HTTP2_HEADER_LIST_SIZE",
        simoom_h2::Error::StreamLimit => "ERR_HTTP2_STREAM_LIMIT",
        simoom_h2::Error::HeadersAlreadySent => "ERR_HTTP2_HEADERS_SENT",
        simoom_h2::Error::InvalidHeader => "ERR_HTTP2_INVALID_HEADER_VALUE",
        _ => "ERR_HTTP2_STREAM_ERROR",
    };
    H2Err::new(code, format!("HTTP/2 operation failed: {error}"))
}

// ---------------------------------------------------------------------------
// Completion payloads
// ---------------------------------------------------------------------------

/// A `Send + 'static` result materialized on the JS thread.
enum Out {
    Void,
    Null,
    Number(u64),
    Json(Json),
}

fn out_value<'js>(ctx: &Ctx<'js>, out: Out) -> rquickjs::Result<Value<'js>> {
    Ok(match out {
        Out::Void => Value::new_undefined(ctx.clone()),
        Out::Null => Value::new_null(ctx.clone()),
        Out::Number(number) => rquickjs::IntoJs::into_js(number, ctx)?,
        Out::Json(value) => ctx.json_parse(value.to_string())?,
    })
}

fn settle(queue: &Arc<CompletionQueue>, op: OpId, result: H2Result<Out>) {
    let converter: CompletionConverter = Box::new(move |ctx| match result {
        Ok(out) => Ok(JsOutcome::Resolve(out_value(ctx, out)?)),
        Err(error) => Ok(JsOutcome::Reject(error_value(ctx, &error)?)),
    });
    queue.push_resolve(op, converter);
}

fn settle_stream_data(
    queue: &Arc<CompletionQueue>,
    op: OpId,
    bytes: Vec<u8>,
    permit: ByteReservation,
) {
    let converter: CompletionConverter = Box::new(move |ctx| {
        let data = TypedArray::<u8>::new(ctx.clone(), bytes)?.into_value();
        let event = Object::new(ctx.clone())?;
        event.set("type", "data")?;
        event.set("data", data)?;
        let _permit = permit;
        Ok(JsOutcome::Resolve(event.into_value()))
    });
    queue.push_resolve(op, converter);
}

fn reject_sync<'js>(ctx: &Ctx<'js>, error: H2Err) -> rquickjs::Result<Promise<'js>> {
    let value = error_value(ctx, &error)?;
    let (promise, _, reject) = Promise::new(ctx)?;
    reject.call::<_, ()>((value,))?;
    Ok(promise)
}

// ---------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------

struct State {
    queue: Arc<CompletionQueue>,
    cap: usize,
    next_id: AtomicU32,
    sessions: Mutex<HashMap<u32, Arc<Session>>>,
    servers: Mutex<HashMap<u32, Arc<Server>>>,
    budget: Mutex<Budget>,
    stopped: AtomicBool,
    pending_handshakes: AtomicU32,
    pending_accepts: AtomicU32,
}

impl State {
    fn alloc_id(&self) -> u32 {
        loop {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if id != 0 {
                return id;
            }
        }
    }
}

struct PendingGuard {
    state: Arc<State>,
    handshake: bool,
}

impl PendingGuard {
    fn accept(state: &Arc<State>) -> Self {
        state.pending_accepts.fetch_add(1, Ordering::SeqCst);
        Self {
            state: Arc::clone(state),
            handshake: false,
        }
    }

    fn handshake(state: &Arc<State>) -> Option<Self> {
        if state.pending_handshakes.fetch_add(1, Ordering::SeqCst) >= MAX_PENDING_HANDSHAKES {
            state.pending_handshakes.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self {
            state: Arc::clone(state),
            handshake: true,
        })
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if self.handshake {
            self.state.pending_handshakes.fetch_sub(1, Ordering::SeqCst);
        } else {
            self.state.pending_accepts.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

struct Budget {
    used: usize,
    next: u32,
    held: HashMap<u32, Held>,
}

struct Held {
    session: u32,
    stream: u32,
    bytes: usize,
}

impl Budget {
    fn new() -> Self {
        Self {
            used: 0,
            next: 0,
            held: HashMap::new(),
        }
    }

    fn reserve(&mut self, session: u32, stream: u32, bytes: usize) -> H2Result<u32> {
        if bytes > MAX_WRITE_CHUNK {
            return Err(H2Err::new(
                "ERR_OUT_OF_RANGE",
                "HTTP/2 write chunk exceeds the 16 MiB limit",
            ));
        }
        if self.held.len() >= MAX_RESERVATIONS {
            return Err(H2Err::new(
                "ERR_HTTP2_STREAM_LIMIT",
                "Too many pending HTTP/2 write reservations",
            ));
        }
        let next = self
            .used
            .checked_add(bytes)
            .filter(|next| *next <= MAX_WRITE_BUDGET)
            .ok_or_else(|| H2Err::new("ENOBUFS", "HTTP/2 write budget exhausted"))?;
        loop {
            self.next = self.next.wrapping_add(1).max(1);
            if !self.held.contains_key(&self.next) {
                break;
            }
        }
        let id = self.next;
        self.used = next;
        self.held.insert(
            id,
            Held {
                session,
                stream,
                bytes,
            },
        );
        Ok(id)
    }

    fn commit(&mut self, session: u32, stream: u32, id: u32) -> H2Result<usize> {
        // Validate ownership before consuming the reservation: removing the
        // entry first would leak its budget charge and strand the owner
        // when a mismatched commit is refused.
        let held = self
            .held
            .get(&id)
            .ok_or_else(|| H2Err::new("ERR_HTTP2_INVALID_STREAM", "Unknown write reservation"))?;
        if held.session != session || held.stream != stream {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_STREAM",
                "Write reservation does not belong to this stream",
            ));
        }
        let bytes = held.bytes;
        self.held.remove(&id);
        Ok(bytes)
    }

    fn cancel(&mut self, session: u32, stream: u32, id: u32) -> H2Result<()> {
        // Same ownership-first order as commit(): a refused cancel must
        // leave the reservation (and its budget charge) intact for its owner.
        let held = self
            .held
            .get(&id)
            .ok_or_else(|| H2Err::new("ERR_HTTP2_INVALID_STREAM", "Unknown write reservation"))?;
        if held.session != session || held.stream != stream {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_STREAM",
                "Write reservation does not belong to this stream",
            ));
        }
        let bytes = held.bytes;
        self.held.remove(&id);
        self.used = self.used.saturating_sub(bytes);
        Ok(())
    }

    fn release(&mut self, bytes: usize) {
        self.used = self.used.saturating_sub(bytes);
    }

    fn drop_session(&mut self, session: u32) {
        let mut released = 0;
        self.held.retain(|_, held| {
            if held.session == session {
                released += held.bytes;
                false
            } else {
                true
            }
        });
        self.used = self.used.saturating_sub(released);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Client,
    Server,
}

struct Session {
    id: u32,
    role: Role,
    server_id: Option<u32>,
    state: Mutex<SessionState>,
    wake: Condvar,
    stopped: AtomicBool,
    refed: AtomicBool,
    authority: String,
    scheme: String,
}

impl Session {
    fn lock(&self) -> MutexGuard<'_, SessionState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
}

struct SessionState {
    commands: VecDeque<Command>,
    events: VecDeque<Json>,
    /// Sum of `json_event_len` over `events`; charged on push, released on pop.
    event_bytes: usize,
    next_op: Option<OpId>,
    streams: HashMap<u32, StreamSlot>,
    finished: bool,
    close_requested: bool,
    peer_max: u32,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            commands: VecDeque::new(),
            events: VecDeque::new(),
            event_bytes: 0,
            next_op: None,
            streams: HashMap::new(),
            finished: false,
            close_requested: false,
            peer_max: u32::MAX,
        }
    }
}

enum Queued {
    Json(Json),
    Data(Vec<u8>, ByteReservation),
}

#[derive(Default)]
struct StreamSlot {
    events: VecDeque<Queued>,
    next_op: Option<OpId>,
    terminal: Option<Json>,
    terminal_op: Option<OpId>,
    recv_done: bool,
    send_done: bool,
    cleaned: bool,
    finished: bool,
    method: Option<String>,
    /// Declared request `content-length` (client streams only), enforced
    /// against accepted writes and the final end (NH2-03).
    expected_length: Option<u64>,
    /// Bytes accepted for this stream so far (client streams only).
    sent_length: u64,
}

impl StreamSlot {
    fn clean_done(&self) -> bool {
        self.recv_done && self.send_done
    }
}

enum Command {
    Request {
        op: OpId,
        pairs: Vec<(String, String)>,
        end_stream: bool,
        expected_length: Option<u64>,
    },
    Ping {
        op: OpId,
        payload: [u8; 8],
    },
    Close {
        op: OpId,
    },
    Destroy {
        op: OpId,
    },
    Goaway {
        op: OpId,
        code: u32,
        debug: Vec<u8>,
    },
    WriteReserve {
        op: OpId,
        stream: u32,
        len: usize,
    },
    WriteCancel {
        op: OpId,
        stream: u32,
        reservation: u32,
    },
    Write {
        op: OpId,
        stream: u32,
        reservation: u32,
        bytes: Vec<u8>,
    },
    End {
        op: OpId,
        stream: u32,
    },
    StreamClose {
        op: OpId,
        stream: u32,
        code: u32,
    },
    Consume {
        op: OpId,
        stream: u32,
        bytes: usize,
    },
    Release {
        op: OpId,
        stream: u32,
    },
    Respond {
        stream: u32,
        status: u16,
        pairs: Vec<(String, String)>,
        end_stream: bool,
    },
    Informational {
        op: OpId,
        stream: u32,
        status: u16,
        pairs: Vec<(String, String)>,
    },
    Trailers {
        op: OpId,
        stream: u32,
        pairs: Vec<(String, String)>,
    },
}

impl Command {
    fn op(&self) -> Option<OpId> {
        Some(match self {
            Self::Request { op, .. }
            | Self::Ping { op, .. }
            | Self::Close { op }
            | Self::Destroy { op }
            | Self::Goaway { op, .. }
            | Self::WriteReserve { op, .. }
            | Self::WriteCancel { op, .. }
            | Self::Write { op, .. }
            | Self::End { op, .. }
            | Self::StreamClose { op, .. }
            | Self::Consume { op, .. }
            | Self::Release { op, .. }
            | Self::Informational { op, .. }
            | Self::Trailers { op, .. } => *op,
            Self::Respond { .. } => return None,
        })
    }

    fn with_op(self, op: OpId) -> Self {
        match self {
            Self::Request {
                pairs,
                end_stream,
                expected_length,
                ..
            } => Self::Request {
                op,
                pairs,
                end_stream,
                expected_length,
            },
            Self::Ping { payload, .. } => Self::Ping { op, payload },
            Self::Close { .. } => Self::Close { op },
            Self::Destroy { .. } => Self::Destroy { op },
            Self::Goaway { code, debug, .. } => Self::Goaway { op, code, debug },
            Self::WriteReserve { stream, len, .. } => Self::WriteReserve { op, stream, len },
            Self::WriteCancel {
                stream,
                reservation,
                ..
            } => Self::WriteCancel {
                op,
                stream,
                reservation,
            },
            Self::Write {
                stream,
                reservation,
                bytes,
                ..
            } => Self::Write {
                op,
                stream,
                reservation,
                bytes,
            },
            Self::End { stream, .. } => Self::End { op, stream },
            Self::StreamClose { stream, code, .. } => Self::StreamClose { op, stream, code },
            Self::Consume { stream, bytes, .. } => Self::Consume { op, stream, bytes },
            Self::Release { stream, .. } => Self::Release { op, stream },
            Self::Respond {
                stream,
                status,
                pairs,
                end_stream,
            } => Self::Respond {
                stream,
                status,
                pairs,
                end_stream,
            },
            Self::Informational {
                stream,
                status,
                pairs,
                ..
            } => Self::Informational {
                op,
                stream,
                status,
                pairs,
            },
            Self::Trailers { stream, pairs, .. } => Self::Trailers { op, stream, pairs },
        }
    }
}

struct Server {
    id: u32,
    state: Mutex<ServerState>,
    stopped: AtomicBool,
    refed: AtomicBool,
    queue: Arc<CompletionQueue>,
}

impl Server {
    fn lock(&self) -> MutexGuard<'_, ServerState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Queues a server event, returning `false` when the backlog is full and
    /// no waiter is parked. Callers that emit a one-shot notification (the
    /// `session` event) must treat `false` as fatal for the subject:
    /// dropping the only notification JS will ever receive would leave a
    /// live session invisible forever (NH2-10).
    fn emit(&self, event: Json) -> bool {
        let mut state = self.lock();
        if let Some(op) = state.next_op.take() {
            drop(state);
            settle(&self.queue, op, Ok(Out::Json(event)));
            return true;
        }
        if state.events.len() >= MAX_SERVER_EVENTS {
            // Never evict an older event: dropping a queued session event
            // would strand its HTTP/2 handler. New events are refused instead.
            return false;
        }
        state.events.push_back(event);
        true
    }

    fn finish(&self) {
        let mut state = self.lock();
        if state.finished {
            return;
        }
        state.finished = true;
        let next = state.next_op.take();
        let close = state.close_op.take();
        drop(state);
        if let Some(op) = next {
            settle(&self.queue, op, Ok(Out::Null));
        }
        if let Some(op) = close {
            settle(&self.queue, op, Ok(Out::Void));
        }
    }
}

struct Adoptable {
    tcp: TcpStream,
    conn: rustls::Connection,
    tls_bytes: ByteReservation,
    config_bytes: Arc<Vec<ByteReservation>>,
    // C1-R2: listener auth context + own leaf for the fallback socket.
    server_auth: Option<Arc<http2_bridge::ServerAuthContext>>,
    own_cert_der: Option<Vec<u8>>,
}

#[derive(Default)]
struct ServerState {
    events: VecDeque<Json>,
    adoptions: VecDeque<Adoptable>,
    next_op: Option<OpId>,
    close_op: Option<OpId>,
    finished: bool,
}

pub(crate) struct Runtime {
    state: Arc<State>,
    reactor: Rc<RefCell<HostReactor>>,
    joins: RefCell<Vec<JoinHandle<()>>>,
    hook: Option<u64>,
}

impl Runtime {
    fn start(
        queue: Arc<CompletionQueue>,
        cap: usize,
        reactor: Rc<RefCell<HostReactor>>,
    ) -> Rc<Self> {
        let state = Arc::new(State {
            queue,
            cap,
            next_id: AtomicU32::new(0),
            sessions: Mutex::new(HashMap::new()),
            servers: Mutex::new(HashMap::new()),
            budget: Mutex::new(Budget::new()),
            stopped: AtomicBool::new(false),
            pending_handshakes: AtomicU32::new(0),
            pending_accepts: AtomicU32::new(0),
        });
        let weak = Arc::downgrade(&state);
        let hook = state.queue.register_cancel_hook(Arc::new(move || {
            if let Some(state) = weak.upgrade() {
                state.stopped.store(true, Ordering::SeqCst);
                for session in state
                    .sessions
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .values()
                {
                    session.stopped.store(true, Ordering::SeqCst);
                    session.wake.notify_all();
                }
                for server in state
                    .servers
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .values()
                {
                    server.stopped.store(true, Ordering::SeqCst);
                }
            }
        }));
        Rc::new(Self {
            state,
            reactor,
            joins: RefCell::new(Vec::new()),
            hook,
        })
    }

    /// Spawns a tracked thread. Failure is reported to the caller instead of
    /// silently dropping the closure (NH2-11): the connect closure owns the
    /// only settlement of its promise, and the listen closure owns the
    /// accept loop, so a dropped closure would strand a promise and leak a
    /// session/server slot under thread exhaustion.
    fn spawn(&self, name: &str, run: impl FnOnce() + Send + 'static) -> io::Result<()> {
        let mut joins = self.joins.borrow_mut();
        joins.retain(|join| !join.is_finished());
        let handle = thread::Builder::new().name(name.into()).spawn(run)?;
        joins.push(handle);
        Ok(())
    }

    fn shutdown(&self) {
        self.state.stopped.store(true, Ordering::SeqCst);
        for session in self
            .state
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .values()
        {
            session.stopped.store(true, Ordering::SeqCst);
            session.wake.notify_all();
        }
        for server in self
            .state
            .servers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .values()
        {
            server.stopped.store(true, Ordering::SeqCst);
        }
        for join in self.joins.borrow_mut().drain(..) {
            let _ = join.join();
        }
        if let Some(hook) = self.hook {
            self.state.queue.unregister_cancel_hook(hook);
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ---------------------------------------------------------------------------
// JS value parsing
// ---------------------------------------------------------------------------

struct Args<'a, 'js>(&'a Ctx<'js>, &'a [Value<'js>]);

impl<'js> Args<'_, 'js> {
    fn value(&self, index: usize) -> Value<'js> {
        self.1
            .get(index)
            .cloned()
            .unwrap_or_else(|| Value::new_undefined(self.0.clone()))
    }

    fn id(&self, index: usize) -> H2Result<u32> {
        self.value(index)
            .as_number()
            .filter(|value| value.fract() == 0.0 && (1.0..=f64::from(u32::MAX)).contains(value))
            .map(|value| value as u32)
            .ok_or_else(|| H2Err::new("ERR_INVALID_ARG_VALUE", "Invalid handle id"))
    }

    fn u32(&self, index: usize) -> H2Result<u32> {
        self.value(index)
            .as_number()
            .filter(|value| value.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(value))
            .map(|value| value as u32)
            .ok_or_else(|| H2Err::new("ERR_OUT_OF_RANGE", "Invalid unsigned integer"))
    }

    fn bytes(&self, index: usize, limit: usize) -> H2Result<Vec<u8>> {
        let ctx = self.0;
        let mut too_long = false;
        let bytes = with_uint8_array_bytes_non_shared(
            ctx,
            &self.value(index),
            "Expected a non-shared byte view",
            |view| {
                if view.len() > limit {
                    too_long = true;
                    return Ok(Vec::new());
                }
                Ok(view.to_vec())
            },
        )
        .map_err(|_| H2Err::new("ERR_INVALID_ARG_TYPE", "Expected a non-shared byte view"))?;
        if too_long {
            return Err(H2Err::new(
                "ERR_OUT_OF_RANGE",
                "HTTP/2 payload exceeds its length limit",
            ));
        }
        Ok(bytes)
    }

    fn pairs(&self, index: usize) -> H2Result<Vec<(String, String)>> {
        if self.value(index).is_undefined() || self.value(index).is_null() {
            return Ok(Vec::new());
        }
        let array = Array::from_js(self.0, self.value(index))
            .map_err(|_| H2Err::new("ERR_INVALID_ARG_TYPE", "Expected a header pair array"))?;
        if array.len() > MAX_HEADERS {
            return Err(H2Err::new(
                "ERR_HTTP2_HEADER_LIST_SIZE",
                "HTTP/2 header list exceeds 256 fields",
            ));
        }
        let mut pairs = Vec::with_capacity(array.len());
        let mut total = 0usize;
        for i in 0..array.len() {
            let pair = array
                .get::<Array<'js>>(i)
                .map_err(|_| H2Err::new("ERR_INVALID_ARG_TYPE", "Expected a header pair"))?;
            if pair.len() != 2 {
                return Err(H2Err::new(
                    "ERR_INVALID_ARG_VALUE",
                    "A header pair must have exactly two entries",
                ));
            }
            let name: String = pair
                .get(0)
                .map_err(|_| H2Err::new("ERR_INVALID_ARG_TYPE", "Header name must be a string"))?;
            let value: String = pair
                .get(1)
                .map_err(|_| H2Err::new("ERR_INVALID_ARG_TYPE", "Header value must be a string"))?;
            total += name.len() + value.len();
            if total > MAX_HEADER_BYTES {
                return Err(H2Err::new(
                    "ERR_HTTP2_HEADER_LIST_SIZE",
                    "HTTP/2 headers exceed 64 KiB",
                ));
            }
            pairs.push((name, value));
        }
        Ok(pairs)
    }
}

fn header_pairs(headers: &simoom_h2::Headers) -> Vec<(String, String)> {
    let mut pairs = Vec::with_capacity(headers.len() + 5);
    if let Some(value) = headers.method() {
        pairs.push((
            ":method".to_owned(),
            String::from_utf8_lossy(value).into_owned(),
        ));
    }
    if let Some(value) = headers.path() {
        pairs.push((
            ":path".to_owned(),
            String::from_utf8_lossy(value).into_owned(),
        ));
    }
    if let Some(value) = headers.authority() {
        pairs.push((
            ":authority".to_owned(),
            String::from_utf8_lossy(value).into_owned(),
        ));
    }
    if let Some(value) = headers.scheme() {
        pairs.push((
            ":scheme".to_owned(),
            String::from_utf8_lossy(value).into_owned(),
        ));
    }
    if let Some(value) = headers.protocol() {
        pairs.push((
            ":protocol".to_owned(),
            String::from_utf8_lossy(value).into_owned(),
        ));
    }
    for (name, value) in headers.iter() {
        pairs.push((
            String::from_utf8_lossy(name).into_owned(),
            String::from_utf8_lossy(value).into_owned(),
        ));
    }
    pairs
}

fn is_http_token(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && bytes.iter().all(|byte| {
            matches!(
                byte,
                b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.'
                    | b'^' | b'_' | b'`' | b'|' | b'~' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z'
            )
        })
}

fn has_control_byte(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .any(|byte| *byte <= 0x08 || (0x0a..=0x1f).contains(byte) || *byte == 0x7f)
}

/// `:path` must be a valid origin-form target: non-empty and free of
/// whitespace, tabs, and controls (0x00..=0x20, 0x7F), matching RFC 9113
/// field-value rules and the `http::Uri` checks applied on V8.
fn validate_path_value(path: &[u8]) -> H2Result<()> {
    if std::str::from_utf8(path).is_err() {
        return Err(H2Err::new(
            "ERR_HTTP2_INVALID_PATH",
            "Non-UTF-8 :path pseudo-header",
        ));
    }
    if path.is_empty() || path.iter().any(|byte| *byte <= 0x20 || *byte == 0x7f) {
        return Err(H2Err::new(
            "ERR_HTTP2_INVALID_PATH",
            "Invalid :path pseudo-header",
        ));
    }
    Ok(())
}

/// Strict CTL/token validation for regular header fields, shared by
/// incoming requests, client responses, and trailers.
fn validate_header_fields(headers: &simoom_h2::Headers) -> H2Result<()> {
    for (name, value) in headers.iter() {
        if !is_http_token(name) || has_control_byte(name) {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_HEADER_NAME",
                "Invalid HTTP/2 header name",
            ));
        }
        if has_control_byte(value) {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_HEADER_VALUE",
                "Invalid control character in HTTP/2 header value",
            ));
        }
        // NH2-12: one cross-engine policy for obs-text. Non-UTF-8 values are
        // rejected here (and fail the stream closed on V8) instead of being
        // dropped on one engine and lossily converted on the other.
        if std::str::from_utf8(value).is_err() {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_HEADER_VALUE",
                "Non-UTF-8 HTTP/2 header value",
            ));
        }
        if std::str::from_utf8(name).is_err() {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_HEADER_NAME",
                "Non-UTF-8 HTTP/2 header name",
            ));
        }
    }
    Ok(())
}

/// Trailers carry no pseudo-headers and no framing/routing fields.
fn validate_trailers(headers: &simoom_h2::Headers) -> H2Result<()> {
    if headers.method().is_some()
        || headers.path().is_some()
        || headers.authority().is_some()
        || headers.scheme().is_some()
        || headers.protocol().is_some()
        || headers.status().is_some()
    {
        return Err(H2Err::new(
            "ERR_HTTP2_INVALID_PSEUDOHEADER",
            "Pseudo-header in HTTP/2 trailers",
        ));
    }
    validate_header_fields(headers)?;
    for (name, _) in headers.iter() {
        if name.eq_ignore_ascii_case(b"content-length")
            || name.eq_ignore_ascii_case(b"transfer-encoding")
            || name.eq_ignore_ascii_case(b"host")
            || name.eq_ignore_ascii_case(b"trailer")
            || name.eq_ignore_ascii_case(b"te")
        {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_HEADER_VALUE",
                "Framing or routing header in HTTP/2 trailers",
            ));
        }
    }
    Ok(())
}

/// Strict RFC 9113 incoming request validation layered over the more
/// permissive `simoom-h2` parser: CTLs, non-token `:method`/`:protocol`,
/// malformed `:path`/`:authority`, and conflicting duplicate `host`
/// headers are rejected before they reach JavaScript.
/// Validates one `:authority` value. Non-UTF-8 (obs-text) authorities are
/// rejected with `ERR_HTTP2_INVALID_HEADER_VALUE`, matching the V8 engine
/// and `http2.d.ts` — they must never reach the lossy UTF-8 conversion in
/// `header_pairs` (NH2-12).
fn validate_authority_value(authority: &[u8]) -> H2Result<()> {
    if std::str::from_utf8(authority).is_err() {
        return Err(H2Err::new(
            "ERR_HTTP2_INVALID_HEADER_VALUE",
            "Non-UTF-8 :authority pseudo-header",
        ));
    }
    if authority.contains(&b'@')
        || authority.contains(&b',')
        || has_control_byte(authority)
        || authority.contains(&b' ')
        || authority.contains(&b'\t')
    {
        return Err(H2Err::new(
            "ERR_HTTP2_INVALID_AUTHORITY",
            "Invalid :authority pseudo-header",
        ));
    }
    Ok(())
}

fn validate_incoming_headers(headers: &simoom_h2::Headers) -> H2Result<()> {
    if let Some(method) = headers.method()
        && !is_http_token(method)
    {
        return Err(H2Err::new(
            "ERR_HTTP2_INVALID_PSEUDOHEADER",
            "Invalid :method pseudo-header",
        ));
    }
    if let Some(protocol) = headers.protocol()
        && !is_http_token(protocol)
    {
        return Err(H2Err::new(
            "ERR_HTTP2_INVALID_PSEUDOHEADER",
            "Invalid :protocol pseudo-header",
        ));
    }
    if let Some(path) = headers.path() {
        validate_path_value(path)?;
    }
    if let Some(scheme) = headers.scheme()
        && (!is_http_token(scheme) || has_control_byte(scheme))
    {
        return Err(H2Err::new(
            "ERR_HTTP2_INVALID_SCHEME",
            "Invalid :scheme pseudo-header",
        ));
    }
    let authority = headers.authority();
    if let Some(authority) = authority {
        validate_authority_value(authority)?;
    }
    let mut hosts = headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(b"host"));
    let first_host = hosts.next();
    if hosts.next().is_some() {
        return Err(H2Err::new(
            "ERR_HTTP2_INVALID_HEADER_VALUE",
            "Conflicting duplicate host headers",
        ));
    }
    if let Some((_, host)) = first_host {
        if host.contains(&b'@')
            || host.contains(&b',')
            || has_control_byte(host)
            || host.contains(&b' ')
            || host.contains(&b'\t')
        {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_HEADER_VALUE",
                "Invalid host header",
            ));
        }
        if let Some(authority) = authority
            && !authority.eq_ignore_ascii_case(host)
        {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_AUTHORITY",
                "Conflicting :authority and host headers",
            ));
        }
    }
    validate_header_fields(headers)
}

/// Approximate serialized size of a queued session event, without allocating.
/// Overestimates string escaping so the NH2-04 byte budget fails closed.
fn json_string_len(text: &str) -> usize {
    let escapes = text
        .bytes()
        .filter(|byte| *byte == b'"' || *byte == b'\\' || *byte < 0x20)
        .count();
    text.len() + 2 + escapes
}

fn json_event_len(value: &Json) -> usize {
    match value {
        Json::Null => 4,
        Json::Bool(_) => 5,
        Json::Number(_) => 20,
        Json::String(text) => json_string_len(text),
        Json::Array(items) => 2 + items.iter().map(json_event_len).sum::<usize>() + items.len(),
        Json::Object(map) => {
            2 + map
                .iter()
                .map(|(key, item)| json_string_len(key) + json_event_len(item) + 1)
                .sum::<usize>()
                + map.len()
        }
    }
}

fn pairs_to_json(pairs: &[(String, String)]) -> Json {
    Json::Array(
        pairs
            .iter()
            .map(|(name, value)| {
                Json::Array(vec![
                    Json::String(name.clone()),
                    Json::String(value.clone()),
                ])
            })
            .collect(),
    )
}

fn pair_refs(pairs: &[(String, String)]) -> Vec<(&[u8], &[u8])> {
    pairs
        .iter()
        .map(|(name, value)| (name.as_bytes(), value.as_bytes()))
        .collect()
}

// ---------------------------------------------------------------------------
// Authority and settings
// ---------------------------------------------------------------------------

struct Authority {
    scheme: String,
    host: String,
    port: u16,
    authority: String,
    secure: bool,
}

fn normalize_scheme(value: &str) -> String {
    value.trim_end_matches(':').to_ascii_lowercase()
}

/// Reads an own property only. `Object::get` walks `Object.prototype`, so a
/// polluted prototype could inject `host`, `port`, or TLS material into an
/// otherwise empty options bag.
fn own_value<'js>(object: &Object<'js>, name: &str) -> Option<Value<'js>> {
    let mut found = false;
    for key in object.keys::<String>() {
        match key {
            Ok(key) if key == name => {
                found = true;
                break;
            }
            _ => {}
        }
    }
    if !found {
        return None;
    }
    object.get::<_, Value>(name).ok()
}

fn own_f64<'js>(object: &Object<'js>, name: &str) -> Option<f64> {
    own_value(object, name).and_then(|value| value.as_number())
}

fn own_string<'js>(object: &Object<'js>, name: &str) -> Option<String> {
    own_value(object, name)
        .and_then(|value| value.as_string().and_then(|text| text.to_string().ok()))
}

fn own_bool<'js>(object: &Object<'js>, name: &str) -> Option<bool> {
    own_value(object, name).and_then(|value| value.as_bool())
}

fn own_object<'js>(object: &Object<'js>, name: &str) -> Option<Object<'js>> {
    own_value(object, name).and_then(|value| value.as_object().cloned())
}

fn parse_authority<'js>(raw: &str, options: &Object<'js>) -> H2Result<Authority> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(H2Err::new(
            "ERR_INVALID_ARG_VALUE",
            "The authority must be a non-empty URL or host:port",
        ));
    }
    let option_scheme = own_string(options, "protocol")
        .map(|value| normalize_scheme(&value))
        .filter(|value| !value.is_empty());
    let (explicit_scheme, url_host, url_port) = if trimmed.contains("://") {
        let url = url::Url::parse(trimmed)
            .map_err(|_| H2Err::new("ERR_INVALID_ARG_VALUE", "Invalid authority URL"))?;
        let scheme = normalize_scheme(url.scheme());
        if scheme.is_empty() {
            return Err(H2Err::new(
                "ERR_INVALID_PROTOCOL",
                "Authority URL has no scheme",
            ));
        }
        let host = url
            .host_str()
            .ok_or_else(|| H2Err::new("ERR_INVALID_ARG_VALUE", "Authority URL has no host"))?
            .to_owned();
        (Some(scheme), host, url.port())
    } else {
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("http:") || lower.starts_with("https:") {
            return Err(H2Err::new(
                "ERR_INVALID_PROTOCOL",
                "HTTP authority requires ://",
            ));
        }
        let (host, port_text) = if let Some(rest) = trimmed.strip_prefix('[') {
            let close = rest.find(']').ok_or_else(|| {
                H2Err::new("ERR_INVALID_ARG_VALUE", "Unterminated IPv6 authority")
            })?;
            let host = &rest[..close];
            let after = &rest[close + 1..];
            let port = if after.is_empty() {
                None
            } else {
                Some(
                    after
                        .strip_prefix(':')
                        .ok_or_else(|| H2Err::new("ERR_INVALID_ARG_VALUE", "Invalid authority"))?,
                )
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
                    return Err(H2Err::new(
                        "ERR_INVALID_ARG_VALUE",
                        "Invalid authority; expected a URL or host:port",
                    ));
                }
                None => (trimmed, None),
            }
        };
        if host.is_empty() {
            return Err(H2Err::new(
                "ERR_INVALID_ARG_VALUE",
                "The authority must include a host",
            ));
        }
        let port = match port_text {
            Some(text) => Some(text.parse::<u16>().map_err(|_| {
                H2Err::new("ERR_SOCKET_BAD_PORT", "Port should be > 0 and < 65536")
            })?),
            None => None,
        };
        (None, host.to_owned(), port)
    };
    let scheme = match (explicit_scheme.as_deref(), option_scheme.as_deref()) {
        (Some(url_scheme), Some(option)) if url_scheme != option => {
            return Err(H2Err::new(
                "ERR_INVALID_PROTOCOL",
                format!(
                    "The URL scheme ({url_scheme}) conflicts with the protocol option ({option})"
                ),
            ));
        }
        (Some(url_scheme), _) => url_scheme.to_owned(),
        (None, Some(option)) => option.to_owned(),
        (None, None) => "http".to_owned(),
    };
    if scheme != "http" && scheme != "https" {
        return Err(H2Err::new(
            "ERR_INVALID_PROTOCOL",
            format!("Unsupported protocol: {scheme}"),
        ));
    }
    let secure = scheme == "https";
    let default_port = if secure { 443 } else { 80 };
    let host = own_string(options, "host").unwrap_or(url_host);
    let port = match own_f64(options, "port") {
        Some(value) => {
            if !value.is_finite() || value.fract() != 0.0 || !(1.0..=65535.0).contains(&value) {
                return Err(H2Err::new(
                    "ERR_SOCKET_BAD_PORT",
                    "Port should be > 0 and < 65536",
                ));
            }
            Some(value as u16)
        }
        None => url_port,
    }
    .unwrap_or(default_port);
    if port == 0 {
        return Err(H2Err::new(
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
        host: host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(&host)
            .to_owned(),
        port,
        authority,
        secure,
    })
}

fn setting_u32<'js>(object: &Object<'js>, name: &str) -> Option<u32> {
    own_f64(object, name)
        .filter(|value| value.is_finite() && value.fract() == 0.0 && *value >= 0.0)
        .map(|value| value.min(f64::from(u32::MAX)) as u32)
}

fn setting_bool<'js>(object: &Object<'js>, name: &str) -> Option<bool> {
    own_bool(object, name)
}

fn build_config<'js>(settings: Option<&Object<'js>>) -> (Config, Json) {
    let mut config = Config {
        window_autotune: false,
        max_concurrent_streams: MAX_LOCAL_CONCURRENT_STREAMS,
        initial_window_size: MAX_LOCAL_INITIAL_WINDOW_SIZE,
        max_header_list_size: MAX_LOCAL_HEADER_LIST_SIZE,
        max_frame_size: 16_384,
        enable_connect_protocol: false,
        ..Config::default()
    };
    if let Some(settings) = settings {
        config.header_table_size = setting_u32(settings, "headerTableSize")
            .unwrap_or(4096)
            .min(MAX_LOCAL_HEADER_TABLE_SIZE);
        config.initial_window_size = setting_u32(settings, "initialWindowSize")
            .unwrap_or(MAX_LOCAL_INITIAL_WINDOW_SIZE)
            .min(MAX_LOCAL_INITIAL_WINDOW_SIZE);
        config.max_concurrent_streams = setting_u32(settings, "maxConcurrentStreams")
            .unwrap_or(MAX_LOCAL_CONCURRENT_STREAMS)
            .min(MAX_SERVER_CONCURRENT_STREAMS);
        config.max_header_list_size = setting_u32(settings, "maxHeaderListSize")
            .unwrap_or(MAX_LOCAL_HEADER_LIST_SIZE)
            .min(MAX_LOCAL_HEADER_LIST_SIZE);
        config.max_frame_size = setting_u32(settings, "maxFrameSize")
            .unwrap_or(16_384)
            .clamp(16_384, MAX_LOCAL_FRAME_SIZE);
        config.enable_connect_protocol =
            setting_bool(settings, "enableConnectProtocol").unwrap_or(false);
    }
    let json = json!({
        "headerTableSize": config.header_table_size,
        "enablePush": false,
        "initialWindowSize": config.initial_window_size,
        "maxFrameSize": config.max_frame_size,
        "maxConcurrentStreams": config.max_concurrent_streams,
        "maxHeaderListSize": config.max_header_list_size,
        "enableConnectProtocol": config.enable_connect_protocol,
    });
    (config, json)
}

// ---------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------

type ClientTls = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;
type ServerTls = rustls::StreamOwned<rustls::ServerConnection, TcpStream>;

enum Transport {
    Plain(TcpStream),
    TlsClient(Box<ClientTls>),
    TlsServer(Box<ServerTls>),
}

impl Transport {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(tcp) => tcp,
            Self::TlsClient(stream) => &stream.sock,
            Self::TlsServer(stream) => &stream.sock,
        }
    }

    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.read(buffer),
            Self::TlsClient(stream) => stream.read(buffer),
            Self::TlsServer(stream) => stream.read(buffer),
        }
    }

    fn write_some(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(tcp) => tcp.write(bytes),
            Self::TlsClient(stream) => stream.write(bytes),
            Self::TlsServer(stream) => stream.write(bytes),
        }
    }

    fn shutdown(&mut self) {
        let _ = self.tcp().shutdown(Shutdown::Both);
    }

    fn shutdown_write(&mut self) {
        let _ = self.tcp().shutdown(Shutdown::Write);
    }

    fn wants_write(&self) -> bool {
        match self {
            Self::Plain(_) => false,
            Self::TlsClient(stream) => stream.conn.wants_write(),
            Self::TlsServer(stream) => stream.conn.wants_write(),
        }
    }
}

fn configure_socket(tcp: &TcpStream) {
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_read_timeout(Some(IO_TIMEOUT));
    // A slow peer must not park the driver thread for the old 10 second
    // budget: writes are partial and retried by the driver itself.
    let _ = tcp.set_write_timeout(Some(IO_TIMEOUT));
}

fn complete_tls_client(
    mut stream: ClientTls,
    deadline: Instant,
    stopped: &dyn Fn() -> bool,
) -> io::Result<ClientTls> {
    loop {
        if stopped() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "TLS handshake aborted",
            ));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "TLS handshake timed out",
            ));
        }
        match stream.conn.complete_io(&mut stream.sock) {
            Ok((read, written)) => {
                if !stream.conn.is_handshaking() {
                    return Ok(stream);
                }
                if read == 0 && written == 0 {
                    // rustls accepted a pathological 1-byte trickle without
                    // making progress; yield instead of burning the CPU.
                    thread::sleep(IO_TIMEOUT);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error),
        }
    }
}

fn complete_tls_server(
    mut stream: ServerTls,
    deadline: Instant,
    stopped: &dyn Fn() -> bool,
) -> io::Result<ServerTls> {
    loop {
        if stopped() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "TLS handshake aborted",
            ));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "TLS handshake timed out",
            ));
        }
        match stream.conn.complete_io(&mut stream.sock) {
            Ok((read, written)) => {
                if !stream.conn.is_handshaking() {
                    return Ok(stream);
                }
                if read == 0 && written == 0 {
                    thread::sleep(IO_TIMEOUT);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(error) => return Err(error),
        }
    }
}

// ---------------------------------------------------------------------------
// Session driver
// ---------------------------------------------------------------------------

struct PendingWrite {
    bytes: Vec<u8>,
    offset: usize,
    end: bool,
    op: OpId,
    budget: usize,
}

struct Driver {
    session: Arc<Session>,
    state: Arc<State>,
    connection: Connection,
    transport: Transport,
    started: Instant,
    pending: HashMap<u32, VecDeque<PendingWrite>>,
    received: HashMap<u32, u64>,
    input: Vec<u8>,
    deferred: VecDeque<DeferredRequest>,
    deferred_since: Option<Instant>,
    ping: Option<(OpId, [u8; 8], Instant)>,
    write_waiters: VecDeque<(OpId, u32, usize)>,
    out_buffer: Vec<u8>,
    out_offset: usize,
    received_any: bool,
    ungraceful: bool,
    fatal_overflow: bool,
    settings_received: bool,
    close_ops: Vec<OpId>,
    close_deadline: Option<Instant>,
    destroyed: bool,
    peer_goaway_no_error: bool,
    peer_goaway_error: bool,
    local_goaway_no_error: bool,
}

impl Driver {
    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn flush_output(&mut self) -> io::Result<()> {
        loop {
            if self.out_offset >= self.out_buffer.len() {
                self.out_buffer.clear();
                self.out_offset = 0;
                let pending = self.connection.output().to_vec();
                if pending.is_empty() {
                    return Ok(());
                }
                self.connection.advance_output(pending.len());
                self.out_buffer = pending;
            }
            let buffer = &self.out_buffer[self.out_offset..];
            match self.transport.write_some(buffer) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "HTTP/2 transport accepted zero bytes",
                    ));
                }
                Ok(written) => {
                    // Forward progress: keep looping inside this turn. The
                    // next write either accepts more bytes or reports
                    // WouldBlock/TimedOut, which is the only partial exit.
                    self.out_offset += written;
                    if self.out_offset >= self.out_buffer.len() {
                        self.out_buffer.clear();
                        self.out_offset = 0;
                        // Loop once more so newly generated frames (ACKs,
                        // WINDOW_UPDATE) also leave this turn.
                        continue;
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn emit_session(&mut self, event: Json) {
        let next = {
            let mut state = self.session.lock();
            if let Some(op) = state.next_op.take() {
                Some(op)
            } else {
                let len = json_event_len(&event);
                if state.events.len() >= MAX_SESSION_EVENTS
                    || state.event_bytes.saturating_add(len) > MAX_SESSION_EVENT_BYTES
                {
                    drop(state);
                    self.overflow_session();
                    return;
                }
                state.event_bytes = state.event_bytes.saturating_add(len);
                state.events.push_back(event.clone());
                None
            }
        };
        if let Some(op) = next {
            settle(&self.state.queue, op, Ok(Out::Json(event)));
        }
    }

    fn overflow_session(&mut self) {
        self.fatal_overflow = true;
    }

    fn overflow_stream(&mut self, stream: u32) {
        self.connection.reset(stream, ErrorCode::ENHANCE_YOUR_CALM);
        {
            let mut state = self.session.lock();
            if let Some(slot) = state.streams.get_mut(&stream) {
                slot.recv_done = true;
                slot.send_done = true;
            }
        }
        self.stream_event(
            stream,
            json!({
                "type": "error",
                "code": "ERR_HTTP2_STREAM_ERROR",
                "message": "HTTP/2 stream event backlog exhausted",
            }),
            true,
        );
        self.cleanup_stream(stream);
    }

    fn stream_event(&mut self, stream: u32, event: Json, terminal: bool) {
        let (next, terminal_op, overflow) = {
            let mut state = self.session.lock();
            let Some(slot) = state.streams.get_mut(&stream) else {
                return;
            };
            if terminal && slot.terminal.is_none() {
                slot.terminal = Some(event.clone());
            }
            let terminal_op = if terminal {
                slot.terminal_op.take()
            } else {
                None
            };
            if let Some(op) = slot.next_op.take() {
                (Some(op), terminal_op, false)
            } else if slot.events.len() >= MAX_STREAM_EVENTS && !terminal {
                (None, terminal_op, true)
            } else {
                slot.events.push_back(Queued::Json(event.clone()));
                (None, terminal_op, false)
            }
        };
        if overflow {
            self.overflow_stream(stream);
            return;
        }
        if let Some(op) = next {
            settle(&self.state.queue, op, Ok(Out::Json(event.clone())));
        }
        if terminal && let Some(op) = terminal_op {
            settle(&self.state.queue, op, Ok(Out::Json(event)));
        }
    }

    fn handle_events(&mut self, events: Vec<OwnedEvent>) {
        for event in events {
            match event {
                OwnedEvent::Headers {
                    stream,
                    headers,
                    end_stream,
                } => {
                    if self.session.role == Role::Server {
                        self.accept_request(stream, headers, end_stream);
                    } else {
                        self.client_headers(stream, headers, end_stream);
                    }
                }
                OwnedEvent::Data {
                    stream,
                    data,
                    end_stream,
                    permit,
                } => {
                    if let Some(permit) = permit {
                        self.received
                            .entry(stream)
                            .and_modify(|bytes| *bytes += data.len() as u64)
                            .or_insert(data.len() as u64);
                        self.deliver_data(stream, data, permit);
                    }
                    if end_stream {
                        self.mark_recv_end(stream);
                    }
                }
                OwnedEvent::Trailers { stream, headers } => {
                    if let Err(error) = validate_trailers(&headers) {
                        self.stream_event(
                            stream,
                            json!({"type": "error", "code": error.code, "message": error.message}),
                            true,
                        );
                        self.cleanup_stream(stream);
                    } else {
                        self.stream_event(
                            stream,
                            json!({"type": "trailers", "headers": pairs_to_json(&header_pairs(&headers))}),
                            false,
                        );
                        self.mark_recv_end(stream);
                    }
                }
                OwnedEvent::Reset { stream, code, .. } => {
                    {
                        let mut state = self.session.lock();
                        if let Some(slot) = state.streams.get_mut(&stream) {
                            slot.recv_done = true;
                            slot.send_done = true;
                        }
                    }
                    self.stream_event(stream, json!({"type": "reset", "code": code.0}), true);
                    self.cleanup_stream(stream);
                }
                OwnedEvent::Pong { data } => {
                    if let Some((op, expected, sent)) = self.ping.take()
                        && expected == data
                    {
                        settle(
                            &self.state.queue,
                            op,
                            Ok(Out::Number(sent.elapsed().as_millis() as u64)),
                        );
                    }
                }
                OwnedEvent::GoAway {
                    last_stream, code, ..
                } => {
                    // A non-zero GOAWAY explicitly clears an earlier
                    // clean GOAWAY so it cannot be masked.
                    self.peer_goaway_no_error = code.0 == 0;
                    if code.0 != 0 {
                        self.peer_goaway_error = true;
                    }
                    self.emit_session(json!({
                        "type": "goaway",
                        "code": code.0,
                        "lastStreamId": last_stream,
                    }));
                }
                OwnedEvent::Settings => {
                    self.settings_received = true;
                    if !self.deferred.is_empty() {
                        let deferred: Vec<DeferredRequest> = self.deferred.drain(..).collect();
                        self.deferred_since = None;
                        if self.connection.peer_connect_protocol() {
                            for (op, pairs, end_stream, expected_length) in deferred {
                                self.run_command(Command::Request {
                                    op,
                                    pairs,
                                    end_stream,
                                    expected_length,
                                });
                            }
                        } else {
                            // The peer answered SETTINGS without
                            // SETTINGS_ENABLE_CONNECT_PROTOCOL=1. Requeueing
                            // these forever was the hang in the audit.
                            for (op, _, _, _) in deferred {
                                settle(
                                    &self.state.queue,
                                    op,
                                    Err(H2Err::new(
                                        "ERR_HTTP2_CONNECT_PROTOCOL_DISABLED",
                                        "The peer did not enable the extended CONNECT protocol",
                                    )),
                                );
                            }
                        }
                    }
                }
                OwnedEvent::Closed => {
                    self.close_deadline = Some(Instant::now());
                }
            }
        }
    }

    fn deliver_data(&mut self, stream: u32, bytes: Vec<u8>, permit: ByteReservation) {
        let next = {
            self.session
                .lock()
                .streams
                .get_mut(&stream)
                .and_then(|slot| slot.next_op.take())
        };
        if let Some(op) = next {
            settle_stream_data(&self.state.queue, op, bytes, permit);
            return;
        }
        let mut overflow = false;
        {
            let mut state = self.session.lock();
            if let Some(slot) = state.streams.get_mut(&stream) {
                if slot.events.len() >= MAX_STREAM_EVENTS {
                    overflow = true;
                } else {
                    slot.events.push_back(Queued::Data(bytes, permit));
                }
            }
        }
        if overflow {
            self.overflow_stream(stream);
        }
    }

    fn accept_request(&mut self, stream: u32, headers: simoom_h2::Headers, end_stream: bool) {
        if let Err(error) = validate_incoming_headers(&headers) {
            let _ = error;
            self.connection.reset(stream, ErrorCode::PROTOCOL_ERROR);
            self.connection.stream_finished(stream);
            return;
        }
        let pairs = header_pairs(&headers);
        let mut state = self.session.lock();
        if state.streams.len() >= MAX_STREAMS {
            drop(state);
            self.connection.reset(stream, ErrorCode::REFUSED_STREAM);
            self.connection.stream_finished(stream);
            return;
        }
        if state.events.len() >= MAX_SESSION_EVENTS {
            drop(state);
            self.connection.reset(stream, ErrorCode::ENHANCE_YOUR_CALM);
            self.connection.stream_finished(stream);
            self.fatal_overflow = true;
            return;
        }
        let peer_max = self.connection.peer_max_concurrent_streams();
        state.peer_max = peer_max;
        let mut slot = StreamSlot {
            recv_done: end_stream,
            method: headers
                .method()
                .map(|method| String::from_utf8_lossy(method).into_owned()),
            ..StreamSlot::default()
        };
        if end_stream {
            // The request head carried END_STREAM, so no DATA/end event will
            // follow. Deliver the terminal marker immediately or the JS stream
            // pump would wait forever.
            slot.events.push_back(Queued::Json(json!({"type": "end"})));
        }
        // The byte-budget check runs BEFORE the slot is inserted: on
        // overflow the stream is refused below without leaving an
        // orphaned slot in the bounded stream map that JS can never
        // observe or release (NH2-04).
        let payload = json!({
            "type": "stream",
            "id": stream,
            "headers": pairs_to_json(&pairs),
            "flags": u8::from(end_stream),
            "peerMaxConcurrentStreams": peer_max,
        });
        if let Some(op) = state.next_op.take() {
            state.streams.insert(stream, slot);
            drop(state);
            settle(&self.state.queue, op, Ok(Out::Json(payload)));
        } else {
            let len = json_event_len(&payload);
            if state.event_bytes.saturating_add(len) > MAX_SESSION_EVENT_BYTES {
                drop(state);
                self.connection.reset(stream, ErrorCode::ENHANCE_YOUR_CALM);
                self.connection.stream_finished(stream);
                self.fatal_overflow = true;
                return;
            }
            state.event_bytes = state.event_bytes.saturating_add(len);
            state.streams.insert(stream, slot);
            state.events.push_back(payload);
        }
    }

    fn client_headers(&mut self, stream: u32, headers: simoom_h2::Headers, end_stream: bool) {
        if let Some(path) = headers.path()
            && let Err(error) = validate_path_value(path)
        {
            self.stream_event(
                stream,
                json!({"type": "error", "code": error.code, "message": error.message}),
                true,
            );
            self.cleanup_stream(stream);
            return;
        }
        if let Err(error) = validate_header_fields(&headers) {
            self.stream_event(
                stream,
                json!({"type": "error", "code": error.code, "message": error.message}),
                true,
            );
            self.cleanup_stream(stream);
            return;
        }
        let Some(status) = headers.status() else {
            self.stream_event(
                stream,
                json!({
                    "type": "error",
                    "code": "ERR_HTTP2_STREAM_ERROR",
                    "message": "HTTP/2 response has no :status",
                }),
                true,
            );
            return;
        };
        if status < 200 {
            self.stream_event(
                stream,
                json!({
                    "type": "headers",
                    "status": status,
                    "headers": pairs_to_json(&header_pairs(&headers)),
                    "informational": true,
                }),
                false,
            );
            return;
        }
        self.stream_event(
            stream,
            json!({
                "type": "response",
                "status": status,
                "headers": pairs_to_json(&header_pairs(&headers)),
            }),
            false,
        );
        if end_stream {
            self.mark_recv_end(stream);
        }
    }

    fn mark_recv_end(&mut self, stream: u32) {
        self.stream_event(stream, json!({"type": "end"}), false);
        let clean = {
            let mut state = self.session.lock();
            let Some(slot) = state.streams.get_mut(&stream) else {
                return;
            };
            slot.recv_done = true;
            slot.clean_done()
        };
        if clean {
            self.cleanup_stream(stream);
        }
    }

    fn cleanup_stream(&mut self, stream: u32) {
        let remaining = self.received.remove(&stream).unwrap_or(0);
        if remaining > 0 {
            self.connection.release(stream, remaining as usize);
        }
        self.connection.stream_finished(stream);
        let (terminal_op, terminal) = {
            let mut state = self.session.lock();
            let Some(slot) = state.streams.get_mut(&stream) else {
                return;
            };
            if slot.cleaned {
                return;
            }
            slot.cleaned = true;
            slot.finished = true;
            (slot.terminal_op.take(), slot.terminal.clone())
        };
        if let Some(op) = terminal_op {
            settle(
                &self.state.queue,
                op,
                Ok(terminal.map_or(Out::Null, Out::Json)),
            );
        }
    }

    fn drop_pending_stream(&mut self, stream: u32, error: &H2Err) {
        if let Some(queue) = self.pending.remove(&stream) {
            for write in queue {
                self.state
                    .budget
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .release(write.budget);
                settle(&self.state.queue, write.op, Err(error.clone()));
            }
        }
    }

    fn drain_write_waiters(&mut self) {
        while let Some((op, stream, len)) = self.write_waiters.pop_front() {
            let result = self
                .state
                .budget
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .reserve(self.session.id, stream, len);
            match result {
                Ok(id) => settle(&self.state.queue, op, Ok(Out::Number(u64::from(id)))),
                Err(error) if error.code == "ENOBUFS" => {
                    self.write_waiters.push_front((op, stream, len));
                    break;
                }
                Err(error) => settle(&self.state.queue, op, Err(error)),
            }
        }
    }

    fn drain_commands(&mut self) {
        loop {
            let command = { self.session.lock().commands.pop_front() };
            let Some(command) = command else {
                return;
            };
            self.run_command(command);
        }
    }

    fn run_command(&mut self, command: Command) {
        let queue = Arc::clone(&self.state.queue);
        match command {
            Command::Request {
                op,
                pairs,
                end_stream,
                expected_length,
            } => {
                if pairs.iter().any(|(name, _)| name == ":protocol")
                    && !self.connection.peer_connect_protocol()
                {
                    if self.settings_received || self.deferred.len() >= MAX_DEFERRED_REQUESTS {
                        settle(
                            &queue,
                            op,
                            Err(H2Err::new(
                                "ERR_HTTP2_CONNECT_PROTOCOL_DISABLED",
                                "The peer did not enable the extended CONNECT protocol",
                            )),
                        );
                        return;
                    }
                    if self.deferred_since.is_none() {
                        self.deferred_since = Some(Instant::now());
                    }
                    self.deferred
                        .push_back((op, pairs, end_stream, expected_length));
                    return;
                }
                match self.send_request(pairs, end_stream) {
                    Ok(stream) => {
                        let mut state = self.session.lock();
                        if state.streams.len() >= MAX_STREAMS {
                            drop(state);
                            self.connection.reset(stream, ErrorCode::REFUSED_STREAM);
                            self.connection.stream_finished(stream);
                            settle(
                                &queue,
                                op,
                                Err(H2Err::new(
                                    "ERR_HTTP2_STREAM_LIMIT",
                                    "Maximum open HTTP/2 streams reached",
                                )),
                            );
                        } else {
                            state.streams.insert(
                                stream,
                                StreamSlot {
                                    send_done: end_stream,
                                    expected_length,
                                    ..StreamSlot::default()
                                },
                            );
                            drop(state);
                            settle(&queue, op, Ok(Out::Number(u64::from(stream))));
                        }
                    }
                    Err(error) => settle(&queue, op, Err(error)),
                }
            }
            Command::Ping { op, payload } => {
                self.ping = Some((op, payload, Instant::now()));
                self.connection.ping(payload);
            }
            Command::Close { op } => {
                self.session.lock().close_requested = true;
                // We are sending GOAWAY(NO_ERROR) ourselves: a peer RST
                // after this point (Windows 10054 during teardown) is a
                // clean close when nothing else is in flight.
                self.local_goaway_no_error = true;
                self.connection.shutdown(self.now());
                self.close_ops.push(op);
                // Graceful close drains existing streams without an arbitrary
                // wall-clock cutoff, matching the V8 transport.
                self.close_deadline = None;
            }
            Command::Destroy { op } => {
                self.destroyed = true;
                self.connection.close(ErrorCode::NO_ERROR, b"");
                self.close_ops.push(op);
                self.close_deadline = Some(Instant::now());
            }
            Command::Goaway { op, code, debug } => {
                self.session.lock().close_requested = true;
                if code == 0 {
                    // Graceful GOAWAY: let the peer finish in-flight streams.
                    self.local_goaway_no_error = true;
                    self.connection.shutdown(self.now());
                    self.close_deadline = None;
                } else {
                    // NH2-14: an abrupt (non-zero) GOAWAY is not a graceful
                    // drain; `finish()` must report `drained: false`.
                    self.ungraceful = true;
                    self.connection.close(ErrorCode(code), &debug);
                    self.close_deadline = Some(Instant::now());
                }
                self.close_ops.push(op);
            }
            Command::WriteReserve { op, stream, len } => {
                let result = self
                    .state
                    .budget
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .reserve(self.session.id, stream, len);
                match result {
                    Ok(id) => settle(&queue, op, Ok(Out::Number(u64::from(id)))),
                    Err(error)
                        if error.code == "ENOBUFS"
                            && self.write_waiters.len() < MAX_WRITE_WAITERS =>
                    {
                        self.write_waiters.push_back((op, stream, len));
                    }
                    Err(error) => settle(&queue, op, Err(error)),
                }
            }
            Command::WriteCancel {
                op,
                stream,
                reservation,
            } => {
                let result = self
                    .state
                    .budget
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .cancel(self.session.id, stream, reservation);
                match result {
                    Ok(()) => settle(&queue, op, Ok(Out::Void)),
                    Err(error) => settle(&queue, op, Err(error)),
                }
            }
            Command::Write {
                op,
                stream,
                reservation,
                bytes,
            } => {
                // NH2-03: reject bytes that would exceed a declared
                // request content-length (mirrors V8 `expected_length`).
                let exceeds = {
                    let state = self.session.lock();
                    match state.streams.get(&stream) {
                        Some(slot) => slot.expected_length.is_some_and(|expected| {
                            slot.sent_length.saturating_add(bytes.len() as u64) > expected
                        }),
                        None => false,
                    }
                };
                if exceeds {
                    // The reservation taken for this write is no longer
                    // usable: cancel it so its budget charge is restored
                    // (otherwise one over-long body permanently shrinks
                    // the isolate-wide write budget), then let parked
                    // write waiters claim the freed budget.
                    let _ = self
                        .state
                        .budget
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .cancel(self.session.id, stream, reservation);
                    let error = H2Err::new(
                        "ERR_HTTP2_STREAM_ERROR",
                        "request body exceeds the declared content-length",
                    );
                    self.connection.reset(stream, ErrorCode::PROTOCOL_ERROR);
                    self.stream_event(
                        stream,
                        json!({"type": "error", "code": error.code, "message": error.message}),
                        true,
                    );
                    self.drop_pending_stream(stream, &error);
                    self.cleanup_stream(stream);
                    settle(&queue, op, Err(error.clone()));
                    self.drain_write_waiters();
                    return;
                }
                {
                    let mut state = self.session.lock();
                    if let Some(slot) = state.streams.get_mut(&stream) {
                        slot.sent_length = slot.sent_length.saturating_add(bytes.len() as u64);
                    }
                }
                let budget = self
                    .state
                    .budget
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .commit(self.session.id, stream, reservation);
                match budget {
                    Ok(budget) => {
                        self.pending
                            .entry(stream)
                            .or_default()
                            .push_back(PendingWrite {
                                bytes,
                                offset: 0,
                                end: false,
                                op,
                                budget,
                            });
                    }
                    Err(error) => settle(&queue, op, Err(error)),
                }
            }
            Command::End { op, stream } => {
                // NH2-03: ending with fewer bytes than declared is a
                // framing error, mirroring V8 `expected_length`.
                let short = {
                    let state = self.session.lock();
                    match state.streams.get(&stream) {
                        Some(slot) => slot
                            .expected_length
                            .is_some_and(|expected| slot.sent_length != expected),
                        None => false,
                    }
                };
                if short {
                    let error = H2Err::new(
                        "ERR_HTTP2_STREAM_ERROR",
                        "request body length does not match content-length",
                    );
                    self.connection.reset(stream, ErrorCode::PROTOCOL_ERROR);
                    self.stream_event(
                        stream,
                        json!({"type": "error", "code": error.code, "message": error.message}),
                        true,
                    );
                    self.drop_pending_stream(stream, &error);
                    self.cleanup_stream(stream);
                    settle(&queue, op, Err(error));
                    return;
                }
                self.pending
                    .entry(stream)
                    .or_default()
                    .push_back(PendingWrite {
                        bytes: Vec::new(),
                        offset: 0,
                        end: true,
                        op,
                        budget: 0,
                    });
            }
            Command::StreamClose { op, stream, code } => {
                self.connection.reset(stream, ErrorCode(code));
                self.drop_pending_stream(
                    stream,
                    &H2Err::new("ERR_HTTP2_STREAM_CANCEL", "HTTP/2 stream was closed"),
                );
                {
                    let mut state = self.session.lock();
                    if let Some(slot) = state.streams.get_mut(&stream) {
                        slot.send_done = true;
                        slot.recv_done = true;
                        slot.terminal = Some(json!({"type": "reset", "code": code}));
                        if let Some(next) = slot.next_op.take() {
                            drop(state);
                            settle(
                                &queue,
                                next,
                                Err(H2Err::new(
                                    "ERR_HTTP2_STREAM_CANCEL",
                                    "HTTP/2 stream was closed",
                                )),
                            );
                        }
                    }
                }
                self.cleanup_stream(stream);
                // Retire the finished slot once its next/terminal waiters
                // have been settled above (cleanup_stream settled the
                // terminal waiter). A locally closed/destroyed stream never
                // takes the Release path in JS, so leaving the slot in the
                // bounded map permanently consumed one of MAX_STREAMS.
                self.session.lock().streams.remove(&stream);
                settle(&queue, op, Ok(Out::Void));
            }
            Command::Consume { op, stream, bytes } => {
                self.connection.release(stream, bytes);
                if let Some(remaining) = self.received.get_mut(&stream) {
                    *remaining = remaining.saturating_sub(bytes as u64);
                }
                settle(&queue, op, Ok(Out::Void));
            }
            Command::Release { op, stream } => {
                let remaining = self.received.remove(&stream).unwrap_or(0);
                if remaining > 0 {
                    self.connection.release(stream, remaining as usize);
                }
                self.connection.stream_finished(stream);
                let (next_op, terminal_op) = {
                    let mut state = self.session.lock();
                    let slot = state.streams.get_mut(&stream);
                    let parked = slot.map(|slot| {
                        slot.events.clear();
                        slot.terminal = None;
                        slot.cleaned = true;
                        slot.finished = true;
                        (slot.next_op.take(), slot.terminal_op.take())
                    });
                    // Releasing a stream retires its slot. Without this a
                    // long-lived session permanently fills the 4096 entry map
                    // after enough sequential requests.
                    state.streams.remove(&stream);
                    parked.unwrap_or((None, None))
                };
                self.drop_pending_stream(
                    stream,
                    &H2Err::new("ERR_HTTP2_STREAM_CANCEL", "HTTP/2 stream was released"),
                );
                // A released stream has no further events: settle any parked
                // next/terminal waiters with a clean end-of-stream instead of
                // dropping their ops unsettled with the slot.
                if let Some(next) = next_op {
                    settle(&queue, next, Ok(Out::Null));
                }
                if let Some(terminal) = terminal_op {
                    settle(&queue, terminal, Ok(Out::Null));
                }
                settle(&queue, op, Ok(Out::Void));
            }
            Command::Respond {
                stream,
                status,
                pairs,
                end_stream,
            } => {
                let fields = pair_refs(&pairs);
                if let Err(error) = self
                    .connection
                    .send_response(stream, status, &fields, end_stream)
                {
                    let error = simoom_error(error);
                    self.stream_event(
                        stream,
                        json!({"type": "error", "code": error.code, "message": error.message}),
                        true,
                    );
                } else if end_stream {
                    self.mark_send_end(stream);
                }
            }
            Command::Informational {
                op,
                stream,
                status,
                pairs,
            } => {
                let fields = pair_refs(&pairs);
                let result = self
                    .connection
                    .send_response(stream, status, &fields, false);
                match result {
                    Ok(()) => settle(&queue, op, Ok(Out::Void)),
                    Err(error) => settle(&queue, op, Err(simoom_error(error))),
                }
            }
            Command::Trailers { op, stream, pairs } => {
                let fields = pair_refs(&pairs);
                let result = self.connection.send_trailers(stream, &fields);
                match result {
                    Ok(()) => {
                        self.mark_send_end(stream);
                        settle(&queue, op, Ok(Out::Void));
                    }
                    Err(error) => settle(&queue, op, Err(simoom_error(error))),
                }
            }
        }
    }

    fn send_request(&mut self, pairs: Vec<(String, String)>, end_stream: bool) -> H2Result<u32> {
        let mut method = b"GET".to_vec();
        let mut path: Option<String> = None;
        let mut scheme: Option<String> = None;
        let mut authority: Option<String> = None;
        let mut protocol: Option<String> = None;
        let mut fields = Vec::new();
        for (name, value) in pairs {
            match name.as_str() {
                ":method" => method = value.into_bytes(),
                ":path" => path = Some(value),
                ":scheme" => scheme = Some(value),
                ":authority" => authority = Some(value),
                ":protocol" => protocol = Some(value),
                _ if name.starts_with(':') => {
                    return Err(H2Err::new(
                        "ERR_HTTP2_INVALID_PSEUDOHEADER",
                        format!("Unknown HTTP/2 pseudo-header: {name}"),
                    ));
                }
                _ => fields.push((name, value)),
            }
        }
        let scheme = scheme
            .unwrap_or_else(|| self.session.scheme.clone())
            .into_bytes();
        let authority = authority
            .unwrap_or_else(|| self.session.authority.clone())
            .into_bytes();
        let path = path.unwrap_or_else(|| "/".to_owned()).into_bytes();
        let refs = pair_refs(&fields);
        if let Some(protocol) = protocol {
            // NH2-01: `simoom-h2`'s `send_extended_connect` has no END_STREAM
            // parameter and always leaves the send half open, while the JS
            // facade relies on the headers carrying END_STREAM when
            // `endStream: true`. Emit the empty DATA frame that half-closes
            // the stream so the peer observes END_STREAM exactly as on V8.
            let id = self
                .connection
                .send_extended_connect(protocol.as_bytes(), &scheme, &authority, &path, &refs)
                .map_err(simoom_error)?;
            if end_stream {
                self.connection
                    .send_data(id, &[], true)
                    .map_err(simoom_error)?;
            }
            Ok(id)
        } else {
            self.connection
                .send_request(&method, &scheme, &authority, &path, &refs, end_stream)
                .map_err(simoom_error)
        }
    }

    fn mark_send_end(&mut self, stream: u32) {
        let clean = {
            let mut state = self.session.lock();
            let Some(slot) = state.streams.get_mut(&stream) else {
                return;
            };
            slot.send_done = true;
            slot.clean_done()
        };
        if clean {
            self.cleanup_stream(stream);
        }
    }

    fn flush_writes(&mut self) {
        let streams: Vec<u32> = self.pending.keys().copied().collect();
        for stream in streams {
            loop {
                let (empty, end, offset, len) = {
                    let Some(front) = self.pending.get(&stream).and_then(|queue| queue.front())
                    else {
                        break;
                    };
                    (
                        front.bytes.is_empty() || front.offset >= front.bytes.len(),
                        front.end,
                        front.offset,
                        front.bytes.len(),
                    )
                };
                if empty {
                    if end {
                        match self.connection.send_data(stream, &[], true) {
                            Ok(_) => {
                                let done =
                                    self.pending.get_mut(&stream).and_then(VecDeque::pop_front);
                                if let Some(done) = done {
                                    self.finish_pending(stream, done, true);
                                }
                                continue;
                            }
                            Err(error) => {
                                let error = simoom_error(error);
                                self.drop_pending_stream(stream, &error);
                                break;
                            }
                        }
                    }
                    let done = self.pending.get_mut(&stream).and_then(VecDeque::pop_front);
                    if let Some(done) = done {
                        self.finish_pending(stream, done, false);
                    }
                    continue;
                }
                let result = {
                    let front = self
                        .pending
                        .get(&stream)
                        .and_then(|queue| queue.front())
                        .expect("front checked");
                    self.connection
                        .send_data(stream, &front.bytes[offset..len], false)
                };
                match result {
                    Ok(0) => break,
                    Ok(sent) => {
                        if let Some(front) = self
                            .pending
                            .get_mut(&stream)
                            .and_then(|queue| queue.front_mut())
                        {
                            front.offset += sent;
                        }
                        let done_now = self
                            .pending
                            .get(&stream)
                            .and_then(|queue| queue.front())
                            .is_none_or(|front| front.offset >= front.bytes.len());
                        if done_now {
                            let done = self.pending.get_mut(&stream).and_then(VecDeque::pop_front);
                            if let Some(done) = done {
                                self.finish_pending(stream, done, false);
                            }
                        }
                    }
                    Err(error) => {
                        let error = simoom_error(error);
                        self.drop_pending_stream(stream, &error);
                        break;
                    }
                }
            }
        }
    }

    fn finish_pending(&mut self, stream: u32, done: PendingWrite, end: bool) {
        self.state
            .budget
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .release(done.budget);
        if end {
            self.mark_send_end(stream);
        }
        settle(&self.state.queue, done.op, Ok(Out::Void));
    }

    fn reject_deferred(&mut self, error: H2Err) {
        let deferred: Vec<DeferredRequest> = self.deferred.drain(..).collect();
        self.deferred_since = None;
        for (op, _, _, _) in deferred {
            settle(&self.state.queue, op, Err(error.clone()));
        }
    }

    fn fail_session(&mut self, error: H2Err) {
        self.ungraceful = true;
        self.emit_session(json!({
            "type": "error",
            "code": error.code,
            "message": error.message,
        }));
    }

    fn run(mut self) {
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            if self.session.stopped.load(Ordering::SeqCst)
                || self.state.stopped.load(Ordering::SeqCst)
            {
                self.destroyed = true;
                break;
            }
            self.drain_commands();
            self.drain_write_waiters();
            self.flush_writes();
            if let Err(error) = self.flush_output() {
                let error = io_error(&error, "HTTP/2 write failed");
                self.fail_session(error);
                break;
            }
            if self.fatal_overflow {
                self.connection
                    .close(ErrorCode::ENHANCE_YOUR_CALM, b"event backlog exhausted");
                let _ = self.flush_output();
                break;
            }
            if !self.received_any && self.started.elapsed() >= PREFACE_TIMEOUT {
                self.fail_session(H2Err::new(
                    "ETIMEDOUT",
                    "HTTP/2 client preface was not received before the timeout",
                ));
                break;
            }
            if self
                .deferred_since
                .is_some_and(|since| since.elapsed() >= DEFERRED_TIMEOUT)
            {
                self.reject_deferred(H2Err::new(
                    "ERR_HTTP2_CONNECT_PROTOCOL_DISABLED",
                    "Timed out waiting for the peer to enable the extended CONNECT protocol",
                ));
            }
            // `close_ops` are settled exclusively by `finish()`, after the
            // session is atomically marked finished and every queued/parked
            // op is drained. Settling them here would wake the JS thread
            // while teardown is still in progress and reopen the
            // check-then-act window against `state.finished`.
            if let Some(deadline) = self.close_deadline
                && Instant::now() >= deadline
            {
                break;
            }
            if self.connection.wants_close() {
                break;
            }
            // NH2-05: lengthen the blocking-read timeout only when the
            // session is completely idle, so idle threads wake ~20x/s
            // instead of ~500x/s. Any queued command, stream, output, or
            // deferred/ping state restores the prompt 2 ms cadence.
            {
                let idle = {
                    let state = self.session.lock();
                    state.streams.is_empty()
                        && state.commands.is_empty()
                        && self.pending.is_empty()
                        && self.write_waiters.is_empty()
                        && self.deferred.is_empty()
                        && self.ping.is_none()
                        && self.out_offset >= self.out_buffer.len()
                        && self.connection.output().is_empty()
                };
                let timeout = if idle { IDLE_IO_TIMEOUT } else { IO_TIMEOUT };
                let _ = self.transport.tcp().set_read_timeout(Some(timeout));
            }
            match self.transport.read(&mut buffer) {
                Ok(0) => {
                    if !self.connection.wants_close() {
                        self.fail_session(H2Err::new(
                            "ECONNRESET",
                            "HTTP/2 peer closed the connection abruptly",
                        ));
                    }
                    break;
                }
                Ok(n) => {
                    self.received_any = true;
                    self.input.extend_from_slice(&buffer[..n]);
                    let now = self.now();
                    let mut events = Vec::new();
                    let mut overflow = false;
                    let queue = Arc::clone(&self.state.queue);
                    let cap = self.state.cap;
                    let consumed =
                        self.connection
                            .recv(&self.input, now, &mut |event| match event {
                                Event::Headers {
                                    stream,
                                    headers,
                                    end_stream,
                                } => events.push(OwnedEvent::Headers {
                                    stream,
                                    headers: headers.clone(),
                                    end_stream,
                                }),
                                Event::Data {
                                    stream,
                                    data,
                                    end_stream,
                                } => match queue.reserve_bytes_with_cap(data.len(), cap) {
                                    Ok(permit) => events.push(OwnedEvent::Data {
                                        stream,
                                        data: data.to_vec(),
                                        end_stream,
                                        permit: Some(permit),
                                    }),
                                    Err(_) => overflow = true,
                                },
                                Event::Trailers { stream, trailers } => {
                                    events.push(OwnedEvent::Trailers {
                                        stream,
                                        headers: trailers.clone(),
                                    })
                                }
                                Event::Reset { stream, code, .. } => {
                                    events.push(OwnedEvent::Reset { stream, code });
                                }
                                Event::Pong { data } => events.push(OwnedEvent::Pong { data }),
                                Event::GoAway {
                                    last_stream, code, ..
                                } => events.push(OwnedEvent::GoAway { last_stream, code }),
                                Event::Settings => events.push(OwnedEvent::Settings),
                                Event::Closed { .. } => events.push(OwnedEvent::Closed),
                            });
                    if consumed > 0 {
                        self.input.drain(..consumed.min(self.input.len()));
                    } else if self.input.len() > 2 * self.state.cap.min(1024 * 1024) {
                        break;
                    }
                    if overflow {
                        self.fail_session(H2Err::new(
                            "ERR_HTTP2_SESSION_ERROR",
                            "HTTP/2 receive buffer budget exhausted",
                        ));
                        break;
                    }
                    self.handle_events(events);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => {
                    if matches!(
                        error.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) && self.reset_is_clean_close()
                    {
                        break;
                    }
                    let error = io_error(&error, "HTTP/2 read failed");
                    self.fail_session(error);
                    break;
                }
            }
            let now = self.now();
            let mut closed = false;
            self.connection.handle_timeout(now, &mut |event| {
                if let Event::Closed { .. } = event {
                    closed = true;
                }
            });
            if closed {
                self.close_deadline = Some(Instant::now());
            }
        }
        self.finish();
    }

    /// Whether a `ConnectionReset`/`ConnectionAborted` read error proves a
    /// cleanly closing session rather than a genuine mid-stream reset.
    ///
    /// This is deliberately narrow: a destroyed session is always clean.
    /// Otherwise every one of these must hold — the close is not ungraceful
    /// (`!ungraceful`), no wire output is buffered (`out_buffer` fully
    /// flushed and no unsent protocol frames in `connection.output()`),
    /// no writes are pending and no write waiters remain, no *open*
    /// streams or commands remain (a slot whose terminal event already
    /// ran — `finished`, awaiting only the JS Release — is not open and
    /// loses no data to a trailing reset), no PING is outstanding
    /// awaiting its PONG (`self.ping.is_none()`), no unparsed inbound
    /// bytes remain (`self.input.is_empty()`, so a truncated peer frame
    /// followed by a reset is never clean), no peer error GOAWAY was
    /// ever received (`!peer_goaway_error`, so a local clean GOAWAY can
    /// never mask a later peer non-zero GOAWAY), and no TLS ciphertext
    /// is queued in rustls (`!self.transport.wants_write()`) — and a
    /// clean GOAWAY(NO_ERROR) is already on the wire in at least one
    /// direction (`peer_goaway_no_error`, cleared by any later non-zero
    /// peer GOAWAY; or `local_goaway_no_error`, set when we send a
    /// graceful close/GOAWAY ourselves) or the protocol state itself
    /// wants close (`wants_close()`). A bare local `close_requested`
    /// alone never qualifies: without a clean GOAWAY in either
    /// direction or `wants_close()`, a reset during active work must
    /// still fail the session with `ECONNRESET`.
    ///
    /// On Windows (notably slow ARM64 runners) the peer's final close
    /// can surface as `WSAECONNRESET` (10054) instead of a FIN even
    /// when the GOAWAY handshake completed with zero open streams;
    /// the finished-slot and local-GOAWAY proofs above keep that
    /// trailing reset from failing an otherwise clean session,
    /// without masking resets that arrive mid-stream.
    fn reset_is_clean_close(&self) -> bool {
        if self.destroyed {
            return true;
        }
        if self.peer_goaway_error {
            return false;
        }
        if !self.input.is_empty() {
            return false;
        }
        if self.ungraceful {
            return false;
        }
        if self.out_offset < self.out_buffer.len() {
            return false;
        }
        if !self.connection.output().is_empty() {
            return false;
        }
        if !self.pending.is_empty() || !self.write_waiters.is_empty() {
            return false;
        }
        {
            let state = self.session.lock();
            if state.streams.values().any(|slot| !slot.finished) || !state.commands.is_empty() {
                return false;
            }
        }
        if self.ping.is_some() {
            return false;
        }
        if self.transport.wants_write() {
            return false;
        }
        !self.peer_goaway_error
            && self.input.is_empty()
            && (self.peer_goaway_no_error
                || self.local_goaway_no_error
                || self.connection.wants_close())
    }

    /// Graceful transport teardown for non-destroyed closes.
    ///
    /// Must be called after `flush_on_close()` has written any GOAWAY
    /// frame. For TLS transports a `close_notify` alert is queued and
    /// flushed first so the peer sees a clean TLS EOF instead of an
    /// unclean one. Half-closing the write side then sends a TCP FIN
    /// after those bytes; inbound bytes are drained for a short bounded
    /// budget so the local kernel receive buffer is empty when the
    /// socket is finally shut down in both directions. On Windows,
    /// closing a socket (`Shutdown::Both`/`closesocket`) with unread
    /// bytes queued made the kernel emit a RST that discarded the
    /// just-sent GOAWAY frame in the peer's receive buffer
    /// (`WSAECONNRESET 10054`); draining first closes cleanly with FIN
    /// instead.
    fn graceful_transport_close(&mut self) {
        if self.transport.tcp().set_nonblocking(true).is_err() {
            self.transport.shutdown_write();
            self.transport.shutdown();
            return;
        }
        let deadline = Instant::now() + CLOSE_DRAIN_BUDGET;
        self.send_tls_close_notify(deadline);
        self.transport.shutdown_write();
        let _ = self.drain_raw_on_close(deadline);
        self.transport.shutdown();
    }

    /// Queue and flush a TLS `close_notify` for TLS transports, bounded
    /// by the shared close deadline. Plain transports have nothing to
    /// send before the TCP FIN from `shutdown_write`.
    fn send_tls_close_notify(&mut self, deadline: Instant) {
        let session = Arc::clone(&self.session);
        let state = Arc::clone(&self.state);
        let stopped =
            || session.stopped.load(Ordering::SeqCst) || state.stopped.load(Ordering::SeqCst);
        match &mut self.transport {
            Transport::Plain(_) => {}
            Transport::TlsClient(stream) => {
                stream.conn.send_close_notify();
                loop {
                    if Instant::now() >= deadline {
                        break;
                    }
                    if stopped() {
                        break;
                    }
                    match stream.conn.write_tls(&mut stream.sock) {
                        Ok(0) => break,
                        Ok(_) => {}
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                            ) =>
                        {
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                break;
                            }
                            thread::sleep(remaining.min(IO_TIMEOUT));
                        }
                        Err(_) => break,
                    }
                }
            }
            Transport::TlsServer(stream) => {
                stream.conn.send_close_notify();
                loop {
                    if Instant::now() >= deadline {
                        break;
                    }
                    if stopped() {
                        break;
                    }
                    match stream.conn.write_tls(&mut stream.sock) {
                        Ok(0) => break,
                        Ok(_) => {}
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                            ) =>
                        {
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                break;
                            }
                            thread::sleep(remaining.min(IO_TIMEOUT));
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    }

    /// Drain inbound wire bytes from the raw underlying `TcpStream`
    /// until EOF, the wall-clock `deadline`, the
    /// `CLOSE_DRAIN_MAX_BYTES` wire cap, or a stop signal — whichever
    /// comes first. Reading the raw socket (not `rustls::Stream::read`,
    /// which can loop across multiple TCP reads internally) keeps the
    /// byte cap exact. Returns the number of bytes drained.
    fn drain_raw_on_close(&mut self, deadline: Instant) -> usize {
        let mut drained = 0usize;
        let mut buffer = [0u8; 4096];
        loop {
            if drained >= CLOSE_DRAIN_MAX_BYTES {
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            if self.session.stopped.load(Ordering::SeqCst)
                || self.state.stopped.load(Ordering::SeqCst)
            {
                break;
            }
            let remaining_bytes = CLOSE_DRAIN_MAX_BYTES - drained;
            let slice_len = remaining_bytes.min(buffer.len());
            if Instant::now() >= deadline {
                break;
            }
            match self.transport.tcp().read(&mut buffer[..slice_len]) {
                Ok(0) => break,
                Ok(read) => drained += read,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    thread::sleep(remaining.min(IO_TIMEOUT));
                }
                Err(_) => break,
            }
        }
        drained
    }

    /// Best-effort drain of the remaining output (GOAWAY/RST frames) within
    /// a bounded budget before the socket is shut down. A single
    /// `flush_output` pass can stop at the first WouldBlock with a partial
    /// frame still buffered, silently discarding the close sequence.
    fn flush_on_close(&mut self) {
        const CLOSE_FLUSH_BUDGET: Duration = Duration::from_millis(100);
        let deadline = Instant::now() + CLOSE_FLUSH_BUDGET;
        loop {
            match self.flush_output() {
                Ok(()) => {
                    if self.out_offset >= self.out_buffer.len()
                        && self.connection.output().is_empty()
                    {
                        return;
                    }
                    if Instant::now() >= deadline {
                        return;
                    }
                    thread::sleep(IO_TIMEOUT);
                }
                Err(_) => return,
            }
        }
    }

    fn finish(&mut self) {
        self.flush_on_close();
        let drained = !self.ungraceful && !self.destroyed;
        let close_event = json!({"type": "close", "drained": drained});
        let queue = Arc::clone(&self.state.queue);
        let session_id = self.session.id;
        let close_ops = std::mem::take(&mut self.close_ops);

        // One atomic session-lock section: mark the session finished and
        // drain every JS-visible op slot before any of them is settled.
        // Host entry points re-check `finished` under this same lock, so a
        // command submitted concurrently either lands in `commands` before
        // the drain (and is settled below) or observes `finished == true`
        // afterwards (and settles immediately without queueing). No op can
        // be stranded between the drain and `state.finished = true`.
        let (commands, next_session, stream_ops, remaining_streams) = {
            let mut state = self.session.lock();
            if state.finished {
                (VecDeque::new(), None, Vec::new(), !state.streams.is_empty())
            } else {
                state.finished = true;
                let commands = std::mem::take(&mut state.commands);
                let next_session = state.next_op.take();
                if next_session.is_none() {
                    // The terminal close event must never be dropped for a
                    // full backlog: evict the oldest queued event to reserve
                    // its slot so the JS session pump always observes close.
                    let close_len = json_event_len(&close_event);
                    while !state.events.is_empty()
                        && (state.events.len() >= MAX_SESSION_EVENTS
                            || state.event_bytes.saturating_add(close_len)
                                > MAX_SESSION_EVENT_BYTES)
                    {
                        match state.events.pop_front() {
                            Some(evicted) => {
                                state.event_bytes =
                                    state.event_bytes.saturating_sub(json_event_len(&evicted));
                            }
                            None => break,
                        }
                    }
                    state.event_bytes = state.event_bytes.saturating_add(close_len);
                    state.events.push_back(close_event.clone());
                }
                let mut stream_ops = Vec::new();
                for slot in state.streams.values_mut() {
                    slot.finished = true;
                    if let Some(op) = slot.next_op.take() {
                        stream_ops.push(op);
                    }
                    if let Some(op) = slot.terminal_op.take() {
                        stream_ops.push(op);
                    }
                }
                let remaining_streams = !state.streams.is_empty();
                (commands, next_session, stream_ops, remaining_streams)
            }
        };

        // Budget accounting first: release queued-write reservations and
        // drop the session's held reservations before JS can wake up.
        for command in &commands {
            if let Command::Write {
                stream,
                reservation,
                ..
            } = command
            {
                let _ = self
                    .state
                    .budget
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .cancel(self.session.id, *stream, *reservation);
            }
        }
        let mut pending_ops = Vec::new();
        for (_, queue) in self.pending.drain() {
            for write in queue {
                self.state
                    .budget
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .release(write.budget);
                pending_ops.push(write.op);
            }
        }
        self.state
            .budget
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .drop_session(session_id);
        if !self.destroyed && !self.fatal_overflow && !self.ungraceful {
            self.graceful_transport_close();
        } else {
            self.transport.shutdown();
        }
        if !remaining_streams {
            self.state
                .sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&session_id);
        }

        // Only now — finished is set, the session map and budget are
        // updated, and every lock is released — settle the drained ops.
        // Teardown ops (close/destroy/goaway/stream close/consume/release)
        // resolve cleanly; all other queued ops reject with the session
        // error, matching their post-exit behaviour at the host boundary.
        for op in close_ops {
            settle(&queue, op, Ok(Out::Void));
        }
        for command in commands {
            if let Some(op) = command.op() {
                let result = match &command {
                    Command::Close { .. }
                    | Command::Destroy { .. }
                    | Command::Goaway { .. }
                    | Command::StreamClose { .. }
                    | Command::Consume { .. }
                    | Command::Release { .. } => Ok(Out::Void),
                    _ => Err(H2Err::new(
                        "ERR_HTTP2_SESSION_ERROR",
                        "HTTP/2 session closed before the operation completed",
                    )),
                };
                settle(&queue, op, result);
            }
        }
        for op in pending_ops {
            settle(
                &queue,
                op,
                Err(H2Err::new(
                    "ERR_HTTP2_STREAM_CANCEL",
                    "HTTP/2 session closed",
                )),
            );
        }
        let closing_error = H2Err::new("ERR_HTTP2_SESSION_ERROR", "HTTP/2 session closed");
        self.reject_deferred(closing_error.clone());
        if let Some((op, _, _)) = self.ping.take() {
            settle(&queue, op, Err(closing_error.clone()));
        }
        for (op, _, _) in self.write_waiters.drain(..) {
            settle(&queue, op, Err(closing_error.clone()));
        }
        if let Some(op) = next_session {
            settle(&queue, op, Ok(Out::Json(close_event)));
        }
        for op in stream_ops {
            settle(
                &queue,
                op,
                Err(H2Err::new(
                    "ERR_HTTP2_STREAM_CANCEL",
                    "HTTP/2 session closed",
                )),
            );
        }
    }
}

enum OwnedEvent {
    Headers {
        stream: u32,
        headers: simoom_h2::Headers,
        end_stream: bool,
    },
    Data {
        stream: u32,
        data: Vec<u8>,
        end_stream: bool,
        permit: Option<ByteReservation>,
    },
    Trailers {
        stream: u32,
        headers: simoom_h2::Headers,
    },
    Reset {
        stream: u32,
        code: ErrorCode,
    },
    Pong {
        data: [u8; 8],
    },
    GoAway {
        last_stream: u32,
        code: ErrorCode,
    },
    Settings,
    Closed,
}

// ---------------------------------------------------------------------------
// Session operations
// ---------------------------------------------------------------------------

fn session_of(state: &Arc<State>, id: u32) -> H2Result<Arc<Session>> {
    state
        .sessions
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&id)
        .cloned()
        .ok_or_else(|| {
            H2Err::new(
                "ERR_HTTP2_INVALID_SESSION",
                "The session has been destroyed",
            )
        })
}

fn invalid_session_err() -> H2Err {
    H2Err::new(
        "ERR_HTTP2_INVALID_SESSION",
        "The session has been destroyed",
    )
}

/// How `submit` settles a command that arrives after the driver exited.
#[derive(Clone, Copy)]
enum FinishedResult {
    /// Idempotent teardown ops resolve cleanly: the desired end state
    /// (session/stream gone) already holds.
    Void,
    /// Non-idempotent ops reject through their returned promise, matching
    /// `session_of` failures and the V8 async ops. A Promise-returning host
    /// function must never throw this synchronously.
    Reject,
}

enum SubmitOutcome<'js> {
    Promise(Promise<'js>),
    /// The driver has exited. Carries any parked stream ops retired with a
    /// slot-retiring command (`StreamClose`/`Release`); the caller settles
    /// them. Every other command carries an empty vec.
    Finished(Vec<OpId>),
}

/// Atomically checks liveness, allocates the op promise, and queues the
/// command under one `session.lock()` acquisition.
///
/// Holding the session lock across `create_promise` + `push_back` closes
/// the window where `Driver::finish()` could drain `commands` after the
/// liveness check but before the push, stranding the op unsettled. Lock
/// ordering is safe: `HostReactor` is a JS-thread-only `Rc<RefCell>` and
/// `create_promise` never touches session state, while the driver thread
/// never borrows the reactor (it settles via the completion queue), so
/// `session.lock() -> reactor.borrow_mut()` cannot deadlock.
fn submit_inner<'js>(
    ctx: &Ctx<'js>,
    reactor: &Rc<RefCell<HostReactor>>,
    session: &Arc<Session>,
    command: Command,
) -> rquickjs::Result<SubmitOutcome<'js>> {
    let unref = !session.refed.load(Ordering::SeqCst);
    let mut state = session.lock();
    if state.finished || session.stopped.load(Ordering::SeqCst) {
        // Slot-retiring commands also retire (and drain) the stream slot
        // here, under the same lock, so no parked op is dropped with a
        // removed slot.
        let retired = match &command {
            Command::StreamClose { stream, .. } | Command::Release { stream, .. } => Some(*stream),
            _ => None,
        };
        let mut parked = Vec::new();
        if let Some(stream) = retired
            && let Some(mut slot) = state.streams.remove(&stream)
        {
            if let Some(op) = slot.next_op.take() {
                parked.push(op);
            }
            if let Some(op) = slot.terminal_op.take() {
                parked.push(op);
            }
        }
        drop(state);
        return Ok(SubmitOutcome::Finished(parked));
    }
    let (op, promise) = reactor.borrow_mut().create_promise(ctx, unref, None)?;
    state.commands.push_back(command.with_op(op));
    drop(state);
    session.wake.notify_one();
    Ok(SubmitOutcome::Promise(promise))
}

fn submit<'js>(
    ctx: &Ctx<'js>,
    reactor: &Rc<RefCell<HostReactor>>,
    session: &Arc<Session>,
    command: Command,
    on_finished: FinishedResult,
) -> rquickjs::Result<Promise<'js>> {
    match submit_inner(ctx, reactor, session, command)? {
        SubmitOutcome::Promise(promise) => Ok(promise),
        SubmitOutcome::Finished(parked) => {
            // Defensive: generic callers never pass slot-retiring commands,
            // but a parked op must never be dropped unsettled.
            for op in parked {
                settle(&reactor.borrow().completions_handle(), op, Ok(Out::Null));
            }
            match on_finished {
                FinishedResult::Void => op_promise(ctx, reactor, Ok(Out::Void)),
                FinishedResult::Reject => op_promise(ctx, reactor, Err(invalid_session_err())),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Server listener
// ---------------------------------------------------------------------------

struct ListenerConfig {
    tls: Option<Arc<http2_bridge::TlsServer>>,
    allow_http1: bool,
    config: Config,
}

#[allow(clippy::too_many_arguments)]
fn spawn_server_session(
    state: &Arc<State>,
    server: &Arc<Server>,
    transport: Transport,
    encrypted: bool,
    alpn: Option<String>,
    protocol: Option<String>,
    local: Option<std::net::SocketAddr>,
    remote: Option<std::net::SocketAddr>,
    config: Config,
) {
    if state
        .sessions
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .len()
        >= MAX_SESSIONS
    {
        return;
    }
    let id = state.alloc_id();
    let authority = String::new();
    let scheme = if encrypted { "https" } else { "http" }.to_owned();
    let session = Arc::new(Session {
        id,
        role: Role::Server,
        server_id: Some(server.id),
        state: Mutex::new(SessionState::default()),
        wake: Condvar::new(),
        stopped: AtomicBool::new(false),
        refed: AtomicBool::new(true),
        authority,
        scheme: scheme.clone(),
    });
    {
        let mut sessions = state
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if sessions.len() >= MAX_SESSIONS {
            return;
        }
        sessions.insert(id, Arc::clone(&session));
    }
    let driver = Driver {
        session: Arc::clone(&session),
        state: Arc::clone(state),
        connection: Connection::server(config),
        transport,
        started: Instant::now(),
        pending: HashMap::new(),
        received: HashMap::new(),
        input: Vec::new(),
        deferred: VecDeque::new(),
        deferred_since: None,
        ping: None,
        write_waiters: VecDeque::new(),
        out_buffer: Vec::new(),
        out_offset: 0,
        received_any: false,
        ungraceful: false,
        fatal_overflow: false,
        settings_received: false,
        close_ops: Vec::new(),
        close_deadline: None,
        destroyed: false,
        peer_goaway_no_error: false,
        peer_goaway_error: false,
        local_goaway_no_error: false,
    };
    if thread::Builder::new()
        .name("lite-http2-session".into())
        .spawn(move || driver.run())
        .is_err()
    {
        state
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&id);
        return;
    }
    let session_delivered = server.emit(json!({
        "type": "session",
        "info": {
            "id": id,
            "authority": "",
            "scheme": scheme,
            "encrypted": encrypted,
            "alpnProtocol": alpn,
            "protocol": protocol,
            "remoteAddress": remote.map(|addr| addr.ip().to_string()),
            "remotePort": remote.map(|addr| addr.port()),
            "localAddress": local.map(|addr| addr.ip().to_string()),
            "localPort": local.map(|addr| addr.port()),
        },
    }));
    if !session_delivered {
        // NH2-10: the session event was dropped because the server backlog
        // is full. The driver thread is already running, so stop it and
        // drop its slot instead of leaving an invisible live session that
        // consumes one of MAX_SESSIONS until the peer disconnects.
        session.stopped.store(true, Ordering::SeqCst);
        state
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&id);
        session.wake.notify_all();
        let _ = server.emit(json!({
            "type": "error",
            "code": "ENHANCE_YOUR_CALM",
            "message": "HTTP/2 server event backlog exhausted",
            "fatal": false,
            "tls": false,
        }));
    }
}
fn run_listener(
    state: Arc<State>,
    server: Arc<Server>,
    listener: TcpListener,
    config: Arc<ListenerConfig>,
) {
    let _ = listener.set_nonblocking(true);
    loop {
        if server.stopped.load(Ordering::SeqCst) || state.stopped.load(Ordering::SeqCst) {
            break;
        }
        match listener.accept() {
            Ok((tcp, remote)) => {
                if state.pending_accepts.load(Ordering::SeqCst) >= MAX_PENDING_ACCEPTS {
                    // Reject instead of spawning unbounded handshake threads.
                    let _ = tcp.shutdown(Shutdown::Both);
                    continue;
                }
                let local = tcp.local_addr().ok();
                configure_socket(&tcp);
                let state = Arc::clone(&state);
                let server = Arc::clone(&server);
                let config = Arc::clone(&config);
                let guard = PendingGuard::accept(&state);
                if thread::Builder::new()
                    .name("lite-http2-accept".into())
                    .spawn(move || {
                        let _guard = guard;
                        accepted(state, server, tcp, local, Some(remote), config)
                    })
                    .is_err()
                {
                    continue;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL_TIMEOUT);
            }
            Err(error) => {
                let error = io_error(&error, "HTTP/2 accept failed");
                server.emit(json!({
                    "type": "error",
                    "code": error.code,
                    "message": error.message,
                    "fatal": true,
                    "tls": false,
                }));
                break;
            }
        }
    }
    server.finish();
    state
        .servers
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&server.id);
}

fn accepted(
    state: Arc<State>,
    server: Arc<Server>,
    tcp: TcpStream,
    local: Option<std::net::SocketAddr>,
    remote: Option<std::net::SocketAddr>,
    config: Arc<ListenerConfig>,
) {
    if server.stopped.load(Ordering::SeqCst) || state.stopped.load(Ordering::SeqCst) {
        return;
    }
    if let Some(tls) = config.tls.clone() {
        if state
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
            >= MAX_SESSIONS
        {
            let _ = tcp.shutdown(Shutdown::Both);
            return;
        }
        let Some(_handshake) = PendingGuard::handshake(&state) else {
            let _ = tcp.shutdown(Shutdown::Both);
            return;
        };
        let Some(permit) = http2_bridge::reserve_connection(&state.queue, state.cap) else {
            return;
        };
        let (conn, config_bytes) = match http2_bridge::server_connection(&tls, &tcp) {
            Ok(pair) => pair,
            Err(code) => {
                server.emit(json!({
                    "type": "error",
                    "code": code,
                    "message": "HTTP/2 TLS configuration failed",
                    "fatal": false,
                    "tls": true,
                }));
                return;
            }
        };
        let conn = match conn {
            rustls::Connection::Server(conn) => conn,
            _ => return,
        };
        let _ = tcp.set_read_timeout(Some(Duration::from_millis(100)));
        let stream = rustls::StreamOwned::new(conn, tcp);
        let stopped =
            || server.stopped.load(Ordering::SeqCst) || state.stopped.load(Ordering::SeqCst);
        let stream = match complete_tls_server(stream, Instant::now() + TLS_TIMEOUT, &stopped) {
            Ok(stream) => stream,
            Err(error) => {
                let error = io_error(&error, "HTTP/2 TLS handshake failed");
                server.emit(json!({
                    "type": "error",
                    "code": error.code,
                    "message": error.message,
                    "fatal": false,
                    "tls": true,
                }));
                return;
            }
        };
        // Restore the fast command-polling timeout; the 100 ms handshake
        // timeout above previously leaked into TLS server sessions and made
        // every JS round trip wait up to 100 ms.
        configure_socket(&stream.sock);
        let alpn = stream
            .conn
            .alpn_protocol()
            .map(|value| String::from_utf8_lossy(value).into_owned());
        let protocol = stream.conn.protocol_version().map(|version| match version {
            rustls::ProtocolVersion::TLSv1_2 => "TLSv1.2".to_owned(),
            rustls::ProtocolVersion::TLSv1_3 => "TLSv1.3".to_owned(),
            _ => "TLS".to_owned(),
        });
        if alpn.as_deref() == Some("h2") {
            spawn_server_session(
                &state,
                &server,
                Transport::TlsServer(Box::new(stream)),
                true,
                alpn,
                protocol,
                local,
                remote,
                config.config.clone(),
            );
            return;
        }
        if (alpn.as_deref() == Some("http/1.1") || alpn.is_none()) && config.allow_http1 {
            let conn = rustls::Connection::Server(stream.conn);
            let sock = stream.sock;
            let mut state_ref = server.lock();
            if state_ref.adoptions.len() >= MAX_HTTP1_FALLBACK_CONNECTIONS {
                drop(state_ref);
                let _ = sock.shutdown(Shutdown::Both);
                return;
            }
            state_ref.adoptions.push_back(Adoptable {
                tcp: sock,
                conn,
                tls_bytes: permit,
                config_bytes,
                server_auth: tls.auth.clone(),
                own_cert_der: tls.own_leaf_der.clone(),
            });
            drop(state_ref);
            // Resolve a parked `http2ServerNext` with a sentinel; the JS pump
            // ignores unknown event types and immediately asks again, at which
            // point the adoption runs on the JS thread.
            server.emit(json!({"type": "__wake"}));
            return;
        }
        return;
    }
    spawn_server_session(
        &state,
        &server,
        Transport::Plain(tcp),
        false,
        Some("h2c".to_owned()),
        None,
        local,
        remote,
        config.config.clone(),
    );
}

// ---------------------------------------------------------------------------
// Host operations
// ---------------------------------------------------------------------------

fn op_promise<'js>(
    ctx: &Ctx<'js>,
    reactor: &Rc<RefCell<HostReactor>>,
    result: H2Result<Out>,
) -> rquickjs::Result<Promise<'js>> {
    let (op, promise) = reactor.borrow_mut().create_promise(ctx, false, None)?;
    settle(&reactor.borrow().completions_handle(), op, result);
    Ok(promise)
}

fn host_connect<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let authority: String = match args.first() {
        Some(value) => String::from_js(ctx, value.clone()).map_err(|_| {
            throw(
                ctx,
                H2Err::new("ERR_INVALID_ARG_TYPE", "The authority must be a string"),
            )
        })?,
        None => {
            return Err(throw(
                ctx,
                H2Err::new("ERR_INVALID_ARG_TYPE", "The authority must be a string"),
            ));
        }
    };
    let options = match args.get(1).and_then(|value| value.as_object().cloned()) {
        Some(options) => options,
        None => Object::new(ctx.clone())?,
    };
    if !runtime.reactor.borrow().allow_host_workers() {
        return reject_sync(ctx, H2Err::new("EACCES", "Host networking is disabled"));
    }
    let parsed = parse_authority(&authority, &options).map_err(|error| throw(ctx, error))?;
    let settings = own_object(&options, "settings");
    if settings
        .as_ref()
        .is_some_and(|settings| setting_bool(settings, "enableConnectProtocol") == Some(true))
    {
        // Parity with the V8 client (`apply_client_settings` in
        // vaeljs-core): `connect()` settings cannot advertise RFC 8441
        // here; servers advertise it via createServer settings instead.
        // `:protocol` requests themselves work on both engines.
        return Err(throw(
            ctx,
            H2Err::new(
                "ERR_NOT_IMPLEMENTED",
                "enableConnectProtocol is not supported by the Phase 1 HTTP/2 client",
            ),
        ));
    }
    let (config, _) = build_config(settings.as_ref());
    let tls = if parsed.secure {
        let client = http2_bridge::client(
            ctx,
            &options,
            Arc::clone(&runtime.state.queue),
            runtime.state.cap,
        )?;
        Some(client)
    } else {
        None
    };
    let state = Arc::clone(&runtime.state);
    let id = state.alloc_id();
    {
        let mut sessions = state
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if sessions.len() >= MAX_SESSIONS {
            return Err(throw(
                ctx,
                H2Err::new(
                    "ERR_HTTP2_SESSION_LIMIT",
                    "maximum open HTTP/2 sessions reached",
                ),
            ));
        }
        sessions.insert(
            id,
            Arc::new(Session {
                id,
                role: Role::Client,
                server_id: None,
                state: Mutex::new(SessionState::default()),
                wake: Condvar::new(),
                stopped: AtomicBool::new(false),
                refed: AtomicBool::new(true),
                authority: parsed.authority.clone(),
                scheme: parsed.scheme.clone(),
            }),
        );
    }
    let (op, promise) = runtime
        .reactor
        .borrow_mut()
        .create_promise(ctx, false, None)?;
    let host = parsed.host.clone();
    // (spawn failure handled after the call below)
    let port = parsed.port;
    let session_authority = parsed.authority.clone();
    let scheme = parsed.scheme.clone();
    let secure = parsed.secure;
    let route = Arc::clone(&state);
    let spawn_result = runtime.spawn("lite-http2-connect", move || {
        let session = match route
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&id)
            .cloned()
        {
            Some(session) => session,
            None => {
                settle(
                    &route.queue,
                    op,
                    Err(H2Err::new(
                        "ERR_HTTP2_INVALID_SESSION",
                        "The session has been destroyed",
                    )),
                );
                return;
            }
        };
        let stopped = || route.stopped.load(Ordering::SeqCst);
        match connect_client(&host, port, secure, tls.as_ref(), &stopped) {
            Ok((transport, encrypted, alpn, protocol, local, remote)) => {
                settle(
                    &route.queue,
                    op,
                    Ok(Out::Json(json!({
                        "id": id,
                        "authority": session_authority,
                        "scheme": scheme,
                        "encrypted": encrypted,
                        "alpnProtocol": alpn,
                        "protocol": protocol,
                        "remoteAddress": remote.map(|addr| addr.ip().to_string()),
                        "remotePort": remote.map(|addr| addr.port()),
                        "localAddress": local.map(|addr| addr.ip().to_string()),
                        "localPort": local.map(|addr| addr.port()),
                    }))),
                );
                Driver {
                    session,
                    state: Arc::clone(&route),
                    connection: Connection::client(config),
                    transport,
                    started: Instant::now(),
                    pending: HashMap::new(),
                    received: HashMap::new(),
                    input: Vec::new(),
                    deferred: VecDeque::new(),
                    deferred_since: None,
                    ping: None,
                    write_waiters: VecDeque::new(),
                    out_buffer: Vec::new(),
                    out_offset: 0,
                    received_any: false,
                    ungraceful: false,
                    fatal_overflow: false,
                    settings_received: false,
                    close_ops: Vec::new(),
                    close_deadline: None,
                    destroyed: false,
                    peer_goaway_no_error: false,
                    peer_goaway_error: false,
                    local_goaway_no_error: false,
                }
                .run();
            }
            Err(error) => {
                settle(&route.queue, op, Err(error));
                route
                    .sessions
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&id);
            }
        }
    });
    if let Err(error) = spawn_result {
        // NH2-11: the closure owned the only settlement of the connect
        // promise and the session entry must not leak.
        state
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&id);
        settle(
            &state.queue,
            op,
            Err(H2Err::new(
                "EAGAIN",
                format!("failed to spawn HTTP/2 connect thread: {error}"),
            )),
        );
    }
    Ok(promise)
}

fn connect_client(
    host: &str,
    port: u16,
    secure: bool,
    tls: Option<&http2_bridge::TlsClient>,
    stopped: &dyn Fn() -> bool,
) -> H2Result<ClientConnection> {
    let started = Instant::now();
    let addrs: Vec<std::net::SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|_| H2Err::new("ENOTFOUND", "HTTP/2 authority could not be resolved"))?
        .take(64)
        .collect();
    if addrs.is_empty() {
        return Err(H2Err::new(
            "ENOTFOUND",
            "HTTP/2 authority could not be resolved",
        ));
    }
    let mut last = H2Err::new("ECONNREFUSED", "HTTP/2 TCP connect failed");
    let mut tcp = None;
    for addr in addrs {
        let remaining = CONNECT_TIMEOUT.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(H2Err::new("ETIMEDOUT", "HTTP/2 TCP connect timed out"));
        }
        match TcpStream::connect_timeout(&addr, remaining) {
            Ok(stream) => {
                tcp = Some(stream);
                break;
            }
            Err(error) => last = io_error(&error, "HTTP/2 TCP connect failed"),
        }
    }
    let tcp = tcp.ok_or(last)?;
    let local = tcp.local_addr().ok();
    let remote = tcp.peer_addr().ok();
    configure_socket(&tcp);
    if !secure {
        return Ok((Transport::Plain(tcp), false, None, None, local, remote));
    }
    let tls = tls.ok_or_else(|| {
        H2Err::new(
            "ERR_HTTP2_NEGOTIATION_FAILED",
            "secure HTTP/2 authority without TLS material",
        )
    })?;
    let (conn, _bytes) = http2_bridge::client_connection(tls, &tcp, Some(host))
        .map_err(|code| H2Err::new(code, "HTTP/2 TLS configuration failed"))?;
    let conn = match conn {
        rustls::Connection::Client(conn) => conn,
        _ => {
            return Err(H2Err::new(
                "ERR_HTTP2_NEGOTIATION_FAILED",
                "HTTP/2 client TLS connection is missing",
            ));
        }
    };
    let _ = tcp.set_read_timeout(Some(Duration::from_millis(100)));
    let stream = rustls::StreamOwned::new(conn, tcp);
    let stream = complete_tls_client(stream, Instant::now() + TLS_TIMEOUT, stopped)
        .map_err(|error| tls_error(&error, "HTTP/2 TLS handshake failed"))?;
    let alpn = stream
        .conn
        .alpn_protocol()
        .map(|value| String::from_utf8_lossy(value).into_owned());
    if alpn.as_deref() != Some("h2") {
        return Err(H2Err::new(
            "ERR_HTTP2_NEGOTIATION_FAILED",
            format!(
                "TLS peer did not negotiate the \"h2\" ALPN protocol (got {})",
                alpn.as_deref().unwrap_or("none")
            ),
        ));
    }
    let protocol = stream.conn.protocol_version().map(|version| match version {
        rustls::ProtocolVersion::TLSv1_2 => "TLSv1.2".to_owned(),
        rustls::ProtocolVersion::TLSv1_3 => "TLSv1.3".to_owned(),
        _ => "TLS".to_owned(),
    });
    configure_socket(&stream.sock);
    Ok((
        Transport::TlsClient(Box::new(stream)),
        true,
        alpn,
        protocol,
        local,
        remote,
    ))
}

fn host_session_ref<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
    refed: bool,
) -> rquickjs::Result<Value<'js>> {
    let id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    if let Ok(session) = session_of(&runtime.state, id) {
        session.refed.store(refed, Ordering::SeqCst);
        // Toggle every parked op for this session, not just the session
        // pump: stream next/terminal waiters and queued submit commands
        // are reactor ops too, and a refed stream op would keep the Lite
        // event loop alive after session.unref().
        let mut ops: Vec<OpId> = Vec::new();
        {
            let state = session.lock();
            if let Some(op) = state.next_op {
                ops.push(op);
            }
            for command in &state.commands {
                if let Some(op) = command.op() {
                    ops.push(op);
                }
            }
            for slot in state.streams.values() {
                if let Some(op) = slot.next_op {
                    ops.push(op);
                }
                if let Some(op) = slot.terminal_op {
                    ops.push(op);
                }
            }
        }
        let mut reactor = runtime.reactor.borrow_mut();
        for op in ops {
            reactor.set_op_unref(op, !refed);
        }
    }
    Ok(Value::new_undefined(ctx.clone()))
}

fn host_server_ref<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
    refed: bool,
) -> rquickjs::Result<Value<'js>> {
    let id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let server = runtime
        .state
        .servers
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&id)
        .cloned();
    if let Some(server) = server {
        server.refed.store(refed, Ordering::SeqCst);
        let (next, close) = {
            let state = server.lock();
            (state.next_op, state.close_op)
        };
        let mut reactor = runtime.reactor.borrow_mut();
        if let Some(op) = next {
            reactor.set_op_unref(op, !refed);
        }
        if let Some(op) = close {
            reactor.set_op_unref(op, !refed);
        }
    }
    Ok(Value::new_undefined(ctx.clone()))
}

fn host_session_next<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let session = match session_of(&runtime.state, id) {
        Ok(session) => session,
        Err(_) => return op_promise(ctx, &runtime.reactor, Ok(Out::Null)),
    };
    let unref = !session.refed.load(Ordering::SeqCst);
    let (op, promise) = runtime
        .reactor
        .borrow_mut()
        .create_promise(ctx, unref, None)?;
    enum Next {
        Event(Json),
        End,
        Park,
    }
    let next = {
        let mut state = session.lock();
        if let Some(event) = state.events.pop_front() {
            state.event_bytes = state.event_bytes.saturating_sub(json_event_len(&event));
            Next::Event(event)
        } else if state.finished {
            Next::End
        } else {
            state.next_op = Some(op);
            Next::Park
        }
    };
    match next {
        Next::Event(event) => settle(&runtime.state.queue, op, Ok(Out::Json(event))),
        Next::End => settle(&runtime.state.queue, op, Ok(Out::Null)),
        Next::Park => {}
    }
    Ok(promise)
}

fn host_session_ping<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let payload = if args
        .get(1)
        .is_none_or(|value| value.is_undefined() || value.is_null())
    {
        [0u8; 8]
    } else {
        let bytes = Args(ctx, args)
            .bytes(1, 8)
            .map_err(|error| throw(ctx, error))?;
        if bytes.len() != 8 {
            return Err(throw(
                ctx,
                H2Err::new(
                    "ERR_HTTP2_PING_LENGTH",
                    "PING payload must be exactly 8 bytes",
                ),
            ));
        }
        let mut payload = [0u8; 8];
        payload.copy_from_slice(&bytes);
        payload
    };
    let session = match session_of(&runtime.state, id) {
        Ok(session) => session,
        Err(error) => return op_promise(ctx, &runtime.reactor, Err(error)),
    };
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::Ping { op: 0, payload },
        FinishedResult::Reject,
    )
}

fn host_session_close<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
    destroy: bool,
) -> rquickjs::Result<Promise<'js>> {
    let id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let session = match session_of(&runtime.state, id) {
        Ok(session) => session,
        // Close/destroy are idempotent: a session that already ended is not a
        // caller error, and Node's teardown paths call both unconditionally.
        Err(_) => return op_promise(ctx, &runtime.reactor, Ok(Out::Void)),
    };
    // `submit_inner` re-checks `finished || stopped` atomically with the
    // queue push; there is no check-then-act window for the driver to exit
    // into. On the finished path this call is the JS acknowledgement that
    // drains the retained finished-session entry.
    match submit_inner(
        ctx,
        &runtime.reactor,
        &session,
        if destroy {
            Command::Destroy { op: 0 }
        } else {
            Command::Close { op: 0 }
        },
    )? {
        SubmitOutcome::Promise(promise) => Ok(promise),
        SubmitOutcome::Finished(_) => {
            runtime
                .state
                .sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&id);
            op_promise(ctx, &runtime.reactor, Ok(Out::Void))
        }
    }
}

fn host_session_goaway<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
    server: bool,
) -> rquickjs::Result<Promise<'js>> {
    let id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let code = Args(ctx, args).u32(1).map_err(|error| throw(ctx, error))?;
    let debug = if server
        || args
            .get(2)
            .is_none_or(|value| value.is_undefined() || value.is_null())
    {
        Vec::new()
    } else {
        Args(ctx, args)
            .bytes(2, 4096)
            .map_err(|error| throw(ctx, error))?
    };
    let session = match session_of(&runtime.state, id) {
        Ok(session) => session,
        Err(_) => return op_promise(ctx, &runtime.reactor, Ok(Out::Void)),
    };
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::Goaway { op: 0, code, debug },
        FinishedResult::Void,
    )
}

fn host_request<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let pairs = Args(ctx, args)
        .pairs(1)
        .map_err(|error| throw(ctx, error))?;
    let end_stream = args
        .get(3)
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    // NH2-03: mirror the V8 request framing validation. A declared
    // `content-length` must be a single u64, and `endStream: true` with a
    // non-zero length can never be satisfied by a body.
    let mut expected_length: Option<u64> = None;
    for (name, value) in &pairs {
        if name.eq_ignore_ascii_case("content-length") {
            let parsed: u64 = value.trim().parse().map_err(|_| {
                throw(
                    ctx,
                    H2Err::new(
                        "ERR_HTTP2_INVALID_HEADER_VALUE",
                        "Invalid content-length value",
                    ),
                )
            })?;
            if expected_length.replace(parsed).is_some() {
                return Err(throw(
                    ctx,
                    H2Err::new(
                        "ERR_HTTP2_HEADER_SINGLE_VALUE",
                        "The \"content-length\" header must only have a single value",
                    ),
                ));
            }
        }
    }
    if end_stream && expected_length.is_some_and(|length| length != 0) {
        return Err(throw(
            ctx,
            H2Err::new(
                "ERR_HTTP2_INVALID_HEADER_VALUE",
                "A request with content-length must not set endStream before sending a body",
            ),
        ));
    }
    let session = match session_of(&runtime.state, id) {
        Ok(session) => session,
        Err(error) => return op_promise(ctx, &runtime.reactor, Err(error)),
    };
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::Request {
            op: 0,
            pairs,
            end_stream,
            expected_length,
        },
        FinishedResult::Reject,
    )
}

fn host_stream_next<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let session_id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let stream_id = Args(ctx, args).id(1).map_err(|error| throw(ctx, error))?;
    let session = match session_of(&runtime.state, session_id) {
        Ok(session) => session,
        Err(_) => {
            return op_promise(
                ctx,
                &runtime.reactor,
                Err(H2Err::new(
                    "ERR_HTTP2_STREAM_CANCEL",
                    "HTTP/2 stream state was discarded",
                )),
            );
        }
    };
    if !session.lock().streams.contains_key(&stream_id) {
        // A released stream is retired from the bounded map. Its JS pump may
        // still ask once more for the terminal marker; report a clean end.
        return op_promise(ctx, &runtime.reactor, Ok(Out::Null));
    }
    let unref = !session.refed.load(Ordering::SeqCst);
    let (op, promise) = runtime
        .reactor
        .borrow_mut()
        .create_promise(ctx, unref, None)?;
    let (queued, finished, displaced) = {
        let mut state = session.lock();
        let session_finished = state.finished;
        let Some(slot) = state.streams.get_mut(&stream_id) else {
            drop(state);
            settle(&runtime.state.queue, op, Ok(Out::Null));
            return Ok(promise);
        };
        let queued = slot.events.pop_front();
        // Never park a waiter once the driver has exited (or is stopping):
        // no driver remains to settle it. Queued events above still drain
        // first; with nothing queued the pump sees a clean end.
        let finished = slot.finished || session_finished || session.stopped.load(Ordering::SeqCst);
        let mut displaced = None;
        if queued.is_none() && !finished {
            displaced = slot.next_op.replace(op);
        }
        (queued, finished, displaced)
    };
    if let Some(old) = displaced {
        settle(&runtime.state.queue, old, Ok(Out::Null));
    }
    match queued {
        Some(Queued::Json(event)) => settle(&runtime.state.queue, op, Ok(Out::Json(event))),
        Some(Queued::Data(bytes, permit)) => {
            settle_stream_data(&runtime.state.queue, op, bytes, permit)
        }
        None if finished => settle(&runtime.state.queue, op, Ok(Out::Null)),
        None => {}
    }
    Ok(promise)
}

fn host_stream_terminal<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let session_id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let stream_id = Args(ctx, args).id(1).map_err(|error| throw(ctx, error))?;
    let session = match session_of(&runtime.state, session_id) {
        Ok(session) => session,
        Err(error) => return op_promise(ctx, &runtime.reactor, Err(error)),
    };
    if !session.lock().streams.contains_key(&stream_id) {
        return op_promise(ctx, &runtime.reactor, Ok(Out::Null));
    }
    let unref = !session.refed.load(Ordering::SeqCst);
    let (op, promise) = runtime
        .reactor
        .borrow_mut()
        .create_promise(ctx, unref, None)?;
    let (terminal, finished, displaced) = {
        let mut state = session.lock();
        let session_finished = state.finished;
        let Some(slot) = state.streams.get_mut(&stream_id) else {
            drop(state);
            settle(&runtime.state.queue, op, Ok(Out::Null));
            return Ok(promise);
        };
        // Same post-exit rule as `host_stream_next`: a recorded terminal
        // event still delivers, but never park a waiter with no driver left.
        let finished = slot.finished || session_finished || session.stopped.load(Ordering::SeqCst);
        if let Some(event) = slot.terminal.clone() {
            (Some(event), slot.clean_done(), None)
        } else if finished || slot.clean_done() {
            (None, true, None)
        } else {
            (None, false, slot.terminal_op.replace(op))
        }
    };
    if let Some(old) = displaced {
        settle(&runtime.state.queue, old, Ok(Out::Null));
    }
    match terminal {
        Some(event) => settle(&runtime.state.queue, op, Ok(Out::Json(event))),
        None if finished => settle(&runtime.state.queue, op, Ok(Out::Null)),
        None => {}
    }
    Ok(promise)
}

fn host_stream_write_reserve<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let session_id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let stream_id = Args(ctx, args).id(1).map_err(|error| throw(ctx, error))?;
    let len = Args(ctx, args).u32(2).map_err(|error| throw(ctx, error))? as usize;
    let session = match session_of(&runtime.state, session_id) {
        Ok(session) => session,
        Err(error) => return op_promise(ctx, &runtime.reactor, Err(error)),
    };
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::WriteReserve {
            op: 0,
            stream: stream_id,
            len,
        },
        FinishedResult::Reject,
    )
}

fn host_stream_write_cancel<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let session_id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let stream_id = Args(ctx, args).id(1).map_err(|error| throw(ctx, error))?;
    let reservation = Args(ctx, args).id(2).map_err(|error| throw(ctx, error))?;
    let session = match session_of(&runtime.state, session_id) {
        Ok(session) => session,
        Err(error) => return op_promise(ctx, &runtime.reactor, Err(error)),
    };
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::WriteCancel {
            op: 0,
            stream: stream_id,
            reservation,
        },
        FinishedResult::Reject,
    )
}

fn host_stream_write<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let session_id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let stream_id = Args(ctx, args).id(1).map_err(|error| throw(ctx, error))?;
    let reservation = Args(ctx, args).id(2).map_err(|error| throw(ctx, error))?;
    let bytes = Args(ctx, args)
        .bytes(3, MAX_WRITE_CHUNK)
        .map_err(|error| throw(ctx, error))?;
    let session = match session_of(&runtime.state, session_id) {
        Ok(session) => session,
        Err(error) => return op_promise(ctx, &runtime.reactor, Err(error)),
    };
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::Write {
            op: 0,
            stream: stream_id,
            reservation,
            bytes,
        },
        FinishedResult::Reject,
    )
}

fn host_stream_end<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
    stream_command: bool,
) -> rquickjs::Result<Promise<'js>> {
    let session_id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let stream_id = Args(ctx, args).id(1).map_err(|error| throw(ctx, error))?;
    let command = if stream_command {
        Command::StreamClose {
            op: 0,
            stream: stream_id,
            code: Args(ctx, args).u32(2).map_err(|error| throw(ctx, error))?,
        }
    } else {
        Command::End {
            op: 0,
            stream: stream_id,
        }
    };
    let session = match session_of(&runtime.state, session_id) {
        Ok(session) => session,
        Err(error) => {
            return if stream_command {
                op_promise(ctx, &runtime.reactor, Ok(Out::Void))
            } else {
                op_promise(ctx, &runtime.reactor, Err(error))
            };
        }
    };
    // `submit_inner` owns the atomic finished check: for a stream-close it
    // also retires the slot and returns its parked ops; for a plain end the
    // command is non-idempotent and rejects like a lost session.
    match submit_inner(ctx, &runtime.reactor, &session, command)? {
        SubmitOutcome::Promise(promise) => Ok(promise),
        SubmitOutcome::Finished(parked) => {
            if stream_command {
                for op in parked {
                    settle(
                        &runtime.state.queue,
                        op,
                        Err(H2Err::new(
                            "ERR_HTTP2_STREAM_CANCEL",
                            "HTTP/2 session closed",
                        )),
                    );
                }
                op_promise(ctx, &runtime.reactor, Ok(Out::Void))
            } else {
                // Unreachable in practice (plain `End` never retires a
                // slot), but never drop a parked op unsettled.
                for op in parked {
                    settle(&runtime.state.queue, op, Ok(Out::Null));
                }
                op_promise(ctx, &runtime.reactor, Err(invalid_session_err()))
            }
        }
    }
}

fn host_stream_consume<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
    release: bool,
) -> rquickjs::Result<Promise<'js>> {
    let session_id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let stream_id = Args(ctx, args).id(1).map_err(|error| throw(ctx, error))?;
    let command = if release {
        Command::Release {
            op: 0,
            stream: stream_id,
        }
    } else {
        Command::Consume {
            op: 0,
            stream: stream_id,
            bytes: Args(ctx, args).u32(2).map_err(|error| throw(ctx, error))? as usize,
        }
    };
    let session = match session_of(&runtime.state, session_id) {
        Ok(session) => session,
        Err(_) => return op_promise(ctx, &runtime.reactor, Ok(Out::Void)),
    };
    // Consume/release are idempotent acknowledgements: after driver exit
    // they resolve cleanly. `submit_inner` retires the slot (and returns
    // its parked ops) for `Release` under the same atomic check.
    match submit_inner(ctx, &runtime.reactor, &session, command)? {
        SubmitOutcome::Promise(promise) => Ok(promise),
        SubmitOutcome::Finished(parked) => {
            for op in parked {
                settle(&runtime.state.queue, op, Ok(Out::Null));
            }
            op_promise(ctx, &runtime.reactor, Ok(Out::Void))
        }
    }
}

fn host_server_listen<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let host = match args.first() {
        Some(value) => String::from_js(ctx, value.clone()).map_err(|_| {
            throw(
                ctx,
                H2Err::new("ERR_INVALID_ARG_TYPE", "The bind host must be a string"),
            )
        })?,
        None => {
            return Err(throw(
                ctx,
                H2Err::new("ERR_INVALID_ARG_TYPE", "Missing bind host"),
            ));
        }
    };
    let port = Args(ctx, args).u32(1).map_err(|error| throw(ctx, error))?;
    let port = u16::try_from(port).map_err(|_| {
        throw(
            ctx,
            H2Err::new("ERR_SOCKET_BAD_PORT", "Port must be 0..=65535"),
        )
    })?;
    if !runtime.reactor.borrow().allow_host_workers() {
        return reject_sync(ctx, H2Err::new("EACCES", "Host networking is disabled"));
    }
    let settings = args.get(2).and_then(|value| value.as_object().cloned());
    let (config, settings_json) = build_config(settings.as_ref());
    let tls_options = args.get(3).and_then(|value| value.as_object().cloned());
    let allow_http1 = args
        .get(4)
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let tls = match tls_options.as_ref() {
        Some(options) => {
            let server = http2_bridge::server(
                ctx,
                options,
                Arc::clone(&runtime.state.queue),
                runtime.state.cap,
                allow_http1,
            )?;
            Some(Arc::new(server))
        }
        None => None,
    };
    // NH2-06: the bind (including `getaddrinfo` for a hostname) runs on the
    // listener thread below, never synchronously on the isolate thread.
    let id = runtime.state.alloc_id();
    {
        let mut servers = runtime
            .state
            .servers
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if servers.len() >= MAX_SERVERS {
            return Err(throw(
                ctx,
                H2Err::new("EMFILE", "maximum open HTTP/2 servers reached"),
            ));
        }
        servers.insert(
            id,
            Arc::new(Server {
                id,
                state: Mutex::new(ServerState::default()),
                stopped: AtomicBool::new(false),
                refed: AtomicBool::new(true),
                queue: Arc::clone(&runtime.state.queue),
            }),
        );
    }
    let (op, promise) = runtime
        .reactor
        .borrow_mut()
        .create_promise(ctx, false, None)?;
    let server = runtime
        .state
        .servers
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&id)
        .cloned()
        .expect("inserted server");
    let state = Arc::clone(&runtime.state);
    let queue = Arc::clone(&runtime.state.queue);
    let listener_config = Arc::new(ListenerConfig {
        tls,
        allow_http1,
        config,
    });
    let spawn_result = runtime.spawn("lite-http2-listen", move || {
        let listener = match TcpListener::bind((host.as_str(), port)) {
            Ok(listener) => listener,
            Err(error) => {
                state
                    .servers
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&id);
                settle(&queue, op, Err(io_error(&error, "HTTP/2 listen failed")));
                return;
            }
        };
        let info = match listener.local_addr() {
            Ok(address) => json!({
                "id": id,
                "settings": settings_json,
                "address": {
                    "address": address.ip().to_string(),
                    "family": if address.is_ipv6() { "IPv6" } else { "IPv4" },
                    "port": address.port(),
                },
            }),
            Err(error) => {
                state
                    .servers
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&id);
                settle(
                    &queue,
                    op,
                    Err(io_error(&error, "HTTP/2 local address unavailable")),
                );
                return;
            }
        };
        settle(&queue, op, Ok(Out::Json(info)));
        run_listener(state, server, listener, listener_config)
    });
    if let Err(error) = spawn_result {
        // NH2-11: on thread-spawn failure the listen op must reject and the
        // server slot must be released, not report `listening` forever.
        runtime
            .state
            .servers
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&id);
        settle(
            &runtime.state.queue,
            op,
            Err(H2Err::new(
                "EAGAIN",
                format!("failed to spawn HTTP/2 listener thread: {error}"),
            )),
        );
    }
    Ok(promise)
}

fn host_server_next<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let server = runtime
        .state
        .servers
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&id)
        .cloned();
    let Some(server) = server else {
        return op_promise(ctx, &runtime.reactor, Ok(Out::Null));
    };
    loop {
        let adopt = { server.lock().adoptions.pop_front() };
        if let Some(adopt) = adopt {
            match http2_bridge::adopt_http1(
                &runtime.reactor,
                adopt.tcp,
                adopt.conn,
                adopt.tls_bytes,
                adopt.config_bytes,
                runtime.state.cap,
                adopt.server_auth,
                adopt.own_cert_der,
            ) {
                Ok(id) => {
                    return op_promise(
                        ctx,
                        &runtime.reactor,
                        Ok(Out::Json(json!({"type": "http1", "id": id}))),
                    );
                }
                Err(code) => {
                    server.emit(json!({
                        "type": "error",
                        "code": code,
                        "message": "HTTP/1.1 fallback could not be adopted",
                        "fatal": false,
                        "tls": true,
                    }));
                    continue;
                }
            }
        }
        let (event, finished) = {
            let mut state = server.lock();
            let event = state.events.pop_front();
            let finished = state.finished;
            if event.is_none() && !finished {
                // Park the op; the caller awaits the returned promise.
                let unref = !server.refed.load(Ordering::SeqCst);
                let (op, promise) = runtime
                    .reactor
                    .borrow_mut()
                    .create_promise(ctx, unref, None)?;
                state.next_op = Some(op);
                return Ok(promise);
            }
            (event, finished)
        };
        match event {
            Some(Json::Object(object)) if object.get("type").is_some() => {
                if object.get("type").and_then(Json::as_str) == Some("__wake") {
                    continue;
                }
                return op_promise(ctx, &runtime.reactor, Ok(Out::Json(Json::Object(object))));
            }
            Some(event) => {
                return op_promise(ctx, &runtime.reactor, Ok(Out::Json(event)));
            }
            None if finished => {
                return op_promise(ctx, &runtime.reactor, Ok(Out::Null));
            }
            None => {}
        }
    }
}

fn host_server_close<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let server = runtime
        .state
        .servers
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&id);
    let Some(server) = server else {
        return op_promise(ctx, &runtime.reactor, Ok(Out::Void));
    };
    server.stopped.store(true, Ordering::SeqCst);
    for session in runtime
        .state
        .sessions
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .values()
    {
        if session.server_id == Some(id) {
            session.stopped.store(true, Ordering::SeqCst);
            session.wake.notify_all();
        }
    }
    let (op, promise) = runtime
        .reactor
        .borrow_mut()
        .create_promise(ctx, false, None)?;
    {
        let mut state = server.lock();
        // Drop negotiated HTTP/1.1 fallbacks that were never adopted.
        state.adoptions.clear();
        state.events.clear();
        if state.finished {
            drop(state);
            settle(&runtime.state.queue, op, Ok(Out::Void));
        } else {
            state.close_op = Some(op);
        }
    }
    Ok(promise)
}

fn validate_response_content_length(
    status: u16,
    pairs: &[(String, String)],
    end_stream: bool,
    method: Option<&str>,
) -> H2Result<()> {
    let mut length: Option<&str> = None;
    for (name, value) in pairs {
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err(H2Err::new(
                    "ERR_HTTP2_HEADER_SINGLE_VALUE",
                    "Duplicate content-length response header",
                ));
            }
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(H2Err::new(
                    "ERR_HTTP2_INVALID_HEADER_VALUE",
                    "Invalid content-length response header",
                ));
            }
            length = Some(value);
        }
    }
    if matches!(status, 204 | 205 | 304) && length.is_some() {
        return Err(H2Err::new(
            "ERR_HTTP2_INVALID_HEADER_VALUE",
            "content-length is not permitted for a bodyless HTTP/2 response",
        ));
    }
    // Parity with the V8 transport: an ended response must not declare a
    // nonzero content-length it will never send. HEAD responses (and
    // successful CONNECT tunnels) are exempt, as on V8.
    let exempt = method.is_some_and(|method| {
        method.eq_ignore_ascii_case("HEAD")
            || (method.eq_ignore_ascii_case("CONNECT") && (200..300).contains(&status))
    });
    if end_stream && !exempt && length.is_some_and(|value| value.bytes().any(|byte| byte != b'0')) {
        return Err(H2Err::new(
            "ERR_HTTP2_STREAM_ERROR",
            "An ended response must not declare a nonzero content-length",
        ));
    }
    Ok(())
}

fn host_server_respond<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Value<'js>> {
    let session_id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let stream_id = Args(ctx, args).id(1).map_err(|error| throw(ctx, error))?;
    let status = Args(ctx, args).u32(2).map_err(|error| throw(ctx, error))?;
    let status = u16::try_from(status)
        .ok()
        .filter(|status| (200..=599).contains(status))
        .ok_or_else(|| {
            throw(
                ctx,
                H2Err::new("ERR_HTTP2_STATUS_INVALID", "Invalid HTTP/2 response status"),
            )
        })?;
    let pairs = Args(ctx, args)
        .pairs(3)
        .map_err(|error| throw(ctx, error))?;
    let end_stream = args
        .get(4)
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let session = match session_of(&runtime.state, session_id) {
        Ok(session) => session,
        Err(_) => {
            validate_response_content_length(status, &pairs, end_stream, None)
                .map_err(|error| throw(ctx, error))?;
            return Ok(Value::new_undefined(ctx.clone()));
        }
    };
    let method = {
        let state = session.lock();
        state
            .streams
            .get(&stream_id)
            .and_then(|slot| slot.method.clone())
    };
    validate_response_content_length(status, &pairs, end_stream, method.as_deref())
        .map_err(|error| throw(ctx, error))?;
    {
        let mut state = session.lock();
        if state.finished {
            return Ok(Value::new_undefined(ctx.clone()));
        }
        state.commands.push_back(Command::Respond {
            stream: stream_id,
            status,
            pairs,
            end_stream,
        });
    }
    session.wake.notify_one();
    Ok(Value::new_undefined(ctx.clone()))
}

fn host_server_informational<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let session_id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let stream_id = Args(ctx, args).id(1).map_err(|error| throw(ctx, error))?;
    let status = Args(ctx, args).u32(2).map_err(|error| throw(ctx, error))?;
    let status = u16::try_from(status)
        .ok()
        .filter(|status| (100..=199).contains(status) && *status != 101)
        .ok_or_else(|| {
            throw(
                ctx,
                H2Err::new(
                    "ERR_HTTP2_STATUS_INVALID",
                    "Informational HTTP/2 responses use 100..=199 (101 is forbidden)",
                ),
            )
        })?;
    let pairs = Args(ctx, args)
        .pairs(3)
        .map_err(|error| throw(ctx, error))?;
    let session = match session_of(&runtime.state, session_id) {
        Ok(session) => session,
        Err(error) => return op_promise(ctx, &runtime.reactor, Err(error)),
    };
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::Informational {
            op: 0,
            stream: stream_id,
            status,
            pairs,
        },
        FinishedResult::Reject,
    )
}

fn host_server_trailers<'js>(
    ctx: &Ctx<'js>,
    args: &[Value<'js>],
    runtime: &Rc<Runtime>,
) -> rquickjs::Result<Promise<'js>> {
    let session_id = Args(ctx, args).id(0).map_err(|error| throw(ctx, error))?;
    let stream_id = Args(ctx, args).id(1).map_err(|error| throw(ctx, error))?;
    let pairs = Args(ctx, args)
        .pairs(2)
        .map_err(|error| throw(ctx, error))?;
    let session = match session_of(&runtime.state, session_id) {
        Ok(session) => session,
        Err(error) => return op_promise(ctx, &runtime.reactor, Err(error)),
    };
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::Trailers {
            op: 0,
            stream: stream_id,
            pairs,
        },
        FinishedResult::Reject,
    )
}

/// Installs the zero-Tokio `node:http2` host surface.
pub(crate) fn install<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    reactor: &Rc<RefCell<HostReactor>>,
    memory_limit: Option<usize>,
) -> rquickjs::Result<()> {
    let cap = memory_limit
        .unwrap_or(MAX_COMPLETION_QUEUE_BYTES)
        .min(MAX_COMPLETION_QUEUE_BYTES);
    let queue = reactor.borrow().completions_handle();
    let runtime = Runtime::start(queue, cap, Rc::clone(reactor));

    let rt = Rc::clone(&runtime);
    host.set(
        "http2SessionSetRef",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_session_ref(&ctx, &args.0, &rt, true)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2SessionSetUnref",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_session_ref(&ctx, &args.0, &rt, false)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerSetRef",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_server_ref(&ctx, &args.0, &rt, true)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerSetUnref",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_server_ref(&ctx, &args.0, &rt, false)
        })?,
    )?;
    // Generic compatibility shims. QuickJS does not expose a promise-to-op
    // registry, so active HTTP/2 sessions/servers toggle the parked reactor
    // op through the http2*SetRef functions above; these keep shared JS
    // helpers that pass non-transport promises from throwing.
    host.set(
        "refOpPromise",
        Function::new(
            ctx.clone(),
            |_ctx: Ctx<'js>, promise: Value<'js>| -> Value<'js> { promise },
        )?,
    )?;
    host.set(
        "unrefOpPromise",
        Function::new(
            ctx.clone(),
            |_ctx: Ctx<'js>, promise: Value<'js>| -> Value<'js> { promise },
        )?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2Connect",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_connect(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2SessionNext",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_session_next(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2SessionPing",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_session_ping(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2SessionClose",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_session_close(&ctx, &args.0, &rt, false)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2SessionDestroy",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_session_close(&ctx, &args.0, &rt, true)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2SessionGoaway",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_session_goaway(&ctx, &args.0, &rt, false)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2Request",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_request(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2StreamNext",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_stream_next(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerStreamTerminal",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_stream_terminal(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2StreamWriteReserve",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_stream_write_reserve(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2StreamWriteCancel",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_stream_write_cancel(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2StreamWrite",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_stream_write(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2StreamEnd",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_stream_end(&ctx, &args.0, &rt, false)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2StreamClose",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_stream_end(&ctx, &args.0, &rt, true)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2StreamConsume",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_stream_consume(&ctx, &args.0, &rt, false)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2StreamRelease",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_stream_consume(&ctx, &args.0, &rt, true)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerListen",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_server_listen(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerNext",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_server_next(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerClose",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_server_close(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerGoaway",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_session_goaway(&ctx, &args.0, &rt, true)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerWindow",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, _args: Rest<Value<'js>>| {
            let _ = &rt;
            reject_sync(
                &ctx,
                H2Err::new(
                    "ERR_NOT_IMPLEMENTED",
                    "Running HTTP/2 sessions cannot change SETTINGS beyond the initial window size",
                ),
            )
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerRespond",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_server_respond(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerInformational",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_server_informational(&ctx, &args.0, &rt)
        })?,
    )?;
    let rt = Rc::clone(&runtime);
    host.set(
        "http2ServerTrailers",
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            host_server_trailers(&ctx, &args.0, &rt)
        })?,
    )?;
    // Keep the runtime alive for the lifetime of the host object.
    host.set(
        "__http2Runtime",
        Function::new(ctx.clone(), move || {
            let _ = &runtime;
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denied_host_networking_rejects_connect_and_listen() {
        let runtime_context = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime_context).unwrap();
        let reactor = Rc::new(RefCell::new(HostReactor::new(false)));
        context.with(|ctx| {
            let host = Object::new(ctx.clone()).unwrap();
            install(&ctx, &host, &reactor, None).unwrap();
            ctx.globals().set("host", host).unwrap();
            ctx.eval::<(), _>(
                r#"
                globalThis.connectCode = null;
                globalThis.listenCode = null;
                host.http2Connect("http://127.0.0.1:1", {}).catch((error) => {
                    globalThis.connectCode = error.code;
                });
                host.http2ServerListen("127.0.0.1", 0, {}, null, false).catch((error) => {
                    globalThis.listenCode = error.code;
                });
                "#,
            )
            .unwrap();
            ctx.drain_jobs().unwrap();
            assert_eq!(
                ctx.globals().get::<_, String>("connectCode").unwrap(),
                "EACCES"
            );
            assert_eq!(
                ctx.globals().get::<_, String>("listenCode").unwrap(),
                "EACCES"
            );
            assert!(reactor.borrow().net.is_none());
        });
        reactor.borrow_mut().shutdown_and_clear();
    }

    #[test]
    fn released_stream_slots_leave_the_bounded_map() {
        // Command::Release removes the slot; the driver used to keep every
        // accepted stream forever, bricking a session at 4096 entries.
        let mut state = SessionState::default();
        for stream in 1..=5000u32 {
            state.streams.insert(
                stream,
                StreamSlot {
                    recv_done: true,
                    send_done: true,
                    ..StreamSlot::default()
                },
            );
            assert!(state.streams.len() <= 1);
            state.streams.remove(&stream);
        }
        assert!(state.streams.is_empty());
    }

    #[test]
    fn submit_to_finished_session_never_throws_queues_or_leaks_parked_ops() {
        // Regression for the close/destroy teardown race: once the driver
        // has finished, a Promise-returning host op must settle through its
        // returned promise (void for idempotent teardown, rejected for
        // non-idempotent ops) instead of throwing synchronously, must not
        // queue a command no driver will ever drain, and a slot-retiring
        // command must drain the slot's parked ops instead of dropping
        // them with the removed slot.
        let runtime_context = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime_context).unwrap();
        let reactor = Rc::new(RefCell::new(HostReactor::new(false)));
        context.with(|ctx| {
            let session = Arc::new(Session {
                id: 7,
                role: Role::Client,
                server_id: None,
                state: Mutex::new(SessionState {
                    finished: true,
                    streams: [(
                        3u32,
                        StreamSlot {
                            next_op: Some(101),
                            terminal_op: Some(102),
                            ..StreamSlot::default()
                        },
                    )]
                    .into_iter()
                    .collect(),
                    ..SessionState::default()
                }),
                wake: Condvar::new(),
                stopped: AtomicBool::new(false),
                refed: AtomicBool::new(true),
                authority: String::new(),
                scheme: "http".to_owned(),
            });
            assert!(
                submit(
                    &ctx,
                    &reactor,
                    &session,
                    Command::Ping {
                        op: 0,
                        payload: [0u8; 8],
                    },
                    FinishedResult::Reject,
                )
                .is_ok(),
                "non-idempotent submit to a finished session returns a promise",
            );
            assert!(
                submit(
                    &ctx,
                    &reactor,
                    &session,
                    Command::Destroy { op: 0 },
                    FinishedResult::Void,
                )
                .is_ok(),
                "idempotent submit to a finished session returns a promise",
            );
            assert!(session.lock().commands.is_empty());
            match submit_inner(
                &ctx,
                &reactor,
                &session,
                Command::StreamClose {
                    op: 0,
                    stream: 3,
                    code: 8,
                },
            )
            .unwrap()
            {
                SubmitOutcome::Finished(parked) => assert_eq!(parked, vec![101, 102]),
                SubmitOutcome::Promise(_) => panic!("finished session must not queue commands"),
            }
            assert!(!session.lock().streams.contains_key(&3));
        });
        reactor.borrow_mut().shutdown_and_clear();
    }

    fn test_session(id: u32) -> Arc<Session> {
        Arc::new(Session {
            id,
            role: Role::Client,
            server_id: None,
            state: Mutex::new(SessionState::default()),
            wake: Condvar::new(),
            stopped: AtomicBool::new(false),
            refed: AtomicBool::new(true),
            authority: String::new(),
            scheme: "http".to_owned(),
        })
    }

    fn test_driver(session: Arc<Session>, transport: Transport) -> Driver {
        Driver {
            session,
            state: Arc::new(State {
                queue: Arc::new(CompletionQueue::new()),
                cap: 1024 * 1024,
                next_id: AtomicU32::new(0),
                sessions: Mutex::new(HashMap::new()),
                servers: Mutex::new(HashMap::new()),
                budget: Mutex::new(Budget::new()),
                stopped: AtomicBool::new(false),
                pending_handshakes: AtomicU32::new(0),
                pending_accepts: AtomicU32::new(0),
            }),
            connection: Connection::client(Config::default()),
            transport,
            started: Instant::now(),
            pending: HashMap::new(),
            received: HashMap::new(),
            input: Vec::new(),
            deferred: VecDeque::new(),
            deferred_since: None,
            ping: None,
            write_waiters: VecDeque::new(),
            out_buffer: Vec::new(),
            out_offset: 0,
            received_any: false,
            ungraceful: false,
            fatal_overflow: false,
            settings_received: false,
            close_ops: Vec::new(),
            close_deadline: None,
            destroyed: false,
            peer_goaway_no_error: false,
            peer_goaway_error: false,
            local_goaway_no_error: false,
        }
    }

    fn loopback_pair() -> (Transport, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let peer = TcpStream::connect(addr).unwrap();
        configure_socket(&peer);
        let (accepted, _) = listener.accept().unwrap();
        configure_socket(&accepted);
        (Transport::Plain(accepted), peer)
    }

    fn clear_connection_output(driver: &mut Driver) {
        let pending = driver.connection.output().len();
        driver.connection.advance_output(pending);
    }

    #[test]
    fn reset_is_clean_close_requires_clean_close_proof() {
        let (transport, _peer) = loopback_pair();
        let session = test_session(41);
        let mut driver = test_driver(Arc::clone(&session), transport);
        clear_connection_output(&mut driver);
        assert!(driver.connection.output().is_empty());
        assert!(!driver.connection.wants_close());

        // No GOAWAY/close handshake at all: a reset is genuine.
        assert!(!driver.reset_is_clean_close());

        // A peer GOAWAY(NO_ERROR) with nothing in flight proves clean
        // teardown, so a trailing reset is swallowed...
        driver.peer_goaway_no_error = true;
        assert!(driver.reset_is_clean_close());

        // ...but never while a stream is still active...
        session.lock().streams.insert(1, StreamSlot::default());
        assert!(
            !driver.reset_is_clean_close(),
            "reset with an active stream must fail the session"
        );
        session.lock().streams.remove(&1);

        // ...never while writes are still pending...
        driver.pending.insert(
            1,
            VecDeque::from([PendingWrite {
                bytes: vec![1, 2, 3],
                offset: 0,
                end: false,
                op: 999,
                budget: 0,
            }]),
        );
        assert!(
            !driver.reset_is_clean_close(),
            "reset with pending writes must fail the session"
        );
        driver.pending.clear();

        // ...never while a write waiter remains...
        driver.write_waiters.push_back((999, 1, 0));
        assert!(
            !driver.reset_is_clean_close(),
            "reset with a write waiter must fail the session"
        );
        driver.write_waiters.clear();

        // ...never while commands are still queued...
        session.lock().commands.push_back(Command::Ping {
            op: 999,
            payload: [0; 8],
        });
        assert!(
            !driver.reset_is_clean_close(),
            "reset with queued commands must fail the session"
        );
        session.lock().commands.clear();

        // ...never with unflushed wire output...
        driver.out_buffer = vec![1, 2, 3];
        driver.out_offset = 0;
        assert!(
            !driver.reset_is_clean_close(),
            "reset with buffered output must fail the session"
        );
        driver.out_buffer.clear();
        driver.out_offset = 0;

        // ...never after an ungraceful close...
        driver.ungraceful = true;
        assert!(
            !driver.reset_is_clean_close(),
            "reset after an ungraceful close must fail the session"
        );
        driver.ungraceful = false;

        // ...never while a PING is outstanding awaiting its PONG...
        driver.ping = Some((999, [0; 8], Instant::now()));
        assert!(
            !driver.reset_is_clean_close(),
            "reset with an outstanding PING (ping.is_some()) must fail the session"
        );
        driver.ping = None;
        assert!(driver.reset_is_clean_close());

        // A bare local close request alone does NOT prove a clean peer
        // close: without a peer GOAWAY(NO_ERROR) or `wants_close()`, the
        // reset is still genuine.
        driver.peer_goaway_no_error = false;
        session.lock().close_requested = true;
        assert!(
            !driver.reset_is_clean_close(),
            "bare local close_requested must not swallow a reset"
        );
        session.lock().close_requested = false;

        // A locally-sent clean GOAWAY (graceful close/goaway) with zero
        // open streams also proves a clean teardown: on Windows the
        // peer's trailing close can arrive as ECONNRESET (10054)
        // instead of FIN while `wants_close()` is still false (server
        // role, before the final GOAWAY).
        driver.local_goaway_no_error = true;
        assert!(
            driver.reset_is_clean_close(),
            "local GOAWAY(NO_ERROR) with nothing in flight must be a clean close"
        );

        // ...but only once every stream has ended: a finished slot
        // awaiting JS Release is not open and must not block, while a
        // genuinely open stream still masks nothing.
        session.lock().streams.insert(
            5,
            StreamSlot {
                finished: true,
                ..StreamSlot::default()
            },
        );
        assert!(
            driver.reset_is_clean_close(),
            "an already-ended (finished) stream slot must not block a clean close"
        );
        session.lock().streams.remove(&5);
        session.lock().streams.insert(6, StreamSlot::default());
        assert!(
            !driver.reset_is_clean_close(),
            "local GOAWAY with an open stream must still fail the session"
        );
        session.lock().streams.remove(&6);
        driver.local_goaway_no_error = false;

        // A destroyed session is always a clean close.
        driver.destroyed = true;
        assert!(driver.reset_is_clean_close());
        session.lock().streams.insert(3, StreamSlot::default());
        assert!(
            driver.reset_is_clean_close(),
            "destroyed session must always report a clean close"
        );
    }

    #[test]
    fn mixed_goaway_clears_peer_goaway_no_error() {
        let (transport, _peer) = loopback_pair();
        let session = test_session(45);
        let mut driver = test_driver(session, transport);
        clear_connection_output(&mut driver);

        driver.handle_events(vec![OwnedEvent::GoAway {
            last_stream: 0,
            code: ErrorCode::NO_ERROR,
        }]);
        assert!(driver.peer_goaway_no_error);
        assert!(driver.reset_is_clean_close());

        // A later non-zero GOAWAY must not be masked by the earlier
        // clean one.
        driver.handle_events(vec![OwnedEvent::GoAway {
            last_stream: 0,
            code: ErrorCode::ENHANCE_YOUR_CALM,
        }]);
        assert!(!driver.peer_goaway_no_error);
        assert!(!driver.reset_is_clean_close());
    }

    #[test]
    fn reset_is_clean_close_rejects_peer_error_goaway_after_local_clean() {
        let (transport, _peer) = loopback_pair();
        let session = test_session(47);
        let mut driver = test_driver(session, transport);
        clear_connection_output(&mut driver);

        // A locally-sent clean GOAWAY alone proves a clean teardown...
        driver.local_goaway_no_error = true;
        assert!(driver.reset_is_clean_close());

        // ...but a later peer non-zero GOAWAY must never be masked by it.
        driver.handle_events(vec![OwnedEvent::GoAway {
            last_stream: 0,
            code: ErrorCode::ENHANCE_YOUR_CALM,
        }]);
        assert!(driver.peer_goaway_error);
        assert!(
            !driver.reset_is_clean_close(),
            "local clean GOAWAY must not mask a later peer error GOAWAY followed by reset"
        );
    }

    #[test]
    fn reset_is_clean_close_rejects_partial_inbound_frame() {
        let (transport, _peer) = loopback_pair();
        let session = test_session(48);
        let mut driver = test_driver(session, transport);
        clear_connection_output(&mut driver);

        driver.peer_goaway_no_error = true;
        assert!(driver.reset_is_clean_close());

        // A truncated peer frame still buffered in `input` proves the
        // peer was mid-frame when the reset arrived: never clean.
        driver.input = vec![0, 0, 5, 1, 2];
        assert!(
            !driver.reset_is_clean_close(),
            "partial/truncated inbound frame followed by reset must not be a clean close"
        );
    }

    #[test]
    fn reset_is_clean_close_rejects_queued_tls_ciphertext() {
        let (client_transport, _server_transport) = tls_loopback_pair();
        let session = test_session(49);
        let mut driver = test_driver(session, client_transport);
        clear_connection_output(&mut driver);
        driver.peer_goaway_no_error = true;

        // Flush any handshake-adjacent ciphertext so the baseline is a
        // clean close with nothing queued in rustls.
        let flush_deadline = Instant::now() + Duration::from_secs(2);
        while driver.transport.wants_write() {
            assert!(
                Instant::now() < flush_deadline,
                "timed out flushing handshake TLS ciphertext"
            );
            match &mut driver.transport {
                Transport::TlsClient(stream) => match stream.conn.write_tls(&mut stream.sock) {
                    Ok(_) => {}
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                    {
                        thread::sleep(IO_TIMEOUT);
                    }
                    Err(error) => panic!("flushing handshake TLS failed: {error}"),
                },
                Transport::TlsServer(stream) => match stream.conn.write_tls(&mut stream.sock) {
                    Ok(_) => {}
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                    {
                        thread::sleep(IO_TIMEOUT);
                    }
                    Err(error) => panic!("flushing handshake TLS failed: {error}"),
                },
                Transport::Plain(_) => break,
            }
        }
        assert!(!driver.transport.wants_write());
        assert!(
            driver.reset_is_clean_close(),
            "clean GOAWAY with no queued TLS ciphertext must be a clean close"
        );

        match &mut driver.transport {
            Transport::TlsClient(stream) => {
                stream
                    .conn
                    .writer()
                    .write_all(b"queued-ciphertext")
                    .expect("queueing TLS plaintext must succeed");
            }
            Transport::TlsServer(stream) => {
                stream
                    .conn
                    .writer()
                    .write_all(b"queued-ciphertext")
                    .expect("queueing TLS plaintext must succeed");
            }
            Transport::Plain(_) => panic!("expected a TLS transport"),
        }
        assert!(
            driver.transport.wants_write(),
            "queued TLS plaintext must leave ciphertext pending (wants_write)"
        );
        assert!(
            !driver.reset_is_clean_close(),
            "reset with queued TLS ciphertext (wants_write) must fail the session"
        );
    }

    #[test]
    fn graceful_transport_close_drains_then_half_closes() {
        let (transport, mut peer) = loopback_pair();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let session = test_session(42);
        let mut driver = test_driver(session, transport);

        // Unread inbound bytes at close time are what made Windows emit a
        // RST that clobbered a just-sent GOAWAY frame.
        peer.write_all(b"peer-settings-ack-bytes").unwrap();
        driver.graceful_transport_close();

        // The peer must observe a clean EOF (FIN), not a reset error.
        let mut buffer = [0u8; 64];
        loop {
            match peer.read(&mut buffer) {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) => panic!("graceful close reset the peer connection: {error}"),
            }
        }
    }

    #[test]
    fn graceful_close_drain_stops_at_wire_byte_cap() {
        use std::sync::atomic::AtomicUsize;

        let (transport, peer) = loopback_pair();
        let session = test_session(43);
        let mut driver = test_driver(session, transport);

        // A peer that continuously writes: the drain must stop at the
        // 64 KiB wire cap, not at however much the peer managed to send
        // before the wall-clock deadline.
        let written = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let writer_written = Arc::clone(&written);
        let writer_stop = Arc::clone(&stop);
        let mut writer_peer = peer.try_clone().expect("clone peer socket");
        let writer = thread::spawn(move || {
            let chunk = [b'x'; 4096];
            while !writer_stop.load(Ordering::SeqCst)
                && writer_written.load(Ordering::SeqCst) < 256 * 1024
            {
                match writer_peer.write_all(&chunk) {
                    Ok(()) => {
                        writer_written.fetch_add(chunk.len(), Ordering::SeqCst);
                    }
                    Err(_) => break,
                }
            }
        });
        // Wait until more than the cap is queued in kernel buffers so
        // the drain has data available immediately.
        let wait_deadline = Instant::now() + Duration::from_secs(5);
        while written.load(Ordering::SeqCst) <= CLOSE_DRAIN_MAX_BYTES {
            assert!(
                Instant::now() < wait_deadline,
                "peer writer did not fill the socket buffer in time"
            );
            thread::sleep(Duration::from_millis(1));
        }

        let drained = driver.drain_raw_on_close(Instant::now() + CLOSE_DRAIN_BUDGET);
        assert_eq!(
            drained, CLOSE_DRAIN_MAX_BYTES,
            "raw drain must stop exactly at the wire byte cap"
        );

        stop.store(true, Ordering::SeqCst);
        drop(driver);
        drop(peer);
        let _ = writer.join();
    }

    // The test deliberately uses the already-locked ring provider,
    // mirroring `node_net_tls_dns::tls::provider`.
    #[allow(deprecated)]
    fn tls_loopback_pair() -> (Transport, Transport) {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject as _};

        let mut ca_params = rcgen::CertificateParams::new(vec!["VaelJS HTTP/2 Test CA".to_owned()])
            .expect("ca params");
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_key = rcgen::KeyPair::generate().expect("ca key");
        let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
        let ca_issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let srv_params =
            rcgen::CertificateParams::new(vec!["localhost".to_owned()]).expect("server params");
        let srv_key = rcgen::KeyPair::generate().expect("server key");
        let srv_cert = srv_params
            .signed_by(&srv_key, &ca_issuer)
            .expect("server cert");
        let certs: Vec<CertificateDer<'static>> =
            CertificateDer::pem_slice_iter(srv_cert.pem().as_bytes())
                .collect::<Result<Vec<_>, _>>()
                .expect("server cert pem");
        let key = PrivateKeyDer::from_pem_slice(srv_key.serialize_pem().as_bytes())
            .expect("server key der");
        let mut roots = rustls::RootCertStore::empty();
        for ca in CertificateDer::pem_slice_iter(ca_cert.pem().as_bytes()) {
            roots.add(ca.expect("ca cert pem")).expect("ca root");
        }

        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let versions: &[&rustls::SupportedProtocolVersion] =
            &[&rustls::version::TLS13, &rustls::version::TLS12];
        let mut server_config = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(versions)
            .expect("server versions")
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .expect("server config");
        server_config.alpn_protocols = vec![b"h2".to_vec()];
        server_config.send_tls13_tickets = 0;
        let mut client_config = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)
            .expect("client versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        client_config.alpn_protocols = vec![b"h2".to_vec()];

        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let addr = listener.local_addr().expect("listener addr");
        let client_tcp = TcpStream::connect(addr).expect("client connect");
        configure_socket(&client_tcp);
        let (server_tcp, _) = listener.accept().expect("server accept");
        configure_socket(&server_tcp);
        let server_name = ServerName::try_from("localhost".to_owned()).expect("server name");
        let client_conn = rustls::ClientConnection::new(Arc::new(client_config), server_name)
            .expect("client connection");
        let server_conn =
            rustls::ServerConnection::new(Arc::new(server_config)).expect("server connection");
        let client_stream = rustls::StreamOwned::new(client_conn, client_tcp);
        let server_stream = rustls::StreamOwned::new(server_conn, server_tcp);
        let server_thread = thread::spawn(move || {
            complete_tls_server(
                server_stream,
                Instant::now() + Duration::from_secs(5),
                &|| false,
            )
        });
        let client_stream = complete_tls_client(
            client_stream,
            Instant::now() + Duration::from_secs(5),
            &|| false,
        )
        .expect("client handshake");
        let server_stream = server_thread
            .join()
            .expect("server handshake thread")
            .expect("server handshake");
        (
            Transport::TlsClient(Box::new(client_stream)),
            Transport::TlsServer(Box::new(server_stream)),
        )
    }

    fn expect_clean_tls_eof(transport: &mut Transport) {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut buffer = [0u8; 64];
        loop {
            match transport.read(&mut buffer) {
                Ok(0) => return,
                Ok(_) => panic!("unexpected plaintext after TLS close_notify"),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for a clean TLS EOF"
                    );
                    thread::sleep(IO_TIMEOUT);
                }
                Err(error) => panic!("unclean TLS EOF instead of close_notify: {error}"),
            }
        }
    }

    #[test]
    fn content_length_overflow_cancels_reservation_and_restores_budget() {
        // NH2-03 (Sec M3): a write that exceeds the declared
        // content-length must cancel its budget reservation and drain
        // write waiters, so the freed budget is immediately reusable
        // instead of leaking for the rest of the isolate's life.
        let (transport, _peer) = loopback_pair();
        let session = test_session(51);
        session.lock().streams.insert(
            1,
            StreamSlot {
                expected_length: Some(2),
                ..StreamSlot::default()
            },
        );
        let mut driver = test_driver(Arc::clone(&session), transport);

        let reservation = driver
            .state
            .budget
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .reserve(51, 1, 4)
            .expect("reserve write budget");
        // A waiter for another stream is parked on the budget.
        driver.write_waiters.push_back((900, 3, 4));

        // Four bytes against a declared content-length of two overflows.
        driver.run_command(Command::Write {
            op: 901,
            stream: 1,
            reservation,
            bytes: vec![0u8; 4],
        });

        let budget = driver
            .state
            .budget
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        assert_eq!(
            budget.held.len(),
            1,
            "overflowing reservation must be cancelled (only the waiter's remains)"
        );
        assert_eq!(
            budget.held.values().next().map(|held| held.stream),
            Some(3),
            "drain_write_waiters must hand the freed budget to the waiter"
        );
        assert_eq!(budget.used, 4, "budget charge must move to the waiter");
        drop(budget);
        assert!(
            driver.write_waiters.is_empty(),
            "waiter must be drained after the overflow"
        );
        let state = session.lock();
        assert!(
            state.streams.get(&1).is_some_and(|slot| slot.cleaned),
            "overflowing stream must be cleaned up"
        );
    }

    #[test]
    fn session_event_byte_cap_overflows_without_queueing() {
        // NH2-04: queued session-event bytes are capped in aggregate, not
        // just by count. An event that would exceed the byte budget is
        // refused (fatal overflow) and never queued; a fitting event is
        // charged exactly `json_event_len` bytes.
        let (transport, _peer) = loopback_pair();
        let session = test_session(52);
        let mut driver = test_driver(Arc::clone(&session), transport);

        session.lock().event_bytes = MAX_SESSION_EVENT_BYTES - 8;
        driver.emit_session(json!({
            "type": "stream",
            "headers": [["x-a", "0123456789abcdef0123456789abcdef"]],
        }));
        assert!(
            driver.fatal_overflow,
            "over-cap event must overflow the session"
        );
        assert!(
            session.lock().events.is_empty(),
            "over-cap event must not be queued"
        );

        driver.fatal_overflow = false;
        session.lock().event_bytes = 0;
        let event = json!({"type": "ping"});
        let expected = json_event_len(&event);
        driver.emit_session(event);
        assert!(!driver.fatal_overflow);
        let state = session.lock();
        assert_eq!(state.events.len(), 1);
        assert_eq!(state.event_bytes, expected, "fitting event must be charged");
    }

    #[test]
    fn server_emit_refuses_when_backlog_full_without_evicting() {
        // NH2-10: when the server backlog is full, `emit` refuses the new
        // event (returns false so the one-shot session notification can
        // tear its subject down) instead of evicting an older event JS
        // is still waiting for.
        let server = Server {
            id: 1,
            state: Mutex::new(ServerState::default()),
            stopped: AtomicBool::new(false),
            refed: AtomicBool::new(true),
            queue: Arc::new(CompletionQueue::new()),
        };
        for _ in 0..MAX_SERVER_EVENTS {
            assert!(
                server.emit(json!({"type": "session"})),
                "emit within cap must queue"
            );
        }
        assert!(
            !server.emit(json!({"type": "session", "id": 999})),
            "emit beyond the cap must be refused"
        );
        assert_eq!(
            server.lock().events.len(),
            MAX_SERVER_EVENTS,
            "refusal must not evict queued events"
        );
    }

    #[test]
    fn non_utf8_authority_is_rejected_with_invalid_header_value() {
        // NH2-12 (Sec L2): a non-UTF-8 :authority fails closed with
        // ERR_HTTP2_INVALID_HEADER_VALUE (matching V8), never reaching
        // lossy UTF-8 conversion.
        let error = validate_authority_value(&[0xff, b'a']).expect_err("non-UTF-8 authority");
        assert_eq!(error.code, "ERR_HTTP2_INVALID_HEADER_VALUE");
        assert!(validate_authority_value(b"example.com:443").is_ok());
        assert_eq!(
            validate_authority_value(b"a@b")
                .expect_err("at-sign authority")
                .code,
            "ERR_HTTP2_INVALID_AUTHORITY"
        );
    }

    #[test]
    fn tls_graceful_close_sends_close_notify() {
        // Client-initiated close: the server peer must observe a clean
        // TLS EOF (close_notify), not an unclean TCP EOF.
        let (client_transport, mut server_transport) = tls_loopback_pair();
        let session = test_session(44);
        let mut driver = test_driver(session, client_transport);
        driver.graceful_transport_close();
        expect_clean_tls_eof(&mut server_transport);

        // Server-initiated close: the client peer must observe the same
        // clean TLS EOF.
        let (mut client_transport, server_transport) = tls_loopback_pair();
        let session = test_session(46);
        let mut driver = test_driver(session, server_transport);
        driver.graceful_transport_close();
        expect_clean_tls_eof(&mut client_transport);
    }
}
