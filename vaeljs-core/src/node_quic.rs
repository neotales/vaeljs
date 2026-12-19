//! V8 driver for the shared sans-I/O `node:quic` engine.
//!
//! The shared engine lives in [`vaeljs_node_core::quic`]. This module owns one
//! Tokio UDP socket and one background receive/timer task per endpoint. All
//! engine mutation happens on the isolate thread inside ops; the background
//! task only receives datagrams and wakes the isolate at the next QUIC timer
//! deadline. Reliable writes are bounded and rejected explicitly when the
//! engine's backlog is full. Unreliable datagrams that JavaScript has not
//! drained share one 64 KiB per-session cap with the engine queue and are
//! dropped past that. Local close, destroy, and peer close release both.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deno_core::{JsBuffer, OpState, op2};
use tokio::net::UdpSocket;
use tokio::sync::{Notify, mpsc, watch};
#[cfg(test)]
use vaeljs_node_core::buffer::{Encoding, encode as encode_buffer};
use vaeljs_node_core::quic::{
    Engine, EngineEvent, MAX_DATAGRAM_RECEIVE_BUFFER, MAX_PENDING_EVENTS, Options, QuicError,
    ReadResult, Transmit, client_config as quic_client_config, server_config as quic_server_config,
};

use crate::node_compat::NodeOpError;

const RECV_CAPACITY: usize = 65_536;
const MAX_PENDING_DATAGRAMS: usize = 4096;
const MAX_PENDING_TRANSMITS: usize = 4096;
/// Aggregate byte cap for transmits parked in an endpoint driver's pending
/// queue behind a full outbound channel (NQUIC-03). The queue is bounded by
/// count and bytes so a wedged socket cannot retain unbounded datagrams;
/// excess datagrams are dropped and QUIC recovers by retransmission.
const MAX_PENDING_TRANSMIT_BYTES: usize = 4 * 1024 * 1024;

struct Wake {
    /// Broadcast generation counter. Every waiter subscribes and observes a
    /// change, so one wakeup is never consumed by a single waiter (unlike a
    /// shared `Notify::notify_one`).
    generation: watch::Sender<u64>,
    task: Arc<Notify>,
    incoming: Mutex<VecDeque<(Vec<u8>, SocketAddr)>>,
    deadline: Mutex<Option<Instant>>,
    /// Set by the isolate pump while transmits are parked in the driver's
    /// pending queue. The background task notifies waiters after draining
    /// the outbound channel while this is set, so parked transmits retry
    /// promptly instead of waiting for an unrelated packet or PTO timer.
    pending_transmits: AtomicBool,
}

impl Wake {
    fn new() -> Self {
        let (generation, _) = watch::channel(0u64);
        Self {
            generation,
            task: Arc::new(Notify::new()),
            incoming: Mutex::new(VecDeque::new()),
            deadline: Mutex::new(None),
            pending_transmits: AtomicBool::new(false),
        }
    }

    fn notify_waiters(&self) {
        self.generation
            .send_modify(|value| *value = value.wrapping_add(1));
    }
}

/// Outcome of one non-blocking attempt to hand a transmit to the driver task.
enum TrySendOutcome {
    Sent,
    Full(Transmit),
    Closed,
}

fn try_send_once(outbound: &mpsc::Sender<Transmit>, transmit: Transmit) -> TrySendOutcome {
    match outbound.try_send(transmit) {
        Ok(()) => TrySendOutcome::Sent,
        Err(mpsc::error::TrySendError::Full(transmit)) => TrySendOutcome::Full(transmit),
        Err(mpsc::error::TrySendError::Closed(_transmit)) => TrySendOutcome::Closed,
    }
}

/// Publish half of the publish-then-recheck protocol for a transmit that
/// just hit a full outbound channel (Rev R2 #2).
///
/// The pump publishes `pending_transmits = true` with `SeqCst` *before*
/// re-attempting the send exactly once (the recheck is a second
/// [`try_send_once`] at the pump call site). Under the `SeqCst` total order
/// one of two things then holds: the background task drained a slot between
/// the first `Full` and the recheck, so the recheck sends immediately; or
/// the recheck also fails, and the task's post-drain
/// [`wake_after_outbound_drain`] swap — ordered after the publish — observes
/// `true` and wakes the isolate to retry the parked queue. Without the
/// publish-before-recheck, a drain landing between the failed send and a
/// later flag store could be missed by both sides and strand the packet.
fn publish_pending_transmits(wake: &Wake) {
    wake.pending_transmits.store(true, Ordering::SeqCst);
}

/// Background-task side of the publish-then-recheck protocol: called right
/// after `outbound.recv()` frees a channel slot. The `SeqCst` swap atomically
/// claims the pending flag; `true` means the pump parked transmits (or is
/// about to recheck against the freed slot), so the isolate must be woken.
fn wake_after_outbound_drain(wake: &Wake) -> bool {
    wake.pending_transmits.swap(false, Ordering::SeqCst)
}

struct EndpointDriver {
    socket: Arc<UdpSocket>,
    wake: Arc<Wake>,
    task: tokio::task::JoinHandle<()>,
    outbound: mpsc::Sender<Transmit>,
    /// Transmits generated by a pump that the bounded outbound channel could
    /// not absorb yet. Retried at the head of the next pump instead of
    /// failing it: transmit backpressure is transient load, never a fatal
    /// endpoint error (NQUIC-03). Bounded by count and by
    /// `pending_transmit_bytes` against `MAX_PENDING_TRANSMIT_BYTES`.
    pending_transmits: VecDeque<Transmit>,
    /// Sum of `data.len()` over `pending_transmits`; charged on push,
    /// released on pop into the outbound channel, reset with the queue.
    pending_transmit_bytes: usize,
}

struct PendingEvent {
    json: String,
    datagram: Option<(u32, usize)>,
}

/// Isolate-scoped QUIC state.
pub(crate) struct NodeQuicState {
    engine: Engine,
    drivers: HashMap<u32, EndpointDriver>,
    pending_events: HashMap<u32, VecDeque<PendingEvent>>,
    pending_datagram_bytes: HashMap<(u32, u32), usize>,
    /// Multi-thread driver runtime captured at extension init. UDP recv runs
    /// here so a synchronous JavaScript turn cannot stall the socket, and a
    /// burst can land in `incoming` before the isolate applies the 64 KiB cap.
    io: tokio::runtime::Handle,
}

impl Default for NodeQuicState {
    fn default() -> Self {
        Self {
            engine: Engine::default(),
            drivers: HashMap::new(),
            pending_events: HashMap::new(),
            pending_datagram_bytes: HashMap::new(),
            io: tokio::runtime::Handle::current(),
        }
    }
}

impl Drop for NodeQuicState {
    fn drop(&mut self) {
        for driver in self.drivers.values() {
            driver.task.abort();
        }
    }
}

impl NodeQuicState {
    fn notify(&self, endpoint: u32) {
        if let Some(driver) = self.drivers.get(&endpoint) {
            driver.wake.notify_waiters();
        }
    }

    fn notify_session(&self, session: u32) {
        if let Some(endpoint) = self.engine.endpoint_for_session(session) {
            self.notify(endpoint);
        }
    }

    fn pop_pending_event(&mut self, endpoint: u32) -> Option<PendingEvent> {
        apply_closed_sessions(
            &mut self.engine,
            endpoint,
            &mut self.pending_events,
            &mut self.pending_datagram_bytes,
        );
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
        if self
            .pending_events
            .get(&endpoint)
            .is_some_and(VecDeque::is_empty)
        {
            self.pending_events.remove(&endpoint);
        }
        Some(event)
    }

    fn purge_endpoint(&mut self, endpoint: u32) {
        self.pending_events.remove(&endpoint);
        self.pending_datagram_bytes
            .retain(|(queued_endpoint, _), _| *queued_endpoint != endpoint);
    }

    fn purge_session_datagrams(&mut self, session: u32) {
        purge_adapter_datagrams(
            &mut self.pending_events,
            &mut self.pending_datagram_bytes,
            session,
        );
    }

    #[cfg(test)]
    fn combined_datagram_bytes(&self, endpoint: u32, session: u32) -> usize {
        self.pending_datagram_bytes
            .get(&(endpoint, session))
            .copied()
            .unwrap_or(0)
            .saturating_add(self.engine.session_queued_datagram_bytes(endpoint, session))
    }
}

fn quic_error(error: QuicError) -> NodeOpError {
    let class = match error.code {
        "ERR_INVALID_ARG_TYPE" => "TypeError",
        "ERR_INVALID_ARG_VALUE" | "ERR_OUT_OF_RANGE" | "ERR_QUIC_BACKPRESSURE" => "RangeError",
        _ => "Error",
    };
    NodeOpError::new(class, Some(error.code), error.message)
}

async fn resolve_address(address: &str, what: &'static str) -> Result<SocketAddr, NodeOpError> {
    let mut addrs = tokio::net::lookup_host(address).await.map_err(|_| {
        NodeOpError::new(
            "Error",
            Some("ERR_INVALID_ARG_VALUE"),
            format!("Invalid QUIC {what} address"),
        )
    })?;
    addrs.next().ok_or_else(|| {
        NodeOpError::new(
            "Error",
            Some("ERR_INVALID_ARG_VALUE"),
            format!("QUIC {what} address did not resolve"),
        )
    })
}

