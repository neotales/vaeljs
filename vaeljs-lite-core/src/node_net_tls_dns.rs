//! Native Lite Node networking. Only the driver owns descriptors; the JS
//! thread publishes bounded commands and reads immutable address snapshots.

#![forbid(unsafe_code)]

mod dns;
#[cfg(feature = "node-http2")]
pub(crate) mod tls;
#[cfg(not(feature = "node-http2"))]
mod tls;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Read, Write as _};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rquickjs::function::Rest;
use rquickjs::{Ctx, FromJs, Function, Object, Promise, Result, TypedArray, Value};
use serde_json::{Value as Json, json};
use vaeljs_node_core::net::{
    ServerAddressInfo, SocketAddressInfo, ip_in_range, ip_in_subnet, is_ip, parse_ip,
};

use crate::native::with_uint8_array_bytes_non_shared;
use crate::reactor::{
    ByteReservation, CompletionQueue, HostReactor, JsOutcome, MAX_COMPLETION_QUEUE_BYTES,
    MAX_IN_FLIGHT_OPS, OpId,
};

/// Per-isolate socket cap, sized from the process fd limit in node-core.
fn max_open_sockets() -> usize {
    vaeljs_node_core::net::max_open_sockets()
}

/// Per-isolate listener cap, sized from the process fd limit in node-core.
fn max_open_servers() -> usize {
    vaeljs_node_core::net::max_open_servers()
}
const MAX_DNS: usize = 64;
const MAX_COMMANDS: usize = 1024;
const MAX_WORK: usize = 64;
const MAX_LISTENER_HANDSHAKES: usize = 16;
const QUANTUM: usize = 64 * 1024;
const MAX_WRITE: usize = 16 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(2);
const DIAL_TIMEOUT: Duration = Duration::from_secs(30);
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

type Id = u32;
pub(crate) type NetResult<T> = std::result::Result<T, NetError>;

#[derive(Clone, Copy, Debug)]
pub(crate) struct NetError(pub(crate) &'static str, pub(crate) &'static str);

const CLOSED: NetError = NetError("ERR_STREAM_DESTROYED", "Network handle is closed");
const BUSY: NetError = NetError("EBUSY", "Network operation or queue is busy");
const FULL: NetError = NetError("EMFILE", "Network handle limit reached");
const INVALID: NetError = NetError("ERR_INVALID_ARG_VALUE", "Invalid network argument");
const UNSUPPORTED: NetError = NetError("ERR_NOT_IMPLEMENTED", "Network option is not supported");
#[cfg(not(unix))]
const UNSUPPORTED_PLATFORM: NetError =
    NetError("ENOTSUP", "Unix sockets are not supported on this platform");
const NOT_FOUND: NetError = NetError("ENOTFOUND", "Name or address family not found");
const TIMEOUT: NetError = NetError("ETIMEDOUT", "Network operation timed out");
const BUDGET: NetError = NetError("ENOBUFS", "Network byte budget exhausted");

impl NetError {
    fn io(error: io::Error) -> Self {
        // Descriptor exhaustion must stay distinguishable from generic EIO so
        // accept loops rearm instead of exiting permanently.
        match error.raw_os_error() {
            #[cfg(unix)]
            Some(24) => return Self("EMFILE", "Too many open files"),
            #[cfg(unix)]
            Some(23) => return Self("ENFILE", "File table overflow"),
            #[cfg(windows)]
            Some(10024) => return Self("EMFILE", "Too many open files"),
            #[cfg(windows)]
            Some(10023) => return Self("ENFILE", "File table overflow"),
            _ => {}
        }
        use io::ErrorKind as K;
        match error.kind() {
            K::ConnectionRefused => Self("ECONNREFUSED", "Connection refused"),
            K::ConnectionReset | K::UnexpectedEof => Self("ECONNRESET", "Connection reset"),
            K::ConnectionAborted => Self("ECONNABORTED", "Connection aborted"),
            K::AddrInUse => Self("EADDRINUSE", "Address already in use"),
            K::AddrNotAvailable => Self("EADDRNOTAVAIL", "Address is unavailable"),
            K::NotFound => Self("ENOENT", "No such file or directory"),
            K::BrokenPipe | K::NotConnected => Self("EPIPE", "Socket is not writable"),
            K::PermissionDenied => Self("EACCES", "Network access denied"),
            K::TimedOut => TIMEOUT,
            _ => Self("EIO", "Network I/O failed"),
        }
    }

    fn throw(self, ctx: &Ctx<'_>) -> rquickjs::Error {
        crate::node_compat::throw_with_code(ctx, None, Some(self.0), self.1)
    }
}

enum Output {
    Null,
    Void,
    Number(u32),
    Bytes(Vec<u8>, ByteReservation),
    Dns(Json, ByteReservation),
    /// Handshake failure carrying the peer endpoint for `tlsClientError`.
    PeerError(NetError, String, u16),
}

fn finish(queue: &CompletionQueue, op: OpId, result: NetResult<Output>) {
    // NDGRAM-05 (shared with DNS): never drop a terminal completion on
    // budget pressure. The success payload was already accounted by its
    // byte reservation where applicable, so a forced 0-byte fallback
    // rejection is budget-safe and guarantees the promise settles.
    let fallback = match &result {
        Err(error) => *error,
        Ok(Output::PeerError(error, _, _)) => *error,
        Ok(_) => NetError("ENOBUFS", "Network completion queue is full"),
    };
    let pushed = queue.try_push_resolve(
        op,
        0,
        Box::new(move |ctx| {
            let value = match result {
                Ok(Output::Null) => Value::new_null(ctx.clone()),
                Ok(Output::Void) => Value::new_undefined(ctx.clone()),
                Ok(Output::Number(n)) => rquickjs::IntoJs::into_js(n, ctx)?,
                Ok(Output::Bytes(bytes, _permit)) => {
                    TypedArray::<u8>::new(ctx.clone(), bytes)?.into_value()
                }
                Ok(Output::Dns(json, _permit)) => {
                    // Null-proto `{ rows }` envelope (mirrors the V8
                    // `DnsRows` wrapper): the host promise must never
                    // resolve to a bare Array, whose inherited
                    // `Object.prototype.then` a guest could pollute.
                    let parsed = ctx.json_parse(json.to_string())?;
                    let envelope = crate::native::new_null_proto_object(ctx)?;
                    envelope.set("rows", parsed)?;
                    envelope.into_value()
                }
                Ok(Output::PeerError(error, remote, port)) => {
                    let _ = error.throw(ctx);
                    let caught = ctx.catch();
                    if let Some(obj) = caught.as_object() {
                        let _ = obj.set("remoteAddress", remote);
                        let _ = obj.set("remotePort", port);
                    }
                    return Ok(JsOutcome::Reject(caught));
                }
                Err(error) => {
                    error.throw(ctx);
                    return Ok(JsOutcome::Reject(ctx.catch()));
                }
            };
            Ok(JsOutcome::Resolve(value))
        }),
    );
    if !pushed {
        queue.push_resolve_forced(
            op,
            Box::new(move |ctx| {
                fallback.throw(ctx);
                Ok(JsOutcome::Reject(ctx.catch()))
            }),
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Tcp,
    Tls,
}

#[derive(Default)]
struct Slot {
    snapshot: Option<Arc<Snapshot>>,
    closed: bool,
    unref: bool,
    parked: Option<OpId>,
    writes: usize,
    ending: bool,
    transferring: bool,
    no_delay: Option<bool>,
    keep_alive: Option<(bool, u64)>,
    reset: bool,
    cancel_token: Option<u32>,
    #[cfg(unix)]
    unix_unlink: Option<(String, Option<(u64, u64)>)>,
}

#[cfg(unix)]
impl Slot {
    /// Single-owner transfer of the unix-socket unlink duty: the caller
    /// that `take`s under `control.lock()` is the only one that ever
    /// receives `(path, inode)` and may unlink; every later teardown or
    /// shutdown caller observes `None`.
    fn take_unix_unlink(&mut self) -> Option<(String, Option<(u64, u64)>)> {
        self.unix_unlink.take()
    }
}

#[derive(Default)]
struct Snapshot {
    #[allow(clippy::struct_field_names)]
    address: Json,
    alpn: Option<String>,
    protocol: Option<&'static str>,
    peer: Option<Json>,
    authorized: bool,
    authorization_error: Option<String>,
    cipher: Option<String>,
    cipher_standard: Option<String>,
    resumed: bool,
    session_token: Vec<u8>,
    servername: Option<String>,
    ephemeral: Option<String>,
    peer_chain: Option<Json>,
    own_cert: Option<Json>,
}

struct Meta {
    kind: Kind,
    slot: Slot,
}

#[derive(Default)]
struct State {
    stopped: bool,
    notified: bool,
    sockets: HashMap<Id, Meta>,
    listeners: HashMap<Id, Meta>,
    pending_dns: usize,
    accepting: usize,
    commands: VecDeque<(OpId, Cmd)>,
    adoptions: VecDeque<(Id, Socket)>,
    jobs: VecDeque<(OpId, Job)>,
    /// NDNS-11: pure DNS lookups run on a dedicated worker so a blocked
    /// `getaddrinfo` cannot pin both dial workers (and every TCP connect
    /// queued behind them).
    dns_jobs: VecDeque<(OpId, Job)>,
    /// NDNS-04: JS cancel token -> wire-query op id.
    dns_tokens: HashMap<u32, OpId>,
    /// NDNS-04: wire queries the JS Resolver has cancelled.
    dns_cancelled: HashSet<OpId>,
    live_jobs: HashSet<OpId>,
    results: VecDeque<(OpId, JobResult)>,
}

/// Bounded TLS client-config cache (H5): FIFO eviction at 64 entries.
pub(crate) struct TlsClientCache {
    map: HashMap<String, Arc<tls::Client>>,
    order: VecDeque<String>,
}

pub(crate) struct Control {
    state: Mutex<State>,
    wake: Condvar,
    workers: Condvar,
    ids: Arc<AtomicU32>,
    queue: Arc<CompletionQueue>,
    cap: usize,
    tls_clients: Mutex<TlsClientCache>,
    /// Session stores keyed by issued `getSession()` token (REV-3).
    tls_sessions: Mutex<HashMap<Vec<u8>, Arc<rustls::client::ClientSessionMemoryCache>>>,
    /// In-flight dial helper threads, capped (H3).
    dial_threads: Arc<std::sync::atomic::AtomicU32>,
}

impl Control {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notify(&self, state: &mut State) {
        state.notified = true;
        self.wake.notify_one();
    }

    fn stop(&self) {
        self.lock().stopped = true;
        self.wake.notify_one();
        self.workers.notify_all();
    }

    fn id(&self) -> NetResult<Id> {
        self.ids
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| FULL)
    }

    fn reserve(&self, bytes: usize) -> NetResult<ByteReservation> {
        self.queue
            .reserve_bytes_with_cap(bytes, self.cap)
            .map_err(|_| BUDGET)
    }

    fn finish(&self, op: OpId, result: NetResult<Output>) {
        finish(&self.queue, op, result);
    }
}

pub(super) struct NetRuntime {
    shared: Arc<Control>,
    joins: RefCell<Vec<JoinHandle<()>>>,
    hook: u64,
}

impl NetRuntime {
    fn start(queue: Arc<CompletionQueue>, ids: Arc<AtomicU32>, cap: usize) -> NetResult<Rc<Self>> {
        let shared = Arc::new(Control {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            workers: Condvar::new(),
            ids,
            queue,
            cap,
            tls_clients: Mutex::new(TlsClientCache {
                map: HashMap::new(),
                order: VecDeque::new(),
            }),
            tls_sessions: Mutex::new(HashMap::new()),
            dial_threads: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        });
        let weak = Arc::downgrade(&shared);
        let hook = shared
            .queue
            .register_cancel_hook(Arc::new(move || {
                if let Some(shared) = weak.upgrade() {
                    shared.stop();
                }
            }))
            .ok_or(CLOSED)?;
        let runtime = Rc::new(Self {
            shared,
            joins: RefCell::new(Vec::new()),
            hook,
        });
        for (name, dns_only) in [("lite-net-dial", false), ("lite-net-dial", false)] {
            let shared = runtime.shared.clone();
            let thread = thread::Builder::new()
                .name(name.into())
                .spawn(move || work(shared, dns_only))
                .map_err(NetError::io)?;
            runtime.joins.borrow_mut().push(thread);
        }
        // NDNS-11: dedicated DNS lookup worker (detached at shutdown if
        // still blocked in the OS resolver, like the dial workers).
        let shared = runtime.shared.clone();
        let thread = thread::Builder::new()
            .name("lite-net-dns".into())
            .spawn(move || work(shared, true))
            .map_err(NetError::io)?;
        runtime.joins.borrow_mut().push(thread);
        let shared = runtime.shared.clone();
        let thread = thread::Builder::new()
            .name("lite-net-driver".into())
            .spawn(move || drive(shared))
            .map_err(NetError::io)?;
        runtime.joins.borrow_mut().push(thread);
        Ok(runtime)
    }

    pub(super) fn shutdown(&self) {
        self.shared.stop();
        self.shared.queue.unregister_cancel_hook(self.hook);
        let threads = self.joins.take();
        for thread in threads {
            // Best-effort join with a deadline (NNET-07): a dial worker may
            // be parked in blocking DNS/connect for seconds. Detach instead
            // of stalling the JS thread; it observes `stopped` and exits.
            let deadline = Instant::now() + Duration::from_millis(250);
            while !thread.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
        // Drop queued configs, byte permits, and any late dial results before
        // the reactor clears completion roots.
        let dropped = {
            let mut state = self.shared.lock();
            std::mem::replace(
                &mut *state,
                State {
                    stopped: true,
                    ..State::default()
                },
            )
        };
        drop(dropped);
    }
}

impl Drop for NetRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

type Reactor = Rc<RefCell<HostReactor>>;

fn runtime(reactor: &Reactor, cap: usize) -> NetResult<Rc<NetRuntime>> {
    let (queue, ids) = {
        let reactor = reactor.borrow();
        if !reactor.allow_host_workers() {
            return Err(NetError("EACCES", "Host networking is disabled"));
        }
        if let Some(net) = &reactor.net {
            return Ok(net.clone());
        }
        (reactor.completions_handle(), reactor.net_ids.clone())
    };
    let net = NetRuntime::start(queue, ids, cap)?;
    reactor.borrow_mut().net = Some(net.clone());
    Ok(net)
}

fn reject<'js>(ctx: &Ctx<'js>, err: rquickjs::Error) -> Result<Promise<'js>> {
    let reason = if matches!(err, rquickjs::Error::Exception) {
        ctx.catch()
    } else {
        INVALID.throw(ctx);
        ctx.catch()
    };
    let (promise, _, reject) = Promise::new(ctx)?;
    reject.call::<_, ()>((reason,))?;
    Ok(promise)
}

