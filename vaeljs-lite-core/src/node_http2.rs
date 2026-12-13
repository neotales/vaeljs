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
const MAX_SESSION_EVENTS: usize = 256;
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
const IO_TIMEOUT: Duration = Duration::from_millis(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const TLS_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_GRACE: Duration = Duration::from_secs(2);

type H2Result<T> = std::result::Result<T, H2Err>;
type HeaderPairs = Vec<(String, String)>;
type DeferredRequest = (OpId, HeaderPairs, bool);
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
        let held = self
            .held
            .remove(&id)
            .ok_or_else(|| H2Err::new("ERR_HTTP2_INVALID_STREAM", "Unknown write reservation"))?;
        if held.session != session || held.stream != stream {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_STREAM",
                "Write reservation does not belong to this stream",
            ));
        }
        Ok(held.bytes)
    }

    fn cancel(&mut self, session: u32, stream: u32, id: u32) -> H2Result<()> {
        let held = self
            .held
            .remove(&id)
            .ok_or_else(|| H2Err::new("ERR_HTTP2_INVALID_STREAM", "Unknown write reservation"))?;
        if held.session != session || held.stream != stream {
            return Err(H2Err::new(
                "ERR_HTTP2_INVALID_STREAM",
                "Write reservation does not belong to this stream",
            ));
        }
        self.used = self.used.saturating_sub(held.bytes);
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
                pairs, end_stream, ..
            } => Self::Request {
                op,
                pairs,
                end_stream,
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
    queue: Arc<CompletionQueue>,
}

impl Server {
    fn lock(&self) -> MutexGuard<'_, ServerState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn emit(&self, event: Json) {
        let mut state = self.lock();
        if let Some(op) = state.next_op.take() {
            drop(state);
            settle(&self.queue, op, Ok(Out::Json(event)));
            return;
        }
        if state.events.len() >= MAX_SERVER_EVENTS {
            state.events.pop_front();
        }
        state.events.push_back(event);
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

    fn spawn(&self, name: &str, run: impl FnOnce() + Send + 'static) {
        let mut joins = self.joins.borrow_mut();
        joins.retain(|join| !join.is_finished());
        if let Ok(handle) = thread::Builder::new().name(name.into()).spawn(run) {
            joins.push(handle);
        }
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
        with_uint8_array_bytes_non_shared(
            ctx,
            &self.value(index),
            "Expected a non-shared byte view",
            |view| {
                if view.len() > limit {
                    return Err(crate::node_compat::throw_with_code(
                        ctx,
                        Some("RangeError"),
                        Some("ERR_OUT_OF_RANGE"),
                        "HTTP/2 payload exceeds its length limit",
                    ));
                }
                Ok(view.to_vec())
            },
        )
        .map_err(|_| H2Err::new("ERR_INVALID_ARG_TYPE", "Expected a non-shared byte view"))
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

fn parse_authority<'js>(raw: &str, options: &Object<'js>) -> H2Result<Authority> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(H2Err::new(
            "ERR_INVALID_ARG_VALUE",
            "The authority must be a non-empty URL or host:port",
        ));
    }
    let option_scheme = options
        .get::<_, Option<String>>("protocol")
        .ok()
        .flatten()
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
    let host = options
        .get::<_, Option<String>>("host")
        .ok()
        .flatten()
        .unwrap_or(url_host);
    let port = options
        .get::<_, Option<u32>>("port")
        .ok()
        .flatten()
        .and_then(|port| u16::try_from(port).ok())
        .or(url_port)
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
    object
        .get::<_, Option<f64>>(name)
        .ok()
        .flatten()
        .filter(|value| value.is_finite() && value.fract() == 0.0 && *value >= 0.0)
        .map(|value| value.min(f64::from(u32::MAX)) as u32)
}

fn setting_bool<'js>(object: &Object<'js>, name: &str) -> Option<bool> {
    object.get::<_, Option<bool>>(name).ok().flatten()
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

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Plain(tcp) => tcp.write_all(bytes),
            Self::TlsClient(stream) => stream.write_all(bytes),
            Self::TlsServer(stream) => stream.write_all(bytes),
        }
    }

    fn shutdown(&mut self) {
        let _ = self.tcp().shutdown(Shutdown::Both);
    }
}

fn configure_socket(tcp: &TcpStream) {
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_read_timeout(Some(IO_TIMEOUT));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));
}

