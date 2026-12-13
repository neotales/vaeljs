//! V8 driver for the shared sans-I/O `node:quic` engine.
//!
//! The shared engine lives in [`vaeljs_node_core::quic`]. This module owns one
//! Tokio UDP socket and one background receive/timer task per endpoint. All
//! engine mutation happens on the isolate thread inside ops; the background
//! task only receives datagrams and wakes the isolate at the next QUIC timer
//! deadline. No data is dropped: writes are bounded and rejected explicitly
//! when the engine's backlog is full.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use deno_core::{JsBuffer, OpState, op2};
use tokio::net::UdpSocket;
use tokio::sync::Notify;
use vaeljs_node_core::buffer::{Encoding, encode as encode_buffer};
use vaeljs_node_core::quic::{
    Engine, Options, QuicError, ReadResult, Transmit, client_config as quic_client_config,
    server_config as quic_server_config,
};

use crate::node_compat::NodeOpError;

const RECV_CAPACITY: usize = 65_536;
const MAX_PENDING_DATAGRAMS: usize = 4096;
const MAX_PENDING_TRANSMITS: usize = 4096;

#[derive(Default)]
struct Wake {
    notified: Arc<Notify>,
    task: Arc<Notify>,
    incoming: Mutex<VecDeque<(Vec<u8>, SocketAddr)>>,
    deadline: Mutex<Option<Instant>>,
}

struct EndpointDriver {
    socket: Arc<UdpSocket>,
    wake: Arc<Wake>,
    task: tokio::task::JoinHandle<()>,
    pending_out: VecDeque<Transmit>,
}

/// Isolate-scoped QUIC state.
#[derive(Default)]
pub(crate) struct NodeQuicState {
    engine: Engine,
    drivers: HashMap<u32, EndpointDriver>,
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
            driver.wake.notified.notify_one();
        }
    }

    fn notify_session(&self, session: u32) {
        if let Some(endpoint) = self.engine.endpoint_for_session(session) {
            self.notify(endpoint);
        }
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

async fn resolve_bind(address: &str) -> Result<SocketAddr, NodeOpError> {
    let mut addrs = tokio::net::lookup_host(address).await.map_err(|_| {
        NodeOpError::new(
            "Error",
            Some("ERR_INVALID_ARG_VALUE"),
            "Invalid QUIC bind address",
        )
    })?;
    addrs.next().ok_or_else(|| {
        NodeOpError::new(
            "Error",
            Some("ERR_INVALID_ARG_VALUE"),
            "QUIC bind address did not resolve",
        )
    })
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
    let wake = Arc::new(Wake::default());
    let thread_wake = Arc::clone(&wake);
    let thread_socket = Arc::clone(&socket);
    let task = tokio::spawn(async move {
        drive(thread_socket, thread_wake).await;
    });
    state.drivers.insert(
        endpoint,
        EndpointDriver {
            socket,
            wake,
            task,
            pending_out: VecDeque::new(),
        },
    );
    Ok(())
}

async fn drive(socket: Arc<UdpSocket>, wake: Arc<Wake>) {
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
            result = socket.recv_from(&mut buffer) => {
                match result {
                    Ok((size, from)) => {
                        let mut incoming = wake.incoming.lock().unwrap_or_else(|err| err.into_inner());
                        if incoming.len() < MAX_PENDING_DATAGRAMS {
                            incoming.push_back((buffer[..size].to_vec(), from));
                        }
                        drop(incoming);
                        wake.notified.notify_one();
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
            }
            () = timer => {
                wake.notified.notify_one();
            }
        }
    }
}

fn flush_transmits(driver: &mut EndpointDriver) {
    let mut remaining = VecDeque::new();
    while let Some(transmit) = driver.pending_out.pop_front() {
        match driver
            .socket
            .try_send_to(&transmit.data, transmit.destination)
        {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                remaining.push_back(transmit);
            }
            Err(_) => {}
        }
        if remaining.len() >= MAX_PENDING_TRANSMITS {
            break;
        }
    }
    driver.pending_out = remaining;
}

fn pump(state: &mut NodeQuicState, endpoint: u32, now: Instant) -> Result<(), NodeOpError> {
    let NodeQuicState { engine, drivers } = state;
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
    for (data, from) in datagrams {
        match engine.handle_datagram(endpoint, data, from, now) {
            Ok(replies) => driver.pending_out.extend(replies),
            Err(error) => return Err(quic_error(error)),
        }
    }
    match engine.poll(endpoint, now) {
        Ok(transmits) => {
            engine.note_transmits(endpoint, &transmits);
            driver.pending_out.extend(transmits);
        }
        Err(error) => return Err(quic_error(error)),
    }
    flush_transmits(driver);
    *driver
        .wake
        .deadline
        .lock()
        .unwrap_or_else(|err| err.into_inner()) = engine.next_timeout(endpoint, now);
    driver.wake.task.notify_one();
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
    let endpoint = quic
        .engine
        .add_endpoint(Some(server), None, None)
        .map_err(quic_error)?;
    start_driver(quic, endpoint, socket)?;
    pump(quic, endpoint, Instant::now())?;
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
    let options = parse_options(&source)?;
    let (client, servername) = quic_client_config(&options).map_err(quic_error)?;
    let (socket, local) = bind_socket(&options, "0.0.0.0:0").await?;
    let remote = resolve_bind(&address).await?;
    let now = Instant::now();
    let mut state = state.borrow_mut();
    let quic = state.borrow_mut::<NodeQuicState>();
    let endpoint = quic
        .engine
        .add_endpoint(None, Some(client), Some(servername.clone()))
        .map_err(quic_error)?;
    start_driver(quic, endpoint, socket)?;
    let session = quic
        .engine
        .connect(endpoint, remote, now)
        .map_err(quic_error)?;
    quic.engine
        .arm_handshake_timeout(session, options.handshake_timeout(), now);
    pump(quic, endpoint, now)?;
    Ok(format!(
        "{{\"endpoint\":{endpoint},\"session\":{session},\"address\":\"{}\",\"remote\":\"{}\",\"servername\":{},\"connected\":false}}",
        local.ip(),
        remote,
        serde_json::to_string(&servername).unwrap_or_else(|_| "\"localhost\"".to_owned())
    ))
}