enum ListenAddr {
    Tcp(SocketAddr),
    #[cfg(unix)]
    Unix(String),
}

enum Cmd {
    Connect {
        id: Id,
        host: String,
        port: u16,
        family: u8,
        tls: Option<tls::Client>,
        cancel_token: Option<u32>,
        auto_select: bool,
        attempt_timeout_ms: u32,
        local: Option<SocketAddr>,
    },
    #[cfg(unix)]
    UnixConnect {
        id: Id,
        path: String,
        cancel_token: Option<u32>,
    },
    Listen {
        id: Id,
        addr: ListenAddr,
        backlog: u32,
        ipv6_only: Option<bool>,
        readable_all: bool,
        writable_all: bool,
        tls: Option<tls::Server>,
    },
    Upgrade {
        old: Id,
        id: Id,
        tls: tls::Client,
    },
    Read(Id, Kind),
    Write(Id, Kind, Vec<u8>, ByteReservation),
    End(Id, Kind),
    Accept(Id, Kind),
    Resolve(Job, ByteReservation),
    Query(dns::Request, ByteReservation),
}

impl Cmd {
    /// Called after allocating the Promise and before publishing the command.
    /// Nothing on this path runs guest code.
    fn admit(&self, state: &mut State, op: OpId) -> NetResult<bool> {
        fn slot(table: &mut HashMap<Id, Meta>, id: Id, kind: Kind) -> NetResult<&mut Slot> {
            table
                .get_mut(&id)
                .filter(|m| m.kind == kind && !m.slot.closed && m.slot.snapshot.is_some())
                .map(|m| &mut m.slot)
                .ok_or(CLOSED)
        }
        if state.stopped {
            return Err(CLOSED);
        }
        if state.commands.len() >= MAX_COMMANDS {
            return Err(BUSY);
        }
        let insert = |table: &mut HashMap<Id, Meta>, id, kind| {
            table.insert(
                id,
                Meta {
                    kind,
                    slot: Slot::default(),
                },
            );
        };
        let kind = |is_tls| if is_tls { Kind::Tls } else { Kind::Tcp };
        match self {
            Self::Connect {
                id,
                tls,
                cancel_token,
                ..
            } => {
                if state.sockets.len() + state.accepting >= max_open_sockets() {
                    return Err(FULL);
                }
                insert(&mut state.sockets, *id, kind(tls.is_some()));
                if let Some(meta) = state.sockets.get_mut(id) {
                    meta.slot.cancel_token = *cancel_token;
                }
            }
            #[cfg(unix)]
            Self::UnixConnect {
                id, cancel_token, ..
            } => {
                if state.sockets.len() + state.accepting >= max_open_sockets() {
                    return Err(FULL);
                }
                insert(&mut state.sockets, *id, Kind::Tcp);
                if let Some(meta) = state.sockets.get_mut(id) {
                    meta.slot.cancel_token = *cancel_token;
                }
            }
            Self::Listen { id, tls, .. } => {
                if state.listeners.len() >= max_open_servers() {
                    return Err(FULL);
                }
                insert(&mut state.listeners, *id, kind(tls.is_some()));
            }
            Self::Upgrade { old, .. } => {
                let slot = slot(&mut state.sockets, *old, Kind::Tcp)?;
                // A parked read is cancelled by the transfer itself (NTLS-23);
                // queued writes or a half-close are a genuine busy state.
                if slot.writes != 0 || slot.ending {
                    return Err(BUSY);
                }
                // Remove the plaintext capability before publishing work.
                slot.snapshot = None;
                slot.transferring = true;
            }
            Self::Resolve(..) => {
                if state.pending_dns >= MAX_DNS {
                    return Err(BUSY);
                }
                state.pending_dns += 1;
            }
            Self::Query(request, ..) => {
                if state.pending_dns >= MAX_DNS {
                    return Err(BUSY);
                }
                state.pending_dns += 1;
                // Register (token, op) synchronously at admission so a
                // same-tick `Resolver.cancel()` finds it.
                if let Some(token) = request.token() {
                    state.dns_tokens.insert(token, op);
                }
            }
            Self::Read(id, kind) | Self::Accept(id, kind) => {
                let table = if matches!(self, Self::Read(..)) {
                    &mut state.sockets
                } else {
                    &mut state.listeners
                };
                let slot = slot(table, *id, *kind)?;
                if slot.parked.is_some() {
                    return Err(BUSY);
                }
                slot.parked = Some(op);
                return Ok(slot.unref);
            }
            Self::Write(id, kind, ..) | Self::End(id, kind) => {
                let slot = slot(&mut state.sockets, *id, *kind)?;
                if slot.ending {
                    return Err(NetError("EPIPE", "Socket has ended"));
                }
                slot.writes += 1;
                slot.ending = matches!(self, Self::End(..));
            }
        }
        Ok(false)
    }
}

fn submit<'js>(ctx: &Ctx<'js>, r: &Reactor, n: &NetRuntime, cmd: Cmd) -> Result<Promise<'js>> {
    if r.borrow().pending_promises_len() >= MAX_IN_FLIGHT_OPS {
        return reject(ctx, BUSY.throw(ctx));
    }
    let created = r.borrow_mut().create_promise(ctx, false, None);
    let (op, promise) = match created {
        Ok(pair) => pair,
        Err(err) => return reject(ctx, err),
    };
    let admission = {
        let mut state = n.shared.lock();
        cmd.admit(&mut state, op).inspect(|_| {
            state.commands.push_back((op, cmd));
            n.shared.notify(&mut state);
        })
    };
    match admission {
        Ok(unref) => {
            if unref {
                r.borrow_mut().set_op_unref(op, true);
            }
            Ok(promise)
        }
        Err(error) => {
            r.borrow_mut().cancel_op(op);
            reject(ctx, error.throw(ctx))
        }
    }
}

enum Job {
    Connect {
        host: String,
        port: u16,
        family: u8,
        id: Id,
        auto_select: bool,
        attempt_timeout_ms: u32,
        local: Option<SocketAddr>,
    },
    #[cfg(unix)]
    UnixConnect(String),
    Lookup(String, u8, u32),
}

enum JobResult {
    Dialing,
    Dial(NetResult<(PlainStream, Vec<String>)>),
    Lookup(NetResult<Json>),
}

/// One blocking connect attempt (dial worker thread). `local` binds first.
fn connect_bound(
    addr: SocketAddr,
    local: Option<SocketAddr>,
    timeout_dur: Duration,
) -> NetResult<TcpStream> {
    match local {
        None => TcpStream::connect_timeout(&addr, timeout_dur).map_err(NetError::io),
        Some(local) => {
            if local.ip().is_ipv4() != addr.is_ipv4() {
                return Err(NetError(
                    "EADDRNOTAVAIL",
                    "Local address family does not match remote family",
                ));
            }
            vaeljs_node_core::net::connect_tcp_bound(local, addr, timeout_dur).map_err(NetError::io)
        }
    }
}

/// Maximum simultaneously running per-candidate dial helper threads (H3).
/// Beyond this, dials fail cleanly with `EMFILE` instead of spawning
/// unbounded OS threads (and `std::thread::spawn` panicking).
const MAX_CONCURRENT_DIAL_THREADS: u32 = 64;
const MAX_DIAL_ADDRESSES: usize = 16;
const MAX_CONCURRENT_ATTEMPTS: usize = 4;

struct DialThreadGuard(Arc<std::sync::atomic::AtomicU32>);

impl Drop for DialThreadGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Spawns a dial-attempt thread under the global cap, returning a clean
/// `EMFILE` error instead of panicking when the cap is reached (H3).
fn spawn_bounded_dial(
    counter: &Arc<std::sync::atomic::AtomicU32>,
    job: impl FnOnce() + Send + 'static,
) -> NetResult<std::thread::JoinHandle<()>> {
    let mut current = counter.load(Ordering::Acquire);
    loop {
        if current >= MAX_CONCURRENT_DIAL_THREADS {
            return Err(FULL);
        }
        match counter.compare_exchange_weak(
            current,
            current + 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => break,
            Err(observed) => current = observed,
        }
    }
    let guard_counter = counter.clone();
    match thread::Builder::new()
        .name("lite-dial-attempt".into())
        .spawn(move || {
            let _guard = DialThreadGuard(guard_counter);
            job();
        }) {
        Ok(handle) => Ok(handle),
        Err(error) => {
            counter.fetch_sub(1, Ordering::AcqRel);
            Err(NetError::io(error))
        }
    }
}

/// Dials resolved candidates, honoring Happy Eyeballs staggering when
/// `auto_select` is set and no local bind was requested. Attempted endpoints
/// are recorded in start order for `autoSelectFamilyAttemptedAddresses`.
/// Candidate count (16), concurrent attempts (4), and concurrent helper
/// threads (64, process-wide per runtime) are all bounded (H3).
fn dial_candidates(
    mut addrs: Vec<SocketAddr>,
    local: Option<SocketAddr>,
    auto_select: bool,
    attempt_timeout_ms: u32,
    cancelled: &dyn Fn() -> bool,
    dial_threads: &Arc<std::sync::atomic::AtomicU32>,
) -> NetResult<(PlainStream, Vec<String>)> {
    addrs.truncate(MAX_DIAL_ADDRESSES);
    let started_at = Instant::now();
    let format_addr = |addr: &SocketAddr| format!("{}:{}", addr.ip(), addr.port());
    if local.is_some() || !auto_select || addrs.len() <= 1 {
        // Sequential attempts run on a bounded spawned thread each so a
        // cancelled dial (destroy() during connect) abandons the blocking
        // connect immediately instead of occupying a dial worker for up
        // to 5s and starving every later connect behind the bounded job
        // queue. The thread count is capped process-wide (H3).
        let mut attempted = Vec::new();
        let mut last = NOT_FOUND;
        for addr in addrs {
            if cancelled() {
                return Err(CLOSED);
            }
            let remaining = DIAL_TIMEOUT.saturating_sub(started_at.elapsed());
            if remaining.is_zero() {
                return Err(TIMEOUT);
            }
            attempted.push(format_addr(&addr));
            let attempt_timeout = remaining.min(Duration::from_secs(5));
            let (tx, rx) = std::sync::mpsc::channel::<NetResult<TcpStream>>();
            spawn_bounded_dial(dial_threads, move || {
                let _ = tx.send(connect_bound(addr, local, attempt_timeout));
            })?;
            let attempt_deadline = Instant::now() + attempt_timeout;
            loop {
                if cancelled() {
                    return Err(CLOSED);
                }
                match rx.recv_timeout(Duration::from_millis(10)) {
                    Ok(Ok(stream)) => return Ok((PlainStream::Tcp(stream), attempted)),
                    Ok(Err(error)) => {
                        last = error;
                        break;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if Instant::now() >= attempt_deadline {
                            last = TIMEOUT;
                            break;
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        last = TIMEOUT;
                        break;
                    }
                }
            }
            if started_at.elapsed() >= DIAL_TIMEOUT {
                return Err(TIMEOUT);
            }
        }
        return Err(last);
    }
    let attempt_dur = Duration::from_millis(u64::from(attempt_timeout_ms.max(10)));
    let (tx, rx) = std::sync::mpsc::channel::<NetResult<TcpStream>>();
    let mut started: Vec<SocketAddr> = Vec::new();
    let mut received = 0usize;
    let mut last = NOT_FOUND;
    loop {
        if cancelled() {
            return Err(CLOSED);
        }
        let in_flight = started.len() - received;
        let due = started.len() < addrs.len()
            && in_flight < MAX_CONCURRENT_ATTEMPTS
            && (started.is_empty()
                || received == started.len()
                || started_at.elapsed() >= attempt_dur * started.len() as u32);
        if due {
            let addr = addrs[started.len()];
            started.push(addr);
            let attempt_tx = tx.clone();
            let remaining = DIAL_TIMEOUT.saturating_sub(started_at.elapsed());
            match spawn_bounded_dial(dial_threads, move || {
                let _ = attempt_tx.send(connect_bound(
                    addr,
                    None,
                    remaining.min(Duration::from_secs(5)),
                ));
            }) {
                Ok(_) => {}
                Err(error) => {
                    received += 1;
                    last = error;
                }
            }
            continue;
        }
        if received == started.len() && started.len() == addrs.len() {
            return Err(last);
        }
        if started_at.elapsed() >= DIAL_TIMEOUT {
            return Err(TIMEOUT);
        }
        let wait = Duration::from_millis(10);
        match rx.recv_timeout(wait) {
            Ok(Ok(stream)) => {
                let attempted = started.iter().map(format_addr).collect();
                return Ok((PlainStream::Tcp(stream), attempted));
            }
            Ok(Err(error)) => {
                received += 1;
                last = error;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(last),
        }
    }
}

fn work(control: Arc<Control>, dns_only: bool) {
    loop {
        let (op, job) = {
            let mut state = control.lock();
            loop {
                if state.stopped {
                    return;
                }
                let queued = if dns_only {
                    state.dns_jobs.pop_front()
                } else {
                    state.jobs.pop_front()
                };
                if let Some(job) = queued {
                    break job;
                }
                state = control
                    .workers
                    .wait(state)
                    .unwrap_or_else(|e| e.into_inner());
            }
        };
        let send = |result| {
            let mut state = control.lock();
            if !state.stopped && state.live_jobs.contains(&op) {
                state.results.push_back((op, result));
                control.notify(&mut state);
            }
        };
        let cancelled = || {
            let state = control.lock();
            state.stopped || !state.live_jobs.contains(&op)
        };
        let slot_closed = |id: Id| {
            let state = control.lock();
            state.sockets.get(&id).is_none_or(|m| m.slot.closed)
        };
        if cancelled() {
            continue;
        }
        let result = match job {
            Job::Connect {
                host,
                port,
                family,
                id,
                auto_select,
                attempt_timeout_ms,
                local,
            } => {
                let start = Instant::now();
                let cancelled_all = || cancelled() || slot_closed(id);
                let result = resolve(&host, port, family).and_then(|addrs| {
                    if start.elapsed() >= LOOKUP_TIMEOUT || cancelled_all() {
                        return Err(TIMEOUT);
                    }
                    send(JobResult::Dialing);
                    dial_candidates(
                        addrs,
                        local,
                        auto_select,
                        attempt_timeout_ms,
                        &cancelled_all,
                        &control.dial_threads,
                    )
                });
                JobResult::Dial(result)
            }
            #[cfg(unix)]
            Job::UnixConnect(path) => JobResult::Dial(
                std::os::unix::net::UnixStream::connect(&path)
                    .map(|stream| (PlainStream::Unix(stream), Vec::new()))
                    .map_err(NetError::io),
            ),
            Job::Lookup(host, family, hints) => JobResult::Lookup(
                // Family/hints filtering happens in `lookup_rows` so
                // V4MAPPED synthesis still sees IPv4 results.
                resolve(&host, 0, 0).map(|addrs| dns::lookup_rows(addrs, family, hints)),
            ),
        };
        send(result);
    }
}

fn resolve(host: &str, port: u16, family: u8) -> NetResult<Vec<SocketAddr>> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return if family == 0 || (family == 4) == ip.is_ipv4() {
            Ok(vec![SocketAddr::new(ip, port)])
        } else {
            Err(NOT_FOUND)
        };
    }
    let mut results = Vec::new();
    for addr in (host, port).to_socket_addrs().map_err(|_| NOT_FOUND)? {
        if (family == 0 || (family == 4) == addr.is_ipv4()) && !results.contains(&addr) {
            results.push(addr);
            if results.len() == 64 {
                break;
            }
        }
    }
    if results.is_empty() {
        Err(NOT_FOUND)
    } else {
        Ok(results)
    }
}

