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
    Engine, Options, QuicError, ReadResult, client_config as quic_client_config,
    server_config as quic_server_config,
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

enum ReadOutcome {
    Data(String),
    Blocked,
    Error(QuicError),
}

struct Driver {
    control: Arc<Control>,
    engine: Engine,
    endpoints: HashMap<u32, EndpointHandle>,
    pending_events: HashMap<u32, VecDeque<String>>,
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
            } => {
                options.servername = Some(servername.clone());
                match self.connect_resolved(endpoint, remote, servername, options) {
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
                match self.engine.close_session(session, code, &reason, now) {
                    Ok(()) => finish_json(&queue, op, "null".to_owned()),
                    Err(error) => finish_quic_error(&queue, op, error),
                }
                self.wake_session(session);
            }
            Cmd::SessionDestroy { session } => {
                let endpoint = self.engine.endpoint_for_session(session);
                self.engine.destroy_session(session);
                self.fail_session_waiters(session);
                if let Some(endpoint) = endpoint {
                    self.control.notify();
                    self.deliver_or_store(
                        endpoint,
                        format!(
                            "{{\"type\":\"close\",\"endpoint\":{endpoint},\"session\":{session},\"code\":\"ERR_QUIC_LOCAL_CLOSE\",\"message\":\"session destroyed\",\"errorCode\":0,\"remote\":false}}"
                        ),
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
                finish_json(&queue, op, "null".to_owned());
            }
            Cmd::EndpointDestroy { endpoint } => {
                self.fail_endpoint_waiters(endpoint);
                self.endpoints.remove(&endpoint);
                self.engine.remove_endpoint(endpoint);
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
        let server = quic_server_config(&options)?;
        let address = options.address.as_deref().unwrap_or("0.0.0.0:0");
        let (socket, local) = bind(address)?;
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
        let (client, _) = quic_client_config(&options)?;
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
                let bind_address = options.address.as_deref().unwrap_or("0.0.0.0:0");
                let (socket, local) = bind(bind_address)?;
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
                    ReadOutcome::Data(json) => {
                        if let Some(waiters) = self.read_waiters.get_mut(&key) {
                            waiters.pop_front();
                        }
                        finish_json(self.queue(), op, json);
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
            }
        }
    }

    fn pump_endpoint(&mut self, endpoint: u32) {
        let now = Instant::now();
        let datagrams: Vec<(Vec<u8>, SocketAddr)> = {
            let mut state = self.control.lock();
            state
                .incoming
                .get_mut(&endpoint)
                .map(|queue| queue.drain(..).collect())
                .unwrap_or_default()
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

    fn dispatch_events(&mut self, endpoint: u32) {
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
            let json = event.to_json();
            let (session, stream) = event_target(&event);
            // Only receive-side progress may be consumed by a parked read.
            // `Finished` and `Stopped` always reach JS so `finish`/`error`
            // are never dropped when a reader happens to be parked.
            let consume_read = matches!(
                &event,
                vaeljs_node_core::quic::EngineEvent::Readable { .. }
                    | vaeljs_node_core::quic::EngineEvent::StreamReset { .. }
            );
            if consume_read {
                let key = (session, stream);
                if let Some(waiters) = self.read_waiters.get_mut(&key)
                    && let Some((op, max)) = waiters.pop_front()
                {
                    match self.read_once(session, stream, max) {
                        ReadOutcome::Data(result) => {
                            finish_json(self.queue(), op, result);
                            continue;
                        }
                        ReadOutcome::Error(error) => {
                            finish_quic_error(self.queue(), op, error);
                            continue;
                        }
                        ReadOutcome::Blocked => {
                            self.read_waiters
                                .entry(key)
                                .or_default()
                                .push_front((op, max));
                        }
                    }
                }
            }
            self.deliver_or_store(endpoint, json);
        }
    }

    fn deliver_or_store(&mut self, endpoint: u32, json: String) {
        if let Some(waiters) = self.event_waiters.get_mut(&endpoint)
            && let Some(op) = waiters.pop_front()
        {
            finish_json(self.queue(), op, json);
            return;
        }
        let queue = self.pending_events.entry(endpoint).or_default();
        // `dispatch_events` stops before this cap, so this branch should be
        // unreachable; never silently drop if it is.
        if queue.len() < MAX_PENDING_EVENTS {
            queue.push_back(json);
        }
    }

    fn park_event(&mut self, op: OpId, endpoint: u32) {
        if !self.engine.has_endpoint(endpoint) {
            finish_json(self.queue(), op, "null".to_owned());
            return;
        }
        self.pump_endpoint(endpoint);
        if let Some(queue) = self.pending_events.get_mut(&endpoint)
            && let Some(json) = queue.pop_front()
        {
            finish_json(self.queue(), op, json);
            return;
        }
        if let Some(queue) = self.pending_events.get_mut(&endpoint)
            && !queue.is_empty()
        {
            let json = queue.pop_front().unwrap_or_default();
            finish_json(self.queue(), op, json);
            return;
        }
        self.event_waiters
            .entry(endpoint)
            .or_default()
            .push_back(op);
    }

    fn park_read(&mut self, op: OpId, session: u32, stream: u64, max: usize) {
        match self.read_once(session, stream, max) {
            ReadOutcome::Data(json) => finish_json(self.queue(), op, json),
            ReadOutcome::Error(error) => finish_quic_error(self.queue(), op, error),
            ReadOutcome::Blocked => self
                .read_waiters
                .entry((session, stream))
                .or_default()
                .push_back((op, max)),
        }
    }

    fn read_once(&mut self, session: u32, stream: u64, max: usize) -> ReadOutcome {
        match self.engine.read_stream(session, stream, max) {
            Ok(ReadResult::Data(bytes)) => ReadOutcome::Data(format!(
                "{{\"data\":\"{}\",\"fin\":false}}",
                vaeljs_node_core::buffer::encode(
                    &bytes,
                    vaeljs_node_core::buffer::Encoding::Base64
                )
            )),
            Ok(ReadResult::Finished) => ReadOutcome::Data("{\"fin\":true}".to_owned()),
            Ok(ReadResult::Reset(code)) => ReadOutcome::Data(format!("{{\"reset\":{code}}}")),
            Ok(ReadResult::Stopped(code)) => ReadOutcome::Data(format!("{{\"stopped\":{code}}}")),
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
    }

    fn shutdown(&mut self) {
        self.endpoints.clear();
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

fn bind(address: &str) -> std::result::Result<(UdpSocket, SocketAddr), QuicError> {
    let addr =
        parse_address(address).map_err(|_| QuicError::invalid("Invalid QUIC bind address"))?;
    let socket = UdpSocket::bind(addr)
        .map_err(|error| QuicError::new("EADDRINUSE", format!("QUIC bind failed: {error}")))?;
    // The driver socket stays blocking so the receiver thread parks in
    // `recv_from` instead of spinning. A short write timeout bounds the one
    // blocking send path; QUIC retransmits anything the kernel refuses.
    socket
        .set_write_timeout(Some(Duration::from_millis(1)))
        .map_err(|error| QuicError::new("EIO", format!("QUIC send timeout failed: {error}")))?;
    let local = socket
        .local_addr()
        .map_err(|error| QuicError::new("EIO", format!("QUIC address failed: {error}")))?;
    Ok((socket, local))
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
    let literal = address.parse::<SocketAddr>().is_ok();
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
            let servername = options.server_name_for(&address);
            control.submit(Cmd::ConnectResolved {
                op,
                endpoint,
                remote,
                servername,
                options,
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
        submit(
            r,
            Cmd::Listen {
                op,
                options: parsed,
            },
        )
        .map_err(|error| throw_with_code(&ctx, Some("Error"), Some(error.code), &error.message))?;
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
