//! Zero-Tokio `node:quic` driver for VaelJS Lite.
//!
//! A single `HostReactor`-owned driver thread owns the shared sans-I/O QUIC
//! engine and every endpoint socket. Each endpoint has one dedicated blocking
//! receiver thread that wakes the driver when a datagram arrives; commands
//! from JavaScript and QUIC timer deadlines wake the same `Condvar`. There is
//! no polling loop, no Tokio, and no `write_all` on the JS thread.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rquickjs::{Ctx, Function, Object, Promise, Result, String as JsString, TypedArray};
use vaeljs_node_core::quic::{
    Engine, EngineEvent, MAX_DATAGRAM_RECEIVE_BUFFER, Options, QuicError, ReadResult,
    client_config as quic_client_config, server_config as quic_server_config,
};

use crate::native::{make_coded_error, new_null_proto_object, with_uint8_array_bytes_non_shared};
use crate::node_compat::throw_with_code;
use crate::reactor::{CompletionQueue, HostReactor, JsOutcome, OpId};

const RECV_CAPACITY: usize = 65_536;
const MAX_INCOMING_DATAGRAMS: usize = 4096;
const MAX_PENDING_EVENTS: usize = 1024;
const RECEIVE_TIMEOUT: Duration = Duration::from_millis(100);

type Reactor = Rc<RefCell<HostReactor>>;

enum Cmd {
    Listen {
        op: OpId,
        options: Options,
    },
    /// Listen whose bind address was already resolved off the driver thread
    /// (NQUIC-11), so a slow resolver cannot stall every endpoint.
    ListenResolved {
        op: OpId,
        options: Options,
        bind: SocketAddr,
    },
    ListenOn {
        op: OpId,
        endpoint: u32,
        options: Options,
    },
    Connect {
        op: OpId,
        address: String,
        options: Options,
    },
    ConnectOn {
        op: OpId,
        endpoint: u32,
        address: String,
        options: Options,
    },
    /// A connect whose hostname was already resolved off the driver thread.
    ConnectResolved {
        op: OpId,
        endpoint: Option<u32>,
        remote: SocketAddr,
        servername: String,
        options: Options,
        /// Pre-resolved bind address for a fresh endpoint, when the caller
        /// supplied a hostname `address` (NQUIC-11).
        bind: Option<SocketAddr>,
    },
    /// A pre-driver failure (for example DNS resolution) reported as a rejection.
    Fail {
        op: OpId,
        code: String,
        message: String,
    },
    Event {
        op: OpId,
        endpoint: u32,
    },
    OpenStream {
        op: OpId,
        session: u32,
        bidi: bool,
    },
    Write {
        op: OpId,
        session: u32,
        stream: u64,
        data: Vec<u8>,
    },
    End {
        op: OpId,
        session: u32,
        stream: u64,
    },
    Read {
        op: OpId,
        session: u32,
        stream: u64,
        max: usize,
    },
    Reset {
        op: OpId,
        session: u32,
        stream: u64,
        code: u64,
    },
    StopSending {
        op: OpId,
        session: u32,
        stream: u64,
        code: u64,
    },
    SendDatagram {
        op: OpId,
        session: u32,
        data: Vec<u8>,
    },
    SessionClose {
        op: OpId,
        session: u32,
        code: u64,
        reason: String,
    },
    SessionDestroy {
        session: u32,
    },
    EndpointClose {
        op: OpId,
        endpoint: u32,
    },
    EndpointDestroy {
        endpoint: u32,
    },
    Stats {
        op: OpId,
        endpoint: u32,
        session: Option<u32>,
    },
}

impl Cmd {
    /// Operation slot that must be released if the command cannot be queued.
    fn op(&self) -> Option<OpId> {
        match self {
            Cmd::Listen { op, .. }
            | Cmd::ListenResolved { op, .. }
            | Cmd::ListenOn { op, .. }
            | Cmd::Connect { op, .. }
            | Cmd::ConnectOn { op, .. }
            | Cmd::ConnectResolved { op, .. }
            | Cmd::Fail { op, .. }
            | Cmd::Event { op, .. }
            | Cmd::OpenStream { op, .. }
            | Cmd::Write { op, .. }
            | Cmd::End { op, .. }
            | Cmd::Read { op, .. }
            | Cmd::Reset { op, .. }
            | Cmd::StopSending { op, .. }
            | Cmd::SendDatagram { op, .. }
            | Cmd::SessionClose { op, .. }
            | Cmd::EndpointClose { op, .. }
            | Cmd::Stats { op, .. } => Some(*op),
            Cmd::SessionDestroy { .. } | Cmd::EndpointDestroy { .. } => None,
        }
    }
}

#[derive(Default)]
struct State {
    stopped: bool,
    commands: VecDeque<Cmd>,
    incoming: HashMap<u32, VecDeque<(Vec<u8>, SocketAddr)>>,
}

struct Control {
    state: Mutex<State>,
    wake: Condvar,
    queue: Arc<CompletionQueue>,
}

impl Control {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn notify(&self) {
        self.wake.notify_one();
    }

    fn stop(&self) {
        self.lock().stopped = true;
        self.wake.notify_all();
    }

    fn submit(&self, command: Cmd) {
        self.lock().commands.push_back(command);
        self.notify();
    }

    fn push_incoming(&self, endpoint: u32, data: Vec<u8>, from: SocketAddr) {
        {
            let mut state = self.lock();
            let queue = state.incoming.entry(endpoint).or_default();
            if queue.len() < MAX_INCOMING_DATAGRAMS {
                queue.push_back((data, from));
            }
        }
        self.notify();
    }
}

struct EndpointHandle {
    socket: Arc<UdpSocket>,
    stop: Arc<AtomicBool>,
    receiver: Option<JoinHandle<()>>,
}

impl Drop for EndpointHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(receiver) = self.receiver.take() {
            let _ = receiver.join();
        }
    }
}

/// Per-reactor QUIC runtime handle. Dropping it stops and joins all threads.
#[derive(Default)]
pub(crate) struct QuicState {
    runtime: Option<Rc<QuicRuntime>>,
}

impl QuicState {
    /// Stops the QUIC driver and joins every endpoint receiver thread.
    pub(crate) fn clear(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            drop(runtime);
        }
    }
}