struct PendingJob {
    submitted: Instant,
    deadline: Instant,
    kind: PendingKind,
}

enum PendingKind {
    Connect(Id, Option<(tls::Client, String)>),
    Lookup(ByteReservation),
}

struct Tables {
    sockets: HashMap<Id, Socket>,
    listeners: HashMap<Id, Listener>,
    dns: HashMap<OpId, dns::Query>,
    jobs: HashMap<OpId, PendingJob>,
}

/// Plain (non-TLS) transport owned by the driver: TCP or, on Unix, a
/// Unix-domain stream. TLS never runs over the Unix variant (the JS layer
/// rejects `path` for `node:tls` explicitly).
enum PlainStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
}

impl PlainStream {
    fn set_nonblocking(&self) -> NetResult<()> {
        match self {
            Self::Tcp(stream) => stream.set_nonblocking(true).map_err(NetError::io),
            #[cfg(unix)]
            Self::Unix(stream) => stream.set_nonblocking(true).map_err(NetError::io),
        }
    }
    fn local_addr(&self) -> Option<SocketAddr> {
        match self {
            Self::Tcp(stream) => stream.local_addr().ok(),
            #[cfg(unix)]
            Self::Unix(_) => None,
        }
    }
    fn peer_addr(&self) -> Option<SocketAddr> {
        match self {
            Self::Tcp(stream) => stream.peer_addr().ok(),
            #[cfg(unix)]
            Self::Unix(_) => None,
        }
    }
    fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        match self {
            Self::Tcp(stream) => stream.shutdown(how),
            #[cfg(unix)]
            Self::Unix(stream) => stream.shutdown(how),
        }
    }
    fn set_nodelay(&self, nodelay: bool) -> NetResult<()> {
        match self {
            Self::Tcp(stream) => stream.set_nodelay(nodelay).map_err(NetError::io),
            #[cfg(unix)]
            Self::Unix(_) => Ok(()),
        }
    }
    fn as_tcp(&self) -> Option<&TcpStream> {
        match self {
            Self::Tcp(stream) => Some(stream),
            #[cfg(unix)]
            Self::Unix(_) => None,
        }
    }
    fn read_into(&self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => (&*stream).read(buf),
            #[cfg(unix)]
            Self::Unix(stream) => (&*stream).read(buf),
        }
    }
    fn write_into(&self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => (&*stream).write(buf),
            #[cfg(unix)]
            Self::Unix(stream) => (&*stream).write(buf),
        }
    }
}

enum ListenerStream {
    Tcp(TcpListener),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixListener),
}

impl ListenerStream {
    fn set_nonblocking(&self) -> NetResult<()> {
        match self {
            Self::Tcp(stream) => stream.set_nonblocking(true).map_err(NetError::io),
            #[cfg(unix)]
            Self::Unix(stream) => stream.set_nonblocking(true).map_err(NetError::io),
        }
    }
    fn accept(&self) -> io::Result<PlainStream> {
        match self {
            Self::Tcp(stream) => stream
                .accept()
                .map(|(accepted, _)| PlainStream::Tcp(accepted)),
            #[cfg(unix)]
            Self::Unix(stream) => stream
                .accept()
                .map(|(accepted, _)| PlainStream::Unix(accepted)),
        }
    }
}

struct Listener {
    stream: ListenerStream,
    config: Option<tls::Server>,
    accept: Option<OpId>,
    handshakes: Vec<Id>,
    ready: VecDeque<Id>,
    // No `unix` path/inode here: single ownership lives in
    // `Slot.unix_unlink` (see `Slot::take_unix_unlink`).
}

struct Handshake {
    target: HandshakeTarget,
    deadline: Instant,
}

enum HandshakeTarget {
    Connect(OpId),
    Accept(Id),
}

enum Write {
    Data(OpId, Vec<u8>, usize, ByteReservation),
    End(OpId, bool),
}

struct Socket {
    stream: PlainStream,
    tls: Option<rustls::Connection>,
    client_auth: Option<Arc<tls::ClientAuthContext>>,
    client_name: Option<rustls::pki_types::ServerName<'static>>,
    server_auth: Option<Arc<tls::ServerAuthContext>>,
    session_store: Option<Arc<rustls::client::ClientSessionMemoryCache>>,
    own_cert_der: Option<Vec<u8>>,
    _tls_bytes: Option<ByteReservation>,
    _tls_config_bytes: Option<Arc<Vec<ByteReservation>>>,
    read: Option<OpId>,
    received_eof: bool,
    writes: VecDeque<Write>,
    handshake: Option<Handshake>,
    no_delay: Option<bool>,
    keep_alive_applied: Option<(bool, u64)>,
    reset_applied: bool,
    attempted: Vec<String>,
    /// REV-1: unique 32-byte CSPRNG opaque session token generated once
    /// per secure socket (never derived from public handshake metadata).
    session_token: Vec<u8>,
}

impl Socket {
    #[allow(dead_code)] // exercised by the in-file driver tests
    fn new(tcp: TcpStream) -> NetResult<Self> {
        Self::from_plain(PlainStream::Tcp(tcp))
    }

    fn from_plain(stream: PlainStream) -> NetResult<Self> {
        stream.set_nonblocking()?;
        Ok(Self {
            stream,
            tls: None,
            client_auth: None,
            client_name: None,
            server_auth: None,
            session_store: None,
            own_cert_der: None,
            _tls_bytes: None,
            _tls_config_bytes: None,
            read: None,
            received_eof: false,
            writes: VecDeque::new(),
            handshake: None,
            no_delay: None,
            keep_alive_applied: None,
            reset_applied: false,
            attempted: Vec::new(),
            session_token: Vec::new(),
        })
    }

    fn secure(
        &mut self,
        control: &Control,
        target: HandshakeTarget,
        side: tls::Side<'_>,
    ) -> NetResult<()> {
        let client_auth = side.client_auth();
        let server_auth = side.server_auth();
        let session_store = side.client_session_store();
        let own_cert_der = side.own_leaf_der();
        let permit = control.reserve(tls::CONNECTION_BYTES)?;
        let Some(tcp) = self.stream.as_tcp() else {
            return Err(CLOSED);
        };
        let client_name = side.client_name(tcp)?;
        // REV-1: unique CSPRNG token per secure socket.
        let session_token = vaeljs_std::crypto::envelope::random_bytes(32)
            .map_err(|_| NetError("EIO", "CSPRNG unavailable for TLS session token"))?;
        let (mut conn, config_permit) = side.connection(tcp)?;
        conn.set_buffer_limit(Some(QUANTUM));
        self.tls = Some(conn);
        self.client_auth = client_auth;
        self.client_name = client_name;
        self.server_auth = server_auth;
        self.session_store = session_store;
        self.own_cert_der = own_cert_der;
        self.session_token = session_token;
        self._tls_bytes = Some(permit);
        self._tls_config_bytes = Some(config_permit);
        self.handshake = Some(Handshake {
            target,
            deadline: Instant::now() + DIAL_TIMEOUT,
        });
        Ok(())
    }

    fn abort(mut self, control: &Control, error: NetError) -> Option<Handshake> {
        let _ = self.stream.shutdown(Shutdown::Both);
        if let Some(op) = self.read {
            control.finish(op, Err(error));
        }
        for write in self.writes {
            match write {
                Write::Data(op, _, _, _) | Write::End(op, _) => control.finish(op, Err(error)),
            }
        }
        self.handshake.take()
    }

    fn snapshot(&self) -> Snapshot {
        let mut snapshot = Snapshot {
            address: json!(
                SocketAddressInfo::new(self.stream.local_addr(), self.stream.peer_addr())
                    .with_attempted_addresses(self.attempted.clone())
            ),
            ..Snapshot::default()
        };
        if let Some(conn) = &self.tls {
            snapshot.alpn = conn
                .alpn_protocol()
                .map(|b| String::from_utf8_lossy(b).into_owned());
            snapshot.protocol = match conn.protocol_version() {
                Some(rustls::ProtocolVersion::TLSv1_2) => Some("TLSv1.2"),
                Some(rustls::ProtocolVersion::TLSv1_3) => Some("TLSv1.3"),
                _ => None,
            };
            if let Some(chain) = conn.peer_certificates() {
                let chain_json: Vec<Json> = chain
                    .iter()
                    .map(|cert| vaeljs_node_core::net::extract_peer_cert_metadata(cert.as_ref()))
                    .collect();
                snapshot.peer = chain_json.first().cloned();
                snapshot.peer_chain = Some(json!(chain_json));
            }
            if let Some(own) = &self.own_cert_der {
                snapshot.own_cert = Some(vaeljs_node_core::net::extract_peer_cert_metadata(own));
            }
            if let Some(suite) = conn.negotiated_cipher_suite() {
                let iana = tls::cipher_suite_name(&suite);
                snapshot.cipher = Some(tls::openssl_cipher_name(&iana));
                snapshot.cipher_standard = Some(iana);
            }
            snapshot.resumed = conn.handshake_kind() == Some(rustls::HandshakeKind::Resumed);
            snapshot.ephemeral = conn
                .negotiated_key_exchange_group()
                .map(|group| format!("{:?}", group.name()));
            // C1: `authorized` is re-derived from `conn.peer_certificates()`
            // on every snapshot — strict handshakes imply verification
            // succeeded; permissive ones re-run the captured inner
            // verifier. No shared outcome map exists to race or leak.
            match conn {
                rustls::Connection::Server(server_conn) => {
                    snapshot.servername = server_conn.server_name().map(str::to_owned);
                    match self.server_auth.as_deref() {
                        Some(ctx) if !ctx.request_cert => {
                            snapshot.authorized = false;
                            snapshot.authorization_error = None;
                        }
                        Some(ctx) if ctx.permissive_accept_any => {
                            if conn.is_handshaking() {
                                snapshot.authorized = false;
                            } else {
                                match (ctx.verifier.as_ref(), conn.peer_certificates()) {
                                    (_, None) => {
                                        snapshot.authorized = false;
                                        snapshot.authorization_error = None;
                                    }
                                    (Some(verifier), Some(chain)) => match chain.split_first() {
                                        None => {
                                            snapshot.authorized = false;
                                            snapshot.authorization_error = None;
                                        }
                                        Some((leaf, intermediates)) => match verifier
                                            .verify_client_cert(
                                                leaf,
                                                intermediates,
                                                rustls::pki_types::UnixTime::now(),
                                            ) {
                                            Ok(_) => snapshot.authorized = true,
                                            Err(err) => {
                                                snapshot.authorized = false;
                                                snapshot.authorization_error = Some(
                                                    tls::authorization_error_code(&err).to_owned(),
                                                );
                                            }
                                        },
                                    },
                                    (None, Some(_)) => {
                                        // Fail closed: no verifier retained,
                                        // so a presented cert can never be
                                        // reported authorized (C1-R2).
                                        snapshot.authorized = false;
                                        snapshot.authorization_error =
                                            Some("ERR_TLS_CERT_INVALID".to_owned());
                                    }
                                }
                            }
                        }
                        Some(_) => {
                            // Strict (or CA-configured permissive) handshake:
                            // completion implies a presented cert verified.
                            snapshot.authorized = !conn.is_handshaking() && snapshot.peer.is_some();
                        }
                        None => {
                            // C1-R2: fail closed. A server socket without
                            // an auth context must never report a presented
                            // peer cert as authorized without re-verification.
                            snapshot.authorized = false;
                            snapshot.authorization_error = snapshot
                                .peer
                                .as_ref()
                                .map(|_| "ERR_TLS_CERT_INVALID".to_owned());
                        }
                    }
                }
                rustls::Connection::Client(_) => match self.client_auth.as_deref() {
                    Some(ctx) if ctx.reject_unauthorized => {
                        snapshot.authorized = !conn.is_handshaking() && snapshot.peer.is_some();
                    }
                    Some(ctx) => {
                        if conn.is_handshaking() {
                            snapshot.authorized = false;
                        } else {
                            match (
                                ctx.verifier.as_ref(),
                                self.client_name.as_ref(),
                                conn.peer_certificates(),
                            ) {
                                (_, _, None) => {
                                    snapshot.authorized = false;
                                    snapshot.authorization_error = None;
                                }
                                (verifier, Some(name), Some(chain)) => match chain.split_first() {
                                    None => {
                                        snapshot.authorized = false;
                                        snapshot.authorization_error = None;
                                    }
                                    Some((leaf, intermediates)) => match verifier
                                        .verify_server_cert(
                                            leaf,
                                            intermediates,
                                            name,
                                            &[],
                                            rustls::pki_types::UnixTime::now(),
                                        ) {
                                        Ok(_) => snapshot.authorized = true,
                                        Err(err)
                                            if ctx.skip_name_check
                                                && tls::is_name_mismatch(&err) =>
                                        {
                                            snapshot.authorized = true;
                                        }
                                        Err(err) => {
                                            snapshot.authorized = false;
                                            snapshot.authorization_error = Some(
                                                tls::authorization_error_code(&err).to_owned(),
                                            );
                                        }
                                    },
                                },
                                _ => {
                                    snapshot.authorized = false;
                                    snapshot.authorization_error = None;
                                }
                            }
                        }
                    }
                    None => {}
                },
            }
            // REV-1: stable per-socket CSPRNG token generated in
            // `secure()`/`adopt_http1()`, never derived from metadata.
            snapshot.session_token = self.session_token.clone();
        }
        snapshot
    }
}

/// Retry interrupted syscalls; a nonblocking descriptor is never waited on
/// from inside the driver. TLS writes also use this adaptor's 64 KiB budget.
fn ready<T>(mut f: impl FnMut() -> io::Result<T>) -> NetResult<Option<T>> {
    loop {
        match f() {
            Ok(value) => return Ok(Some(value)),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) => return Err(NetError::io(e)),
        }
    }
}