async fn resolve_bind(address: &str) -> Result<SocketAddr, NodeOpError> {
    resolve_address(address, "bind").await
}

async fn bind_socket(
    options: &Options,
    default_address: &str,
) -> Result<(Arc<UdpSocket>, SocketAddr), NodeOpError> {
    let address = options.address.as_deref().unwrap_or(default_address);
    let addr = resolve_bind(address).await?;
    let socket = UdpSocket::bind(addr).await.map_err(|error| {
        NodeOpError::new(
            "Error",
            Some("EADDRINUSE"),
            format!("QUIC bind failed: {error}"),
        )
    })?;
    let local = socket.local_addr().map_err(|error| {
        NodeOpError::new(
            "Error",
            Some("EIO"),
            format!("QUIC socket address failed: {error}"),
        )
    })?;
    Ok((Arc::new(socket), local))
}

fn start_driver(
    state: &mut NodeQuicState,
    endpoint: u32,
    socket: Arc<UdpSocket>,
) -> Result<(), NodeOpError> {
    let wake = Arc::new(Wake::new());
    let thread_wake = Arc::clone(&wake);
    let thread_socket = Arc::clone(&socket);
    let (outbound, receiver) = mpsc::channel(MAX_PENDING_TRANSMITS);
    // Spawn on the driver runtime, not the current-thread ops runtime. A
    // synchronous JS spin blocks the ops runtime; recv must keep running so
    // the next isolate pump sees the whole burst and can drop past 64 KiB.
    let task = state.io.spawn(async move {
        drive(thread_socket, thread_wake, receiver).await;
    });
    state.drivers.insert(
        endpoint,
        EndpointDriver {
            socket,
            wake,
            task,
            outbound,
            pending_transmits: VecDeque::new(),
            pending_transmit_bytes: 0,
        },
    );
    Ok(())
}

fn is_benign_udp_error(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::ConnectionRefused
    )
}

fn enqueue_incoming(wake: &Wake, data: &[u8], from: SocketAddr) {
    let mut incoming = wake.incoming.lock().unwrap_or_else(|err| err.into_inner());
    if incoming.len() < MAX_PENDING_DATAGRAMS {
        incoming.push_back((data.to_vec(), from));
    }
}