fn complete_tls_client(mut stream: ClientTls, deadline: Instant) -> io::Result<ClientTls> {
    loop {
        match stream.conn.complete_io(&mut stream.sock) {
            Ok(_) => {
                if !stream.conn.is_handshaking() {
                    return Ok(stream);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "TLS handshake timed out",
                    ));
                }
            }
            Err(error) => return Err(error),
        }
    }
}

fn complete_tls_server(mut stream: ServerTls, deadline: Instant) -> io::Result<ServerTls> {
    loop {
        match stream.conn.complete_io(&mut stream.sock) {
            Ok(_) => {
                if !stream.conn.is_handshaking() {
                    return Ok(stream);
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "TLS handshake timed out",
                    ));
                }
            }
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
    close_op: Option<OpId>,
    close_deadline: Option<Instant>,
    destroyed: bool,
}

impl Driver {
    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn flush_output(&mut self) -> io::Result<()> {
        loop {
            let pending = self.connection.output().to_vec();
            if pending.is_empty() {
                return Ok(());
            }
            self.transport.write_all(&pending)?;
            self.connection.advance_output(pending.len());
        }
    }

    fn emit_session(&mut self, event: Json) {
        let next = {
            let mut state = self.session.lock();
            if let Some(op) = state.next_op.take() {
                Some(op)
            } else {
                if state.events.len() >= MAX_SESSION_EVENTS {
                    state.events.pop_front();
                }
                state.events.push_back(event.clone());
                None
            }
        };
        if let Some(op) = next {
            settle(&self.state.queue, op, Ok(Out::Json(event)));
        }
    }