struct LimitedWriter<'a>(&'a PlainStream, usize);

impl io::Write for LimitedWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.1 == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let n = self.0.write_into(&buf[..buf.len().min(self.1)])?;
        self.1 -= n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn pump_tls(
    conn: &mut rustls::Connection,
    stream: &PlainStream,
    writer: &mut LimitedWriter<'_>,
    read: bool,
) -> NetResult<()> {
    if conn.wants_write() && ready(|| conn.write_tls(writer))? == Some(0) {
        return Err(NetError("EPIPE", "TLS socket is not writable"));
    }
    if read && conn.wants_read() {
        let Some(tcp) = stream.as_tcp() else {
            return Err(CLOSED);
        };
        let mut reader = tcp.take(QUANTUM as u64);
        if let Some(n) = ready(|| conn.read_tls(&mut reader))? {
            if n == 0 && conn.is_handshaking() {
                return Err(NetError(
                    "ERR_TLS_HANDSHAKE_FAILED",
                    "TLS handshake ended early",
                ));
            }
            if let Err(error) = conn.process_new_packets() {
                // Send a fatal alert when the descriptor can take it without
                // blocking; preserve the original verification failure.
                let _ = conn.write_tls(writer);
                return Err(tls::protocol_error(error));
            }
        }
    }
    Ok(())
}

impl Socket {
    fn poll(&mut self, id: Id, control: &Control) -> NetResult<bool> {
        let Some((closed, no_delay, transferring, keep_alive, reset)) =
            control.lock().sockets.get(&id).map(|m| {
                (
                    m.slot.closed,
                    m.slot.no_delay,
                    m.slot.transferring,
                    m.slot.keep_alive,
                    m.slot.reset,
                )
            })
        else {
            return Err(CLOSED);
        };
        // L2: a pending reset must arm SO_LINGER even when the slot was
        // already marked closed (resetAndDestroy sets both); check it
        // before the closed early-exit below.
        if reset && !self.reset_applied {
            if let Some(tcp) = self.stream.as_tcp() {
                let _ = vaeljs_node_core::net::tcp_reset_linger(tcp);
            }
            self.reset_applied = true;
            return Err(NetError("ECONNRESET", "Connection reset by peer"));
        }
        if closed {
            return Err(CLOSED);
        }
        if transferring {
            return Ok(false);
        }
        if no_delay != self.no_delay {
            self.stream.set_nodelay(no_delay.unwrap_or(false))?;
            self.no_delay = no_delay;
        }
        if keep_alive != self.keep_alive_applied {
            if let Some((enable, delay_ms)) = keep_alive
                && let Some(tcp) = self.stream.as_tcp()
            {
                let _ = vaeljs_node_core::net::tcp_set_keepalive(tcp, enable, delay_ms);
            }
            self.keep_alive_applied = keep_alive;
        }
        let mut writer = LimitedWriter(&self.stream, QUANTUM);
        if let Some(conn) = &mut self.tls {
            // Outbound records (including close_notify) may remain after a
            // read, but never consume more network input without demand.
            pump_tls(
                conn,
                &self.stream,
                &mut writer,
                self.handshake.is_some() || self.read.is_some(),
            )?;
            if let Some(handshake) = &self.handshake {
                if !conn.is_handshaking() && !conn.wants_write() {
                    return Ok(false);
                }
                if Instant::now() >= handshake.deadline {
                    return Err(TIMEOUT);
                }
                return Ok(true);
            }
        }
        let read_limit = control.cap.min(QUANTUM);
        if let Some(op) = self.read
            && let Ok(permit) = control.reserve(read_limit)
        {
            // Under pressure leave the read parked without blocking writes.
            // The driver retries on its idle tick; only allocate for delivery
            // after reserving its full byte budget.
            let mut buf = [0_u8; QUANTUM];
            let buf = &mut buf[..read_limit];
            let n = match &mut self.tls {
                _ if self.received_eof => Some(0),
                Some(conn) => ready(|| conn.reader().read(buf))?,
                None => ready(|| self.stream.read_into(buf))?,
            };
            if let Some(n) = n {
                self.read = None;
                clear_parked(control, id, false);
                let out = if n == 0 {
                    self.received_eof = true;
                    Output::Null
                } else {
                    Output::Bytes(buf[..n].to_vec(), permit)
                };
                control.finish(op, Ok(out));
            }
        }
        let mut complete = None;
        if let Some(write) = self.writes.front_mut() {
            match write {
                Write::Data(op, bytes, offset, _permit) => {
                    if *offset < bytes.len() {
                        let slice = &bytes[*offset..bytes.len().min(*offset + QUANTUM)];
                        let n = match &mut self.tls {
                            // Do not enqueue additional plaintext behind an
                            // already backpressured TLS record.
                            Some(conn) if conn.wants_write() => None,
                            Some(conn) => ready(|| conn.writer().write(slice))?,
                            None => ready(|| writer.write(slice))?,
                        };
                        match n {
                            Some(0) => {
                                return Err(NetError("EPIPE", "Socket write made no progress"));
                            }
                            Some(n) => *offset += n,
                            None => {}
                        }
                    }
                    if *offset == bytes.len() && !self.tls.as_ref().is_some_and(|c| c.wants_write())
                    {
                        complete = Some((*op, Output::Number(bytes.len() as u32)));
                    }
                }
                Write::End(op, sent) => {
                    if let Some(conn) = &mut self.tls
                        && !*sent
                    {
                        conn.send_close_notify();
                        *sent = true;
                    }
                    if !self.tls.as_ref().is_some_and(|c| c.wants_write())
                        && ready(|| match self.stream.shutdown(Shutdown::Write) {
                            // Some kernels report ENOTCONN after exchanging
                            // both FINs. A clean peer EOF and a fully flushed
                            // write half are already the desired outcome.
                            Err(err)
                                if self.received_eof
                                    && err.kind() == io::ErrorKind::NotConnected =>
                            {
                                Ok(())
                            }
                            result => result,
                        })?
                        .is_some()
                    {
                        complete = Some((*op, Output::Void));
                    }
                }
            }
        }
        if let Some((op, value)) = complete {
            self.writes.pop_front();
            if let Some(meta) = control.lock().sockets.get_mut(&id) {
                meta.slot.writes -= 1;
            }
            control.finish(op, Ok(value));
        }
        Ok(self.read.is_some()
            || !self.writes.is_empty()
            || self.tls.as_ref().is_some_and(|c| c.wants_write()))
    }
}

fn clear_parked(control: &Control, id: Id, listener: bool) {
    let mut state = control.lock();
    let table = if listener {
        &mut state.listeners
    } else {
        &mut state.sockets
    };
    if let Some(meta) = table.get_mut(&id) {
        meta.slot.parked = None;
    }
}

fn publish(control: &Control, id: Id, snapshot: Snapshot) {
    if let Some(meta) = control.lock().sockets.get_mut(&id) {
        meta.slot.snapshot = Some(Arc::new(snapshot));
    }
}

impl Tables {
    fn command(&mut self, control: &Control, op: OpId, cmd: Cmd) {
        let result = match cmd {
            Cmd::Connect {
                id,
                host,
                port,
                family,
                tls,
                auto_select,
                attempt_timeout_ms,
                local,
                ..
            } => {
                let tls = tls.map(|tls| (tls, host.clone()));
                if self.job(
                    control,
                    op,
                    Job::Connect {
                        host,
                        port,
                        family,
                        id,
                        auto_select,
                        attempt_timeout_ms,
                        local,
                    },
                    PendingKind::Connect(id, tls),
                ) {
                    return;
                }
                control.lock().sockets.remove(&id);
                Err(BUSY)
            }
            #[cfg(unix)]
            Cmd::UnixConnect { id, path, .. } => {
                if self.job(
                    control,
                    op,
                    Job::UnixConnect(path),
                    PendingKind::Connect(id, None),
                ) {
                    return;
                }
                control.lock().sockets.remove(&id);
                Err(BUSY)
            }
            Cmd::Listen {
                id,
                addr,
                backlog,
                ipv6_only,
                readable_all,
                writable_all,
                tls,
            } => {
                // On non-unix targets the chmod-mode flags below are
                // unused (the `Unix` listen arm is cfg'd out).
                #[cfg(not(unix))]
                let _ = (readable_all, writable_all);
                let listening = (|| {
                    let (listener_stream, address, unix_info) = match addr {
                        ListenAddr::Tcp(socket_addr) => {
                            let bound = (|| {
                                let std_listener = vaeljs_node_core::net::bind_tcp_listener(
                                    socket_addr,
                                    backlog,
                                    ipv6_only,
                                )
                                .map_err(NetError::io)?;
                                std_listener.set_nonblocking(true).map_err(NetError::io)?;
                                let local = std_listener.local_addr().map_err(NetError::io)?;
                                Ok::<_, NetError>((std_listener, local))
                            })();
                            let (std_listener, local) = match bound {
                                Ok(pair) => pair,
                                Err(error) => {
                                    // JS default host `::` without an explicit
                                    // ipv6-only demand falls back to 0.0.0.0.
                                    if socket_addr.ip().is_ipv6()
                                        && socket_addr.ip().is_unspecified()
                                        && ipv6_only != Some(true)
                                    {
                                        let fallback =
                                            SocketAddr::from(([0, 0, 0, 0], socket_addr.port()));
                                        let std_listener =
                                            vaeljs_node_core::net::bind_tcp_listener(
                                                fallback, backlog, ipv6_only,
                                            )
                                            .map_err(NetError::io)?;
                                        std_listener.set_nonblocking(true).map_err(NetError::io)?;
                                        let local =
                                            std_listener.local_addr().map_err(NetError::io)?;
                                        (std_listener, local)
                                    } else {
                                        return Err(error);
                                    }
                                }
                            };
                            (
                                ListenerStream::Tcp(std_listener),
                                json!(ServerAddressInfo::from(local)),
                                // Turbofish: on non-unix targets the
                                // `Unix` arm below is cfg'd out, leaving
                                // this `None` without an inferred type.
                                None::<(String, Option<(u64, u64)>)>,
                            )
                        }
                        #[cfg(unix)]
                        ListenAddr::Unix(path) => {
                            let std_listener = std::os::unix::net::UnixListener::bind(&path)
                                .map_err(NetError::io)?;
                            // M1: inode via symlink_metadata (socket files
                            // only); chmod re-verifies it before the path.
                            let chmod_mode = if readable_all || writable_all {
                                let mut mode = 0o600;
                                if readable_all {
                                    mode |= 0o444;
                                }
                                if writable_all {
                                    mode |= 0o222;
                                }
                                Some(mode)
                            } else {
                                None
                            };
                            let inode = vaeljs_node_core::net::unix_socket_inode(&path);
                            if let Some(mode) = chmod_mode {
                                let _ = vaeljs_node_core::net::chmod_unix_socket_if_same(
                                    &path, mode, inode,
                                );
                            }
                            (
                                ListenerStream::Unix(std_listener),
                                json!(path),
                                Some((path, inode)),
                            )
                        }
                    };
                    #[cfg(not(unix))]
                    let _ = &unix_info;
                    let bind_result = (|| -> NetResult<()> {
                        listener_stream.set_nonblocking()?;
                        let mut state = control.lock();
                        let meta = state.listeners.get_mut(&id).ok_or(CLOSED)?;
                        meta.slot.snapshot = Some(Arc::new(Snapshot {
                            address,
                            ..Snapshot::default()
                        }));
                        #[cfg(unix)]
                        {
                            // Single owner: transferred into the slot
                            // under `control.lock()`; the local clone
                            // above only covers the bind-failure path.
                            meta.slot.unix_unlink = unix_info.clone();
                        }
                        Ok(())
                    })();
                    if let Err(error) = bind_result {
                        // M1: registration failed after bind — unlink the
                        // socket file we just created (inode-checked).
                        #[cfg(unix)]
                        if let Some((path, inode)) = &unix_info {
                            vaeljs_node_core::net::unlink_unix_socket_if_same(path, *inode);
                        }
                        return Err(error);
                    }
                    self.listeners.insert(
                        id,
                        Listener {
                            stream: listener_stream,
                            config: tls,
                            accept: None,
                            handshakes: Vec::new(),
                            ready: VecDeque::new(),
                        },
                    );
                    Ok(Output::Number(id))
                })();
                if listening.is_err() {
                    control.lock().listeners.remove(&id);
                }
                listening
            }
            Cmd::Upgrade { old, id, tls } => {
                // Release a parked plain read as *transferred* (not EOF): the
                // JS read loop recognizes the code and stops without closing
                // the base socket (NTLS-23, STARTTLS pattern).
                let parked_read = self
                    .sockets
                    .get_mut(&old)
                    .and_then(|socket| socket.read.take());
                if let Some(read_op) = parked_read {
                    clear_parked(control, old, false);
                    control.finish(
                        read_op,
                        Err(NetError(
                            "ERR_TLS_TRANSFERRED",
                            "Socket read transferred to TLS upgrade",
                        )),
                    );
                }
                {
                    let mut state = control.lock();
                    if let Some(mut meta) = state.sockets.remove(&old)
                        && !meta.slot.closed
                    {
                        meta.kind = Kind::Tls;
                        meta.slot.transferring = false;
                        state.sockets.insert(id, meta);
                    }
                }
                let upgraded = self
                    .sockets
                    .remove(&old)
                    .ok_or(CLOSED)
                    .and_then(|mut socket| {
                        if !control.lock().sockets.contains_key(&id) {
                            return Err(CLOSED);
                        }
                        socket.secure(
                            control,
                            HandshakeTarget::Connect(op),
                            tls::Side::Client(&tls, None),
                        )?;
                        self.sockets.insert(id, socket);
                        Ok(())
                    });
                if let Err(error) = upgraded {
                    control.lock().sockets.remove(&id);
                    Err(error)
                } else {
                    return;
                }
            }
            Cmd::Read(id, _) => {
                if let Some(socket) = self.sockets.get_mut(&id) {
                    socket.read = Some(op);
                    return;
                }
                Err(CLOSED)
            }
            Cmd::Write(id, _, bytes, permit) => {
                if let Some(socket) = self.sockets.get_mut(&id) {
                    socket.writes.push_back(Write::Data(op, bytes, 0, permit));
                    return;
                }
                Err(CLOSED)
            }
            Cmd::End(id, _) => {
                if let Some(socket) = self.sockets.get_mut(&id) {
                    socket.writes.push_back(Write::End(op, false));
                    return;
                }
                Err(CLOSED)
            }
            Cmd::Accept(id, _) => {
                if let Some(listener) = self.listeners.get_mut(&id) {
                    listener.accept = Some(op);
                    return;
                }
                Ok(Output::Null)
            }
            Cmd::Resolve(job, permit) => {
                if self.job(control, op, job, PendingKind::Lookup(permit)) {
                    return;
                }
                control.lock().pending_dns -= 1;
                Err(BUSY)
            }
            Cmd::Query(request, permit) => {
                let request_token = request.token();
                match dns::Query::start(request, permit) {
                    Ok(query) => {
                        // Admission already registered (token, op); re-check
                        // defensively in case cancellation landed between
                        // admission and the driver taking the command.
                        if let Some(token) = query.token() {
                            let mut state = control.lock();
                            state.dns_tokens.insert(token, op);
                        }
                        self.dns.insert(op, query);
                        return;
                    }
                    Err(error) => {
                        let mut state = control.lock();
                        if let Some(token) = request_token
                            && state.dns_tokens.get(&token) == Some(&op)
                        {
                            state.dns_tokens.remove(&token);
                        }
                        state.dns_cancelled.remove(&op);
                        state.pending_dns -= 1;
                        Err(error)
                    }
                }
            }
        };
        control.finish(op, result);
    }