/// Starts a session on an existing endpoint.
#[op2]
#[string]
pub(crate) fn op_node_quic_connect_on(
    state: &mut OpState,
    endpoint: u32,
    #[string] address: String,
    #[string] source: String,
) -> Result<String, NodeOpError> {
    let options = parse_options(&source)?;
    let now = Instant::now();
    let remote = std::net::ToSocketAddrs::to_socket_addrs(&address)
        .map_err(|_| {
            NodeOpError::new(
                "Error",
                Some("ERR_INVALID_ARG_VALUE"),
                "Invalid QUIC remote address",
            )
        })?
        .next()
        .ok_or_else(|| {
            NodeOpError::new(
                "Error",
                Some("ERR_INVALID_ARG_VALUE"),
                "QUIC remote address did not resolve",
            )
        })?;
    let quic = state.borrow_mut::<NodeQuicState>();
    let session = quic
        .engine
        .connect(endpoint, remote, now)
        .map_err(quic_error)?;
    quic.engine
        .arm_handshake_timeout(session, options.handshake_timeout(), now);
    quic.notify(endpoint);
    Ok(format!(
        "{{\"endpoint\":{endpoint},\"session\":{session},\"remote\":\"{}\",\"connected\":false}}",
        remote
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
        let notified = {
            let mut op_state = state.borrow_mut();
            let quic = op_state.borrow_mut::<NodeQuicState>();
            if !quic.engine.has_endpoint(endpoint) {
                return Ok("null".to_owned());
            }
            pump(quic, endpoint, Instant::now())?;
            if let Some(event) = quic.engine.take_event(endpoint) {
                return Ok(event.to_json());
            }
            let Some(driver) = quic.drivers.get(&endpoint) else {
                return Ok("null".to_owned());
            };
            Arc::clone(&driver.wake.notified)
        };
        notified.notified().await;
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

/// Reads one stream chunk, parking until data, FIN, a reset, or close.
#[op2]
#[string]
pub(crate) async fn op_node_quic_read(
    state: Rc<RefCell<OpState>>,
    session: u32,
    stream: f64,
    max: u32,
) -> Result<String, NodeOpError> {
    loop {
        let notified = {
            let mut op_state = state.borrow_mut();
            let quic = op_state.borrow_mut::<NodeQuicState>();
            let Some(endpoint) = quic.engine.endpoint_for_session(session) else {
                return Err(NodeOpError::new(
                    "Error",
                    Some("ERR_QUIC_CLOSED"),
                    "QUIC session is closed",
                ));
            };
            pump(quic, endpoint, Instant::now())?;
            match quic
                .engine
                .read_stream(session, stream as u64, max as usize)
                .map_err(quic_error)?
            {
                ReadResult::Data(bytes) => {
                    return Ok(format!(
                        "{{\"data\":\"{}\",\"fin\":false}}",
                        encode_buffer(&bytes, Encoding::Base64)
                    ));
                }
                ReadResult::Finished => return Ok("{\"fin\":true}".to_owned()),
                ReadResult::Reset(code) => return Ok(format!("{{\"reset\":{code}}}")),
                ReadResult::Blocked => {}
            }
            let Some(driver) = quic.drivers.get(&endpoint) else {
                return Err(NodeOpError::new(
                    "Error",
                    Some("ERR_QUIC_CLOSED"),
                    "QUIC session is closed",
                ));
            };
            Arc::clone(&driver.wake.notified)
        };
        notified.notified().await;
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
    quic.engine
        .close_session(session, code as u64, &reason, Instant::now())
        .map_err(quic_error)?;
    quic.notify_session(session);
    Ok("null".to_owned())
}

/// Destroys a session immediately.
#[op2(fast)]
pub(crate) fn op_node_quic_session_destroy(state: &mut OpState, session: u32) {
    let quic = state.borrow_mut::<NodeQuicState>();
    let endpoint = quic.engine.endpoint_for_session(session);
    quic.engine.destroy_session(session);
    if let Some(endpoint) = endpoint {
        quic.notify(endpoint);
    }
}

/// Closes an endpoint and its sessions.
#[op2]
#[string]
pub(crate) fn op_node_quic_endpoint_close(
    state: &mut OpState,
    endpoint: u32,
) -> Result<String, NodeOpError> {
    let now = Instant::now();
    let quic = state.borrow_mut::<NodeQuicState>();
    quic.engine
        .close_endpoint(endpoint, 0, "endpoint closed", now);
    pump(quic, endpoint, now)?;
    if let Some(driver) = quic.drivers.remove(&endpoint) {
        driver.task.abort();
        driver.wake.notified.notify_waiters();
        driver.wake.notified.notify_one();
    }
    quic.engine.remove_endpoint(endpoint);
    Ok("null".to_owned())
}

/// Destroys an endpoint immediately.
#[op2(fast)]
pub(crate) fn op_node_quic_endpoint_destroy(state: &mut OpState, endpoint: u32) {
    let quic = state.borrow_mut::<NodeQuicState>();
    if let Some(driver) = quic.drivers.remove(&endpoint) {
        driver.task.abort();
        driver.wake.notified.notify_waiters();
        driver.wake.notified.notify_one();
    }
    quic.engine.remove_endpoint(endpoint);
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