struct QuicRuntime {
    control: Arc<Control>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for QuicRuntime {
    fn drop(&mut self) {
        self.control.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn finish_json(queue: &CompletionQueue, op: OpId, json: String) {
    queue.push_resolve(
        op,
        Box::new(move |ctx| {
            Ok(JsOutcome::Resolve(
                JsString::from_str(ctx.clone(), &json)?.into_value(),
            ))
        }),
    );
}

fn finish_error(queue: &CompletionQueue, op: OpId, code: String, message: String) {
    queue.push_resolve(
        op,
        Box::new(move |ctx| {
            let value = make_coded_error(ctx, None, &code, &message)?;
            Ok(JsOutcome::Reject(value))
        }),
    );
}

fn finish_quic_error(queue: &CompletionQueue, op: OpId, error: QuicError) {
    finish_error(queue, op, error.code.to_owned(), error.message);
}

fn parse_address(address: &str) -> std::result::Result<SocketAddr, String> {
    if let Ok(addr) = address.parse::<SocketAddr>() {
        return Ok(addr);
    }
    address
        .to_socket_addrs()
        .ok()
        .and_then(|mut addrs| addrs.next())
        .ok_or_else(|| "Invalid QUIC address".to_owned())
}

fn endpoint_json(endpoint: u32, local: SocketAddr) -> String {
    format!(
        "{{\"id\":{endpoint},\"address\":\"{}\",\"host\":\"{}\",\"family\":\"{}\",\"port\":{}}}",
        local,
        local.ip(),
        if local.is_ipv6() { "IPv6" } else { "IPv4" },
        local.port()
    )
}

/// Structured read result (NQUIC-09): bytes travel as a real `Uint8Array`
/// instead of base64-in-JSON, removing two copies and the +33% encoding
/// from every read chunk. Datagram events keep the base64 framing.
enum ReadPayload {
    Bytes(Vec<u8>),
    Finished,
    Reset(u64),
    Stopped(u64),
}

enum ReadOutcome {
    Data(ReadPayload),
    Blocked,
    Error(QuicError),
}

fn finish_read(queue: &CompletionQueue, op: OpId, payload: ReadPayload) {
    queue.push_resolve(
        op,
        Box::new(move |ctx| {
            // Null-prototype wire object (Sec M1): fields are populated via
            // `.set(...)`, so an `Object.prototype.{data,fin,reset,stopped}`
            // setter installed by guest code must never intercept them.
            let object = new_null_proto_object(ctx)?;
            match payload {
                ReadPayload::Bytes(bytes) => {
                    let data = TypedArray::<u8>::new(ctx.clone(), bytes)?;
                    object.set("data", data)?;
                    object.set("fin", false)?;
                }
                ReadPayload::Finished => {
                    object.set("fin", true)?;
                }
                ReadPayload::Reset(code) => {
                    object.set(
                        "reset",
                        rquickjs::Value::new_number(ctx.clone(), code as f64),
                    )?;
                    object.set("fin", false)?;
                }
                ReadPayload::Stopped(code) => {
                    object.set(
                        "stopped",
                        rquickjs::Value::new_number(ctx.clone(), code as f64),
                    )?;
                    object.set("fin", false)?;
                }
            }
            Ok(JsOutcome::Resolve(object.into_value()))
        }),
    );
}

struct PendingEvent {
    json: String,
    datagram: Option<(u32, usize)>,
}

struct Driver {
    control: Arc<Control>,
    engine: Engine,
    endpoints: HashMap<u32, EndpointHandle>,
    pending_events: HashMap<u32, VecDeque<PendingEvent>>,
    pending_datagram_bytes: HashMap<(u32, u32), usize>,
    event_waiters: HashMap<u32, VecDeque<OpId>>,
    read_waiters: HashMap<(u32, u64), VecDeque<(OpId, usize)>>,
}

impl Driver {
    fn run(control: Arc<Control>) {
        let mut driver = Self {
            control,
            engine: Engine::new(),
            endpoints: HashMap::new(),
            pending_events: HashMap::new(),
            pending_datagram_bytes: HashMap::new(),
            event_waiters: HashMap::new(),
            read_waiters: HashMap::new(),
        };
        driver.loop_forever();
    }

    fn queue(&self) -> &Arc<CompletionQueue> {
        &self.control.queue
    }

    fn loop_forever(&mut self) {
        loop {
            let (commands, stopped) = {
                let mut state = self.control.lock();
                loop {
                    let incoming_empty = state.incoming.values().all(VecDeque::is_empty);
                    if state.stopped || !state.commands.is_empty() || !incoming_empty {
                        break;
                    }
                    let now = Instant::now();
                    let timeout = self
                        .earliest_timeout(now)
                        .map_or(Duration::from_secs(3600), |deadline| {
                            deadline.saturating_duration_since(now)
                        })
                        .min(Duration::from_secs(3600));
                    let (guard, wait) = self
                        .control
                        .wake
                        .wait_timeout(state, timeout)
                        .unwrap_or_else(|err| err.into_inner());
                    state = guard;
                    // A timer deadline elapsed: leave the wait loop so
                    // `pump_endpoints` runs quinn's handshake/idle/ack timers
                    // instead of spinning on a zero timeout.
                    if wait.timed_out() || timeout.is_zero() {
                        break;
                    }
                }
                let commands = state.commands.drain(..).collect::<Vec<_>>();
                let stopped = state.stopped;
                (commands, stopped)
            };
            if stopped {
                break;
            }
            for command in commands {
                self.handle(command);
            }
            self.pump_endpoints();
        }
        self.shutdown();
    }

    fn earliest_timeout(&self, now: Instant) -> Option<Instant> {
        let mut earliest: Option<Instant> = None;
        for endpoint in self.endpoints.keys().copied() {
            if let Some(deadline) = self.engine.next_timeout(endpoint, now) {
                earliest = Some(earliest.map_or(deadline, |current| current.min(deadline)));
            }
        }
        earliest
    }

    fn handle(&mut self, command: Cmd) {
        let now = Instant::now();
        let queue = Arc::clone(self.queue());
        match command {
            Cmd::Listen { op, options } => match self.listen(options) {
                Ok(json) => finish_json(&queue, op, json),
                Err(error) => finish_quic_error(&queue, op, error),
            },
            Cmd::ListenResolved { op, options, bind } => {
                match self.listen_resolved(options, bind) {
                    Ok(json) => finish_json(&queue, op, json),
                    Err(error) => finish_quic_error(&queue, op, error),
                }
            }
            Cmd::ListenOn {
                op,
                endpoint,
                options,
            } => match self.listen_on(endpoint, options) {
                Ok(()) => finish_json(&queue, op, "null".to_owned()),
                Err(error) => finish_quic_error(&queue, op, error),
            },
            Cmd::Connect {
                op,
                address,
                options,
            } => match self.connect(address, options) {
                Ok(json) => {
                    finish_json(&queue, op, json);
                    self.pump_endpoints();
                }
                Err(error) => finish_quic_error(&queue, op, error),
            },
            Cmd::ConnectOn {
                op,
                endpoint,
                address,
                options,
            } => match self.connect_on(endpoint, address, options) {
                Ok(json) => finish_json(&queue, op, json),
                Err(error) => finish_quic_error(&queue, op, error),
            },
            Cmd::ConnectResolved {
                op,
                endpoint,
                remote,
                servername,
                mut options,
                bind,
            } => {
                options.servername = Some(servername.clone());
                match self.connect_resolved_bound(endpoint, remote, servername, options, bind) {
                    Ok(json) => {
                        finish_json(&queue, op, json);
                        self.pump_endpoints();
                    }
                    Err(error) => finish_quic_error(&queue, op, error),
                }
            }
            Cmd::Fail { op, code, message } => finish_error(&queue, op, code, message),
            Cmd::Event { op, endpoint } => self.park_event(op, endpoint),
            Cmd::OpenStream { op, session, bidi } => {
                match self.engine.open_stream(session, bidi, now) {
                    Ok(stream) => finish_json(&queue, op, format!("{{\"stream\":{stream}}}")),
                    Err(error) => finish_quic_error(&queue, op, error),
                }
                self.wake_session(session);
            }
            Cmd::Write {
                op,
                session,
                stream,
                data,
            } => match self.engine.write_stream(session, stream, &data) {
                Ok(result) => {
                    finish_json(&queue, op, format!("{{\"buffered\":{}}}", result.buffered));
                    self.wake_session(session);
                }
                Err(error) => finish_quic_error(&queue, op, error),
            },
            Cmd::End {
                op,
                session,
                stream,
            } => {
                match self.engine.end_stream(session, stream, now) {
                    Ok(()) => finish_json(&queue, op, "null".to_owned()),
                    Err(error) => finish_quic_error(&queue, op, error),
                }
                self.wake_session(session);
            }
            Cmd::Read {
                op,
                session,
                stream,
                max,
            } => self.park_read(op, session, stream, max),
            Cmd::Reset {
                op,
                session,
                stream,
                code,
            } => {
                match self.engine.reset_stream(session, stream, code, now) {
                    Ok(()) => finish_json(&queue, op, "null".to_owned()),
                    Err(error) => finish_quic_error(&queue, op, error),
                }
                self.wake_session(session);
            }
            Cmd::StopSending {
                op,
                session,
                stream,
                code,
            } => {
                match self.engine.stop_stream(session, stream, code, now) {
                    Ok(()) => finish_json(&queue, op, "null".to_owned()),
                    Err(error) => finish_quic_error(&queue, op, error),
                }
                self.wake_session(session);
            }
            Cmd::SendDatagram { op, session, data } => {
                match self.engine.send_datagram(session, &data) {
                    Ok(()) => finish_json(&queue, op, "null".to_owned()),
                    Err(error) => finish_quic_error(&queue, op, error),
                }
                self.wake_session(session);
            }
            Cmd::SessionClose {
                op,
                session,
                code,
                reason,
            } => {
                let result = self.engine.close_session(session, code, &reason, now);
                self.release_session_datagrams(session);
                match result {
                    Ok(()) => finish_json(&queue, op, "null".to_owned()),
                    Err(error) => finish_quic_error(&queue, op, error),
                }
                self.wake_session(session);
            }
            Cmd::SessionDestroy { session } => {
                let endpoint = self.engine.endpoint_for_session(session);
                self.engine.destroy_session(session);
                self.release_session_datagrams(session);
                self.fail_session_waiters(session);
                if let Some(endpoint) = endpoint {
                    self.control.notify();
                    self.deliver_or_store(
                        endpoint,
                        format!(
                            "{{\"type\":\"close\",\"endpoint\":{endpoint},\"session\":{session},\"code\":\"ERR_QUIC_LOCAL_CLOSE\",\"message\":\"session destroyed\",\"errorCode\":0,\"remote\":false}}"
                        ),
                        None,
                    );
                }
            }
            Cmd::EndpointClose { op, endpoint } => {
                self.engine
                    .close_endpoint(endpoint, 0, "endpoint closed", now);
                self.pump_endpoint(endpoint);
                self.fail_endpoint_waiters(endpoint);
                self.endpoints.remove(&endpoint);
                self.engine.remove_endpoint(endpoint);
                // NQUIC-07: do not retain an incoming queue (or its key in
                // the per-wakeup emptiness scan) for a dead endpoint.
                self.control.lock().incoming.remove(&endpoint);
                finish_json(&queue, op, "null".to_owned());
            }
            Cmd::EndpointDestroy { endpoint } => {
                self.fail_endpoint_waiters(endpoint);
                self.endpoints.remove(&endpoint);
                self.engine.remove_endpoint(endpoint);
                self.control.lock().incoming.remove(&endpoint);
            }
            Cmd::Stats {
                op,
                endpoint,
                session,
            } => match self.engine.stats_json(endpoint, session) {
                Ok(json) => finish_json(&queue, op, json),
                Err(error) => finish_quic_error(&queue, op, error),
            },
        }
    }

    fn listen(&mut self, options: Options) -> std::result::Result<String, QuicError> {
        let address = options.address.as_deref().unwrap_or("0.0.0.0:0");
        let (socket, local) = bind(address)?;
        self.listen_bound(options, socket, local)
    }

    /// Listen on an already-resolved bind address (NQUIC-11): the only
    /// blocking step left on the driver thread is the `bind` syscall itself.
    fn listen_resolved(
        &mut self,
        options: Options,
        bind_address: SocketAddr,
    ) -> std::result::Result<String, QuicError> {
        let (socket, local) = bind_addr(bind_address)?;
        self.listen_bound(options, socket, local)
    }

    fn listen_bound(
        &mut self,
        options: Options,
        socket: UdpSocket,
        local: SocketAddr,
    ) -> std::result::Result<String, QuicError> {
        let server = quic_server_config(&options)?;
        let endpoint = self.engine.add_endpoint(Some(server))?;
        self.engine
            .set_handshake_timeout(endpoint, options.handshake_timeout());
        if let Err(error) = self.start_endpoint(endpoint, socket) {
            self.engine.remove_endpoint(endpoint);
            return Err(error);
        }
        self.pump_endpoint(endpoint);
        Ok(endpoint_json(endpoint, local))
    }

    fn listen_on(&mut self, endpoint: u32, options: Options) -> std::result::Result<(), QuicError> {
        let server = quic_server_config(&options)?;
        self.engine.enable_server(endpoint, server)?;
        self.engine
            .set_handshake_timeout(endpoint, options.handshake_timeout());
        self.control.notify();
        Ok(())
    }

    fn connect(
        &mut self,
        address: String,
        mut options: Options,
    ) -> std::result::Result<String, QuicError> {
        let remote = parse_address(&address)
            .map_err(|_| QuicError::invalid("Invalid QUIC remote address"))?;
        let servername = options.server_name_for(&address);
        options.servername = Some(servername.clone());
        self.connect_resolved(None, remote, servername, options)
    }

    fn connect_on(
        &mut self,
        endpoint: u32,
        address: String,
        mut options: Options,
    ) -> std::result::Result<String, QuicError> {
        let remote = parse_address(&address)
            .map_err(|_| QuicError::invalid("Invalid QUIC remote address"))?;
        let servername = options.server_name_for(&address);
        options.servername = Some(servername.clone());
        self.connect_resolved(Some(endpoint), remote, servername, options)
    }

    /// Creates a client session against an already-resolved address.
    ///
    /// Kept separate from hostname parsing so DNS can run on a worker thread
    /// instead of stalling the single QUIC driver thread.
    fn connect_resolved(
        &mut self,
        existing: Option<u32>,
        remote: SocketAddr,
        servername: String,
        options: Options,
    ) -> std::result::Result<String, QuicError> {
        self.connect_resolved_bound(existing, remote, servername, options, None)
    }

    fn connect_resolved_bound(
        &mut self,
        existing: Option<u32>,
        remote: SocketAddr,
        servername: String,
        options: Options,
        bind_address: Option<SocketAddr>,
    ) -> std::result::Result<String, QuicError> {
        let (client, _) = quic_client_config(&options, &remote.to_string())?;
        let now = Instant::now();
        let (endpoint, local) = match existing {
            Some(endpoint) => {
                let local = self.endpoints.get(&endpoint).map_or_else(
                    || "0.0.0.0:0".to_owned(),
                    |handle| {
                        handle
                            .socket
                            .local_addr()
                            .map_or_else(|_| "0.0.0.0:0".to_owned(), |addr| addr.to_string())
                    },
                );
                (endpoint, local)
            }
            None => {
                let (socket, local) = match bind_address {
                    Some(bind_address) => bind_addr(bind_address)?,
                    None => {
                        let bind_address = options.address.as_deref().unwrap_or("0.0.0.0:0");
                        bind(bind_address)?
                    }
                };
                let endpoint = self.engine.add_endpoint(None)?;
                if let Err(error) = self.start_endpoint(endpoint, socket) {
                    self.engine.remove_endpoint(endpoint);
                    return Err(error);
                }
                (endpoint, local.to_string())
            }
        };
        let session = match self
            .engine
            .connect(endpoint, remote, client, &servername, now)
        {
            Ok(session) => session,
            Err(error) => {
                if existing.is_none() {
                    // Roll back the endpoint slot, socket, and receiver thread.
                    self.endpoints.remove(&endpoint);
                    self.engine.remove_endpoint(endpoint);
                }
                return Err(error);
            }
        };
        self.engine
            .arm_handshake_timeout(session, options.handshake_timeout(), now);
        if existing.is_none() {
            self.control.notify();
        }
        Ok(format!(
            "{{\"endpoint\":{endpoint},\"session\":{session},\"address\":\"{}\",\"remote\":\"{}\",\"servername\":{},\"connected\":false}}",
            local,
            remote,
            serde_json::to_string(&servername)
                .map_err(|error| QuicError::new("EIO", format!("QUIC servername: {error}")))?
        ))
    }

    fn start_endpoint(
        &mut self,
        endpoint: u32,
        socket: UdpSocket,
    ) -> std::result::Result<(), QuicError> {
        let socket = Arc::new(socket);
        let receiver_socket = socket
            .try_clone()
            .map_err(|error| QuicError::new("EIO", format!("QUIC socket clone failed: {error}")))?;
        receiver_socket
            .set_read_timeout(Some(RECEIVE_TIMEOUT))
            .map_err(|error| {
                QuicError::new("EIO", format!("QUIC socket timeout failed: {error}"))
            })?;
        let control = Arc::clone(&self.control);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let receiver = thread::Builder::new()
            .name("vaeljs-quic-rx".into())
            .spawn(move || {
                let mut buffer = vec![0u8; RECV_CAPACITY];
                while !thread_stop.load(Ordering::Acquire) {
                    match receiver_socket.recv_from(&mut buffer) {
                        Ok((size, from)) => {
                            control.push_incoming(endpoint, buffer[..size].to_vec(), from)
                        }
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::WouldBlock
                                    | io::ErrorKind::TimedOut
                                    | io::ErrorKind::Interrupted
                                    // Windows returns WSAECONNRESET for a prior
                                    // datagram to an unreachable peer.
                                    | io::ErrorKind::ConnectionReset
                                    | io::ErrorKind::ConnectionAborted
                                    | io::ErrorKind::ConnectionRefused
                            ) => {}
                        Err(_) => thread::sleep(Duration::from_millis(10)),
                    }
                }
            })
            .map_err(|error| QuicError::new("EIO", format!("QUIC receiver failed: {error}")))?;
        self.endpoints.insert(
            endpoint,
            EndpointHandle {
                socket,
                stop,
                receiver: Some(receiver),
            },
        );
        Ok(())
    }

    fn wake_session(&mut self, session: u32) {
        if self.engine.endpoint_for_session(session).is_some() {
            self.control.notify();
        }
    }

    fn pump_endpoints(&mut self) {
        let endpoints: Vec<u32> = self.endpoints.keys().copied().collect();
        for endpoint in endpoints {
            self.pump_endpoint(endpoint);
        }
        let keys: Vec<(u32, u64)> = self.read_waiters.keys().copied().collect();
        for key in keys {
            while let Some(&(op, max)) = self
                .read_waiters
                .get(&key)
                .and_then(|waiters| waiters.front())
            {
                match self.read_once(key.0, key.1, max) {
                    ReadOutcome::Data(payload) => {
                        if let Some(waiters) = self.read_waiters.get_mut(&key) {
                            waiters.pop_front();
                        }
                        finish_read(self.queue(), op, payload);
                    }
                    ReadOutcome::Error(error) => {
                        if let Some(waiters) = self.read_waiters.get_mut(&key) {
                            waiters.pop_front();
                        }
                        finish_quic_error(self.queue(), op, error);
                    }
                    ReadOutcome::Blocked => break,
                }
            }
            if self.read_waiters.get(&key).is_none_or(VecDeque::is_empty) {
                self.read_waiters.remove(&key);
                self.engine.clear_pending_read(key.0, key.1);
            }
        }
    }

    fn pump_endpoint(&mut self, endpoint: u32) {
        let now = Instant::now();
        self.engine.clear_session_datagram_holds(endpoint);
        for ((queued_endpoint, session), bytes) in &self.pending_datagram_bytes {
            if *queued_endpoint == endpoint && *bytes > 0 {
                self.engine
                    .set_session_datagram_hold(endpoint, *session, *bytes);
            }
        }
        let datagrams: Vec<(Vec<u8>, SocketAddr)> = {
            let mut state = self.control.lock();
            let drained = state
                .incoming
                .get_mut(&endpoint)
                .map(|queue| queue.drain(..).collect())
                .unwrap_or_default();
            // NQUIC-07: an empty queue key would otherwise live forever and
            // be scanned on every driver wakeup.
            if state
                .incoming
                .get(&endpoint)
                .is_some_and(VecDeque::is_empty)
            {
                state.incoming.remove(&endpoint);
            }
            drained
        };
        let mut transmits = Vec::new();
        for (data, from) in datagrams {
            if let Ok(mut replies) = self.engine.handle_datagram(endpoint, data, from, now) {
                transmits.append(&mut replies);
            }
        }
        if let Ok(mut produced) = self.engine.poll(endpoint, now) {
            transmits.append(&mut produced);
        }
        self.engine.note_transmits(endpoint, &transmits);
        if let Some(handle) = self.endpoints.get(&endpoint) {
            for transmit in transmits {
                // One send syscall per datagram; UDP loss is handled by QUIC.
                let _ = handle.socket.send_to(&transmit.data, transmit.destination);
            }
        }
        self.dispatch_events(endpoint);
    }

    fn apply_closed_sessions(&mut self, endpoint: u32) -> Vec<u32> {
        let closed = self.engine.drain_closed_sessions(endpoint);
        for session in &closed {
            self.engine.set_session_datagram_hold(endpoint, *session, 0);
            self.release_session_datagrams(*session);
        }
        closed
    }

    fn sync_pending_read(&mut self, session: u32, stream: u64) {
        let waiting = self
            .read_waiters
            .get(&(session, stream))
            .is_some_and(|waiters| !waiters.is_empty());
        if waiting {
            self.engine.note_pending_read(session, stream);
        } else {
            self.engine.clear_pending_read(session, stream);
        }
    }

    fn dispatch_events(&mut self, endpoint: u32) {
        self.apply_closed_sessions(endpoint);
        loop {
            let queue_full = self
                .pending_events
                .get(&endpoint)
                .is_some_and(|queue| queue.len() >= MAX_PENDING_EVENTS);
            let has_waiter = self
                .event_waiters
                .get(&endpoint)
                .is_some_and(|waiters| !waiters.is_empty());
            if queue_full && !has_waiter {
                // Leave events queued in the engine; it pauses polling at the
                // same cap and resumes once JavaScript drains the queue.
                break;
            }
            let Some(event) = self.engine.take_event(endpoint) else {
                break;
            };
            let (session, stream) = event_target(&event);
            // Only receive-side progress (`Readable`) may be consumed by a
            // parked read. `StreamReset`, `Finished`, and `Stopped` always
            // reach JS so the wrapper's reset/finish/stop handlers retire
            // it and emit `error`/`close` even when a reader is parked
            // (NQUIC-05); the parked read itself then settles with the
            // reset result on the next `pump_endpoints` pass.
            let consume_read =
                matches!(&event, vaeljs_node_core::quic::EngineEvent::Readable { .. });
            if consume_read {
                let key = (session, stream);
                if let Some(waiters) = self.read_waiters.get_mut(&key)
                    && let Some((op, max)) = waiters.pop_front()
                {
                    match self.read_once(session, stream, max) {
                        ReadOutcome::Data(payload) => {
                            finish_read(self.queue(), op, payload);
                            self.sync_pending_read(session, stream);
                            continue;
                        }
                        ReadOutcome::Error(error) => {
                            finish_quic_error(self.queue(), op, error);
                            self.sync_pending_read(session, stream);
                            continue;
                        }
                        ReadOutcome::Blocked => {
                            self.read_waiters
                                .entry(key)
                                .or_default()
                                .push_front((op, max));
                        }
                    }
                    self.sync_pending_read(session, stream);
                }
            }
            self.store_event(endpoint, event);
        }
    }

    /// Buffers one engine event into the adapter queue, applying the shared
    /// datagram cap and purging adapter datagrams on peer close.
    #[cfg(test)]
    fn buffer_stored_event(&mut self, endpoint: u32) -> bool {
        self.apply_closed_sessions(endpoint);
        let Some(event) = self.engine.take_event(endpoint) else {
            return false;
        };
        self.store_event(endpoint, event);
        true
    }

    fn store_event(&mut self, endpoint: u32, event: EngineEvent) {
        if let EngineEvent::ConnectionLost { session, .. } = &event {
            self.release_session_datagrams(*session);
        }
        let datagram = match &event {
            EngineEvent::Datagram { session, data, .. } => Some((*session, data.len())),
            _ => None,
        };
        let json = event.to_json();
        self.deliver_or_store(endpoint, json, datagram);
    }

    #[cfg(test)]
    fn combined_datagram_bytes(&self, endpoint: u32, session: u32) -> usize {
        self.pending_datagram_bytes
            .get(&(endpoint, session))
            .copied()
            .unwrap_or(0)
            .saturating_add(self.engine.session_queued_datagram_bytes(endpoint, session))
    }

    fn deliver_or_store(&mut self, endpoint: u32, json: String, datagram: Option<(u32, usize)>) {
        if let Some(waiters) = self.event_waiters.get_mut(&endpoint)
            && let Some(op) = waiters.pop_front()
        {
            finish_json(self.queue(), op, json);
            return;
        }
        if self
            .pending_events
            .get(&endpoint)
            .is_some_and(|queue| queue.len() >= MAX_PENDING_EVENTS)
        {
            // `dispatch_events` stops before this cap; never silently overwrite.
            return;
        }
        if let Some((session, len)) = datagram {
            let adapter_used = self
                .pending_datagram_bytes
                .get(&(endpoint, session))
                .copied()
                .unwrap_or(0);
            let engine_used = self.engine.session_queued_datagram_bytes(endpoint, session);
            if adapter_used.saturating_add(engine_used).saturating_add(len)
                > MAX_DATAGRAM_RECEIVE_BUFFER
            {
                // Drop an undelivered unreliable datagram. `take_event` already
                // released the engine charge; do not queue a second copy.
                return;
            }
            self.pending_datagram_bytes
                .insert((endpoint, session), adapter_used.saturating_add(len));
        }
        let queue = self.pending_events.entry(endpoint).or_default();
        queue.push_back(PendingEvent { json, datagram });
    }

    fn pop_pending_event(&mut self, endpoint: u32) -> Option<PendingEvent> {
        self.apply_closed_sessions(endpoint);
        let event = self
            .pending_events
            .get_mut(&endpoint)
            .and_then(VecDeque::pop_front)?;
        if let Some((session, len)) = event.datagram {
            let key = (endpoint, session);
            let remove = if let Some(total) = self.pending_datagram_bytes.get_mut(&key) {
                *total = total.saturating_sub(len);
                *total == 0
            } else {
                false
            };
            if remove {
                self.pending_datagram_bytes.remove(&key);
            }
        }
        Some(event)
    }

    fn release_session_datagrams(&mut self, session: u32) {
        for queue in self.pending_events.values_mut() {
            queue.retain(|event| {
                !matches!(event.datagram, Some((queued_session, _)) if queued_session == session)
            });
        }
        self.pending_events.retain(|_, queue| !queue.is_empty());
        self.pending_datagram_bytes
            .retain(|(_, queued_session), _| *queued_session != session);
    }

    fn park_event(&mut self, op: OpId, endpoint: u32) {
        if !self.engine.has_endpoint(endpoint) {
            finish_json(self.queue(), op, "null".to_owned());
            return;
        }
        self.pump_endpoint(endpoint);
        if let Some(event) = self.pop_pending_event(endpoint) {
            finish_json(self.queue(), op, event.json);
            return;
        }
        self.event_waiters
            .entry(endpoint)
            .or_default()
            .push_back(op);
    }

    fn park_read(&mut self, op: OpId, session: u32, stream: u64, max: usize) {
        match self.read_once(session, stream, max) {
            ReadOutcome::Data(payload) => finish_read(self.queue(), op, payload),
            ReadOutcome::Error(error) => finish_quic_error(self.queue(), op, error),
            ReadOutcome::Blocked => {
                self.read_waiters
                    .entry((session, stream))
                    .or_default()
                    .push_back((op, max));
                self.engine.note_pending_read(session, stream);
            }
        }
    }

    fn read_once(&mut self, session: u32, stream: u64, max: usize) -> ReadOutcome {
        match self.engine.read_stream(session, stream, max) {
            Ok(ReadResult::Data(bytes)) => ReadOutcome::Data(ReadPayload::Bytes(bytes)),
            Ok(ReadResult::Finished) => ReadOutcome::Data(ReadPayload::Finished),
            Ok(ReadResult::Reset(code)) => ReadOutcome::Data(ReadPayload::Reset(code)),
            Ok(ReadResult::Stopped(code)) => ReadOutcome::Data(ReadPayload::Stopped(code)),
            Ok(ReadResult::Blocked) => ReadOutcome::Blocked,
            Err(error) => ReadOutcome::Error(error),
        }
    }

    fn fail_session_waiters(&mut self, session: u32) {
        let keys: Vec<(u32, u64)> = self
            .read_waiters
            .keys()
            .filter(|(id, _)| *id == session)
            .copied()
            .collect();
        for key in keys {
            if let Some(waiters) = self.read_waiters.remove(&key) {
                for (op, _) in waiters {
                    finish_error(
                        self.queue(),
                        op,
                        "ERR_QUIC_CLOSED".to_owned(),
                        "QUIC session is closed".to_owned(),
                    );
                }
                self.engine.abandon_pending_read(key.0, key.1);
            }
        }
    }

    fn fail_endpoint_waiters(&mut self, endpoint: u32) {
        if let Some(waiters) = self.event_waiters.remove(&endpoint) {
            for op in waiters {
                finish_json(self.queue(), op, "null".to_owned());
            }
        }
        self.pending_events.remove(&endpoint);
        self.pending_datagram_bytes
            .retain(|(queued_endpoint, _), _| *queued_endpoint != endpoint);
    }

    fn shutdown(&mut self) {
        // NQUIC-10: signal every receiver first so their 100 ms read
        // timeouts overlap, instead of joining them one by one on the
        // teardown path (up to ~1.6 s for 16 endpoints).
        for handle in self.endpoints.values() {
            handle.stop.store(true, Ordering::Release);
        }
        self.endpoints.clear();
        self.control.lock().incoming.clear();
        self.pending_events.clear();
        self.pending_datagram_bytes.clear();
        self.event_waiters.clear();
        self.read_waiters.clear();
    }
}

fn event_target(event: &vaeljs_node_core::quic::EngineEvent) -> (u32, u64) {
    use vaeljs_node_core::quic::EngineEvent as E;
    match event {
        E::IncomingSession { session, .. }
        | E::Connected { session, .. }
        | E::ConnectionLost { session, .. }
        | E::StreamOpened { session, .. }
        | E::Readable { session, .. }
        | E::StreamReset { session, .. }
        | E::Writable { session, .. }
        | E::Finished { session, .. }
        | E::Stopped { session, .. }
        | E::Datagram { session, .. } => {
            let stream = match event {
                E::StreamOpened { stream, .. }
                | E::Readable { stream, .. }
                | E::StreamReset { stream, .. }
                | E::Writable { stream, .. }
                | E::Finished { stream, .. }
                | E::Stopped { stream, .. } => *stream,
                _ => 0,
            };
            (*session, stream)
        }
    }
}

/// Binds a UDP socket at an already-resolved address and applies the
/// driver's 1 ms write timeout (Sec M4). Every bound QUIC socket must go
/// through this helper: the driver socket stays blocking so the receiver
/// thread parks in `recv_from` instead of spinning, and the short write
/// timeout bounds the one blocking send path; QUIC retransmits anything
/// the kernel refuses.
fn bind_addr(addr: SocketAddr) -> std::result::Result<(UdpSocket, SocketAddr), QuicError> {
    let socket = UdpSocket::bind(addr)
        .map_err(|error| QuicError::new("EADDRINUSE", format!("QUIC bind failed: {error}")))?;
    socket
        .set_write_timeout(Some(Duration::from_millis(1)))
        .map_err(|error| QuicError::new("EIO", format!("QUIC send timeout failed: {error}")))?;
    let local = socket
        .local_addr()
        .map_err(|error| QuicError::new("EIO", format!("QUIC address failed: {error}")))?;
    Ok((socket, local))
}

fn bind(address: &str) -> std::result::Result<(UdpSocket, SocketAddr), QuicError> {
    let addr =
        parse_address(address).map_err(|_| QuicError::invalid("Invalid QUIC bind address"))?;
    bind_addr(addr)
}

fn pending<'js>(ctx: &Ctx<'js>, reactor: &mut HostReactor) -> Result<(OpId, Object<'js>)> {
    let out = new_null_proto_object(ctx)?;
    let (op_id, promise): (_, Promise<'js>) = reactor.create_promise(ctx, false, None)?;
    if let Err(error) = out
        .set("0", promise)
        .and_then(|()| out.set("1", op_id as f64))
    {
        reactor.cancel_op(op_id);
        return Err(error);
    }
    Ok((op_id, out))
}

fn ensure_runtime(reactor: &mut HostReactor) -> std::result::Result<Rc<QuicRuntime>, QuicError> {
    // Defense in depth: even if `node_compat` were ever enabled without host
    // workers, never spawn the QUIC driver thread.
    if !reactor.allow_host_workers() {
        return Err(QuicError::new(
            "EACCES",
            "QUIC is not available in this runtime",
        ));
    }
    if let Some(runtime) = reactor.quic.runtime.as_ref() {
        return Ok(runtime.clone());
    }
    let control = Arc::new(Control {
        state: Mutex::new(State::default()),
        wake: Condvar::new(),
        queue: reactor.completions_handle(),
    });
    let thread = thread::Builder::new()
        .name("vaeljs-quic".into())
        .spawn({
            let control = Arc::clone(&control);
            move || Driver::run(control)
        })
        .map_err(|error| QuicError::new("EIO", format!("QUIC driver failed: {error}")))?;
    let runtime = Rc::new(QuicRuntime {
        control,
        thread: Some(thread),
    });
    reactor.quic.runtime = Some(runtime.clone());
    Ok(runtime)
}

fn submit(
    reactor: &mut HostReactor,
    command: Cmd,
) -> std::result::Result<Rc<QuicRuntime>, QuicError> {
    let op = command.op();
    let runtime = match ensure_runtime(reactor) {
        Ok(runtime) => runtime,
        Err(error) => {
            // A failed dispatch must not leak the allocated `OpId`, its
            // pending promise, or its in-flight ref count.
            if let Some(op) = op {
                reactor.cancel_op(op);
            }
            return Err(error);
        }
    };
    runtime.control.submit(command);
    Ok(runtime)
}

/// Submits a connect command, resolving hostnames on a worker thread.
///
/// Literal IP addresses skip the worker entirely. A hostname is resolved off
/// the isolate and off the single QUIC driver thread, then handed back as a
/// [`Cmd::ConnectResolved`] command.
fn submit_connect(
    reactor: &mut HostReactor,
    ctx: &Ctx<'_>,
    op: OpId,
    endpoint: Option<u32>,
    address: String,
    options: Options,
) -> Result<()> {
    let bind_literal = options
        .address
        .as_deref()
        .is_none_or(|bind| bind.parse::<SocketAddr>().is_ok());
    let literal = address.parse::<SocketAddr>().is_ok() && (endpoint.is_some() || bind_literal);
    if literal {
        let command = match endpoint {
            Some(endpoint) => Cmd::ConnectOn {
                op,
                endpoint,
                address,
                options,
            },
            None => Cmd::Connect {
                op,
                address,
                options,
            },
        };
        submit(reactor, command).map_err(|error| {
            throw_with_code(ctx, Some("Error"), Some(error.code), &error.message)
        })?;
        return Ok(());
    }
    let runtime = match ensure_runtime(reactor) {
        Ok(runtime) => runtime,
        Err(error) => {
            reactor.cancel_op(op);
            return Err(throw_with_code(
                ctx,
                Some("Error"),
                Some(error.code),
                &error.message,
            ));
        }
    };
    let control = Arc::clone(&runtime.control);
    let fallback = options.clone();
    let fallback_address = address.clone();
    let job = Box::new(move || match parse_address(&address) {
        Ok(remote) => {
            // NQUIC-11: resolve a hostname bind address here too, so the
            // driver thread never blocks in DNS for `connect` either.
            let bind = match (&options.address, endpoint) {
                (Some(bind_address), None) => match parse_address(bind_address) {
                    Ok(bind) => Some(bind),
                    Err(_) => {
                        control.submit(Cmd::Fail {
                            op,
                            code: "ERR_INVALID_ARG_VALUE".to_owned(),
                            message: "Invalid QUIC bind address".to_owned(),
                        });
                        return;
                    }
                },
                _ => None,
            };
            let servername = options.server_name_for(&address);
            control.submit(Cmd::ConnectResolved {
                op,
                endpoint,
                remote,
                servername,
                options,
                bind,
            });
        }
        Err(_) => control.submit(Cmd::Fail {
            op,
            code: "ERR_INVALID_ARG_VALUE".to_owned(),
            message: "Invalid QUIC remote address".to_owned(),
        }),
    });
    if reactor.spawn_worker(job).is_ok() {
        return Ok(());
    }
    // No worker pool: fall back to the driver's synchronous resolver.
    let command = match endpoint {
        Some(endpoint) => Cmd::ConnectOn {
            op,
            endpoint,
            address: fallback_address,
            options: fallback,
        },
        None => Cmd::Connect {
            op,
            address: fallback_address,
            options: fallback,
        },
    };
    submit(reactor, command)
        .map_err(|error| throw_with_code(ctx, Some("Error"), Some(error.code), &error.message))?;
    Ok(())
}

/// Submits a listen command, resolving a hostname bind address on a worker
/// thread (NQUIC-11) so the single QUIC driver thread never blocks in DNS.
/// Literal bind addresses go straight to the driver as
/// [`Cmd::ListenResolved`]; without a worker pool the driver-side
/// synchronous resolver remains the fallback.
fn submit_listen(
    reactor: &mut HostReactor,
    ctx: &Ctx<'_>,
    op: OpId,
    options: Options,
) -> Result<()> {
    let address = options
        .address
        .clone()
        .unwrap_or_else(|| "0.0.0.0:0".to_owned());
    if let Ok(bind) = address.parse::<SocketAddr>() {
        return submit(reactor, Cmd::ListenResolved { op, options, bind })
            .map_err(|error| throw_with_code(ctx, Some("Error"), Some(error.code), &error.message))
            .map(|_| ());
    }
    let runtime = match ensure_runtime(reactor) {
        Ok(runtime) => runtime,
        Err(error) => {
            reactor.cancel_op(op);
            return Err(throw_with_code(
                ctx,
                Some("Error"),
                Some(error.code),
                &error.message,
            ));
        }
    };
    let control = Arc::clone(&runtime.control);
    let fallback = options.clone();
    let job = Box::new(move || match parse_address(&address) {
        Ok(bind) => control.submit(Cmd::ListenResolved { op, options, bind }),
        Err(_) => control.submit(Cmd::Fail {
            op,
            code: "ERR_INVALID_ARG_VALUE".to_owned(),
            message: "Invalid QUIC bind address".to_owned(),
        }),
    });
    if reactor.spawn_worker(job).is_ok() {
        return Ok(());
    }
    submit(
        reactor,
        Cmd::Listen {
            op,
            options: fallback,
        },
    )
    .map_err(|error| throw_with_code(ctx, Some("Error"), Some(error.code), &error.message))?;
    Ok(())
}

fn deny(ctx: &Ctx<'_>) -> Result<()> {
    Err(throw_with_code(
        ctx,
        Some("Error"),
        Some("EACCES"),
        "QUIC is not available in this runtime",
    ))
}

fn options_from(reactor: &HostReactor, raw: String) -> std::result::Result<Options, QuicError> {
    let _ = reactor;
    Options::parse(&raw)
}

pub(super) fn install<'js>(ctx: &Ctx<'js>, host: &Object<'js>, reactor: &Reactor) -> Result<()> {
    host.set("hasQuic", reactor.borrow().allow_host_workers())?;
    // NQUIC-14 (Sec L4): when host workers are denied, do not bind any
    // `quic*` host functions at all. `host.hasQuic === false` already
    // gates the JS surface (`node:quic` group, `module.isBuiltin`,
    // `process.features.quic`); skipping the bindings keeps the host
    // object itself consistent with that surface.
    if !reactor.borrow().allow_host_workers() {
        return Ok(());
    }
    macro_rules! bind {
        ($name:literal, |$r:ident $(, $arg:ident : $ty:ty)*| -> $ret:ty $body:block) => {{
            let reactor = reactor.clone();
            host.set($name, Function::new(ctx.clone(), move |$($arg: $ty),*| -> $ret {
                let $r = &mut *reactor.borrow_mut();
                $body
            })?)?;
        }};
        ($name:literal, |$r:ident $(, $arg:ident : $ty:ty)*| $body:expr) => {{
            let reactor = reactor.clone();
            host.set($name, Function::new(ctx.clone(), move |$($arg: $ty),*| {
                let $r = &mut *reactor.borrow_mut();
                $body
            })?)?;
        }};
    }

    bind!("quicListen", |r,
                         ctx: Ctx<'js>,
                         options: String|
     -> Result<Object<'js>> {
        if !r.allow_host_workers() {
            deny(&ctx)?;
        }
        let parsed = options_from(r, options).map_err(|error| {
            throw_with_code(&ctx, Some("TypeError"), Some(error.code), &error.message)
        })?;
        let (op, out) = pending(&ctx, r)?;
        submit_listen(r, &ctx, op, parsed)?;
        Ok(out)
    });
    bind!("quicListenOn", |r,
                           ctx: Ctx<'js>,
                           endpoint: u32,
                           options: String|
     -> Result<Object<'js>> {
        if !r.allow_host_workers() {
            deny(&ctx)?;
        }
        let parsed = options_from(r, options).map_err(|error| {
            throw_with_code(&ctx, Some("TypeError"), Some(error.code), &error.message)
        })?;
        let (op, out) = pending(&ctx, r)?;
        submit(
            r,
            Cmd::ListenOn {
                op,
                endpoint,
                options: parsed,
            },
        )
        .map_err(|error| throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message))?;
        Ok(out)
    });
    bind!("quicConnect", |r,
                          ctx: Ctx<'js>,
                          address: String,
                          options: String|
     -> Result<Object<'js>> {
        if !r.allow_host_workers() {
            deny(&ctx)?;
        }
        let parsed = options_from(r, options).map_err(|error| {
            throw_with_code(&ctx, Some("TypeError"), Some(error.code), &error.message)
        })?;
        let (op, out) = pending(&ctx, r)?;
        submit_connect(r, &ctx, op, None, address, parsed)?;
        Ok(out)
    });
    bind!("quicConnectOn", |r,
                            ctx: Ctx<'js>,
                            endpoint: u32,
                            address: String,
                            options: String|
     -> Result<Object<'js>> {
        if !r.allow_host_workers() {
            deny(&ctx)?;
        }
        let parsed = options_from(r, options).map_err(|error| {
            throw_with_code(&ctx, Some("TypeError"), Some(error.code), &error.message)
        })?;
        let (op, out) = pending(&ctx, r)?;
        submit_connect(r, &ctx, op, Some(endpoint), address, parsed)?;
        Ok(out)
    });
    bind!("quicEvent", |r,
                        ctx: Ctx<'js>,
                        endpoint: u32|
     -> Result<Object<'js>> {
        let (op, out) = pending(&ctx, r)?;
        submit(r, Cmd::Event { op, endpoint }).map_err(|error| {
            throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message)
        })?;
        Ok(out)
    });
    bind!("quicOpenStream", |r,
                             ctx: Ctx<'js>,
                             session: u32,
                             bidi: bool|
     -> Result<Object<'js>> {
        let (op, out) = pending(&ctx, r)?;
        submit(r, Cmd::OpenStream { op, session, bidi }).map_err(|error| {
            throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message)
        })?;
        Ok(out)
    });
    bind!("quicWrite", |r,
                        ctx: Ctx<'js>,
                        session: u32,
                        stream: f64,
                        data: TypedArray<'js, u8>|
     -> Result<Object<'js>> {
        let bytes = with_uint8_array_bytes_non_shared(
            &ctx,
            data.as_value(),
            "QUIC payload must be a non-shared Uint8Array",
            |bytes| Ok(bytes.to_vec()),
        )?;
        let (op, out) = pending(&ctx, r)?;
        submit(
            r,
            Cmd::Write {
                op,
                session,
                stream: stream as u64,
                data: bytes,
            },
        )
        .map_err(|error| throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message))?;
        Ok(out)
    });
    bind!("quicEnd", |r,
                      ctx: Ctx<'js>,
                      session: u32,
                      stream: f64|
     -> Result<Object<'js>> {
        let (op, out) = pending(&ctx, r)?;
        submit(
            r,
            Cmd::End {
                op,
                session,
                stream: stream as u64,
            },
        )
        .map_err(|error| throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message))?;
        Ok(out)
    });
    bind!("quicRead", |r,
                       ctx: Ctx<'js>,
                       session: u32,
                       stream: f64,
                       max: f64|
     -> Result<Object<'js>> {
        let (op, out) = pending(&ctx, r)?;
        submit(
            r,
            Cmd::Read {
                op,
                session,
                stream: stream as u64,
                max: max.max(1.0) as usize,
            },
        )
        .map_err(|error| throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message))?;
        Ok(out)
    });
    bind!("quicReset", |r,
                        ctx: Ctx<'js>,
                        session: u32,
                        stream: f64,
                        code: f64|
     -> Result<Object<'js>> {
        let (op, out) = pending(&ctx, r)?;
        submit(
            r,
            Cmd::Reset {
                op,
                session,
                stream: stream as u64,
                code: code as u64,
            },
        )
        .map_err(|error| throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message))?;
        Ok(out)
    });
    bind!("quicStopSending", |r,
                              ctx: Ctx<'js>,
                              session: u32,
                              stream: f64,
                              code: f64|
     -> Result<Object<'js>> {
        let (op, out) = pending(&ctx, r)?;
        submit(
            r,
            Cmd::StopSending {
                op,
                session,
                stream: stream as u64,
                code: code as u64,
            },
        )
        .map_err(|error| throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message))?;
        Ok(out)
    });
    bind!("quicSendDatagram", |r,
                               ctx: Ctx<'js>,
                               session: u32,
                               data: TypedArray<'js, u8>|
     -> Result<Object<'js>> {
        let bytes = with_uint8_array_bytes_non_shared(
            &ctx,
            data.as_value(),
            "QUIC datagram must be a non-shared Uint8Array",
            |bytes| Ok(bytes.to_vec()),
        )?;
        let (op, out) = pending(&ctx, r)?;
        submit(
            r,
            Cmd::SendDatagram {
                op,
                session,
                data: bytes,
            },
        )
        .map_err(|error| throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message))?;
        Ok(out)
    });
    bind!("quicSessionClose", |r,
                               ctx: Ctx<'js>,
                               session: u32,
                               code: f64,
                               reason: String|
     -> Result<Object<'js>> {
        let (op, out) = pending(&ctx, r)?;
        submit(
            r,
            Cmd::SessionClose {
                op,
                session,
                code: code as u64,
                reason,
            },
        )
        .map_err(|error| throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message))?;
        Ok(out)
    });
    bind!("quicSessionDestroy", |r, session: u32| {
        if let Some(runtime) = r.quic.runtime.as_ref() {
            runtime.control.submit(Cmd::SessionDestroy { session });
        }
    });
    bind!("quicEndpointClose", |r,
                                ctx: Ctx<'js>,
                                endpoint: u32|
     -> Result<Object<'js>> {
        let (op, out) = pending(&ctx, r)?;
        submit(r, Cmd::EndpointClose { op, endpoint }).map_err(|error| {
            throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message)
        })?;
        Ok(out)
    });
    bind!("quicEndpointDestroy", |r, endpoint: u32| {
        if let Some(runtime) = r.quic.runtime.as_ref() {
            runtime.control.submit(Cmd::EndpointDestroy { endpoint });
        }
    });
    bind!("quicStats", |r,
                        ctx: Ctx<'js>,
                        endpoint: u32,
                        session: f64|
     -> Result<Object<'js>> {
        let session = if session.is_finite() && session >= 1.0 {
            Some(session as u32)
        } else {
            None
        };
        let (op, out) = pending(&ctx, r)?;
        submit(
            r,
            Cmd::Stats {
                op,
                endpoint,
                session,
            },
        )
        .map_err(|error| throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message))?;
        Ok(out)
    });
    bind!("quicSetRef", |r, op_id: f64, refed: bool| {
        let _ = r.set_op_unref(op_id as OpId, !refed);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vaeljs_node_core::buffer::{Encoding, encode};
    use vaeljs_node_core::quic::{
        DEFAULT_HANDSHAKE_TIMEOUT, Engine, EngineEvent, Options,
        client_config as quic_client_config, server_config as quic_server_config,
    };

    fn driver() -> (Driver, u32) {
        let control = Arc::new(Control {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            queue: Arc::new(CompletionQueue::new()),
        });
        let mut driver = Driver {
            control,
            engine: Engine::new(),
            endpoints: HashMap::new(),
            pending_events: HashMap::new(),
            pending_datagram_bytes: HashMap::new(),
            event_waiters: HashMap::new(),
            read_waiters: HashMap::new(),
        };
        let endpoint = driver.engine.add_endpoint(None).expect("endpoint");
        (driver, endpoint)
    }

    fn live_session(engine: &mut Engine, endpoint: u32) -> u32 {
        let options = Options::parse(r#"{"rejectUnauthorized":false,"servername":"localhost"}"#)
            .expect("options");
        let (client, servername) = quic_client_config(&options, "127.0.0.1:9").expect("client");
        engine
            .connect(
                endpoint,
                "127.0.0.1:9".parse().expect("address"),
                client,
                &servername,
                Instant::now(),
            )
            .expect("live session")
    }

    fn fill_exact_datagram_cap(engine: &mut Engine, endpoint: u32, session: u32) {
        let payload = vec![0x5au8; 1024];
        for index in 0..64 {
            assert!(
                engine.testing_enqueue_datagram(endpoint, session, payload.clone()),
                "datagram {index} must be accepted"
            );
        }
        assert_eq!(
            engine.session_queued_datagram_bytes(endpoint, session),
            MAX_DATAGRAM_RECEIVE_BUFFER
        );
        assert!(
            !engine.testing_enqueue_datagram(endpoint, session, payload),
            "65th 1024B datagram must be dropped at the 64 KiB boundary"
        );
    }

    fn pad_fifo(driver: &mut Driver, endpoint: u32) {
        let queue = driver.pending_events.entry(endpoint).or_default();
        while queue.len() < MAX_PENDING_EVENTS {
            queue.push_back(PendingEvent {
                json: "{\"type\":\"pad\"}".to_owned(),
                datagram: None,
            });
        }
        assert_eq!(queue.len(), MAX_PENDING_EVENTS);
    }

    #[test]
    fn bind_addr_applies_one_ms_write_timeout() {
        // NQUIC-11 (Sec M4): every QUIC socket created via `bind_addr`
        // (bind, listen_resolved, connect_resolved_bound) carries the
        // 1 ms write timeout bounding the blocking send path.
        let (socket, _local) = bind_addr("127.0.0.1:0".parse().expect("addr")).expect("bind_addr");
        assert_eq!(
            socket.write_timeout().expect("write timeout"),
            Some(Duration::from_millis(1))
        );
    }

    #[test]
    fn install_skips_quic_bindings_when_host_workers_denied() {
        // NQUIC-14 (Sec L4): with `allow_host_workers() == false` the
        // host reports `hasQuic === false` and no `quic*` functions are
        // bound, keeping the JS surface (`node:quic` unresolvable,
        // `process.features.quic === false`) consistent.
        let runtime = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime).unwrap();
        let reactor: Reactor = Rc::new(RefCell::new(HostReactor::new(false)));
        context.with(|ctx| {
            let host = Object::new(ctx.clone()).unwrap();
            install(&ctx, &host, &reactor).unwrap();
            assert!(!host.get::<_, bool>("hasQuic").unwrap());
            for name in ["quicConnect", "quicListen", "quicEvent", "quicRead"] {
                let value: rquickjs::Value<'_> = host.get(name).unwrap();
                assert!(
                    value.is_undefined(),
                    "{name} must not be bound when host workers are denied"
                );
            }
        });
        reactor.borrow_mut().shutdown_and_clear();
    }

    #[test]
    fn finish_read_uses_null_proto_object_against_prototype_setters() {
        // NQUIC-09 (Sec M1): the Lite read wire object must have a null
        // prototype, so guest-installed `Object.prototype` setters for
        // `data`/`fin`/`reset`/`stopped` are never invoked and the
        // fields land as own properties.
        let runtime = rquickjs::Runtime::new().unwrap();
        let context = rquickjs::Context::full(&runtime).unwrap();
        let reactor: Reactor = Rc::new(RefCell::new(HostReactor::new(false)));
        context.with(|ctx| {
            ctx.eval::<(), _>(
                r#"
                globalThis.hits = [];
                for (const key of ["data", "fin", "reset", "stopped"]) {
                    Object.defineProperty(Object.prototype, key, {
                        configurable: true,
                        set() { globalThis.hits.push(key); },
                    });
                }
                "#,
            )
            .unwrap();
            let (op, queue) = {
                let mut reactor = reactor.borrow_mut();
                let (op, _promise) = reactor.create_promise(&ctx, false, None).unwrap();
                (op, reactor.completions_handle())
            };
            finish_read(&queue, op, ReadPayload::Bytes(vec![1, 2, 3]));
            let mut events = reactor.borrow_mut().pop_all_completions();
            assert_eq!(events.len(), 1, "finish_read must enqueue one completion");
            let event = events.remove(0);
            let crate::reactor::CompletionKind::Resolve(convert) = event.kind else {
                panic!("finish_read must resolve, not stream");
            };
            let crate::reactor::JsOutcome::Resolve(value) = convert(&ctx).unwrap() else {
                panic!("finish_read must resolve");
            };
            ctx.globals().set("__readObj", value).unwrap();
            let hits: i32 = ctx.eval("globalThis.hits.length").unwrap();
            let null_proto: bool = ctx
                .eval("Object.getPrototypeOf(globalThis.__readObj) === null")
                .unwrap();
            let fin: bool = ctx.eval("globalThis.__readObj.fin").unwrap();
            let data_len: usize = ctx.eval("globalThis.__readObj.data.length").unwrap();
            ctx.eval::<(), _>(
                r#"
                for (const key of ["data", "fin", "reset", "stopped"]) {
                    delete Object.prototype[key];
                }
                "#,
            )
            .unwrap();
            assert_eq!(hits, 0, "Object.prototype setters must never run");
            assert!(null_proto, "read object must have a null prototype");
            assert!(!fin);
            assert_eq!(data_len, 3);
        });
        reactor.borrow_mut().shutdown_and_clear();
    }

    #[test]
    fn datagram_boundary_dequeue_and_full_fifo_close_purge() {
        let (mut driver, endpoint) = driver();
        let session = live_session(&mut driver.engine, endpoint);
        fill_exact_datagram_cap(&mut driver.engine, endpoint, session);

        let dequeued = driver.engine.take_event(endpoint).expect("queued datagram");
        assert!(matches!(dequeued, EngineEvent::Datagram { data, .. } if data.len() == 1024));
        assert_eq!(
            driver
                .engine
                .session_queued_datagram_bytes(endpoint, session),
            MAX_DATAGRAM_RECEIVE_BUFFER - 1024
        );
        assert!(
            driver
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0x5a; 1024]),
            "dequeue must free room for another 1024B datagram"
        );
        assert_eq!(
            driver
                .engine
                .session_queued_datagram_bytes(endpoint, session),
            MAX_DATAGRAM_RECEIVE_BUFFER
        );

        let mut moved = 0;
        while driver.buffer_stored_event(endpoint) {
            moved += 1;
        }
        assert_eq!(moved, 64);
        assert_eq!(
            driver
                .pending_datagram_bytes
                .get(&(endpoint, session))
                .copied(),
            Some(MAX_DATAGRAM_RECEIVE_BUFFER)
        );
        driver
            .engine
            .set_session_datagram_hold(endpoint, session, MAX_DATAGRAM_RECEIVE_BUFFER);
        assert!(
            !driver
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0x5a; 1024]),
            "adapter hold must keep the combined cap closed"
        );
        let popped = driver
            .pop_pending_event(endpoint)
            .expect("adapter datagram");
        assert_eq!(popped.datagram, Some((session, 1024)));
        driver.engine.set_session_datagram_hold(
            endpoint,
            session,
            driver
                .pending_datagram_bytes
                .get(&(endpoint, session))
                .copied()
                .unwrap_or(0),
        );
        assert!(
            driver
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0x11; 1024]),
            "adapter dequeue must accept the next 1024B datagram"
        );

        driver.pending_events.clear();
        driver.pending_datagram_bytes.clear();
        driver.engine.clear_session_datagram_holds(endpoint);
        while driver.engine.take_event(endpoint).is_some() {}
        assert!(
            driver
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xab; 1024])
        );
        assert!(driver.buffer_stored_event(endpoint));
        pad_fifo(&mut driver, endpoint);
        assert!(
            driver
                .engine
                .testing_push_connection_lost(endpoint, session)
        );
        driver.dispatch_events(endpoint);
        assert_eq!(driver.combined_datagram_bytes(endpoint, session), 0);
        assert!(
            driver
                .pending_events
                .get(&endpoint)
                .is_none_or(|queue| { queue.iter().all(|event| event.datagram.is_none()) }),
            "transfer must not leave a datagram from the closed session"
        );
        while let Some(event) = driver.pop_pending_event(endpoint) {
            assert!(
                event.datagram.is_none(),
                "pop must not deliver a stale datagram"
            );
        }
        assert_eq!(driver.combined_datagram_bytes(endpoint, session), 0);

        let session = live_session(&mut driver.engine, endpoint);
        assert!(
            driver
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xcd; 1024])
        );
        assert!(driver.buffer_stored_event(endpoint));
        pad_fifo(&mut driver, endpoint);
        assert!(
            driver
                .engine
                .testing_push_connection_lost(endpoint, session)
        );
        let first = driver.pop_pending_event(endpoint).expect("pad remains");
        assert!(
            first.datagram.is_none(),
            "a full FIFO must not deliver a datagram ahead of peer close"
        );
        assert_eq!(driver.combined_datagram_bytes(endpoint, session), 0);

        let session = live_session(&mut driver.engine, endpoint);
        assert!(
            driver
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xef; 1024])
        );
        assert!(driver.buffer_stored_event(endpoint));
        driver
            .engine
            .close_session(session, 1, "local", Instant::now())
            .expect("close_session on a live session");
        let _ = driver.pop_pending_event(endpoint);
        assert_eq!(driver.combined_datagram_bytes(endpoint, session), 0);
        assert!(
            !driver
                .pending_datagram_bytes
                .contains_key(&(endpoint, session))
        );
    }

    struct LinkedPair {
        driver: Driver,
        peer: Engine,
        endpoint: u32,
        peer_ep: u32,
        session: u32,
        peer_session: u32,
        now: Instant,
    }

    struct TestPki {
        cert_b64: String,
        key_b64: String,
        ca_b64: String,
    }

    fn test_pki() -> TestPki {
        let mut ca_params = rcgen::CertificateParams::new(vec!["VaelJS QUIC Test CA".to_owned()])
            .expect("ca params");
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_key = rcgen::KeyPair::generate().expect("ca key");
        let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
        let ca_issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let srv_params =
            rcgen::CertificateParams::new(vec!["localhost".to_owned(), "127.0.0.1".to_owned()])
                .expect("server params");
        let srv_key = rcgen::KeyPair::generate().expect("server key");
        let srv_cert = srv_params
            .signed_by(&srv_key, &ca_issuer)
            .expect("server cert");
        TestPki {
            cert_b64: encode(srv_cert.pem().as_bytes(), Encoding::Base64),
            key_b64: encode(srv_key.serialize_pem().as_bytes(), Encoding::Base64),
            ca_b64: encode(ca_cert.pem().as_bytes(), Encoding::Base64),
        }
    }

    fn linked_pair() -> LinkedPair {
        let (mut driver, endpoint) = driver();
        let pki = test_pki();
        let server = quic_server_config(
            &Options::parse(&format!(
                r#"{{"alpn":"vael-quic-test","certs":["{}"],"keys":["{}"]}}"#,
                pki.cert_b64, pki.key_b64
            ))
            .expect("server options"),
        )
        .expect("server config");
        let mut peer = Engine::new();
        let peer_ep = peer.add_endpoint(Some(server)).expect("server endpoint");
        let (client, servername) = quic_client_config(
            &Options::parse(&format!(
                r#"{{"alpn":"vael-quic-test","ca":["{}"],"servername":"localhost","rejectUnauthorized":true}}"#,
                pki.ca_b64
            ))
            .expect("client options"),
            "127.0.0.1:4433",
        )
        .expect("client config");
        let now = Instant::now();
        let session = driver
            .engine
            .connect(
                endpoint,
                "127.0.0.1:4433".parse().expect("server addr"),
                client,
                &servername,
                now,
            )
            .expect("connect");
        driver
            .engine
            .arm_handshake_timeout(session, DEFAULT_HANDSHAKE_TIMEOUT, now);
        LinkedPair {
            driver,
            peer,
            endpoint,
            peer_ep,
            session,
            peer_session: 0,
            now,
        }
    }

    fn exchange_pair(pair: &mut LinkedPair) {
        let client_out = pair
            .driver
            .engine
            .poll(pair.endpoint, pair.now)
            .expect("client poll");
        pair.driver
            .engine
            .note_transmits(pair.endpoint, &client_out);
        for transmit in client_out {
            let replies = pair
                .peer
                .handle_datagram(
                    pair.peer_ep,
                    transmit.data,
                    "127.0.0.1:50000".parse().expect("client addr"),
                    pair.now,
                )
                .expect("server receive");
            for reply in replies {
                pair.driver
                    .engine
                    .handle_datagram(
                        pair.endpoint,
                        reply.data,
                        "127.0.0.1:4433".parse().expect("server addr"),
                        pair.now,
                    )
                    .expect("client receive reply");
            }
        }
        let server_out = pair.peer.poll(pair.peer_ep, pair.now).expect("server poll");
        pair.peer.note_transmits(pair.peer_ep, &server_out);
        for transmit in server_out {
            let replies = pair
                .driver
                .engine
                .handle_datagram(
                    pair.endpoint,
                    transmit.data,
                    "127.0.0.1:4433".parse().expect("server addr"),
                    pair.now,
                )
                .expect("client receive");
            for reply in replies {
                pair.peer
                    .handle_datagram(
                        pair.peer_ep,
                        reply.data,
                        "127.0.0.1:50000".parse().expect("client addr"),
                        pair.now,
                    )
                    .expect("server receive reply");
            }
        }
    }

    #[test]
    fn peer_close_purges_when_both_fifos_are_full() {
        let mut pair = linked_pair();
        let started = pair.now;
        let mut client_up = false;
        let mut server_up = false;
        while pair.now.duration_since(started) < Duration::from_secs(5) {
            exchange_pair(&mut pair);
            pair.now += Duration::from_millis(1);
            while let Some(event) = pair.driver.engine.take_event(pair.endpoint) {
                if matches!(event, EngineEvent::Connected { .. }) {
                    client_up = true;
                }
            }
            while let Some(event) = pair.peer.take_event(pair.peer_ep) {
                if let EngineEvent::IncomingSession { session, .. } = &event {
                    pair.peer_session = *session;
                    pair.peer
                        .arm_handshake_timeout(*session, DEFAULT_HANDSHAKE_TIMEOUT, pair.now);
                }
                if matches!(event, EngineEvent::Connected { .. }) {
                    server_up = true;
                }
            }
            if client_up && server_up && pair.peer_session != 0 {
                break;
            }
        }
        assert!(client_up && server_up, "handshake did not complete");
        let endpoint = pair.endpoint;
        let session = pair.session;
        while pair.driver.engine.take_event(endpoint).is_some() {}
        assert!(
            pair.driver
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xab; 32])
        );
        assert!(pair.driver.buffer_stored_event(endpoint));
        pad_fifo(&mut pair.driver, endpoint);
        assert_eq!(
            pair.driver
                .pending_events
                .get(&endpoint)
                .map(VecDeque::len)
                .unwrap_or(0),
            MAX_PENDING_EVENTS
        );
        assert_eq!(
            pair.driver
                .engine
                .testing_fill_event_queue(endpoint, vaeljs_node_core::quic::MAX_PENDING_EVENTS),
            vaeljs_node_core::quic::MAX_PENDING_EVENTS
        );
        assert!(
            pair.driver
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xcd; 8])
        );
        assert_eq!(
            pair.driver.engine.testing_pending_event_count(endpoint),
            vaeljs_node_core::quic::MAX_PENDING_EVENTS + 1
        );
        assert_eq!(pair.driver.combined_datagram_bytes(endpoint, session), 40);

        pair.peer
            .close_session(pair.peer_session, 9, "peer", pair.now)
            .expect("peer close_session");
        let started = pair.now;
        loop {
            exchange_pair(&mut pair);
            pair.now += Duration::from_millis(1);
            if pair
                .driver
                .engine
                .session_queued_datagram_bytes(endpoint, session)
                == 0
            {
                break;
            }
            assert!(
                pair.now.duration_since(started) < Duration::from_secs(2),
                "real peer close was not applied while both FIFOs were full"
            );
        }
        assert_eq!(
            pair.driver.engine.testing_pending_event_count(endpoint),
            vaeljs_node_core::quic::MAX_PENDING_EVENTS,
            "engine FIFO must stay full so ConnectionLost cannot be queued"
        );
        let closed = pair.driver.apply_closed_sessions(endpoint);
        assert!(
            closed.contains(&session),
            "drain_closed_sessions must report {session} while both FIFOs are full, got {closed:?}"
        );
        assert_eq!(pair.driver.combined_datagram_bytes(endpoint, session), 0);
        while let Some(event) = pair.driver.pop_pending_event(endpoint) {
            assert!(
                event.datagram.is_none(),
                "a full adapter FIFO must not deliver a stale datagram"
            );
        }
        assert_eq!(pair.driver.combined_datagram_bytes(endpoint, session), 0);
    }
}