    fn job(&mut self, control: &Control, op: OpId, job: Job, kind: PendingKind) -> bool {
        let mut state = control.lock();
        // NDNS-11: DNS lookups have their own bounded queue/worker, so
        // blocked resolvers cannot starve dials (and vice versa).
        let dns_only = matches!(job, Job::Lookup(..));
        let queued = if dns_only {
            state.dns_jobs.len()
        } else {
            state.jobs.len()
        };
        if state.stopped || queued >= MAX_WORK {
            return false;
        }
        let now = Instant::now();
        self.jobs.insert(
            op,
            PendingJob {
                submitted: now,
                deadline: now + LOOKUP_TIMEOUT,
                kind,
            },
        );
        if dns_only {
            state.dns_jobs.push_back((op, job));
        } else {
            state.jobs.push_back((op, job));
        }
        state.live_jobs.insert(op);
        // Both worker kinds wait on this condvar; wake all so the wakeup
        // cannot be consumed by a worker for the other queue.
        control.workers.notify_all();
        true
    }

    fn job_done(&mut self, control: &Control, op: OpId, result: JobResult) {
        let Some(job) = self.jobs.get_mut(&op) else {
            return;
        };
        if Instant::now() >= job.deadline {
            self.job_timeout(control, op);
            return;
        }
        if matches!(result, JobResult::Dialing) {
            job.deadline = job.submitted + DIAL_TIMEOUT;
            return;
        }
        let Some(job) = self.jobs.remove(&op) else {
            return;
        };
        control.lock().live_jobs.remove(&op);
        match (job.kind, result) {
            (PendingKind::Connect(id, tls), JobResult::Dial(result)) => {
                let result = result
                    .and_then(|(stream, attempted)| {
                        let mut socket = Socket::from_plain(stream)?;
                        socket.attempted = attempted;
                        Ok(socket)
                    })
                    .and_then(|mut socket| {
                        if let Some((tls, host)) = tls {
                            socket.secure(
                                control,
                                HandshakeTarget::Connect(op),
                                tls::Side::Client(&tls, Some(&host)),
                            )?;
                            self.sockets.insert(id, socket);
                            Ok(None)
                        } else {
                            publish(control, id, socket.snapshot());
                            self.sockets.insert(id, socket);
                            Ok(Some(Output::Number(id)))
                        }
                    });
                match result {
                    Ok(None) => {}
                    Ok(Some(value)) => control.finish(op, Ok(value)),
                    Err(error) => {
                        control.lock().sockets.remove(&id);
                        control.finish(op, Err(error));
                    }
                }
            }
            (PendingKind::Lookup(permit), JobResult::Lookup(result)) => {
                control.lock().pending_dns -= 1;
                control.finish(op, result.map(|value| Output::Dns(value, permit)));
            }
            _ => unreachable!("worker result matches its operation"),
        }
    }

    fn job_timeout(&mut self, control: &Control, op: OpId) {
        if let Some(job) = self.jobs.remove(&op) {
            // NDNS-16: DNS lookup timeouts report ETIMEOUT like
            // `dns.TIMEOUT`; dial timeouts keep ETIMEDOUT.
            let error = if matches!(job.kind, PendingKind::Lookup(_)) {
                NetError("ETIMEOUT", "DNS lookup timed out")
            } else {
                TIMEOUT
            };
            let mut state = control.lock();
            state.live_jobs.remove(&op);
            state.jobs.retain(|(queued, _)| *queued != op);
            state.dns_jobs.retain(|(queued, _)| *queued != op);
            match job.kind {
                PendingKind::Connect(id, _) => {
                    state.sockets.remove(&id);
                }
                PendingKind::Lookup(_) => state.pending_dns -= 1,
            }
            drop(state);
            control.finish(op, Err(error));
        }
    }

    fn poll_listener(&mut self, id: Id, control: &Control) -> bool {
        let Some(mut listener) = self.listeners.remove(&id) else {
            return false;
        };
        #[cfg(unix)]
        let mut unix_to_unlink: Option<(String, Option<(u64, u64)>)> = None;
        let closed = {
            #[allow(unused_mut)]
            let mut state = control.lock();
            let closed = state.listeners.get(&id).is_none_or(|m| m.slot.closed);
            #[cfg(unix)]
            if closed && let Some(meta) = state.listeners.get_mut(&id) {
                // Single-owner transfer under the lock; the guard is
                // dropped (below) before any filesystem I/O.
                unix_to_unlink = meta.slot.take_unix_unlink();
            }
            closed
        };
        if closed {
            #[cfg(unix)]
            if let Some((path, inode)) = unix_to_unlink {
                vaeljs_node_core::net::unlink_unix_socket_if_same(&path, inode);
            }
            drop(listener.stream);
            for sid in listener.handshakes.into_iter().chain(listener.ready) {
                self.close_socket(sid, control, CLOSED);
            }
            control.lock().listeners.remove(&id);
            if let Some(op) = listener.accept {
                control.finish(op, Ok(Output::Null));
            }
            return false;
        }
        // Only this driver adds accepted slots. JS may reserve a dial slot
        // concurrently, so reserve under the same lock before accepting.
        if let Some(op) = listener.accept {
            if let Some(sid) = listener.ready.pop_front() {
                listener.accept = None;
                clear_parked(control, id, true);
                control.finish(op, Ok(Output::Number(sid)));
            } else if listener.handshakes.len() < MAX_LISTENER_HANDSHAKES {
                match self.accept_tcp(control, id, &mut listener) {
                    Ok(None) => {}
                    result => {
                        listener.accept = None;
                        clear_parked(control, id, true);
                        control
                            .finish(op, result.map(|id| id.map_or(Output::Null, Output::Number)));
                    }
                }
            }
        }
        let active = listener.accept.is_some();
        self.listeners.insert(id, listener);
        active
    }

    fn accept_tcp(
        &mut self,
        control: &Control,
        id: Id,
        listener: &mut Listener,
    ) -> NetResult<Option<Id>> {
        let reserved = {
            let mut state = control.lock();
            if state.sockets.len() + state.accepting >= max_open_sockets() {
                false
            } else {
                state.accepting += 1;
                true
            }
        };
        if !reserved {
            // At capacity, accept and drop one excess peer and report the
            // distinct capacity error so JS keeps the accept loop armed.
            return match ready(|| listener.stream.accept()) {
                Ok(Some(stream)) => {
                    drop(stream);
                    Err(FULL)
                }
                Ok(None) => Ok(None),
                Err(error) => Err(error),
            };
        }
        let accepted = ready(|| listener.stream.accept());
        let admitted = {
            let mut state = control.lock();
            state.accepting -= 1;
            accepted.and_then(|accepted| {
                accepted
                    .map(|stream| {
                        let sid = control.id()?;
                        state.sockets.insert(
                            sid,
                            Meta {
                                kind: if listener.config.is_some() {
                                    Kind::Tls
                                } else {
                                    Kind::Tcp
                                },
                                slot: Slot::default(),
                            },
                        );
                        Ok((sid, stream))
                    })
                    .transpose()
            })
        };
        admitted.and_then(|accepted| {
            let Some((sid, stream)) = accepted else {
                return Ok(None);
            };
            let install = (|| {
                let mut socket = Socket::from_plain(stream)?;
                let ready = if let Some(config) = &listener.config {
                    socket.secure(
                        control,
                        HandshakeTarget::Accept(id),
                        tls::Side::Server(config),
                    )?;
                    listener.handshakes.push(sid);
                    None
                } else {
                    publish(control, sid, socket.snapshot());
                    Some(sid)
                };
                self.sockets.insert(sid, socket);
                Ok(ready)
            })();
            if install.is_err() {
                control.lock().sockets.remove(&sid);
            }
            install
        })
    }

    fn established(
        &mut self,
        control: &Control,
        id: Id,
        n: Handshake,
        result: NetResult<()>,
        peer: Option<SocketAddr>,
    ) {
        let result = result.map(|()| Output::Number(id));
        match n.target {
            HandshakeTarget::Connect(op) => control.finish(op, result),
            HandshakeTarget::Accept(listener_id) => {
                let Some(listener) = self.listeners.get_mut(&listener_id) else {
                    // The closed listener still owns its accept promise.
                    return;
                };
                let closed = control
                    .lock()
                    .listeners
                    .get(&listener_id)
                    .is_none_or(|m| m.slot.closed);
                if closed && result.is_ok() {
                    // The close sweep still owns this descriptor.
                    return;
                }
                listener.handshakes.retain(|sid| *sid != id);
                if closed {
                    return;
                }
                if let Some(op) = listener.accept.take() {
                    clear_parked(control, listener_id, true);
                    let output = match result {
                        Err(error) => match peer {
                            Some(peer) => {
                                Ok(Output::PeerError(error, peer.ip().to_string(), peer.port()))
                            }
                            None => Err(error),
                        },
                        Ok(value) => Ok(value),
                    };
                    control.finish(op, output);
                } else if result.is_ok() {
                    listener.ready.push_back(id);
                }
            }
        }
    }

    fn close_socket(&mut self, id: Id, control: &Control, error: NetError) {
        let peer = self.sockets.get(&id).and_then(|s| s.stream.peer_addr());
        if let Some(socket) = self.sockets.remove(&id)
            && let Some(pending) = socket.abort(control, error)
        {
            self.established(control, id, pending, Err(error), peer);
        }
        control.lock().sockets.remove(&id);
    }

    fn poll_socket(&mut self, id: Id, control: &Control) -> bool {
        let Some(socket) = self.sockets.get_mut(&id) else {
            return false;
        };
        match socket.poll(id, control) {
            Ok(active) => {
                if !active && let Some(pending) = socket.handshake.take() {
                    let snap = socket.snapshot();
                    // REV-3: register this connection's session store
                    // under the token `getSession()` will hand out, so a
                    // later connect presenting that token resumes through
                    // exactly this store (and bogus tokens never do).
                    if let Some(store) = &socket.session_store {
                        tls::register_session_store(control, &snap.session_token, store.clone());
                    }
                    publish(control, id, snap);
                    self.established(control, id, pending, Ok(()), None);
                }
                active
            }
            Err(error) => {
                self.close_socket(id, control, error);
                false
            }
        }
    }
}

fn rotated<T: Copy, V>(table: &HashMap<T, V>, scan: usize) -> Vec<T> {
    // No per-tick sort (NTLS-10): rotate the stable iteration order instead.
    let mut ids: Vec<_> = table.keys().copied().collect();
    if !ids.is_empty() {
        let start = scan % ids.len();
        ids.rotate_left(start);
    }
    ids
}

fn drive(control: Arc<Control>) {
    let mut tables = Tables {
        sockets: HashMap::new(),
        listeners: HashMap::new(),
        dns: HashMap::new(),
        jobs: HashMap::new(),
    };
    let mut scan = 0usize;
    let mut backoff = POLL;
    'driver: loop {
        let (commands, results, adopted) = {
            let mut state = control.lock();
            if state.stopped {
                break;
            }
            state.notified = false;
            (
                std::mem::take(&mut state.commands),
                std::mem::take(&mut state.results),
                std::mem::take(&mut state.adoptions),
            )
        };
        // Publish adopted HTTP/1.1 fallback sockets before running commands:
        // the JS TLS socket attaches immediately after `adopt_http1()` and its
        // first command must find the descriptor, not a closed handle.
        let had_work = !commands.is_empty() || !results.is_empty() || !adopted.is_empty();
        if had_work {
            backoff = POLL;
        }
        for (id, socket) in adopted {
            tables.sockets.insert(id, socket);
        }
        for (op, command) in commands {
            if control.lock().stopped {
                break 'driver;
            }
            tables.command(&control, op, command);
        }
        for (op, result) in results {
            tables.job_done(&control, op, result);
        }
        let mut active = !tables.jobs.is_empty() || !tables.dns.is_empty();
        for id in rotated(&tables.listeners, scan) {
            active |= tables.poll_listener(id, &control);
        }
        for id in rotated(&tables.sockets, scan) {
            active |= tables.poll_socket(id, &control);
        }
        for op in rotated(&tables.dns, scan) {
            if control.lock().stopped {
                break 'driver;
            }
            // NDNS-04: Resolver.cancel() flags the op here; the driver
            // drops the query (and its socket) instead of polling it.
            let cancelled = control.lock().dns_cancelled.remove(&op);
            if cancelled {
                if let Some(query) = tables.dns.remove(&op) {
                    if let Some(token) = query.token() {
                        let mut state = control.lock();
                        state.dns_tokens.remove(&token);
                    }
                    control.lock().pending_dns -= 1;
                    drop(query);
                    control.finish(op, Err(NetError("ECANCELLED", "DNS query cancelled")));
                }
                continue;
            }
            if let Some(result) = tables.dns.get_mut(&op).and_then(dns::Query::poll) {
                let query = tables.dns.remove(&op).expect("polled query exists");
                {
                    let mut state = control.lock();
                    // Normal completion: no stale cancellation may leak
                    // into a later query reusing this op/token slot.
                    state.dns_cancelled.remove(&op);
                    if let Some(token) = query.token() {
                        state.dns_tokens.remove(&token);
                    }
                }
                control.lock().pending_dns -= 1;
                control.finish(op, result.map(|json| Output::Dns(json, query.permit)));
            }
        }
        let now = Instant::now();
        for op in rotated(&tables.jobs, scan) {
            if now >= tables.jobs[&op].deadline {
                tables.job_timeout(&control, op);
            }
        }
        scan = scan.wrapping_add(1);
        let state = control.lock();
        if !state.stopped && !state.notified {
            if active {
                // Adaptive backoff (NNET-08/NTLS-10): parked reads keep the
                // driver "active" forever, so grow the idle wait 2ms -> 25ms
                // and reset it whenever commands/results arrive.
                let wait_for = backoff;
                drop(control.wake.wait_timeout(state, wait_for));
                backoff = Duration::min(backoff * 2, Duration::from_millis(25));
            } else {
                backoff = POLL;
                drop(control.wake.wait(state));
            }
        }
    }
    for (_, socket) in tables.sockets {
        let _ = socket.stream.shutdown(Shutdown::Both);
    }
    #[cfg(unix)]
    {
        // Runtime shutdown: collect every remaining single-owner transfer
        // under the lock, then unlink after releasing it. Entries already
        // taken by JS close / driver poll yield `None` here, so at most
        // one caller ever unlinks a given socket file.
        let pending: Vec<(String, Option<(u64, u64)>)> = {
            let mut state = control.lock();
            state
                .listeners
                .values_mut()
                .filter_map(|meta| meta.slot.take_unix_unlink())
                .collect()
        };
        for (path, inode) in pending {
            vaeljs_node_core::net::unlink_unix_socket_if_same(&path, inode);
        }
    }
}