    fn stream_event(&mut self, stream: u32, event: Json, terminal: bool) {
        let (next, terminal_op) = {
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
                (Some(op), terminal_op)
            } else {
                if slot.events.len() >= MAX_STREAM_EVENTS {
                    slot.events.pop_front();
                }
                slot.events.push_back(Queued::Json(event.clone()));
                (None, terminal_op)
            }
        };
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
                    self.stream_event(
                        stream,
                        json!({"type": "trailers", "headers": pairs_to_json(&header_pairs(&headers))}),
                        false,
                    );
                    self.mark_recv_end(stream);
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
                    self.emit_session(json!({
                        "type": "goaway",
                        "code": code.0,
                        "lastStreamId": last_stream,
                    }));
                }
                OwnedEvent::Settings => {
                    if !self.deferred.is_empty() {
                        let deferred: Vec<DeferredRequest> = self.deferred.drain(..).collect();
                        self.deferred_since = None;
                        for (op, pairs, end_stream) in deferred {
                            self.run_command(Command::Request {
                                op,
                                pairs,
                                end_stream,
                            });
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
        let mut state = self.session.lock();
        if let Some(slot) = state.streams.get_mut(&stream) {
            if slot.events.len() >= MAX_STREAM_EVENTS {
                slot.events.pop_front();
            }
            slot.events.push_back(Queued::Data(bytes, permit));
        }
    }

    fn accept_request(&mut self, stream: u32, headers: simoom_h2::Headers, end_stream: bool) {
        let pairs = header_pairs(&headers);
        let mut state = self.session.lock();
        if state.streams.len() >= MAX_STREAMS {
            drop(state);
            self.connection.reset(stream, ErrorCode::REFUSED_STREAM);
            self.connection.stream_finished(stream);
            return;
        }
        let peer_max = self.connection.peer_max_concurrent_streams();
        state.peer_max = peer_max;
        let mut slot = StreamSlot {
            recv_done: end_stream,
            ..StreamSlot::default()
        };
        if end_stream {
            // The request head carried END_STREAM, so no DATA/end event will
            // follow. Deliver the terminal marker immediately or the JS stream
            // pump would wait forever.
            slot.events.push_back(Queued::Json(json!({"type": "end"})));
        }
        state.streams.insert(stream, slot);
        let payload = json!({
            "type": "stream",
            "id": stream,
            "headers": pairs_to_json(&pairs),
            "flags": u8::from(end_stream),
            "peerMaxConcurrentStreams": peer_max,
        });
        if let Some(op) = state.next_op.take() {
            drop(state);
            settle(&self.state.queue, op, Ok(Out::Json(payload)));
        } else {
            if state.events.len() >= MAX_SERVER_EVENTS {
                state.events.pop_front();
            }
            state.events.push_back(payload);
        }
    }

    fn client_headers(&mut self, stream: u32, headers: simoom_h2::Headers, end_stream: bool) {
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
            } => {
                if pairs.iter().any(|(name, _)| name == ":protocol")
                    && !self.connection.peer_connect_protocol()
                {
                    if self.deferred_since.is_none() {
                        self.deferred_since = Some(Instant::now());
                    }
                    self.deferred.push_back((op, pairs, end_stream));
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
                self.connection.shutdown(self.now());
                self.close_op = Some(op);
                self.close_deadline = Some(Instant::now() + CLOSE_GRACE);
            }
            Command::Destroy { op } => {
                self.destroyed = true;
                self.connection.close(ErrorCode::NO_ERROR, b"");
                self.close_op = Some(op);
                self.close_deadline = Some(Instant::now());
            }
            Command::Goaway { op, code, debug } => {
                self.session.lock().close_requested = true;
                self.connection.close(ErrorCode(code), &debug);
                self.close_op = Some(op);
                self.close_deadline = Some(Instant::now() + CLOSE_GRACE);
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
                let terminal_op = {
                    let mut state = self.session.lock();
                    state.streams.get_mut(&stream).and_then(|slot| {
                        slot.events.clear();
                        slot.terminal = None;
                        slot.cleaned = true;
                        slot.finished = true;
                        slot.terminal_op.take()
                    })
                };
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
            self.connection
                .send_extended_connect(protocol.as_bytes(), &scheme, &authority, &path, &refs)
                .map_err(simoom_error)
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
                                let done =
                                    self.pending.get_mut(&stream).and_then(VecDeque::pop_front);
                                if let Some(done) = done {
                                    self.state
                                        .budget
                                        .lock()
                                        .unwrap_or_else(|error| error.into_inner())
                                        .release(done.budget);
                                    settle(&self.state.queue, done.op, Err(simoom_error(error)));
                                }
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
                        let done = self.pending.get_mut(&stream).and_then(VecDeque::pop_front);
                        if let Some(done) = done {
                            self.state
                                .budget
                                .lock()
                                .unwrap_or_else(|error| error.into_inner())
                                .release(done.budget);
                            settle(&self.state.queue, done.op, Err(simoom_error(error)));
                        }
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
            self.flush_writes();
            if self.flush_output().is_err() {
                break;
            }
            if let Some(op) = self.close_op.take()
                && (self.destroyed || self.connection.wants_close())
            {
                settle(&self.state.queue, op, Ok(Out::Void));
            }
            if let Some(deadline) = self.close_deadline
                && Instant::now() >= deadline
            {
                break;
            }
            if self.connection.wants_close() {
                break;
            }
            match self.transport.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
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
                        self.emit_session(json!({
                            "type": "error",
                            "code": "ERR_HTTP2_SESSION_ERROR",
                            "message": "HTTP/2 receive buffer budget exhausted",
                        }));
                        break;
                    }
                    self.handle_events(events);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => break,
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

    fn finish(&mut self) {
        let _ = self.flush_output();
        if let Some(op) = self.close_op.take() {
            settle(&self.state.queue, op, Ok(Out::Void));
        }
        let commands: VecDeque<Command> = {
            let mut state = self.session.lock();
            std::mem::take(&mut state.commands)
        };
        for command in commands {
            if let Command::Write {
                stream,
                reservation,
                ..
            } = &command
            {
                let _ = self
                    .state
                    .budget
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .cancel(self.session.id, *stream, *reservation);
            }
            if let Some(op) = command.op() {
                settle(
                    &self.state.queue,
                    op,
                    Err(H2Err::new(
                        "ERR_HTTP2_SESSION_ERROR",
                        "HTTP/2 session closed before the operation completed",
                    )),
                );
            }
        }
        for (_, queue) in self.pending.drain() {
            for write in queue {
                self.state
                    .budget
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .release(write.budget);
                settle(
                    &self.state.queue,
                    write.op,
                    Err(H2Err::new(
                        "ERR_HTTP2_STREAM_CANCEL",
                        "HTTP/2 session closed",
                    )),
                );
            }
        }
        let queue = Arc::clone(&self.state.queue);
        let session_id = self.session.id;
        let mut next_session = None;
        let mut stream_ops = Vec::new();
        {
            let mut state = self.session.lock();
            if state.finished {
                return;
            }
            state.finished = true;
            let close = json!({"type": "close", "drained": true});
            if let Some(op) = state.next_op.take() {
                next_session = Some(op);
            } else {
                if state.events.len() >= MAX_SESSION_EVENTS {
                    state.events.pop_front();
                }
                state.events.push_back(close);
            }
            for slot in state.streams.values_mut() {
                if let Some(op) = slot.next_op.take() {
                    stream_ops.push(op);
                }
                if let Some(op) = slot.terminal_op.take() {
                    stream_ops.push(op);
                }
            }
        }
        if let Some(op) = next_session {
            settle(
                &queue,
                op,
                Ok(Out::Json(json!({"type": "close", "drained": true}))),
            );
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
        self.state
            .budget
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .drop_session(session_id);
        self.transport.shutdown();
        self.state
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&session_id);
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

fn submit<'js>(
    ctx: &Ctx<'js>,
    reactor: &Rc<RefCell<HostReactor>>,
    session: &Arc<Session>,
    command: Command,
) -> rquickjs::Result<Promise<'js>> {
    let (op, promise) = reactor.borrow_mut().create_promise(ctx, false, None)?;
    let command = command.with_op(op);
    {
        let mut state = session.lock();
        if state.finished || session.stopped.load(Ordering::SeqCst) {
            drop(state);
            reactor.borrow_mut().cancel_op(op);
            return Err(throw(
                ctx,
                H2Err::new(
                    "ERR_HTTP2_INVALID_SESSION",
                    "The session has been destroyed",
                ),
            ));
        }
        state.commands.push_back(command);
    }
    session.wake.notify_one();
    Ok(promise)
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
    server.emit(json!({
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
        close_op: None,
        close_deadline: None,
        destroyed: false,
    };
    thread::Builder::new()
        .name("lite-http2-session".into())
        .spawn(move || driver.run())
        .ok();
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
                let local = tcp.local_addr().ok();
                configure_socket(&tcp);
                let state = Arc::clone(&state);
                let server = Arc::clone(&server);
                let config = Arc::clone(&config);
                thread::Builder::new()
                    .name("lite-http2-accept".into())
                    .spawn(move || accepted(state, server, tcp, local, Some(remote), config))
                    .ok();
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(IO_TIMEOUT);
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
        let stream = match complete_tls_server(stream, Instant::now() + TLS_TIMEOUT) {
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
            if state_ref.adoptions.len() >= MAX_SERVER_EVENTS {
                state_ref.adoptions.pop_front();
            }
            state_ref.adoptions.push_back(Adoptable {
                tcp: sock,
                conn,
                tls_bytes: permit,
                config_bytes,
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
    let parsed = parse_authority(&authority, &options).map_err(|error| throw(ctx, error))?;
    let settings = options.get::<_, Option<Object>>("settings").ok().flatten();
    let (config, _) = build_config(settings.as_ref());
    let tls = if parsed.secure {
        Some(
            http2_bridge::client(
                ctx,
                &options,
                Arc::clone(&runtime.state.queue),
                runtime.state.cap,
            )
            .map_err(|error| {
                let _ = error;
                throw(
                    ctx,
                    H2Err::new("ERR_TLS_CONFIG_INVALID", "Invalid HTTP/2 TLS options"),
                )
            })?,
        )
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
    let port = parsed.port;
    let session_authority = parsed.authority.clone();
    let scheme = parsed.scheme.clone();
    let secure = parsed.secure;
    let route = Arc::clone(&state);
    runtime.spawn("lite-http2-connect", move || {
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
        match connect_client(&host, port, secure, tls.as_ref()) {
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
                    close_op: None,
                    close_deadline: None,
                    destroyed: false,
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
    Ok(promise)
}

fn connect_client(
    host: &str,
    port: u16,
    secure: bool,
    tls: Option<&http2_bridge::TlsClient>,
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
    let stream = complete_tls_client(stream, Instant::now() + TLS_TIMEOUT)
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
    let (op, promise) = runtime
        .reactor
        .borrow_mut()
        .create_promise(ctx, false, None)?;
    enum Next {
        Event(Json),
        End,
        Park,
    }
    let next = {
        let mut state = session.lock();
        if let Some(event) = state.events.pop_front() {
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
    let session = session_of(&runtime.state, id).map_err(|error| throw(ctx, error))?;
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::Ping { op: 0, payload },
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
    if session.stopped.load(Ordering::SeqCst) || session.lock().finished {
        return op_promise(ctx, &runtime.reactor, Ok(Out::Void));
    }
    submit(
        ctx,
        &runtime.reactor,
        &session,
        if destroy {
            Command::Destroy { op: 0 }
        } else {
            Command::Close { op: 0 }
        },
    )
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
    if session.stopped.load(Ordering::SeqCst) || session.lock().finished {
        return op_promise(ctx, &runtime.reactor, Ok(Out::Void));
    }
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::Goaway { op: 0, code, debug },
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
    let session = session_of(&runtime.state, id).map_err(|error| throw(ctx, error))?;
    submit(
        ctx,
        &runtime.reactor,
        &session,
        Command::Request {
            op: 0,
            pairs,
            end_stream,
        },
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
        return op_promise(
            ctx,
            &runtime.reactor,
            Err(H2Err::new(
                "ERR_HTTP2_STREAM_CANCEL",
                "HTTP/2 stream state was discarded",
            )),
        );
    }
    let (op, promise) = runtime
        .reactor
        .borrow_mut()
        .create_promise(ctx, false, None)?;
    let (queued, finished) = {
        let mut state = session.lock();
        let Some(slot) = state.streams.get_mut(&stream_id) else {
            drop(state);
            settle(
                &runtime.state.queue,
                op,
                Err(H2Err::new(
                    "ERR_HTTP2_STREAM_CANCEL",
                    "HTTP/2 stream state was discarded",
                )),
            );
            return Ok(promise);
        };
        let queued = slot.events.pop_front();
        if queued.is_none() && !slot.finished {
            slot.next_op = Some(op);
        }
        (queued, slot.finished)
    };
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
        return Err(throw(
            ctx,
            H2Err::new("ERR_HTTP2_INVALID_STREAM", "The stream has been destroyed"),
        ));
    }
    let (op, promise) = runtime
        .reactor
        .borrow_mut()
        .create_promise(ctx, false, None)?;
    let (terminal, finished) = {
        let mut state = session.lock();
        let Some(slot) = state.streams.get_mut(&stream_id) else {
            drop(state);
            settle(
                &runtime.state.queue,
                op,
                Err(H2Err::new(
                    "ERR_HTTP2_INVALID_STREAM",
                    "The stream has been destroyed",
                )),
            );
            return Ok(promise);
        };
        if let Some(event) = slot.terminal.clone() {
            (Some(event), slot.clean_done())
        } else if slot.clean_done() {
            (None, true)
        } else {
            slot.terminal_op = Some(op);
            (None, false)
        }
    };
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
    submit(ctx, &runtime.reactor, &session, command)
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
    submit(ctx, &runtime.reactor, &session, command)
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
    let settings = args.get(2).and_then(|value| value.as_object().cloned());
    let (config, settings_json) = build_config(settings.as_ref());
    let tls_options = args.get(3).and_then(|value| value.as_object().cloned());
    let allow_http1 = args
        .get(4)
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let tls = match tls_options.as_ref() {
        Some(options) => Some(Arc::new(
            http2_bridge::server(
                ctx,
                options,
                Arc::clone(&runtime.state.queue),
                runtime.state.cap,
                allow_http1,
            )
            .map_err(|_| {
                throw(
                    ctx,
                    H2Err::new("ERR_TLS_CONFIG_INVALID", "Invalid HTTP/2 TLS options"),
                )
            })?,
        )),
        None => None,
    };
    let listener = TcpListener::bind((host.as_str(), port))
        .map_err(|error| throw(ctx, io_error(&error, "HTTP/2 listen failed")))?;
    let address = listener
        .local_addr()
        .map_err(|error| throw(ctx, io_error(&error, "HTTP/2 local address unavailable")))?;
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
                queue: Arc::clone(&runtime.state.queue),
            }),
        );
    }
    let info = json!({
        "id": id,
        "settings": settings_json,
        "address": {
            "address": address.ip().to_string(),
            "family": if address.is_ipv6() { "IPv6" } else { "IPv4" },
            "port": address.port(),
        },
    });
    let (op, promise) = runtime
        .reactor
        .borrow_mut()
        .create_promise(ctx, false, None)?;
    settle(&runtime.state.queue, op, Ok(Out::Json(info)));
    let server = runtime
        .state
        .servers
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&id)
        .cloned()
        .expect("inserted server");
    let state = Arc::clone(&runtime.state);
    let listener_config = Arc::new(ListenerConfig {
        tls,
        allow_http1,
        config,
    });
    runtime.spawn("lite-http2-listen", move || {
        run_listener(state, server, listener, listener_config)
    });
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
                let (op, promise) = runtime
                    .reactor
                    .borrow_mut()
                    .create_promise(ctx, false, None)?;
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
        Err(_) => return Ok(Value::new_undefined(ctx.clone())),
    };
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