/// Background receive/timer/transmit task.
///
/// Outgoing datagrams are sent here with `send_to().await`, which waits for
/// socket writability instead of failing with `WouldBlock` on a freshly bound
/// socket (the previous design trapped the client Initial until QUIC's ~1 s
/// PTO timer, producing second-long loopback handshakes).
async fn drive(socket: Arc<UdpSocket>, wake: Arc<Wake>, mut outbound: mpsc::Receiver<Transmit>) {
    let mut buffer = vec![0u8; RECV_CAPACITY];
    loop {
        let deadline = *wake.deadline.lock().unwrap_or_else(|err| err.into_inner());
        let timer = async {
            match deadline {
                Some(instant) => {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(instant)).await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            () = wake.task.notified() => {}
            Some(transmit) = outbound.recv() => {
                // Draining the outbound channel may have freed a slot for
                // transmits parked in the driver's pending queue. Claim the
                // pending flag with a SeqCst swap right after the drain and
                // wake the isolate so the next pump retries them now instead
                // of waiting for an unrelated packet or PTO timer
                // (NQUIC-03, Rev R2 #2 publish-then-recheck).
                if wake_after_outbound_drain(&wake) {
                    wake.notify_waiters();
                }
                let _ = socket.send_to(&transmit.data, transmit.destination).await;
            }
            result = socket.recv_from(&mut buffer) => {
                match result {
                    Ok((size, from)) => {
                        enqueue_incoming(&wake, &buffer[..size], from);
                        // Drain the kernel buffer before waking the isolate so
                        // one pump observes the burst and the receive cap can
                        // drop the excess instead of interleaving with JS.
                        loop {
                            match socket.try_recv_from(&mut buffer) {
                                Ok((size, from)) => {
                                    enqueue_incoming(&wake, &buffer[..size], from);
                                }
                                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                                Err(error) if is_benign_udp_error(&error) => break,
                                Err(_) => break,
                            }
                        }
                        wake.notify_waiters();
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                    // Windows returns WSAECONNRESET (ConnectionReset) for a
                    // previous datagram to an unreachable peer. Treating it as
                    // fatal sleeps the shared loop and starves every session.
                    Err(error) if is_benign_udp_error(&error) => {}
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
            }
            () = timer => {
                *wake.deadline.lock().unwrap_or_else(|err| err.into_inner()) = None;
                wake.notify_waiters();
            }
        }
    }
}

/// Purges datagrams for sessions closed or lost since the last drain.
///
/// Runs before the adapter FIFO cap is consulted, so a full queue cannot
/// deliver a datagram from a session the peer has already closed.
fn apply_closed_sessions(
    engine: &mut Engine,
    endpoint: u32,
    pending_events: &mut HashMap<u32, VecDeque<PendingEvent>>,
    pending_datagram_bytes: &mut HashMap<(u32, u32), usize>,
) -> Vec<u32> {
    let closed = engine.drain_closed_sessions(endpoint);
    for session in &closed {
        engine.set_session_datagram_hold(endpoint, *session, 0);
        purge_adapter_datagrams(pending_events, pending_datagram_bytes, *session);
    }
    closed
}

fn purge_adapter_datagrams(
    pending_events: &mut HashMap<u32, VecDeque<PendingEvent>>,
    pending_datagram_bytes: &mut HashMap<(u32, u32), usize>,
    session: u32,
) {
    for queue in pending_events.values_mut() {
        queue.retain(|event| {
            !matches!(event.datagram, Some((queued_session, _)) if queued_session == session)
        });
    }
    pending_events.retain(|_, queue| !queue.is_empty());
    pending_datagram_bytes.retain(|(_, queued_session), _| *queued_session != session);
}

/// Moves one engine event into the adapter queue.
///
/// Returns `true` when an event was taken (and either queued or dropped).
/// Datagrams are kept only when the adapter queue plus the datagrams still
/// queued in the engine stay within the single 64 KiB per-session cap.
fn buffer_next_event(
    engine: &mut Engine,
    endpoint: u32,
    pending_events: &mut HashMap<u32, VecDeque<PendingEvent>>,
    pending_datagram_bytes: &mut HashMap<(u32, u32), usize>,
) -> bool {
    apply_closed_sessions(engine, endpoint, pending_events, pending_datagram_bytes);
    if pending_events
        .get(&endpoint)
        .is_some_and(|queue| queue.len() >= MAX_PENDING_EVENTS)
    {
        return false;
    }
    let Some(event) = engine.take_event(endpoint) else {
        return false;
    };
    if let EngineEvent::ConnectionLost { session, .. } = &event {
        purge_adapter_datagrams(pending_events, pending_datagram_bytes, *session);
    }
    let datagram = match &event {
        EngineEvent::Datagram { session, data, .. } => Some((*session, data.len())),
        _ => None,
    };
    if let Some((session, len)) = datagram {
        let key = (endpoint, session);
        let adapter_used = pending_datagram_bytes.get(&key).copied().unwrap_or(0);
        let engine_used = engine.session_queued_datagram_bytes(endpoint, session);
        if adapter_used.saturating_add(engine_used).saturating_add(len)
            > MAX_DATAGRAM_RECEIVE_BUFFER
        {
            // Drop an undelivered unreliable datagram. The engine charge was
            // released by `take_event`; do not queue it in the adapter.
            return true;
        }
        pending_datagram_bytes.insert(key, adapter_used.saturating_add(len));
    }
    let json = event.to_json();
    pending_events
        .entry(endpoint)
        .or_default()
        .push_back(PendingEvent { json, datagram });
    true
}

fn drain_events(
    engine: &mut Engine,
    endpoint: u32,
    pending_events: &mut HashMap<u32, VecDeque<PendingEvent>>,
    pending_datagram_bytes: &mut HashMap<(u32, u32), usize>,
) {
    while buffer_next_event(engine, endpoint, pending_events, pending_datagram_bytes) {}
}

fn sync_datagram_holds(
    engine: &mut Engine,
    endpoint: u32,
    pending_datagram_bytes: &HashMap<(u32, u32), usize>,
) {
    engine.clear_session_datagram_holds(endpoint);
    for ((queued_endpoint, session), bytes) in pending_datagram_bytes {
        if *queued_endpoint == endpoint && *bytes > 0 {
            engine.set_session_datagram_hold(endpoint, *session, *bytes);
        }
    }
}

fn pump(state: &mut NodeQuicState, endpoint: u32, now: Instant) -> Result<(), NodeOpError> {
    let NodeQuicState {
        engine,
        drivers,
        pending_events,
        pending_datagram_bytes,
        io: _,
    } = state;
    sync_datagram_holds(engine, endpoint, pending_datagram_bytes);
    let Some(driver) = drivers.get_mut(&endpoint) else {
        return Ok(());
    };
    let datagrams: Vec<_> = {
        let mut incoming = driver
            .wake
            .incoming
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        incoming.drain(..).collect()
    };
    // A peer close is recorded inside `handle_datagram` / `poll`, including
    // when the engine event FIFO cannot accept `ConnectionLost`. Apply that
    // notice before any early return: outbound backpressure must not leave
    // adapter-queued datagrams or byte holds for a session the peer closed.
    let mut transmits: Vec<Transmit> = Vec::new();
    for (data, from) in datagrams {
        match engine.handle_datagram(endpoint, data, from, now) {
            Ok(replies) => transmits.extend(replies),
            Err(error) => {
                apply_closed_sessions(engine, endpoint, pending_events, pending_datagram_bytes);
                return Err(quic_error(error));
            }
        }
    }
    match engine.poll(endpoint, now) {
        Ok(produced) => {
            transmits.extend(produced);
        }
        Err(error) => {
            apply_closed_sessions(engine, endpoint, pending_events, pending_datagram_bytes);
            return Err(quic_error(error));
        }
    }
    apply_closed_sessions(engine, endpoint, pending_events, pending_datagram_bytes);
    // NQUIC-03: a full outbound channel is transient backpressure, not a
    // fatal pump error. Queue the remainder in order and retry it at the
    // head of the next pump; the deadline update and event drain below
    // always run so the endpoint pump (and `session.opened`) survive a
    // transmit flood. The queue is capped by both count and aggregate
    // bytes (`MAX_PENDING_TRANSMIT_BYTES`) so a permanently wedged socket
    // cannot grow it without bound; excess datagrams are dropped, which
    // QUIC recovers from by retransmission. Only accepted transmits are
    // noted in endpoint stats (NQUIC-16 stateless replies included);
    // dropped ones are not.
    const MAX_QUEUED_TRANSMITS: usize = MAX_PENDING_TRANSMITS * 4;
    for transmit in transmits {
        let bytes = transmit.data.len();
        if driver.pending_transmits.len() < MAX_QUEUED_TRANSMITS
            && driver.pending_transmit_bytes.saturating_add(bytes) <= MAX_PENDING_TRANSMIT_BYTES
        {
            engine.note_transmits(endpoint, std::slice::from_ref(&transmit));
            driver.pending_transmit_bytes += bytes;
            driver.pending_transmits.push_back(transmit);
        }
    }
    while let Some(transmit) = driver.pending_transmits.pop_front() {
        let bytes = transmit.data.len();
        match try_send_once(&driver.outbound, transmit) {
            TrySendOutcome::Sent => {
                driver.pending_transmit_bytes = driver.pending_transmit_bytes.saturating_sub(bytes);
            }
            TrySendOutcome::Full(transmit) => {
                // Rev R2 #2 publish-then-recheck: publish the pending flag
                // (SeqCst) BEFORE re-attempting the send once. Either the
                // background task drained a slot in between and the recheck
                // sends now, or it drains later and its SeqCst swap observes
                // the published flag and wakes this isolate — a packet can
                // no longer be stranded between a Full check and a late
                // flag store.
                publish_pending_transmits(&driver.wake);
                match try_send_once(&driver.outbound, transmit) {
                    TrySendOutcome::Sent => {
                        driver.pending_transmit_bytes =
                            driver.pending_transmit_bytes.saturating_sub(bytes);
                    }
                    TrySendOutcome::Full(transmit) => {
                        driver.pending_transmits.push_front(transmit);
                        break;
                    }
                    TrySendOutcome::Closed => {
                        // The background task is gone: the parked transmits
                        // can never drain. Clear the queue and its byte
                        // charge instead of pushing the transmit back forever.
                        driver.pending_transmits.clear();
                        driver.pending_transmit_bytes = 0;
                        break;
                    }
                }
            }
            TrySendOutcome::Closed => {
                // The background task is gone: the parked transmits can
                // never drain. Clear the queue and its byte charge
                // instead of pushing the transmit back forever.
                driver.pending_transmits.clear();
                driver.pending_transmit_bytes = 0;
                break;
            }
        }
    }
    driver
        .wake
        .pending_transmits
        .store(!driver.pending_transmits.is_empty(), Ordering::SeqCst);
    *driver
        .wake
        .deadline
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = engine.next_timeout(endpoint, now);
    driver.wake.task.notify_one();
    drain_events(engine, endpoint, pending_events, pending_datagram_bytes);
    Ok(())
}

fn endpoint_info(endpoint: u32, local: SocketAddr) -> String {
    format!(
        "{{\"id\":{endpoint},\"address\":\"{}\",\"host\":\"{}\",\"family\":\"{}\",\"port\":{}}}",
        local,
        local.ip(),
        if local.is_ipv6() { "IPv6" } else { "IPv4" },
        local.port()
    )
}

fn parse_options(source: &str) -> Result<Options, NodeOpError> {
    Options::parse(source).map_err(quic_error)
}

/// Binds a UDP socket and starts a listening QUIC endpoint.
#[op2]
#[string]
pub(crate) async fn op_node_quic_listen(
    state: Rc<RefCell<OpState>>,
    #[string] source: String,
) -> Result<String, NodeOpError> {
    let options = parse_options(&source)?;
    let server = quic_server_config(&options).map_err(quic_error)?;
    let (socket, local) = bind_socket(&options, "0.0.0.0:0").await?;
    let mut state = state.borrow_mut();
    let quic = state.borrow_mut::<NodeQuicState>();
    let endpoint = quic.engine.add_endpoint(Some(server)).map_err(quic_error)?;
    quic.engine
        .set_handshake_timeout(endpoint, options.handshake_timeout());
    start_driver(quic, endpoint, socket)?;
    if let Err(error) = pump(quic, endpoint, Instant::now()) {
        if let Some(driver) = quic.drivers.remove(&endpoint) {
            driver.task.abort();
            driver.wake.notify_waiters();
        }
        quic.engine.remove_endpoint(endpoint);
        quic.purge_endpoint(endpoint);
        return Err(error);
    }
    Ok(endpoint_info(endpoint, local))
}

/// Enables server acceptance on an existing endpoint.
#[op2]
#[string]
pub(crate) fn op_node_quic_listen_on(
    state: &mut OpState,
    endpoint: u32,
    #[string] source: String,
) -> Result<String, NodeOpError> {
    let options = parse_options(&source)?;
    let server = quic_server_config(&options).map_err(quic_error)?;
    let quic = state.borrow_mut::<NodeQuicState>();
    quic.engine
        .enable_server(endpoint, server)
        .map_err(quic_error)?;
    quic.engine
        .set_handshake_timeout(endpoint, options.handshake_timeout());
    quic.notify(endpoint);
    Ok("null".to_owned())
}

/// Creates a client endpoint and starts a session.
#[op2]
#[string]
pub(crate) async fn op_node_quic_connect(
    state: Rc<RefCell<OpState>>,
    #[string] address: String,
    #[string] source: String,
) -> Result<String, NodeOpError> {
    let mut options = parse_options(&source)?;
    let (socket, local) = bind_socket(&options, "0.0.0.0:0").await?;
    let remote = resolve_address(&address, "remote").await?;
    let servername = options.server_name_for(&address);
    options.servername = Some(servername.clone());
    let (client, _) = quic_client_config(&options, &address).map_err(quic_error)?;
    let now = Instant::now();
    let mut state = state.borrow_mut();
    let quic = state.borrow_mut::<NodeQuicState>();
    let endpoint = quic.engine.add_endpoint(None).map_err(quic_error)?;
    start_driver(quic, endpoint, socket)?;
    let session = match quic
        .engine
        .connect(endpoint, remote, client, &servername, now)
    {
        Ok(session) => session,
        Err(error) => {
            // Never leak a bounded endpoint slot, socket, or driver task when
            // the connection cannot be created.
            if let Some(driver) = quic.drivers.remove(&endpoint) {
                driver.task.abort();
                driver.wake.notify_waiters();
            }
            quic.engine.remove_endpoint(endpoint);
            quic.purge_endpoint(endpoint);
            return Err(quic_error(error));
        }
    };
    quic.engine
        .arm_handshake_timeout(session, options.handshake_timeout(), now);
    if let Err(error) = pump(quic, endpoint, now) {
        if let Some(driver) = quic.drivers.remove(&endpoint) {
            driver.task.abort();
            driver.wake.notify_waiters();
        }
        quic.engine.remove_endpoint(endpoint);
        quic.purge_endpoint(endpoint);
        return Err(error);
    }
    Ok(format!(
        "{{\"endpoint\":{endpoint},\"session\":{session},\"address\":\"{}\",\"remote\":\"{}\",\"servername\":{},\"connected\":false}}",
        local,
        remote,
        serde_json::to_string(&servername).unwrap_or_else(|_| "\"localhost\"".to_owned())
    ))
}

/// Starts a session on an existing endpoint.
#[op2]
#[string]
pub(crate) async fn op_node_quic_connect_on(
    state: Rc<RefCell<OpState>>,
    endpoint: u32,
    #[string] address: String,
    #[string] source: String,
) -> Result<String, NodeOpError> {
    let mut options = parse_options(&source)?;
    // Resolve off the isolate thread so a slow hostname lookup cannot block JS.
    let remote = resolve_address(&address, "remote").await?;
    let servername = options.server_name_for(&address);
    options.servername = Some(servername.clone());
    let (client, _) = quic_client_config(&options, &address).map_err(quic_error)?;
    let now = Instant::now();
    let mut state = state.borrow_mut();
    let quic = state.borrow_mut::<NodeQuicState>();
    let session = quic
        .engine
        .connect(endpoint, remote, client, &servername, now)
        .map_err(quic_error)?;
    quic.engine
        .arm_handshake_timeout(session, options.handshake_timeout(), now);
    quic.notify(endpoint);
    Ok(format!(
        "{{\"endpoint\":{endpoint},\"session\":{session},\"remote\":\"{}\",\"servername\":{},\"connected\":false}}",
        remote,
        serde_json::to_string(&servername).unwrap_or_else(|_| "\"localhost\"".to_owned())
    ))
}

/// Waits for the next endpoint event.
#[op2]
#[string]
pub(crate) async fn op_node_quic_event(
    state: Rc<RefCell<OpState>>,
    endpoint: u32,
) -> Result<String, NodeOpError> {
    loop {
        let (mut changed, seen) = {
            let mut op_state = state.borrow_mut();
            let quic = op_state.borrow_mut::<NodeQuicState>();
            if !quic.engine.has_endpoint(endpoint) {
                return Ok("null".to_owned());
            }
            let Some(driver) = quic.drivers.get(&endpoint) else {
                return Ok("null".to_owned());
            };
            // Subscribe BEFORE pumping (NQUIC-03 wake-window note): a
            // datagram the driver task enqueues while this pump runs bumps
            // the generation, and the seen-value check below turns that
            // into an immediate re-pump instead of a missed wakeup.
            let receiver = driver.wake.generation.subscribe();
            let seen = *receiver.borrow();
            pump(quic, endpoint, Instant::now())?;
            if let Some(event) = quic.pop_pending_event(endpoint) {
                return Ok(event.json);
            }
            (receiver, seen)
        };
        if *changed.borrow() != seen {
            continue;
        }
        if changed.changed().await.is_err() {
            return Ok("null".to_owned());
        }
    }
}

/// Opens a stream.
#[op2]
#[string]
pub(crate) fn op_node_quic_open_stream(
    state: &mut OpState,
    session: u32,
    bidi: bool,
) -> Result<String, NodeOpError> {
    let quic = state.borrow_mut::<NodeQuicState>();
    let stream = quic
        .engine
        .open_stream(session, bidi, Instant::now())
        .map_err(quic_error)?;
    quic.notify_session(session);
    Ok(format!("{{\"stream\":{stream}}}"))
}

/// Queues bytes on a stream.
#[op2]
#[string]
pub(crate) fn op_node_quic_write(
    state: &mut OpState,
    session: u32,
    stream: f64,
    #[buffer] data: JsBuffer,
) -> Result<String, NodeOpError> {
    let quic = state.borrow_mut::<NodeQuicState>();
    let result = quic
        .engine
        .write_stream(session, stream as u64, &data)
        .map_err(quic_error)?;
    quic.notify_session(session);
    Ok(format!("{{\"buffered\":{}}}", result.buffered))
}

/// Marks the local send side finished.
#[op2]
#[string]
pub(crate) fn op_node_quic_end(
    state: &mut OpState,
    session: u32,
    stream: f64,
) -> Result<String, NodeOpError> {
    let quic = state.borrow_mut::<NodeQuicState>();
    quic.engine
        .end_stream(session, stream as u64, Instant::now())
        .map_err(quic_error)?;
    quic.notify_session(session);
    Ok("null".to_owned())
}

/// Structured read result (NQUIC-09): chunk bytes travel as a real
/// `Uint8Array`, not base64-in-JSON, removing two copies and the +33%
/// encoding from every read.
#[derive(serde::Serialize)]
struct QuicReadDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<deno_core::ToJsBuffer>,
    fin: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reset: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stopped: Option<u64>,
}

/// Reads one stream chunk, parking until data, FIN, a reset, or close.
#[op2]
#[serde]
pub(crate) async fn op_node_quic_read(
    state: Rc<RefCell<OpState>>,
    session: u32,
    stream: f64,
    max: u32,
) -> Result<QuicReadDto, NodeOpError> {
    read_stream_op(state, session, stream, max).await
}

/// Parked stream read used by [`op_node_quic_read`].
///
/// Split out so a test can poll the same wake/retry path the op uses. The
/// parked-read mark stays set until [`read_stream`](vaeljs_node_core::quic::Engine::read_stream)
/// returns a terminal result, including across the pump that runs after wake.
async fn read_stream_op(
    state: Rc<RefCell<OpState>>,
    session: u32,
    stream: f64,
    max: u32,
) -> Result<QuicReadDto, NodeOpError> {
    let stream_id = stream as u64;
    // Lives across wake retries. Dropping it before the retry pump would clear
    // the parked-read mark, and a `STOP_SENDING` processed by that pump would
    // surface as `ERR_QUIC_STREAM_CLOSED` instead of `ERR_QUIC_STOPPED`.
    let mut guard = PendingReadGuard {
        state: Rc::clone(&state),
        session,
        stream: stream_id,
        abandon: true,
    };
    loop {
        let (mut changed, seen) = {
            let mut op_state = state.borrow_mut();
            let quic = op_state.borrow_mut::<NodeQuicState>();
            let Some(endpoint) = quic.engine.endpoint_for_session(session) else {
                return Err(NodeOpError::new(
                    "Error",
                    Some("ERR_QUIC_CLOSED"),
                    "QUIC session is closed",
                ));
            };
            let Some(driver) = quic.drivers.get(&endpoint) else {
                return Err(NodeOpError::new(
                    "Error",
                    Some("ERR_QUIC_CLOSED"),
                    "QUIC session is closed",
                ));
            };
            // Subscribe before pumping, as in `op_node_quic_event`, so a
            // wakeup that lands during the pump is re-checked below instead
            // of parking this read until the next datagram.
            let receiver = driver.wake.generation.subscribe();
            let seen = *receiver.borrow();
            pump(quic, endpoint, Instant::now())?;
            match quic
                .engine
                .read_stream(session, stream_id, max as usize)
                .map_err(quic_error)?
            {
                ReadResult::Data(bytes) => {
                    finish_parked_read(quic, &mut guard);
                    return Ok(QuicReadDto {
                        data: Some(deno_core::ToJsBuffer::from(bytes)),
                        fin: false,
                        reset: None,
                        stopped: None,
                    });
                }
                ReadResult::Finished => {
                    finish_parked_read(quic, &mut guard);
                    return Ok(QuicReadDto {
                        data: None,
                        fin: true,
                        reset: None,
                        stopped: None,
                    });
                }
                ReadResult::Reset(code) => {
                    finish_parked_read(quic, &mut guard);
                    return Ok(QuicReadDto {
                        data: None,
                        fin: false,
                        reset: Some(code),
                        stopped: None,
                    });
                }
                ReadResult::Stopped(code) => {
                    finish_parked_read(quic, &mut guard);
                    return Ok(QuicReadDto {
                        data: None,
                        fin: false,
                        reset: None,
                        stopped: Some(code),
                    });
                }
                ReadResult::Blocked => {
                    quic.engine.note_pending_read(session, stream_id);
                }
            }
            (receiver, seen)
        };
        if *changed.borrow() != seen {
            continue;
        }
        if changed.changed().await.is_err() {
            return Err(NodeOpError::new(
                "Error",
                Some("ERR_QUIC_CLOSED"),
                "QUIC session is closed",
            ));
        }
    }
}

/// Clears the parked-read mark after [`ReadResult`] is terminal.
///
/// The guard stays alive until this point so a wake retry still has
/// [`Engine::note_pending_read`] set while `pump` handles `STOP_SENDING`.
fn finish_parked_read(quic: &mut NodeQuicState, guard: &mut PendingReadGuard) {
    quic.engine.clear_pending_read(guard.session, guard.stream);
    guard.abandon = false;
}

/// Abandons a parked read if `op_node_quic_read` is dropped while still waiting.
///
/// `abandon` stays true across wake retries. It is cleared only after
/// [`finish_parked_read`] sees a terminal read, so cancellation drops the stop
/// code and a completed read does not.
struct PendingReadGuard {
    state: Rc<RefCell<OpState>>,
    session: u32,
    stream: u64,
    abandon: bool,
}

impl Drop for PendingReadGuard {
    fn drop(&mut self) {
        if !self.abandon {
            return;
        }
        let mut op_state = self.state.borrow_mut();
        let quic = op_state.borrow_mut::<NodeQuicState>();
        quic.engine.abandon_pending_read(self.session, self.stream);
    }
}

/// Resets the local send side.
#[op2]
#[string]
pub(crate) fn op_node_quic_reset(
    state: &mut OpState,
    session: u32,
    stream: f64,
    code: f64,
) -> Result<String, NodeOpError> {
    let quic = state.borrow_mut::<NodeQuicState>();
    quic.engine
        .reset_stream(session, stream as u64, code as u64, Instant::now())
        .map_err(quic_error)?;
    quic.notify_session(session);
    Ok("null".to_owned())
}

/// Asks the peer to stop sending.
#[op2]
#[string]
pub(crate) fn op_node_quic_stop_sending(
    state: &mut OpState,
    session: u32,
    stream: f64,
    code: f64,
) -> Result<String, NodeOpError> {
    let quic = state.borrow_mut::<NodeQuicState>();
    quic.engine
        .stop_stream(session, stream as u64, code as u64, Instant::now())
        .map_err(quic_error)?;
    quic.notify_session(session);
    Ok("null".to_owned())
}

/// Sends one unreliable datagram.
#[op2]
#[string]
pub(crate) fn op_node_quic_send_datagram(
    state: &mut OpState,
    session: u32,
    #[buffer] data: JsBuffer,
) -> Result<String, NodeOpError> {
    let quic = state.borrow_mut::<NodeQuicState>();
    quic.engine
        .send_datagram(session, &data)
        .map_err(quic_error)?;
    quic.notify_session(session);
    Ok("null".to_owned())
}

/// Closes a session gracefully.
#[op2]
#[string]
pub(crate) fn op_node_quic_session_close(
    state: &mut OpState,
    session: u32,
    code: f64,
    #[string] reason: String,
) -> Result<String, NodeOpError> {
    let quic = state.borrow_mut::<NodeQuicState>();
    let closed = quic
        .engine
        .close_session(session, code as u64, &reason, Instant::now());
    // Release queued datagram bytes even if the session is already gone.
    quic.purge_session_datagrams(session);
    closed.map_err(quic_error)?;
    quic.notify_session(session);
    Ok("null".to_owned())
}

/// Destroys a session immediately.
#[op2(fast)]
pub(crate) fn op_node_quic_session_destroy(state: &mut OpState, session: u32) {
    let quic = state.borrow_mut::<NodeQuicState>();
    let endpoint = quic.engine.endpoint_for_session(session);
    quic.engine.destroy_session(session);
    quic.purge_session_datagrams(session);
    if let Some(endpoint) = endpoint {
        quic.notify(endpoint);
    }
}

/// Closes an endpoint and its sessions.
#[op2]
#[string]
pub(crate) async fn op_node_quic_endpoint_close(
    state: Rc<RefCell<OpState>>,
    endpoint: u32,
) -> Result<String, NodeOpError> {
    let now = Instant::now();
    let (socket, task, wake, transmits) = {
        let mut op_state = state.borrow_mut();
        let quic = op_state.borrow_mut::<NodeQuicState>();
        quic.engine
            .close_endpoint(endpoint, 0, "endpoint closed", now);
        let transmits = quic.engine.poll(endpoint, now).map_err(quic_error)?;
        quic.engine.note_transmits(endpoint, &transmits);
        match quic.drivers.remove(&endpoint) {
            Some(driver) => (driver.socket, driver.task, driver.wake, transmits),
            None => {
                quic.engine.remove_endpoint(endpoint);
                quic.purge_endpoint(endpoint);
                return Ok("null".to_owned());
            }
        }
    };
    // Deliver the CONNECTION_CLOSE frames to peers before tearing down the
    // driver task; queued transmits are otherwise lost on abort.
    for transmit in transmits {
        let _ = socket.send_to(&transmit.data, transmit.destination).await;
    }
    task.abort();
    wake.notify_waiters();
    let mut op_state = state.borrow_mut();
    let quic = op_state.borrow_mut::<NodeQuicState>();
    quic.engine.remove_endpoint(endpoint);
    quic.purge_endpoint(endpoint);
    Ok("null".to_owned())
}

/// Destroys an endpoint immediately.
#[op2(fast)]
pub(crate) fn op_node_quic_endpoint_destroy(state: &mut OpState, endpoint: u32) {
    let quic = state.borrow_mut::<NodeQuicState>();
    if let Some(driver) = quic.drivers.remove(&endpoint) {
        driver.task.abort();
        driver.wake.notify_waiters();
    }
    quic.engine.remove_endpoint(endpoint);
    quic.purge_endpoint(endpoint);
}

/// Returns endpoint or session statistics.
#[op2]
#[string]
pub(crate) fn op_node_quic_stats(
    state: &mut OpState,
    endpoint: u32,
    session: f64,
) -> Result<String, NodeOpError> {
    let session = if session.is_finite() && session >= 1.0 {
        Some(session as u32)
    } else {
        None
    };
    let quic = state.borrow_mut::<NodeQuicState>();
    quic.engine
        .stats_json(endpoint, session)
        .map_err(quic_error)
}

deno_core::extension!(
    vaeljs_node_quic,
    ops = [
        op_node_quic_listen,
        op_node_quic_listen_on,
        op_node_quic_connect,
        op_node_quic_connect_on,
        op_node_quic_event,
        op_node_quic_open_stream,
        op_node_quic_write,
        op_node_quic_end,
        op_node_quic_read,
        op_node_quic_reset,
        op_node_quic_stop_sending,
        op_node_quic_send_datagram,
        op_node_quic_session_close,
        op_node_quic_session_destroy,
        op_node_quic_endpoint_close,
        op_node_quic_endpoint_destroy,
        op_node_quic_stats,
    ],
    state = |state| state.put(NodeQuicState::default()),
    docs = "Private host ops for the transport-only `node:quic` module."
);

#[cfg(test)]
mod tests {
    use super::*;
    use vaeljs_node_core::quic::{
        DEFAULT_HANDSHAKE_TIMEOUT, Engine, EngineEvent, Options, Transmit,
        client_config as quic_client_config, server_config as quic_server_config,
    };

    fn harness() -> (tokio::runtime::Runtime, NodeQuicState, u32) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let (state, endpoint) = {
            let _guard = runtime.enter();
            let mut state = NodeQuicState::default();
            let endpoint = state.engine.add_endpoint(None).expect("endpoint");
            (state, endpoint)
        };
        (runtime, state, endpoint)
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

    fn pad_fifo(state: &mut NodeQuicState, endpoint: u32) {
        let queue = state.pending_events.entry(endpoint).or_default();
        while queue.len() < MAX_PENDING_EVENTS {
            queue.push_back(PendingEvent {
                json: "{\"type\":\"pad\"}".to_owned(),
                datagram: None,
            });
        }
        assert_eq!(queue.len(), MAX_PENDING_EVENTS);
    }

    #[test]
    fn datagram_boundary_dequeue_and_full_fifo_close_purge() {
        let (_runtime, mut state, endpoint) = harness();
        let session = live_session(&mut state.engine, endpoint);
        fill_exact_datagram_cap(&mut state.engine, endpoint, session);

        let dequeued = state.engine.take_event(endpoint).expect("queued datagram");
        assert!(matches!(dequeued, EngineEvent::Datagram { data, .. } if data.len() == 1024));
        assert_eq!(
            state
                .engine
                .session_queued_datagram_bytes(endpoint, session),
            MAX_DATAGRAM_RECEIVE_BUFFER - 1024
        );
        assert!(
            state
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0x5a; 1024]),
            "dequeue must free room for another 1024B datagram"
        );
        assert_eq!(
            state
                .engine
                .session_queued_datagram_bytes(endpoint, session),
            MAX_DATAGRAM_RECEIVE_BUFFER
        );

        // Move the full cap into the adapter, then prove a pop frees 1024B.
        let mut moved = 0;
        while buffer_next_event(
            &mut state.engine,
            endpoint,
            &mut state.pending_events,
            &mut state.pending_datagram_bytes,
        ) {
            moved += 1;
        }
        assert_eq!(moved, 64);
        assert_eq!(
            state
                .pending_datagram_bytes
                .get(&(endpoint, session))
                .copied(),
            Some(MAX_DATAGRAM_RECEIVE_BUFFER)
        );
        sync_datagram_holds(&mut state.engine, endpoint, &state.pending_datagram_bytes);
        assert!(
            !state
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0x5a; 1024]),
            "adapter hold must keep the combined cap closed"
        );
        let popped = state.pop_pending_event(endpoint).expect("adapter datagram");
        assert_eq!(popped.datagram, Some((session, 1024)));
        sync_datagram_holds(&mut state.engine, endpoint, &state.pending_datagram_bytes);
        assert!(
            state
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0x11; 1024]),
            "adapter dequeue must accept the next 1024B datagram"
        );

        // Peer close while the adapter FIFO is full must purge before any pop.
        state.pending_events.clear();
        state.pending_datagram_bytes.clear();
        state.engine.clear_session_datagram_holds(endpoint);
        while state.engine.take_event(endpoint).is_some() {}
        assert!(
            state
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xab; 1024])
        );
        assert!(buffer_next_event(
            &mut state.engine,
            endpoint,
            &mut state.pending_events,
            &mut state.pending_datagram_bytes,
        ));
        pad_fifo(&mut state, endpoint);
        assert!(state.engine.testing_push_connection_lost(endpoint, session));
        let _transferred = buffer_next_event(
            &mut state.engine,
            endpoint,
            &mut state.pending_events,
            &mut state.pending_datagram_bytes,
        );
        assert_eq!(state.combined_datagram_bytes(endpoint, session), 0);
        assert!(
            state
                .pending_events
                .get(&endpoint)
                .is_none_or(|queue| { queue.iter().all(|event| event.datagram.is_none()) }),
            "transfer must not leave a datagram from the closed session"
        );
        while let Some(event) = state.pop_pending_event(endpoint) {
            assert!(
                event.datagram.is_none(),
                "pop must not deliver a stale datagram"
            );
        }
        assert_eq!(state.combined_datagram_bytes(endpoint, session), 0);

        // Pop path alone, with the FIFO still full and ConnectionLost untransferred.
        let session = live_session(&mut state.engine, endpoint);
        assert!(
            state
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xcd; 1024])
        );
        assert!(buffer_next_event(
            &mut state.engine,
            endpoint,
            &mut state.pending_events,
            &mut state.pending_datagram_bytes,
        ));
        pad_fifo(&mut state, endpoint);
        assert!(state.engine.testing_push_connection_lost(endpoint, session));
        let first = state.pop_pending_event(endpoint).expect("pad remains");
        assert!(
            first.datagram.is_none(),
            "a full FIFO must not deliver a datagram ahead of peer close"
        );
        assert_eq!(state.combined_datagram_bytes(endpoint, session), 0);

        // Local close on a real session returns Ok and the side channel purges.
        let session = live_session(&mut state.engine, endpoint);
        assert!(
            state
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xef; 1024])
        );
        assert!(buffer_next_event(
            &mut state.engine,
            endpoint,
            &mut state.pending_events,
            &mut state.pending_datagram_bytes,
        ));
        state
            .engine
            .close_session(session, 1, "local", Instant::now())
            .expect("close_session on a live session");
        let _ = state.pop_pending_event(endpoint);
        assert_eq!(state.combined_datagram_bytes(endpoint, session), 0);
        assert!(
            !state
                .pending_datagram_bytes
                .contains_key(&(endpoint, session))
        );
    }

    struct LinkedPair {
        _runtime: tokio::runtime::Runtime,
        state: NodeQuicState,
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
            cert_b64: encode_buffer(srv_cert.pem().as_bytes(), Encoding::Base64),
            key_b64: encode_buffer(srv_key.serialize_pem().as_bytes(), Encoding::Base64),
            ca_b64: encode_buffer(ca_cert.pem().as_bytes(), Encoding::Base64),
        }
    }

    fn linked_pair() -> LinkedPair {
        let (_runtime, mut state, endpoint) = harness();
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
        let session = state
            .engine
            .connect(
                endpoint,
                "127.0.0.1:4433".parse().expect("server addr"),
                client,
                &servername,
                now,
            )
            .expect("connect");
        state
            .engine
            .arm_handshake_timeout(session, DEFAULT_HANDSHAKE_TIMEOUT, now);
        LinkedPair {
            _runtime,
            state,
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
            .state
            .engine
            .poll(pair.endpoint, pair.now)
            .expect("client poll");
        pair.state.engine.note_transmits(pair.endpoint, &client_out);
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
                pair.state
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
                .state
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

    fn handshake_pair(pair: &mut LinkedPair, realtime: bool) {
        let started = Instant::now();
        let mut client_up = false;
        let mut server_up = false;
        while started.elapsed() < Duration::from_secs(5) {
            if realtime {
                std::thread::sleep(Duration::from_millis(1));
                pair.now = Instant::now();
            }
            exchange_pair(pair);
            if !realtime {
                pair.now += Duration::from_millis(1);
            }
            while let Some(event) = pair.state.engine.take_event(pair.endpoint) {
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
                return;
            }
        }
        panic!("handshake did not complete");
    }

    #[test]
    fn peer_close_purges_when_both_fifos_are_full() {
        let mut pair = linked_pair();
        handshake_pair(&mut pair, false);
        let endpoint = pair.endpoint;
        let session = pair.session;
        while pair.state.engine.take_event(endpoint).is_some() {}
        assert!(
            pair.state
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xab; 32])
        );
        assert!(buffer_next_event(
            &mut pair.state.engine,
            endpoint,
            &mut pair.state.pending_events,
            &mut pair.state.pending_datagram_bytes,
        ));
        pad_fifo(&mut pair.state, endpoint);
        assert_eq!(
            pair.state
                .pending_events
                .get(&endpoint)
                .map(VecDeque::len)
                .unwrap_or(0),
            MAX_PENDING_EVENTS,
            "adapter FIFO must be full"
        );
        assert_eq!(
            pair.state
                .engine
                .testing_fill_event_queue(endpoint, MAX_PENDING_EVENTS),
            MAX_PENDING_EVENTS
        );
        assert!(
            pair.state
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xcd; 8])
        );
        assert_eq!(
            pair.state.engine.testing_pending_event_count(endpoint),
            MAX_PENDING_EVENTS + 1
        );
        assert_eq!(pair.state.combined_datagram_bytes(endpoint, session), 40);

        pair.peer
            .close_session(pair.peer_session, 9, "peer", pair.now)
            .expect("peer close_session");
        let started = pair.now;
        loop {
            exchange_pair(&mut pair);
            pair.now += Duration::from_millis(1);
            if pair
                .state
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
            pair.state.engine.testing_pending_event_count(endpoint),
            MAX_PENDING_EVENTS,
            "engine FIFO must stay full so ConnectionLost cannot be queued"
        );
        assert_eq!(
            pair.state
                .pending_events
                .get(&endpoint)
                .map(VecDeque::len)
                .unwrap_or(0),
            MAX_PENDING_EVENTS,
            "adapter FIFO must still be full when the close is drained"
        );
        let closed = apply_closed_sessions(
            &mut pair.state.engine,
            endpoint,
            &mut pair.state.pending_events,
            &mut pair.state.pending_datagram_bytes,
        );
        assert!(
            closed.contains(&session),
            "drain_closed_sessions must report {session} while both FIFOs are full, got {closed:?}"
        );
        assert_eq!(pair.state.combined_datagram_bytes(endpoint, session), 0);
        while let Some(event) = pair.state.pop_pending_event(endpoint) {
            assert!(
                event.datagram.is_none(),
                "a full adapter FIFO must not deliver a stale datagram"
            );
        }
        assert_eq!(pair.state.combined_datagram_bytes(endpoint, session), 0);
    }

    #[test]
    fn peer_close_purges_adapter_holds_when_transmit_queue_is_full() {
        let mut pair = linked_pair();
        handshake_pair(&mut pair, false);
        let endpoint = pair.endpoint;
        let session = pair.session;
        while pair.state.engine.take_event(endpoint).is_some() {}
        assert!(
            pair.state
                .engine
                .testing_enqueue_datagram(endpoint, session, vec![0xab; 32])
        );
        assert!(buffer_next_event(
            &mut pair.state.engine,
            endpoint,
            &mut pair.state.pending_events,
            &mut pair.state.pending_datagram_bytes,
        ));
        assert_eq!(pair.state.combined_datagram_bytes(endpoint, session), 32);
        assert_eq!(
            pair.state
                .pending_datagram_bytes
                .get(&(endpoint, session))
                .copied(),
            Some(32),
            "adapter byte hold must be queued before the pump"
        );

        pair.peer
            .close_session(pair.peer_session, 9, "peer", pair.now)
            .expect("peer close_session");
        let close_packets = pair.peer.poll(pair.peer_ep, pair.now).expect("peer poll");
        pair.peer.note_transmits(pair.peer_ep, &close_packets);
        assert!(
            !close_packets.is_empty(),
            "peer close must produce a datagram the client pump can receive"
        );

        let _enter = pair._runtime.enter();
        let std_socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind");
        std_socket.set_nonblocking(true).expect("nonblocking");
        let socket = Arc::new(tokio::net::UdpSocket::from_std(std_socket).expect("tokio socket"));
        start_driver(&mut pair.state, endpoint, socket).expect("driver");
        let destination = "127.0.0.1:9".parse().expect("destination");
        {
            let driver = pair.state.drivers.get(&endpoint).expect("driver");
            for _ in 0..MAX_PENDING_TRANSMITS {
                driver
                    .outbound
                    .try_send(Transmit {
                        destination,
                        data: vec![0],
                    })
                    .expect("outbound slot");
            }
            assert!(
                driver
                    .outbound
                    .try_send(Transmit {
                        destination,
                        data: vec![1],
                    })
                    .is_err(),
                "outbound must be full before the pump"
            );
            for transmit in &close_packets {
                enqueue_incoming(
                    &driver.wake,
                    &transmit.data,
                    "127.0.0.1:4433".parse().expect("server addr"),
                );
            }
        }

        // NQUIC-03: a full outbound channel no longer aborts the pump.
        // The close is still applied (holds purged below) and any
        // generated transmits wait in the driver's pending queue for the
        // next pump instead of being dropped or failing the endpoint.
        pump(&mut pair.state, endpoint, pair.now)
            .expect("a full outbound queue must not abort the pump");
        assert_eq!(
            pair.state
                .pending_datagram_bytes
                .get(&(endpoint, session))
                .copied()
                .unwrap_or(0),
            0,
            "adapter byte hold must be purged when the pump runs under transmit backpressure"
        );
        assert!(
            pair.state
                .pending_events
                .get(&endpoint)
                .is_none_or(|queue| {
                    queue.iter().all(
                        |event| !matches!(event.datagram, Some((queued, _)) if queued == session),
                    )
                }),
            "adapter-queued datagrams must be purged when the pump runs under transmit backpressure"
        );
        assert_eq!(pair.state.combined_datagram_bytes(endpoint, session), 0);
        assert!(
            pair.state.engine.testing_enqueue_datagram(
                endpoint,
                session,
                vec![0x11; MAX_DATAGRAM_RECEIVE_BUFFER],
            ),
            "engine byte hold must be cleared when the pump runs under transmit backpressure"
        );
    }

    #[test]
    fn full_outbound_channel_queues_transmits_for_the_next_pump() {
        // NQUIC-03: backpressure retries queued transmits on the next pump
        // instead of failing the endpoint event pump.
        let mut pair = linked_pair();
        handshake_pair(&mut pair, false);
        let endpoint = pair.endpoint;
        while pair.state.engine.take_event(endpoint).is_some() {}

        let _enter = pair._runtime.enter();
        let std_socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind");
        std_socket.set_nonblocking(true).expect("nonblocking");
        let socket = Arc::new(tokio::net::UdpSocket::from_std(std_socket).expect("tokio socket"));
        let (sender, mut receiver) = mpsc::channel(1);
        let dummy_destination: SocketAddr = "127.0.0.1:9".parse().expect("destination");
        sender
            .try_send(Transmit {
                destination: dummy_destination,
                data: vec![0],
            })
            .expect("fill outbound channel");
        let task = tokio::spawn(std::future::pending::<()>());
        pair.state.drivers.insert(
            endpoint,
            EndpointDriver {
                socket,
                wake: Arc::new(Wake::new()),
                task,
                outbound: sender,
                pending_transmits: VecDeque::new(),
                pending_transmit_bytes: 0,
            },
        );

        // Queue one stream write so the next poll produces a transmit.
        let stream = pair
            .state
            .engine
            .open_stream(pair.session, true, pair.now)
            .expect("open bidi");
        pair.state
            .engine
            .write_stream(pair.session, stream, b"queued-bytes")
            .expect("write");

        let packets_before: u64 = serde_json::from_str::<serde_json::Value>(
            &pair.state.engine.stats_json(endpoint, None).expect("stats"),
        )
        .expect("stats json")["packetsSent"]
            .as_u64()
            .expect("packetsSent counter");

        pump(&mut pair.state, endpoint, pair.now)
            .expect("full outbound channel must not abort the pump");
        let queued = pair
            .state
            .drivers
            .get(&endpoint)
            .expect("driver")
            .pending_transmits
            .len();
        assert!(
            queued >= 1,
            "generated transmits must wait in the pending queue, got {queued}"
        );
        // NQUIC-16: queued transmits are still counted as sent.
        let packets_after: u64 = serde_json::from_str::<serde_json::Value>(
            &pair.state.engine.stats_json(endpoint, None).expect("stats"),
        )
        .expect("stats json")["packetsSent"]
            .as_u64()
            .expect("packetsSent counter");
        assert!(
            packets_after > packets_before,
            "packetsSent must count queued transmits ({packets_before} -> {packets_after})"
        );

        // Free one channel slot (the dummy) and pump again: the queued
        // transmit must flush into the channel in order.
        let dummy = receiver.try_recv().expect("dummy transmit");
        assert_eq!(dummy.destination, dummy_destination);
        pump(&mut pair.state, endpoint, pair.now).expect("second pump");
        assert!(
            pair.state
                .drivers
                .get(&endpoint)
                .expect("driver")
                .pending_transmits
                .is_empty(),
            "pending queue must drain once the channel has room"
        );
        let flushed = receiver.try_recv().expect("flushed transmit");
        assert_eq!(
            flushed.destination,
            "127.0.0.1:4433".parse::<SocketAddr>().expect("server addr")
        );
        assert!(!flushed.data.is_empty());
    }

    #[test]
    fn pending_transmit_byte_cap_drops_without_noting_or_growing() {
        // NQUIC-03: the pending queue is bounded by aggregate bytes as
        // well as count. Transmits beyond MAX_PENDING_TRANSMIT_BYTES are
        // dropped (QUIC retransmits), are not counted in packetsSent,
        // and the wake flag stays set while the queue is non-empty so
        // the background drain can retry them promptly.
        let mut pair = linked_pair();
        handshake_pair(&mut pair, false);
        let endpoint = pair.endpoint;
        while pair.state.engine.take_event(endpoint).is_some() {}

        let _enter = pair._runtime.enter();
        let std_socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind");
        std_socket.set_nonblocking(true).expect("nonblocking");
        let socket = Arc::new(tokio::net::UdpSocket::from_std(std_socket).expect("tokio socket"));
        let (sender, mut receiver) = mpsc::channel(1);
        let dummy_destination: SocketAddr = "127.0.0.1:9".parse().expect("destination");
        sender
            .try_send(Transmit {
                destination: dummy_destination,
                data: vec![0],
            })
            .expect("fill outbound channel");
        let task = tokio::spawn(std::future::pending::<()>());
        let mut parked: VecDeque<Transmit> = VecDeque::new();
        for _ in 0..4 {
            parked.push_back(Transmit {
                destination: dummy_destination,
                data: vec![0u8; 1024 * 1024],
            });
        }
        pair.state.drivers.insert(
            endpoint,
            EndpointDriver {
                socket,
                wake: Arc::new(Wake::new()),
                task,
                outbound: sender,
                pending_transmits: parked,
                pending_transmit_bytes: MAX_PENDING_TRANSMIT_BYTES,
            },
        );

        // Queue one stream write so the next poll produces a transmit
        // that cannot be accepted (the byte cap is already reached).
        let stream = pair
            .state
            .engine
            .open_stream(pair.session, true, pair.now)
            .expect("open bidi");
        pair.state
            .engine
            .write_stream(pair.session, stream, b"over-cap-bytes")
            .expect("write");
        let packets_before: u64 = serde_json::from_str::<serde_json::Value>(
            &pair.state.engine.stats_json(endpoint, None).expect("stats"),
        )
        .expect("stats json")["packetsSent"]
            .as_u64()
            .expect("packetsSent counter");

        pump(&mut pair.state, endpoint, pair.now)
            .expect("full outbound channel must not abort the pump");
        let driver = pair.state.drivers.get(&endpoint).expect("driver");
        assert_eq!(
            driver.pending_transmits.len(),
            4,
            "over-cap transmit must be dropped"
        );
        assert_eq!(driver.pending_transmit_bytes, MAX_PENDING_TRANSMIT_BYTES);
        assert!(
            driver.wake.pending_transmits.load(Ordering::SeqCst),
            "wake flag must stay set while transmits are parked"
        );
        let packets_after: u64 = serde_json::from_str::<serde_json::Value>(
            &pair.state.engine.stats_json(endpoint, None).expect("stats"),
        )
        .expect("stats json")["packetsSent"]
            .as_u64()
            .expect("packetsSent counter");
        assert_eq!(
            packets_after, packets_before,
            "dropped over-cap transmits must not be noted as sent"
        );

        // Free one channel slot (the dummy) and pump again: the head
        // parked transmit drains into the channel and its bytes are
        // released, while the rest stay queued behind the full channel.
        let dummy = receiver.try_recv().expect("dummy transmit");
        assert_eq!(dummy.destination, dummy_destination);
        pump(&mut pair.state, endpoint, pair.now).expect("second pump");
        let driver = pair.state.drivers.get(&endpoint).expect("driver");
        assert_eq!(driver.pending_transmits.len(), 3);
        assert_eq!(
            driver.pending_transmit_bytes,
            MAX_PENDING_TRANSMIT_BYTES - 1024 * 1024
        );
        assert!(driver.wake.pending_transmits.load(Ordering::SeqCst));
    }

    #[test]
    fn closed_outbound_channel_clears_pending_transmits_and_bytes() {
        // NQUIC-03: TrySendError::Closed means the background task is
        // gone and parked transmits can never drain. The queue and its
        // byte charge are cleared instead of pushing the transmit back.
        let mut pair = linked_pair();
        handshake_pair(&mut pair, false);
        let endpoint = pair.endpoint;
        while pair.state.engine.take_event(endpoint).is_some() {}

        let _enter = pair._runtime.enter();
        let std_socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind");
        std_socket.set_nonblocking(true).expect("nonblocking");
        let socket = Arc::new(tokio::net::UdpSocket::from_std(std_socket).expect("tokio socket"));
        let (sender, receiver) = mpsc::channel::<Transmit>(4);
        drop(receiver);
        let task = tokio::spawn(std::future::pending::<()>());
        let destination: SocketAddr = "127.0.0.1:9".parse().expect("destination");
        pair.state.drivers.insert(
            endpoint,
            EndpointDriver {
                socket,
                wake: Arc::new(Wake::new()),
                task,
                outbound: sender,
                pending_transmits: VecDeque::from([
                    Transmit {
                        destination,
                        data: vec![1u8; 100],
                    },
                    Transmit {
                        destination,
                        data: vec![2u8; 100],
                    },
                ]),
                pending_transmit_bytes: 200,
            },
        );

        pump(&mut pair.state, endpoint, pair.now).expect("pump with closed channel");
        let driver = pair.state.drivers.get(&endpoint).expect("driver");
        assert!(
            driver.pending_transmits.is_empty(),
            "closed channel must clear the pending queue"
        );
        assert_eq!(driver.pending_transmit_bytes, 0);
        assert!(
            !driver.wake.pending_transmits.load(Ordering::SeqCst),
            "wake flag must clear with the queue"
        );
    }

    #[test]
    fn publish_then_recheck_never_strands_transmit_when_driver_drains_after_first_full() {
        // Rev R2 #2: deterministic replay of the drain interleavings around
        // the pump's first Full, using the same helpers the pump (`try_send_once`
        // + `publish_pending_transmits`) and the background task
        // (`wake_after_outbound_drain`, modelling its `outbound.recv()` drain)
        // use in production. In both arms the transmit ends up in the channel:
        // it is never stranded in the pending queue with the flag missed.
        let destination: SocketAddr = "127.0.0.1:9".parse().expect("destination");
        let make = |byte: u8| Transmit {
            destination,
            data: vec![byte],
        };

        // Arm 1: the drain lands after the first Full but before the recheck,
        // so the published recheck send observes the freed slot.
        {
            let wake = Wake::new();
            let (sender, mut receiver) = mpsc::channel::<Transmit>(1);
            sender.try_send(make(0)).expect("fill outbound channel");
            let transmit = match try_send_once(&sender, make(1)) {
                TrySendOutcome::Full(transmit) => transmit,
                TrySendOutcome::Sent | TrySendOutcome::Closed => {
                    panic!("first attempt must be Full on a filled channel")
                }
            };
            // Pump publishes pending (SeqCst) before rechecking.
            publish_pending_transmits(&wake);
            // Background task drains the outbound channel between the
            // publish and the recheck attempt.
            let dummy = receiver.try_recv().expect("dummy transmit");
            assert_eq!(dummy.data, vec![0]);
            match try_send_once(&sender, transmit) {
                TrySendOutcome::Sent => {}
                TrySendOutcome::Full(_) | TrySendOutcome::Closed => {
                    panic!("recheck must send into the slot freed after the first Full")
                }
            }
            let sent = receiver
                .try_recv()
                .expect("rechecked transmit must not be stranded");
            assert_eq!(sent.data, vec![1]);
        }

        // Arm 2: the recheck also fails (drain has not landed yet), the
        // transmit parks, and the later drain's SeqCst swap observes the
        // publish, so the isolate is woken to retry it.
        {
            let wake = Wake::new();
            let (sender, mut receiver) = mpsc::channel::<Transmit>(1);
            sender.try_send(make(0)).expect("fill outbound channel");
            let transmit = match try_send_once(&sender, make(2)) {
                TrySendOutcome::Full(transmit) => transmit,
                TrySendOutcome::Sent | TrySendOutcome::Closed => {
                    panic!("first attempt must be Full on a filled channel")
                }
            };
            publish_pending_transmits(&wake);
            let parked = match try_send_once(&sender, transmit) {
                TrySendOutcome::Full(transmit) => transmit,
                TrySendOutcome::Sent | TrySendOutcome::Closed => {
                    panic!("recheck must be Full while the channel is still filled")
                }
            };
            assert!(
                wake.pending_transmits.load(Ordering::SeqCst),
                "publish must be visible before the transmit parks"
            );
            // Background task drains after the recheck.
            let dummy = receiver.try_recv().expect("dummy transmit");
            assert_eq!(dummy.data, vec![0]);
            assert!(
                wake_after_outbound_drain(&wake),
                "post-drain SeqCst swap must observe the publish and wake the isolate"
            );
            assert!(
                !wake_after_outbound_drain(&wake),
                "swap must claim the pending flag exactly once"
            );
            // The woken isolate retries the parked transmit into the freed slot.
            match try_send_once(&sender, parked) {
                TrySendOutcome::Sent => {}
                TrySendOutcome::Full(_) | TrySendOutcome::Closed => {
                    panic!("retry after the wake must send into the freed slot")
                }
            }
            let sent = receiver
                .try_recv()
                .expect("parked transmit must be retried after the wake, not stranded");
            assert_eq!(sent.data, vec![2]);
        }
    }

    #[test]
    fn parked_read_observes_stop_during_wake_pump() {
        let mut pair = linked_pair();
        handshake_pair(&mut pair, true);
        let stream = pair
            .state
            .engine
            .open_stream(pair.session, true, pair.now)
            .expect("open bidi");
        pair.state
            .engine
            .write_stream(pair.session, stream, b"hello")
            .expect("write");
        let started = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(1));
            pair.now = Instant::now();
            exchange_pair(&mut pair);
            let mut opened = false;
            while let Some(event) = pair.peer.take_event(pair.peer_ep) {
                if matches!(event, EngineEvent::StreamOpened { stream: id, .. } if id == stream) {
                    opened = true;
                }
            }
            while pair.state.engine.take_event(pair.endpoint).is_some() {}
            if opened {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "server did not observe the client stream"
            );
        }

        let _enter = pair._runtime.enter();
        let std_socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind");
        std_socket.set_nonblocking(true).expect("nonblocking");
        let socket = Arc::new(tokio::net::UdpSocket::from_std(std_socket).expect("tokio socket"));
        start_driver(&mut pair.state, pair.endpoint, socket).expect("driver");

        let endpoint = pair.endpoint;
        let session = pair.session;
        let peer_session = pair.peer_session;
        let mut peer = pair.peer;
        let peer_ep = pair.peer_ep;
        let mut now = pair.now;
        let op_state = Rc::new(RefCell::new(OpState::new(None)));
        op_state.borrow_mut().put(pair.state);

        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        let mut read = std::pin::pin!(read_stream_op(
            Rc::clone(&op_state),
            session,
            stream as f64,
            1024
        ));
        assert!(
            read.as_mut().poll(&mut cx).is_pending(),
            "read must park before STOP_SENDING"
        );

        peer.stop_stream(peer_session, stream, 7, now)
            .expect("server STOP_SENDING");
        // NQUIC-13: STOP_SENDING closes only our send half. The parked
        // read must stay parked (not settle as Stopped) while the receive
        // half remains open inside Quinn's flow-controlled window.
        let started = Instant::now();
        let mut stop_applied = false;
        while started.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(1));
            now = Instant::now();
            let out = peer.poll(peer_ep, now).expect("server poll");
            peer.note_transmits(peer_ep, &out);
            {
                let op = op_state.borrow();
                let quic = op.borrow::<NodeQuicState>();
                let wake = &quic.drivers.get(&endpoint).expect("driver").wake;
                for transmit in &out {
                    enqueue_incoming(
                        wake,
                        &transmit.data,
                        "127.0.0.1:4433".parse().expect("server addr"),
                    );
                }
                wake.notify_waiters();
            }
            match read.as_mut().poll(&mut cx) {
                std::task::Poll::Pending => {
                    // Give the wake pump a few turns to apply the stop;
                    // the read must remain parked throughout.
                    if started.elapsed() > Duration::from_millis(50) {
                        stop_applied = true;
                        break;
                    }
                }
                std::task::Poll::Ready(Ok(dto)) => {
                    panic!(
                        "parked read must stay parked after STOP_SENDING, got data={:?} fin={} stopped={:?}",
                        dto.data.is_some(),
                        dto.fin,
                        dto.stopped
                    );
                }
                std::task::Poll::Ready(Err(error)) => {
                    panic!("parked read must stay parked after STOP_SENDING, not {error:?}");
                }
            }
        }
        assert!(
            stop_applied,
            "STOP_SENDING was not applied during the wake pump"
        );

        // Peer data sent AFTER STOP_SENDING resolves the parked read with
        // the data (not a stop), and the peer FIN then finishes cleanly.
        peer.write_stream(peer_session, stream, b"after-stop")
            .expect("server write after stop");
        peer.end_stream(peer_session, stream, now)
            .expect("server end after stop");
        let started = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(1));
            now = Instant::now();
            let out = peer.poll(peer_ep, now).expect("server poll");
            peer.note_transmits(peer_ep, &out);
            {
                let op = op_state.borrow();
                let quic = op.borrow::<NodeQuicState>();
                let wake = &quic.drivers.get(&endpoint).expect("driver").wake;
                for transmit in &out {
                    enqueue_incoming(
                        wake,
                        &transmit.data,
                        "127.0.0.1:4433".parse().expect("server addr"),
                    );
                }
                wake.notify_waiters();
            }
            match read.as_mut().poll(&mut cx) {
                std::task::Poll::Ready(Ok(dto)) => {
                    assert_eq!(dto.stopped, None, "data after STOP_SENDING is not a stop");
                    assert!(!dto.fin, "data chunk must not be reported as FIN");
                    // Chunk content itself is asserted by the engine-level
                    // NQUIC-13 test; here the parked read must resolve with
                    // a data chunk (not a stop) after STOP_SENDING.
                    assert!(
                        dto.data.is_some(),
                        "parked read must resolve with data after STOP_SENDING"
                    );
                    break;
                }
                std::task::Poll::Ready(Err(error)) => {
                    panic!("parked read must resolve with data after STOP_SENDING, not {error:?}");
                }
                std::task::Poll::Pending => {
                    assert!(
                        started.elapsed() < Duration::from_secs(2),
                        "data after STOP_SENDING was not delivered to the parked read"
                    );
                }
            }
        }

        // A follow-up read observes the peer FIN cleanly.
        let mut fin_read = std::pin::pin!(read_stream_op(
            Rc::clone(&op_state),
            session,
            stream as f64,
            1024
        ));
        let started = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(1));
            now = Instant::now();
            let out = peer.poll(peer_ep, now).expect("server poll");
            peer.note_transmits(peer_ep, &out);
            {
                let op = op_state.borrow();
                let quic = op.borrow::<NodeQuicState>();
                let wake = &quic.drivers.get(&endpoint).expect("driver").wake;
                for transmit in &out {
                    enqueue_incoming(
                        wake,
                        &transmit.data,
                        "127.0.0.1:4433".parse().expect("server addr"),
                    );
                }
                wake.notify_waiters();
            }
            match fin_read.as_mut().poll(&mut cx) {
                std::task::Poll::Ready(Ok(dto)) => {
                    assert!(dto.fin, "peer FIN after STOP_SENDING must finish cleanly");
                    assert_eq!(dto.stopped, None);
                    return;
                }
                std::task::Poll::Ready(Err(error)) => {
                    panic!("FIN read must succeed after STOP_SENDING, not {error:?}");
                }
                std::task::Poll::Pending => {
                    assert!(
                        started.elapsed() < Duration::from_secs(2),
                        "peer FIN was not delivered after STOP_SENDING"
                    );
                }
            }
        }
    }
}