struct Args<'a, 'js>(&'a Ctx<'js>, &'a [Value<'js>]);

impl<'js> Args<'_, 'js> {
    fn value(&self, index: usize) -> Value<'js> {
        self.1
            .get(index)
            .cloned()
            .unwrap_or_else(|| Value::new_undefined(self.0.clone()))
    }

    fn get<T: FromJs<'js>>(&self, index: usize) -> Result<T> {
        T::from_js(self.0, self.value(index))
    }

    fn text(&self, index: usize, limit: usize) -> Result<String> {
        bounded_text(self.0, self.value(index), limit)
    }

    fn opts(&self, index: usize) -> Result<Options<'js>> {
        let value = self.value(index);
        if absent(&value) {
            Ok(Options(self.0.clone(), None))
        } else {
            Ok(Options(
                self.0.clone(),
                Some(Object::from_js(self.0, value)?),
            ))
        }
    }

    fn port(&self, index: usize, bind: bool) -> Result<u16> {
        self.value(index)
            .as_number()
            .filter(|n| n.fract() == 0.0 && (if bind { 0.0 } else { 1.0 }..=65535.0).contains(n))
            .map(|n| n as u16)
            .ok_or_else(|| NetError("ERR_SOCKET_BAD_PORT", "Invalid port").throw(self.0))
    }

    fn id(&self) -> Result<Id> {
        self.value(0)
            .as_number()
            .filter(|n| n.fract() == 0.0 && (1.0..=f64::from(u32::MAX)).contains(n))
            .map(|n| n as u32)
            .ok_or_else(|| INVALID.throw(self.0))
    }
}

fn absent(value: &Value<'_>) -> bool {
    value.is_undefined() || value.is_null()
}

fn bounded_text<'js>(ctx: &Ctx<'js>, value: Value<'js>, limit: usize) -> Result<String> {
    let text = rquickjs::String::from_js(ctx, value)?;
    if crate::node_compat::network_string_length(ctx, &text)? > limit {
        return Err(INVALID.throw(ctx));
    }
    let text = text.to_string()?;
    if text.len() > limit {
        return Err(INVALID.throw(ctx));
    }
    Ok(text)
}

pub(crate) struct Options<'js>(Ctx<'js>, Option<Object<'js>>);

impl<'js> Options<'js> {
    fn value(&self, name: &str) -> Result<Value<'js>> {
        let Some(obj) = self.1.as_ref() else {
            return Ok(Value::new_undefined(self.0.clone()));
        };
        // Read own properties only: `Object::get` walks `Object.prototype`, so
        // a polluted prototype could inject `host`, `port`, `servername`, or
        // TLS material into an otherwise empty options bag.
        let mut present = false;
        for key in obj.keys::<String>() {
            match key {
                Ok(key) if key == name => {
                    present = true;
                    break;
                }
                _ => {}
            }
        }
        if !present {
            return Ok(Value::new_undefined(self.0.clone()));
        }
        obj.get(name)
    }

    fn get<T: FromJs<'js>>(&self, name: &str) -> Result<Option<T>> {
        let value = self.value(name)?;
        if absent(&value) {
            Ok(None)
        } else {
            T::from_js(&self.0, value).map(Some)
        }
    }

    fn text(&self, name: &str, limit: usize) -> Result<Option<String>> {
        let value = self.value(name)?;
        if absent(&value) {
            Ok(None)
        } else {
            bounded_text(&self.0, value, limit).map(Some)
        }
    }

    fn family(&self) -> Result<u8> {
        match self.get::<f64>("family")?.unwrap_or(0.0) {
            0.0 => Ok(0),
            4.0 => Ok(4),
            6.0 => Ok(6),
            _ => Err(INVALID.throw(&self.0)),
        }
    }

    /// NDNS-12: `getaddrinfo` hint flags (ADDRCONFIG|V4MAPPED|ALL = 56).
    fn hints(&self) -> Result<u32> {
        let value = self.get::<f64>("hints")?.unwrap_or(0.0);
        if value.fract() == 0.0 && (0.0..=56.0).contains(&value) && (value as u32) & !56 == 0 {
            Ok(value as u32)
        } else {
            Err(INVALID.throw(&self.0))
        }
    }
}

fn cancel_token_of(opts: &Options<'_>) -> Result<Option<u32>> {
    let value = opts.value("cancelToken")?;
    if absent(&value) {
        return Ok(None);
    }
    Ok(value
        .as_number()
        .filter(|n| n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n))
        .map(|n| n as u32))
}

/// Parses `localAddress`/`localPort` connect options into a bind address.
/// A port without an address binds the family wildcard.
fn local_bind_of(opts: &Options<'_>, family: u8) -> Result<Option<SocketAddr>> {
    let address = opts.text("localAddress", 253)?;
    let port_value = opts.value("localPort")?;
    let port = if absent(&port_value) {
        0u16
    } else {
        let number = port_value
            .as_number()
            .filter(|n| n.fract() == 0.0 && (0.0..=65535.0).contains(n))
            .ok_or_else(|| INVALID.throw(&opts.0))?;
        number as u16
    };
    match address {
        Some(text) => {
            let ip: IpAddr = text.parse().map_err(|_| {
                NetError("ERR_INVALID_ADDRESS", "Invalid localAddress").throw(&opts.0)
            })?;
            Ok(Some(SocketAddr::new(ip, port)))
        }
        None if !absent(&port_value) => Ok(Some(SocketAddr::new(
            if family == 6 {
                IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED)
            } else {
                IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
            },
            port,
        ))),
        None => Ok(None),
    }
}

fn backlog_of(args: &Args<'_, '_>) -> Result<u32> {
    match args.value(2).as_number() {
        Some(n) if n.fract() == 0.0 && (0.0..=65535.0).contains(&n) => Ok(n as u32),
        _ => Ok(511),
    }
}

fn host_name(args: &Args<'_, '_>) -> Result<String> {
    let name = args.text(0, 253)?;
    if name.is_empty() || name.contains('\0') {
        return Err(NOT_FOUND.throw(args.0));
    }
    Ok(name)
}

fn bind_address(args: &Args<'_, '_>) -> Result<SocketAddr> {
    let host = host_name(args)?;
    let ip = if host.eq_ignore_ascii_case("localhost") {
        IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
    } else {
        host.parse().map_err(|_| UNSUPPORTED.throw(args.0))?
    };
    Ok(SocketAddr::new(ip, args.port(1, true)?))
}

fn async_hook<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    reactor: &Reactor,
    cap: usize,
    name: &str,
    command: impl Fn(&Args<'_, '_>, &Control) -> Result<Cmd> + 'static,
) -> Result<()> {
    let reactor = reactor.clone();
    host.set(
        name,
        Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
            let parsed = (|| {
                let net = runtime(&reactor, cap).map_err(|e| e.throw(&ctx))?;
                let cmd = command(&Args(&ctx, &args.0), &net.shared)?;
                submit(&ctx, &reactor, &net, cmd)
            })();
            match parsed {
                Ok(promise) => Ok(promise),
                Err(err) => reject(&ctx, err),
            }
        })?,
    )
}

#[derive(Clone, Copy)]
enum Metric {
    Address,
    Alpn,
    Protocol,
    Peer,
    Authorized,
    Cipher,
    Session,
    Resumed,
    Servername,
    Ephemeral,
    PeerChain,
    OwnCert,
}

fn snapshot(reactor: &Reactor, id: Id, kind: Kind, listener: bool) -> Option<Arc<Snapshot>> {
    let net = reactor.borrow().net.clone()?;
    let state = net.shared.lock();
    let table = if listener {
        &state.listeners
    } else {
        &state.sockets
    };
    table
        .get(&id)
        .filter(|m| m.kind == kind && !m.slot.closed)?
        .slot
        .snapshot
        .clone()
}

#[derive(Clone, Copy)]
enum Update {
    Close,
    Ref(bool),
    NoDelay,
    KeepAlive,
    Reset,
}

fn update(
    reactor: &Reactor,
    id: Id,
    kind: Option<Kind>,
    listener: bool,
    update: Update,
    flag: bool,
    delay_ms: u64,
) {
    let Some(net) = reactor.borrow().net.clone() else {
        return;
    };
    #[cfg(unix)]
    let mut unix_to_unlink: Option<(String, Option<(u64, u64)>)> = None;
    let unref = {
        let mut state = net.shared.lock();
        let table = if listener {
            &mut state.listeners
        } else {
            &mut state.sockets
        };
        let Some(meta) = table
            .get_mut(&id)
            .filter(|m| kind.is_none_or(|kind| m.kind == kind))
        else {
            // Dial tokens (high-bit namespace) identify a pending connect
            // whose socket id JS does not know yet: close by token.
            if matches!(update, Update::Close) && id >= 0x8000_0000 {
                let mut found = false;
                for meta in state.sockets.values_mut() {
                    if meta.slot.cancel_token == Some(id) {
                        meta.slot.closed = true;
                        found = true;
                        break;
                    }
                }
                if found {
                    net.shared.notify(&mut state);
                }
            }
            return;
        };
        let slot = &mut meta.slot;
        let mut unref = None;
        match update {
            Update::Close => {
                slot.closed = true;
                #[cfg(unix)]
                if listener {
                    // Single-owner transfer under `control.lock()`; the
                    // guard drops before the unlink below.
                    unix_to_unlink = slot.take_unix_unlink();
                }
            }
            Update::Ref(value) => {
                slot.unref = value;
                unref = slot.parked.map(|op| (op, value));
            }
            Update::NoDelay => slot.no_delay = Some(flag),
            Update::KeepAlive => slot.keep_alive = Some((flag, delay_ms)),
            Update::Reset => slot.reset = true,
        }
        net.shared.notify(&mut state);
        unref
    };
    // The state guard is dropped here, before any filesystem I/O. Unlink
    // synchronously before returning to JS so the socket file is gone by
    // the time `server.close()` emits `"close"` (NNET-12/15 race).
    #[cfg(unix)]
    if let Some((path, inode)) = unix_to_unlink {
        vaeljs_node_core::net::unlink_unix_socket_if_same(&path, inode);
    }
    if let Some((op, value)) = unref {
        reactor.borrow_mut().set_op_unref(op, value);
    }
}

pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    reactor: &Reactor,
    memory_limit: Option<usize>,
) -> Result<()> {
    let cap = memory_limit
        .unwrap_or(MAX_COMPLETION_QUEUE_BYTES)
        .min(MAX_COMPLETION_QUEUE_BYTES);
    let register = |name, command: fn(&Args<'_, '_>, &Control) -> Result<Cmd>| {
        async_hook(ctx, host, reactor, cap, name, command)
    };
    // Without the `node-http2` transport the `node:http2` module still exports
    // its API surface, and every transport entry point reports
    // `ERR_NOT_IMPLEMENTED`. With the feature enabled the real host ops are
    // installed by `crate::node_http2`.
    #[cfg(not(feature = "node-http2"))]
    host.set("hasHttp2Surface", true)?;
    host.set("tlsAcceptsByteViews", true)?;
    host.set(
        "netIsIP",
        Function::new(ctx.clone(), |s: String| is_ip(&s))?,
    )?;
    host.set(
        "netIpInSubnet",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, ip: String, network: String, prefix: u8| -> Result<bool> {
                let parse = |value: &str| {
                    parse_ip(value).ok_or_else(|| {
                        NetError("ERR_INVALID_IP_ADDRESS", "Invalid IP address").throw(&ctx)
                    })
                };
                let ip = parse(&ip)?;
                let network = parse(&network)?;
                ip_in_subnet(ip, network, prefix)
                    .map_err(|_| NetError("ERR_INVALID_ARG_VALUE", "Invalid subnet").throw(&ctx))
            },
        )?,
    )?;
    host.set(
        "netIpInRange",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, ip: String, start: String, end: String| -> Result<bool> {
                let parse = |value: &str| {
                    parse_ip(value).ok_or_else(|| {
                        NetError("ERR_INVALID_IP_ADDRESS", "Invalid IP address").throw(&ctx)
                    })
                };
                let ip = parse(&ip)?;
                let start = parse(&start)?;
                let end = parse(&end)?;
                ip_in_range(ip, start, end)
                    .map_err(|_| NetError("ERR_INVALID_ARG_VALUE", "Invalid IP range").throw(&ctx))
            },
        )?,
    )?;
    #[cfg(unix)]
    register("netUnixConnect", |args, c| {
        let path = args.text(0, 4096)?;
        if path.is_empty() || path.contains('\0') {
            return Err(INVALID.throw(args.0));
        }
        let token = args
            .value(1)
            .as_number()
            .filter(|n| n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n))
            .map(|n| n as u32);
        Ok(Cmd::UnixConnect {
            id: c.id().map_err(|e| e.throw(args.0))?,
            path,
            cancel_token: token,
        })
    })?;
    #[cfg(not(unix))]
    register("netUnixConnect", |args, _c| {
        Err(UNSUPPORTED_PLATFORM.throw(args.0))
    })?;
    #[cfg(unix)]
    register("netUnixListen", |args, c| {
        let path = args.text(0, 4096)?;
        if path.is_empty() || path.contains('\0') {
            return Err(INVALID.throw(args.0));
        }
        let opts = args.opts(2)?;
        Ok(Cmd::Listen {
            id: c.id().map_err(|e| e.throw(args.0))?,
            addr: ListenAddr::Unix(path),
            backlog: backlog_of(args)?,
            ipv6_only: None,
            readable_all: opts.get::<bool>("readableAll")?.unwrap_or(false),
            writable_all: opts.get::<bool>("writableAll")?.unwrap_or(false),
            tls: None,
        })
    })?;
    #[cfg(not(unix))]
    register("netUnixListen", |args, _c| {
        Err(UNSUPPORTED_PLATFORM.throw(args.0))
    })?;
    register("netTcpConnect", |args, c| {
        let opts = args.opts(2)?;
        let family = opts.family()?;
        Ok(Cmd::Connect {
            id: c.id().map_err(|e| e.throw(args.0))?,
            host: host_name(args)?,
            port: args.port(1, false)?,
            family,
            tls: None,
            cancel_token: cancel_token_of(&opts)?,
            auto_select: opts.get::<bool>("autoSelectFamily")?.unwrap_or(true),
            attempt_timeout_ms: opts
                .get::<f64>("autoSelectFamilyAttemptTimeout")?
                .map(|n| (n as u32).max(10))
                .unwrap_or(250),
            local: local_bind_of(&opts, family)?,
        })
    })?;
    register("netTcpListen", |args, c| {
        Ok(Cmd::Listen {
            id: c.id().map_err(|e| e.throw(args.0))?,
            addr: ListenAddr::Tcp(bind_address(args)?),
            backlog: backlog_of(args)?,
            ipv6_only: args.opts(3)?.get::<bool>("ipv6Only")?,
            readable_all: false,
            writable_all: false,
            tls: None,
        })
    })?;
    register("tlsConnect", |args, c| {
        let opts = args.opts(2)?;
        let family = opts.family()?;
        Ok(Cmd::Connect {
            id: c.id().map_err(|e| e.throw(args.0))?,
            host: host_name(args)?,
            port: args.port(1, false)?,
            family,
            tls: Some(tls::Client::parse(&opts, c)?),
            // H2: wire the JS-allocated cancel token so TLSSocket destroy
            // during connect cancels the in-flight dial promptly.
            cancel_token: cancel_token_of(&opts)?,
            auto_select: true,
            attempt_timeout_ms: 250,
            local: local_bind_of(&opts, family)?,
        })
    })?;
    register("tlsListen", |args, c| {
        let opts = args.opts(3)?;
        Ok(Cmd::Listen {
            id: c.id().map_err(|e| e.throw(args.0))?,
            addr: ListenAddr::Tcp(bind_address(args)?),
            backlog: backlog_of(args)?,
            ipv6_only: opts.get::<bool>("ipv6Only")?,
            readable_all: false,
            writable_all: false,
            tls: Some(tls::Server::parse(&opts, c)?),
        })
    })?;
    register("tlsUpgrade", |args, c| {
        let opts = args.opts(1)?;
        Ok(Cmd::Upgrade {
            old: args.id()?,
            id: c.id().map_err(|e| e.throw(args.0))?,
            tls: tls::Client::parse(&opts, c)?,
        })
    })?;
    for (kind, read, write, end, accept) in [
        (
            Kind::Tcp,
            "netSocketRead",
            "netSocketWrite",
            "netSocketEnd",
            "netServerAccept",
        ),
        (Kind::Tls, "tlsRead", "tlsWrite", "tlsEnd", "tlsAccept"),
    ] {
        async_hook(ctx, host, reactor, cap, read, move |args, _| {
            Ok(Cmd::Read(args.id()?, kind))
        })?;
        async_hook(ctx, host, reactor, cap, end, move |args, _| {
            Ok(Cmd::End(args.id()?, kind))
        })?;
        async_hook(ctx, host, reactor, cap, accept, move |args, _| {
            Ok(Cmd::Accept(args.id()?, kind))
        })?;
        async_hook(ctx, host, reactor, cap, write, move |args, c| {
            let id = args.id()?;
            with_uint8_array_bytes_non_shared(
                args.0,
                &args.value(1),
                "Expected a Uint8Array",
                |bytes| {
                    if bytes.len() > MAX_WRITE {
                        return Err(
                            NetError("ERR_OUT_OF_RANGE", "Write exceeds 16 MiB").throw(args.0)
                        );
                    }
                    let permit = c.reserve(bytes.len()).map_err(|e| e.throw(args.0))?;
                    Ok(Cmd::Write(id, kind, bytes.to_vec(), permit))
                },
            )
        })?;
    }
    for (name, kind, listener, metric) in [
        ("netSocketAddress", Kind::Tcp, false, Metric::Address),
        ("netServerAddress", Kind::Tcp, true, Metric::Address),
        ("tlsSocketAddress", Kind::Tls, false, Metric::Address),
        ("tlsServerAddress", Kind::Tls, true, Metric::Address),
        ("tlsGetAlpnProtocol", Kind::Tls, false, Metric::Alpn),
        ("tlsGetProtocol", Kind::Tls, false, Metric::Protocol),
        ("tlsGetPeerCertificate", Kind::Tls, false, Metric::Peer),
        ("tlsGetAuthorized", Kind::Tls, false, Metric::Authorized),
        ("tlsGetCipher", Kind::Tls, false, Metric::Cipher),
        ("tlsGetSession", Kind::Tls, false, Metric::Session),
        ("tlsIsSessionReused", Kind::Tls, false, Metric::Resumed),
        ("tlsGetServername", Kind::Tls, false, Metric::Servername),
        (
            "tlsGetEphemeralKeyInfo",
            Kind::Tls,
            false,
            Metric::Ephemeral,
        ),
        (
            "tlsGetPeerCertificateChain",
            Kind::Tls,
            false,
            Metric::PeerChain,
        ),
        ("tlsGetOwnCertificate", Kind::Tls, false, Metric::OwnCert),
    ] {
        let reactor = reactor.clone();
        host.set(
            name,
            Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: Id| {
                let Some(snapshot) = snapshot(&reactor, id, kind, listener) else {
                    return Ok(Value::new_null(ctx));
                };
                if matches!(metric, Metric::Session) {
                    if snapshot.session_token.is_empty() {
                        return Ok(Value::new_null(ctx));
                    }
                    let view = TypedArray::<u8>::new(ctx.clone(), snapshot.session_token.clone())?;
                    return Ok(view.into_value());
                }
                let value = match metric {
                    Metric::Address => snapshot.address.clone(),
                    Metric::Alpn => json!(snapshot.alpn),
                    Metric::Protocol => json!(snapshot.protocol),
                    Metric::Peer => snapshot.peer.clone().unwrap_or(Json::Null),
                    Metric::Authorized => json!({
                        "authorized": snapshot.authorized,
                        "authorizationError": snapshot.authorization_error.clone(),
                    }),
                    Metric::Cipher => json!({
                        "name": snapshot.cipher,
                        "standardName": snapshot.cipher_standard,
                        "version": snapshot.protocol,
                    }),
                    Metric::Session => Json::Null,
                    Metric::Resumed => json!(snapshot.resumed),
                    Metric::Servername => json!(snapshot.servername),
                    Metric::Ephemeral => json!(snapshot.ephemeral),
                    Metric::PeerChain => snapshot.peer_chain.clone().unwrap_or(Json::Null),
                    Metric::OwnCert => snapshot.own_cert.clone().unwrap_or(Json::Null),
                };
                ctx.json_parse(value.to_string())
            })?,
        )?;
    }
    for (name, listener) in [("tlsSocketSetRef", false), ("tlsServerSetRef", true)] {
        let reactor = reactor.clone();
        host.set(
            name,
            Function::new(ctx.clone(), move |id: Id, refed: bool| {
                update(
                    &reactor,
                    id,
                    Some(Kind::Tls),
                    listener,
                    Update::Ref(!refed),
                    false,
                    0,
                );
            })?,
        )?;
    }
    for (name, kind, listener, action) in [
        ("netSocketDestroy", Some(Kind::Tcp), false, Update::Close),
        ("netServerClose", Some(Kind::Tcp), true, Update::Close),
        ("tlsClose", Some(Kind::Tls), false, Update::Close),
        ("tlsServerClose", Some(Kind::Tls), true, Update::Close),
        ("netSocketSetNoDelay", None, false, Update::NoDelay),
        ("netSocketSetKeepAlive", None, false, Update::KeepAlive),
        ("netSocketReset", None, false, Update::Reset),
        ("netSocketRef", None, false, Update::Ref(false)),
        ("netSocketUnref", None, false, Update::Ref(true)),
        ("netServerRef", None, true, Update::Ref(false)),
        ("netServerUnref", None, true, Update::Ref(true)),
    ] {
        let reactor = reactor.clone();
        host.set(
            name,
            Function::new(ctx.clone(), move |id: Id, args: Rest<Value<'js>>| {
                update(
                    &reactor,
                    id,
                    kind,
                    listener,
                    action,
                    args.0.first().and_then(Value::as_bool).unwrap_or(false),
                    args.0
                        .get(1)
                        .and_then(Value::as_number)
                        .filter(|n| *n >= 0.0)
                        .map(|n| n as u64)
                        .unwrap_or(0),
                );
            })?,
        )?;
    }
    host.set(
        "tlsRootCertificates",
        Function::new(
            ctx.clone(),
            vaeljs_node_core::net::tls_root_certificates_pem,
        )?,
    )?;
    host.set(
        "tlsParseCertificate",
        Function::new(
            ctx.clone(),
            |ctx: Ctx<'js>, pem: String| -> Result<Value<'js>> {
                use rustls::pki_types::pem::PemObject as _;
                let value = rustls::pki_types::CertificateDer::pem_slice_iter(pem.as_bytes())
                    .next()
                    .and_then(std::result::Result::ok)
                    .map(|der| vaeljs_node_core::net::extract_peer_cert_metadata(der.as_ref()));
                match value {
                    Some(metadata) => ctx.json_parse(metadata.to_string()),
                    None => Ok(Value::new_null(ctx)),
                }
            },
        )?,
    )?;
    {
        let reactor = reactor.clone();
        host.set(
            "tlsValidateSecureContext",
            Function::new(
                ctx.clone(),
                move |ctx: Ctx<'js>, value: Value<'js>| -> Result<bool> {
                    let opts = match Object::from_js(&ctx, value) {
                        Ok(object) => Options(ctx.clone(), Some(object)),
                        Err(_) => Options(ctx.clone(), None),
                    };
                    let has_cert = !absent(&opts.value("cert")?);
                    let has_key = !absent(&opts.value("key")?);
                    if has_cert != has_key {
                        return Err(INVALID.throw(&ctx));
                    }
                    let net = runtime(&reactor, cap).map_err(|e| e.throw(&ctx))?;
                    // H5: validation must not insert into the client cache.
                    tls::Client::parse_for_validation(&opts, &net.shared)?;
                    if has_cert {
                        tls::Server::parse(&opts, &net.shared)?;
                    }
                    Ok(true)
                },
            )?,
        )?;
    }
    let gate = reactor.clone();
    host.set(
        "dnsGetServers",
        Function::new(ctx.clone(), move || {
            let allowed = gate.borrow().allow_host_workers();
            if allowed { dns::servers() } else { Vec::new() }
        })?,
    )?;
    // NDNS-04: Resolver.cancel() lands here; flag the wire query so
    // the driver drops it (and its socket) on its next pass.
    {
        let cancel_gate = reactor.clone();
        host.set(
            "dnsCancelQuery",
            Function::new(ctx.clone(), move |token: u32| {
                let net = cancel_gate.borrow().net.clone();
                if let Some(net) = net {
                    let mut state = net.shared.lock();
                    if let Some(op) = state.dns_tokens.get(&token).copied() {
                        state.dns_cancelled.insert(op);
                    }
                    net.shared.notify(&mut state);
                }
            })?,
        )?;
    }
    register("dnsLookup", |args, c| {
        let opts = args.opts(1)?;
        let job = Job::Lookup(host_name(args)?, opts.family()?, opts.hints()?);
        if c.lock().pending_dns >= MAX_DNS {
            return Err(BUSY.throw(args.0));
        }
        Ok(Cmd::Resolve(
            job,
            c.reserve(dns::LOOKUP_BYTES).map_err(|e| e.throw(args.0))?,
        ))
    })?;
    host.set(
        "dnsLookupService",
        Function::new(ctx.clone(), {
            let reactor = reactor.clone();
            move |ctx: Ctx<'js>, args: Rest<Value<'js>>| {
                if !reactor.borrow().allow_host_workers() {
                    return reject(
                        &ctx,
                        NetError("EACCES", "Host networking is disabled").throw(&ctx),
                    );
                }
                let result = dns::service(&Args(&ctx, &args.0));
                match result {
                    Ok(json) => {
                        // Null-prototype `{ hostname, service }`: the
                        // host promise must never resolve to a plain
                        // object whose inherited
                        // `Object.prototype.then` a guest could
                        // pollute. `dns.js` copies into a shielded
                        // plain object for the caller.
                        let hostname = json
                            .get("hostname")
                            .and_then(|value| value.as_str())
                            .unwrap_or_default();
                        let service = json
                            .get("service")
                            .and_then(|value| value.as_str())
                            .unwrap_or_default();
                        let envelope = crate::native::new_null_proto_object(&ctx)?;
                        envelope.set("hostname", hostname)?;
                        envelope.set("service", service)?;
                        let (promise, resolve, _) = Promise::new(&ctx)?;
                        resolve.call::<_, ()>((envelope,))?;
                        Ok(promise)
                    }
                    Err(err) => reject(&ctx, err),
                }
            }
        })?,
    )?;
    register("dnsUdpQuery", |args, c| {
        if c.lock().pending_dns >= MAX_DNS {
            return Err(BUSY.throw(args.0));
        }
        let permit = c
            .reserve(dns::RESPONSE_BYTES)
            .map_err(|e| e.throw(args.0))?;
        Ok(Cmd::Query(dns::Request::parse(args)?, permit))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Embedders may deny host workers even without the virtual module loader.
    #[test]
    fn parked_tcp_read_survives_delivery_budget_pressure_while_writes_progress() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut socket = Socket::new(listener.accept().unwrap().0).unwrap();
        let control = Control {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            workers: Condvar::new(),
            ids: Arc::new(AtomicU32::new(1)),
            queue: Arc::new(CompletionQueue::new()),
            cap: QUANTUM + 16,
            tls_clients: Mutex::new(TlsClientCache {
                map: HashMap::new(),
                order: VecDeque::new(),
            }),
            tls_sessions: Mutex::new(HashMap::new()),
            dial_threads: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };
        let id = control.id().unwrap();
        control.lock().sockets.insert(
            id,
            Meta {
                kind: Kind::Tcp,
                slot: Slot {
                    parked: Some(1),
                    writes: 1,
                    ..Slot::default()
                },
            },
        );
        socket.read = Some(1);
        let pressure = control.reserve(32).unwrap();
        assert!(control.reserve(QUANTUM).is_err());
        socket.writes.push_back(Write::Data(
            2,
            b"ping".to_vec(),
            0,
            control.reserve(4).unwrap(),
        ));

        let deadline = Instant::now() + Duration::from_secs(2);
        while !socket.writes.is_empty() {
            assert!(socket.poll(id, &control).unwrap());
            assert!(Instant::now() < deadline);
        }
        assert_eq!(socket.read, Some(1));
        let mut received = [0; 4];
        peer.read_exact(&mut received).unwrap();
        assert_eq!(&received, b"ping");
        peer.write_all(b"pong").unwrap();
        assert!(socket.poll(id, &control).unwrap());
        assert_eq!(socket.read, Some(1));

        drop(pressure);
        let deadline = Instant::now() + Duration::from_secs(2);
        while socket.read.is_some() {
            socket.poll(id, &control).unwrap();
            assert!(Instant::now() < deadline);
            thread::sleep(POLL);
        }
        assert_eq!(control.lock().sockets[&id].slot.parked, None);
        assert_eq!(control.queue.accounted_bytes(), QUANTUM);
    }

    #[test]
    fn denied_network_host_does_not_start_threads_or_read_resolver_config() {
        let runtime_context = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime_context).unwrap();
        let reactor = Rc::new(RefCell::new(HostReactor::new(false)));
        context.with(|ctx| {
            let host = Object::new(ctx.clone()).unwrap();
            install(&ctx, &host, &reactor, None).unwrap();
            ctx.globals().set("host", host).unwrap();
            ctx.eval::<(), _>(
                r#"
                globalThis.code = null;
                if (host.dnsGetServers().length !== 0) throw Error("host resolver config leaked");
                host.netTcpListen("127.0.0.1", 0, 1, {}).catch(e => { globalThis.code = e.code; });
            "#,
            )
            .unwrap();
            ctx.drain_jobs().unwrap();
            assert_eq!(ctx.globals().get::<_, String>("code").unwrap(), "EACCES");
            assert!(reactor.borrow().net.is_none());
        });
    }

    #[test]
    fn descriptor_exhaustion_maps_to_emfile_and_enfile() {
        #[cfg(unix)]
        {
            assert_eq!(NetError::io(io::Error::from_raw_os_error(24)).0, "EMFILE");
            assert_eq!(NetError::io(io::Error::from_raw_os_error(23)).0, "ENFILE");
        }
        assert_eq!(NetError::io(io::Error::from_raw_os_error(0)).0, "EIO");
    }

    #[test]
    fn accept_reports_capacity_and_recovers_after_slot_release() {
        let tcp = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        tcp.set_nonblocking(true).unwrap();
        let addr = tcp.local_addr().unwrap();
        let control = Control {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            workers: Condvar::new(),
            ids: Arc::new(AtomicU32::new(1)),
            queue: Arc::new(CompletionQueue::new()),
            cap: QUANTUM,
            tls_clients: Mutex::new(TlsClientCache {
                map: HashMap::new(),
                order: VecDeque::new(),
            }),
            tls_sessions: Mutex::new(HashMap::new()),
            dial_threads: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        };
        let listener_id = control.id().unwrap();
        let mut listener = Listener {
            stream: ListenerStream::Tcp(tcp),
            config: None,
            accept: Some(1),
            handshakes: Vec::new(),
            ready: VecDeque::new(),
        };
        {
            let mut state = control.lock();
            for _ in 0..max_open_sockets() {
                let id = control.id().unwrap();
                state.sockets.insert(
                    id,
                    Meta {
                        kind: Kind::Tcp,
                        slot: Slot::default(),
                    },
                );
            }
        }
        let mut tables = Tables {
            sockets: HashMap::new(),
            listeners: HashMap::new(),
            dns: HashMap::new(),
            jobs: HashMap::new(),
        };
        let excess = TcpStream::connect(addr).unwrap();
        let err = tables
            .accept_tcp(&control, listener_id, &mut listener)
            .expect_err("accept must report capacity");
        assert_eq!(err.0, "EMFILE");
        drop(excess);
        control.lock().sockets.clear();
        let peer = TcpStream::connect(addr).unwrap();
        let sid = tables
            .accept_tcp(&control, listener_id, &mut listener)
            .expect("accept recovers")
            .expect("accepted socket id");
        assert!(control.lock().sockets.contains_key(&sid));
        drop(peer);
    }

    // Internal lifecycle invariant: external loopback tests can see that a
    // descriptor closes, but not whether worker handles, roots and permits
    // were released before the next run.
    #[test]
    fn reset_joins_actor_and_reclaims_pending_roots_and_bytes() {
        let runtime_context = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime_context).unwrap();
        let reactor = Rc::new(RefCell::new(HostReactor::new(true)));
        let mut last = 0;
        context.with(|ctx| {
            for _ in 0..4 {
                let net = runtime(&reactor, MAX_COMPLETION_QUEUE_BYTES).expect("network starts");
                // NetRuntime::start spawns 4 threads: 2 dial + 1 dedicated DNS + 1 driver.
                assert_eq!(net.joins.borrow().len(), 4);
                let id = net.shared.id().expect("new ID");
                assert!(id > last);
                last = id;
                submit(
                    &ctx,
                    &reactor,
                    &net,
                    Cmd::Listen {
                        id,
                        addr: ListenAddr::Tcp(SocketAddr::from(([127, 0, 0, 1], 0))),
                        backlog: 511,
                        ipv6_only: None,
                        readable_all: false,
                        writable_all: false,
                        tls: None,
                    },
                )
                .unwrap();
                net.shared.queue.wait_timeout(Duration::from_secs(2));
                let snapshot = snapshot(&reactor, id, Kind::Tcp, true).expect("listener bound");
                let port = snapshot.address["port"].as_u64().unwrap() as u16;
                submit(&ctx, &reactor, &net, Cmd::Accept(id, Kind::Tcp)).unwrap();
                let bytes = net
                    .shared
                    .reserve(dns::LOOKUP_BYTES)
                    .expect("reserve DNS bytes");
                submit(
                    &ctx,
                    &reactor,
                    &net,
                    Cmd::Resolve(Job::Lookup("localhost".into(), 4, 0), bytes),
                )
                .unwrap();
                assert_eq!(reactor.borrow().pending_promises_len(), 3);
                assert_eq!(net.shared.queue.accounted_bytes(), dns::LOOKUP_BYTES);
                reactor.borrow_mut().clear_roots_between_runs();
                assert!(net.joins.borrow().is_empty());
                assert_eq!(reactor.borrow().pending_promises_len(), 0);
                assert_eq!(net.shared.queue.accounted_bytes(), 0);
                assert!(net.shared.queue.is_empty());
                let state = net.shared.lock();
                assert!(state.stopped && state.sockets.is_empty() && state.listeners.is_empty());
                assert!(
                    state.live_jobs.is_empty()
                        && state.commands.is_empty()
                        && state.jobs.is_empty()
                );
                assert_eq!(state.pending_dns, 0);
                drop(state);
                TcpListener::bind(("127.0.0.1", port)).expect("descriptor released at reset");
            }
        });
    }
    #[test]
    fn shutdown_detaches_blocked_dial_workers_within_deadline() {
        // NNET-07: a dial parked in the blocking OS resolver must not stall
        // runtime teardown for tens of seconds; shutdown joins with a
        // deadline and detaches the stuck worker.
        let runtime_context = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime_context).unwrap();
        let reactor = Rc::new(RefCell::new(HostReactor::new(true)));
        context.with(|ctx| {
            let net = runtime(&reactor, MAX_COMPLETION_QUEUE_BYTES).expect("network starts");
            let id = net.shared.id().expect("new ID");
            submit(
                &ctx,
                &reactor,
                &net,
                Cmd::Connect {
                    id,
                    host: "does-not-exist.invalid".to_owned(),
                    port: 80,
                    family: 0,
                    tls: None,
                    cancel_token: None,
                    auto_select: false,
                    attempt_timeout_ms: 250,
                    local: None,
                },
            )
            .unwrap();
            // Give the dial worker a moment to enter the blocking resolver.
            std::thread::sleep(Duration::from_millis(50));
            let started = Instant::now();
            net.shutdown();
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "shutdown must detach blocked dial workers promptly, took {:?}",
                started.elapsed()
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn unix_unlink_take_transfers_to_first_caller_only() {
        // Deterministic single-owner proof (no threads, no filesystem):
        // the three cleanup sites — JS `update(Close)`, driver
        // `poll_listener`, and drive-tail shutdown — all call
        // `take_unix_unlink()` under `control.lock()`. Serialized by that
        // lock, exactly the first caller receives `(path, inode)`; every
        // later caller gets `None` and therefore cannot unlink. A socket
        // re-bound at the same path (new slot, new inode) is untouched by
        // stale takes against the old slot.
        let path = "/tmp/vaeljs-lite-single-owner.sock".to_owned();
        let mut slot = Slot {
            unix_unlink: Some((path.clone(), Some((10, 20)))),
            ..Slot::default()
        };
        // First teardown caller (e.g. JS close) owns the unlink duty.
        assert_eq!(
            slot.take_unix_unlink(),
            Some((path.clone(), Some((10, 20))))
        );
        // Subsequent driver-close and shutdown callers get nothing.
        assert_eq!(slot.take_unix_unlink(), None);
        let shutdown_pending: Vec<(String, Option<(u64, u64)>)> = std::iter::once(&mut slot)
            .filter_map(|s| s.take_unix_unlink())
            .collect();
        assert!(shutdown_pending.is_empty());
        assert_eq!(slot.take_unix_unlink(), None);
        // Re-bind at the same path: fresh slot with a new inode. Stale
        // takes on the old slot still yield `None` and do not disturb it.
        let mut rebound = Slot {
            unix_unlink: Some((path.clone(), Some((11, 21)))),
            ..Slot::default()
        };
        assert_eq!(slot.take_unix_unlink(), None);
        assert_eq!(rebound.take_unix_unlink(), Some((path, Some((11, 21)))));
        assert_eq!(rebound.take_unix_unlink(), None);
    }
}

/// Narrow bridge used by the optional zero-Tokio `node:http2` transport.
/// It reuses the verified TLS option parser and the net runtime's TLS socket
/// table so `allowHTTP1` fallback can hand a negotiated HTTP/1.1 connection
/// back to `node:http` without a second TLS stack.
#[cfg(feature = "node-http2")]
pub(crate) mod http2_bridge {
    use super::*;

    pub(crate) type TlsClient = tls::Client;
    pub(crate) type TlsServer = tls::Server;
    pub(crate) type ServerAuthContext = tls::ServerAuthContext;

    fn standalone(queue: Arc<CompletionQueue>, cap: usize) -> Control {
        Control {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            workers: Condvar::new(),
            ids: Arc::new(AtomicU32::new(1)),
            queue,
            cap,
            tls_clients: Mutex::new(TlsClientCache {
                map: HashMap::new(),
                order: VecDeque::new(),
            }),
            tls_sessions: Mutex::new(HashMap::new()),
            dial_threads: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        }
    }

    pub(crate) fn client<'js>(
        ctx: &Ctx<'js>,
        options: &Object<'js>,
        queue: Arc<CompletionQueue>,
        cap: usize,
    ) -> Result<TlsClient> {
        let control = standalone(queue, cap);
        let opts = Options(ctx.clone(), Some(options.clone()));
        tls::Client::parse_with_alpn(&opts, &control, Some(vec![b"h2".to_vec()]))
    }

    pub(crate) fn server<'js>(
        ctx: &Ctx<'js>,
        options: &Object<'js>,
        queue: Arc<CompletionQueue>,
        cap: usize,
        allow_http1: bool,
    ) -> Result<TlsServer> {
        let control = standalone(queue, cap);
        let opts = Options(ctx.clone(), Some(options.clone()));
        let mut alpn = vec![b"h2".to_vec()];
        if allow_http1 {
            alpn.push(b"http/1.1".to_vec());
        }
        tls::Server::parse_with_alpn(&opts, &control, Some(alpn))
    }

    pub(crate) fn client_connection(
        client: &TlsClient,
        tcp: &TcpStream,
        host: Option<&str>,
    ) -> std::result::Result<(rustls::Connection, Arc<Vec<ByteReservation>>), &'static str> {
        tls::Side::Client(client, host)
            .connection(tcp)
            .map_err(|error| error.0)
    }

    pub(crate) fn server_connection(
        server: &TlsServer,
        tcp: &TcpStream,
    ) -> std::result::Result<(rustls::Connection, Arc<Vec<ByteReservation>>), &'static str> {
        tls::Side::Server(server)
            .connection(tcp)
            .map_err(|error| error.0)
    }

    pub(crate) fn reserve_connection(
        queue: &Arc<CompletionQueue>,
        cap: usize,
    ) -> Option<ByteReservation> {
        queue
            .reserve_bytes_with_cap(tls::CONNECTION_BYTES, cap)
            .ok()
    }

    /// Inserts a completed TLS connection into the net runtime's socket table
    /// and returns its `node:tls` id for the HTTP/1.1 fallback.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn adopt_http1(
        reactor: &Reactor,
        tcp: TcpStream,
        conn: rustls::Connection,
        tls_bytes: ByteReservation,
        config_bytes: Arc<Vec<ByteReservation>>,
        cap: usize,
        server_auth: Option<Arc<tls::ServerAuthContext>>,
        own_cert_der: Option<Vec<u8>>,
    ) -> std::result::Result<u32, &'static str> {
        tcp.set_nonblocking(true)
            .map_err(|error| NetError::io(error).0)?;
        // REV-1: unique CSPRNG token per adopted socket.
        let session_token = vaeljs_std::crypto::envelope::random_bytes(32).map_err(|_| "EIO")?;
        let net = runtime(reactor, cap).map_err(|error| error.0)?;
        let id = net.shared.id().map_err(|error| error.0)?;
        let socket = Socket {
            stream: PlainStream::Tcp(tcp),
            tls: Some(conn),
            client_auth: None,
            client_name: None,
            // C1-R2: propagate the listener's auth context so the
            // HTTP/1.1 fallback verifies identically to `node:tls`.
            server_auth,
            session_store: None,
            own_cert_der,
            _tls_bytes: Some(tls_bytes),
            _tls_config_bytes: Some(config_bytes),
            read: None,
            received_eof: false,
            writes: VecDeque::new(),
            handshake: None,
            no_delay: None,
            keep_alive_applied: None,
            reset_applied: false,
            attempted: Vec::new(),
            session_token,
        };
        let snapshot = socket.snapshot();
        {
            let mut state = net.shared.lock();
            state.sockets.insert(
                id,
                Meta {
                    kind: Kind::Tls,
                    slot: Slot {
                        snapshot: Some(Arc::new(snapshot)),
                        ..Slot::default()
                    },
                },
            );
            state.adoptions.push_back((id, socket));
            net.shared.notify(&mut state);
        }
        Ok(id)
    }
}
