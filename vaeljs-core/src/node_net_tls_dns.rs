//! Tokio-backed `node:net`, `node:tls`, `node:dns`, and `node:tty` ops for V8.
//!
//! Enforces bounded socket/server tables, bounded read/write chunks, timeouts,
//! `SharedArrayBuffer` rejection, and fail-closed TLS verification via `rustls`
//! (`ring` provider + `webpki-roots` by default).

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use deno_core::OpState;
use deno_core::ToV8;
use deno_core::op2;
use deno_core::v8;
use deno_error::{AdditionalProperties, JsErrorClass, PropertyValue};
use rustls::DigitallySignedStruct;
use rustls::SignatureScheme;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};
use vaeljs_node_core::net::{
    DnsRecordData, DnsRecordType, build_dns_query, ip_in_range, ip_in_subnet, is_ip,
    parse_dns_response_checked,
};
use vaeljs_node_core::tty::isatty;

const MAX_OPEN_SOCKETS: usize = 512;
const MAX_OPEN_SERVERS: usize = 64;
const MAX_OPEN_TLS_SOCKETS: usize = 512;
const MAX_OPEN_TLS_SERVERS: usize = 64;
const MAX_READ_CHUNK: usize = 64 * 1024;
const MAX_WRITE_CHUNK: usize = 16 * 1024 * 1024;
const MAX_DNS_PACKET_BYTES: usize = 4096;
const DNS_TIMEOUT: Duration = Duration::from_secs(5);
const DNS_LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(not(windows))]
const MAX_RESOLV_CONF_BYTES: usize = 16 * 1024;
const MAX_PEM_INPUT_BYTES: usize = 1024 * 1024;
const MAX_PEM_CERTS: usize = 128;

// ---------------------------------------------------------------------------
// Unified Stream Abstraction & Per-Isolate State
// ---------------------------------------------------------------------------

enum NetReadHalf {
    Tcp(OwnedReadHalf),
    #[cfg(unix)]
    Unix(ReadHalf<UnixStream>),
}

enum NetWriteHalf {
    Tcp(OwnedWriteHalf),
    #[cfg(unix)]
    Unix(WriteHalf<UnixStream>),
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SocketAddressInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    local_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_family: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_family: Option<&'static str>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ServerAddressInfo {
    address: String,
    family: &'static str,
    port: u16,
}

impl From<SocketAddr> for ServerAddressInfo {
    fn from(addr: SocketAddr) -> Self {
        Self {
            address: addr.ip().to_string(),
            family: if addr.is_ipv4() { "IPv4" } else { "IPv6" },
            port: addr.port(),
        }
    }
}

#[derive(Clone)]
struct NetSocketEntry {
    reader: Arc<AsyncMutex<Option<NetReadHalf>>>,
    writer: Arc<AsyncMutex<Option<NetWriteHalf>>>,
    tcp_ctrl: Option<Arc<StdMutex<TcpSocketCtrl>>>,
    addr: SocketAddressInfo,
    cancel: watch::Sender<bool>,
}

struct TcpSocketCtrl {
    nodelay: bool,
    nodelay_pending: bool,
    keepalive: bool,
    keepalive_delay_ms: u64,
}

#[derive(Clone)]
enum ListenerKind {
    Tcp(Arc<AsyncMutex<TcpListener>>),
    #[cfg(unix)]
    Unix(Arc<AsyncMutex<UnixListener>>),
}

#[derive(Clone)]
struct NetServerEntry {
    listener: ListenerKind,
    tcp_addr: Option<ServerAddressInfo>,
    #[cfg(unix)]
    unix_path: Option<String>,
    cancel: watch::Sender<bool>,
}

#[derive(Clone)]
struct TlsSocketEntry {
    reader: Arc<AsyncMutex<Option<ReadHalf<TlsStream<TcpStream>>>>>,
    writer: Arc<AsyncMutex<Option<WriteHalf<TlsStream<TcpStream>>>>>,
    addr: SocketAddressInfo,
    alpn: Option<String>,
    protocol: Option<String>,
    peer_cert_der: Option<Vec<u8>>,
    cancel: watch::Sender<bool>,
    _fallback_admission: Option<Arc<OwnedSemaphorePermit>>,
}

enum TlsAcceptEvent {
    Stream(u32),
    Error(NetOpError),
}

#[derive(Clone)]
struct TlsServerEntry {
    accepted_rx: Arc<AsyncMutex<mpsc::Receiver<TlsAcceptEvent>>>,
    addr: ServerAddressInfo,
    cancel: watch::Sender<bool>,
}

#[derive(Default)]
struct NetInner {
    next_id: AtomicU32,
    sockets: StdMutex<HashMap<u32, NetSocketEntry>>,
    servers: StdMutex<HashMap<u32, NetServerEntry>>,
    tls_sockets: StdMutex<HashMap<u32, TlsSocketEntry>>,
    tls_servers: StdMutex<HashMap<u32, TlsServerEntry>>,
}

impl NetInner {
    fn alloc_id(&self) -> u32 {
        loop {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if id != 0 {
                return id;
            }
        }
    }

    fn close_all(&self) {
        if let Ok(mut map) = self.sockets.lock() {
            for (_, entry) in map.drain() {
                let _ = entry.cancel.send(true);
            }
        }
        if let Ok(mut map) = self.servers.lock() {
            for (_, entry) in map.drain() {
                let _ = entry.cancel.send(true);
            }
        }
        if let Ok(mut map) = self.tls_sockets.lock() {
            for (_, entry) in map.drain() {
                let _ = entry.cancel.send(true);
            }
        }
        if let Ok(mut map) = self.tls_servers.lock() {
            for (_, entry) in map.drain() {
                let _ = entry.cancel.send(true);
            }
        }
    }
}

/// Per-isolate network/TLS/DNS state stored in `OpState`.
#[derive(Clone, Default)]
pub(crate) struct NodeNetState {
    inner: Arc<NetInner>,
}

impl Drop for NodeNetState {
    fn drop(&mut self) {
        if Arc::strong_count(&self.inner) <= 1 {
            self.inner.close_all();
        }
    }
}

fn net_state(state: &Rc<RefCell<OpState>>) -> Arc<NetInner> {
    state.borrow().borrow::<NodeNetState>().inner.clone()
}

#[derive(Debug)]
pub(crate) struct NetOpError {
    class: &'static str,
    code: &'static str,
    message: String,
}

impl NetOpError {
    fn new(class: &'static str, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            code,
            message: message.into(),
        }
    }

    /// Stable Node-style error code, reused by callers that wrap TLS setup.
    #[cfg(feature = "node-http2")]
    pub(crate) fn code(&self) -> &'static str {
        self.code
    }

    /// Human-readable message, preserved when wrapping TLS setup failures.
    #[cfg(feature = "node-http2")]
    pub(crate) fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for NetOpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for NetOpError {}

impl JsErrorClass for NetOpError {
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

pub(crate) fn node_err(code: &'static str, message: impl Into<String>) -> NetOpError {
    let class = match code {
        "ERR_INVALID_ARG_VALUE" | "ERR_INVALID_IP_ADDRESS" => "TypeError",
        "ERR_OUT_OF_RANGE" | "ERR_SOCKET_BAD_PORT" => "RangeError",
        _ => "Error",
    };
    NetOpError::new(class, code, message)
}

fn io_err(context: &str, err: &io::Error) -> NetOpError {
    let code = match err.kind() {
        io::ErrorKind::ConnectionRefused => "ECONNREFUSED",
        io::ErrorKind::ConnectionReset => "ECONNRESET",
        io::ErrorKind::ConnectionAborted => "ECONNABORTED",
        io::ErrorKind::NotFound => "ENOENT",
        io::ErrorKind::AddrInUse => "EADDRINUSE",
        io::ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
        io::ErrorKind::PermissionDenied => "EACCES",
        io::ErrorKind::TimedOut => "ETIMEDOUT",
        io::ErrorKind::BrokenPipe => "EPIPE",
        _ => "EIO",
    };
    NetOpError::new("Error", code, format!("{context} ({code})"))
}

fn family_name(addr: &SocketAddr) -> &'static str {
    if addr.is_ipv4() { "IPv4" } else { "IPv6" }
}

fn tcp_socket_addr_info(stream: &TcpStream) -> SocketAddressInfo {
    let local = stream.local_addr().ok();
    let peer = stream.peer_addr().ok();
    SocketAddressInfo {
        local_address: local.map(|a| a.ip().to_string()),
        local_port: local.map(|a| a.port()),
        local_family: local.as_ref().map(family_name),
        remote_address: peer.map(|a| a.ip().to_string()),
        remote_port: peer.map(|a| a.port()),
        remote_family: peer.as_ref().map(family_name),
    }
}

// ---------------------------------------------------------------------------
// Safe V8 Byte Helpers (rejecting SharedArrayBuffer & ResizableArrayBuffer)
// ---------------------------------------------------------------------------

enum ReadBytesOutcome {
    Chunk(Vec<u8>),
    Eof,
}

impl<'a> ToV8<'a> for ReadBytesOutcome {
    type Error = NetOpError;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'a, 'i>,
    ) -> Result<v8::Local<'a, v8::Value>, Self::Error> {
        match self {
            Self::Eof => Ok(v8::null(scope).into()),
            Self::Chunk(bytes) => {
                let len = bytes.len();
                if len == 0 {
                    let buf = v8::ArrayBuffer::new(scope, 0);
                    let view = v8::Uint8Array::new(scope, buf, 0, 0)
                        .ok_or_else(|| node_err("EIO", "failed to create Uint8Array"))?;
                    return Ok(view.into());
                }
                let store = v8::ArrayBuffer::new_backing_store_from_bytes(bytes.into_boxed_slice());
                let store = store.make_shared();
                let buf = v8::ArrayBuffer::with_backing_store(scope, &store);
                let view = v8::Uint8Array::new(scope, buf, 0, len)
                    .ok_or_else(|| node_err("EIO", "failed to create Uint8Array"))?;
                Ok(view.into())
            }
        }
    }
}

async fn read_with_cancel<R: AsyncRead + Unpin>(
    reader: &mut R,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<ReadBytesOutcome, NetOpError> {
    let mut buf = vec![0u8; MAX_READ_CHUNK];
    loop {
        if *cancel_rx.borrow() {
            return Ok(ReadBytesOutcome::Eof);
        }
        tokio::select! {
            biased;
            _ = cancel_rx.changed() => {
                return Ok(ReadBytesOutcome::Eof);
            }
            res = reader.read(&mut buf) => {
                match res {
                    Ok(0) => return Ok(ReadBytesOutcome::Eof),
                    Ok(n) => {
                        buf.truncate(n);
                        return Ok(ReadBytesOutcome::Chunk(buf));
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(io_err("socket read failed", &e)),
                }
            }
        }
    }
}

async fn write_all_stream<W: AsyncWrite + Unpin>(
    writer: &mut W,
    data: &[u8],
) -> Result<u32, NetOpError> {
    writer
        .write_all(data)
        .await
        .map_err(|e| io_err("socket write failed", &e))?;
    writer
        .flush()
        .await
        .map_err(|e| io_err("socket flush failed", &e))?;
    u32::try_from(data.len()).map_err(|_| node_err("ERR_OUT_OF_RANGE", "write length exceeds u32"))
}

// ---------------------------------------------------------------------------
// TTY & IP Classification Ops
// ---------------------------------------------------------------------------

#[op2(fast)]
pub(crate) fn op_node_tty_isatty(state: &mut OpState, fd: i32) -> bool {
    if let Some(sinks) = state.try_borrow::<crate::host_bridge::HostIoSinks>() {
        match fd {
            1 => return sinks.is_stdout_tty(),
            2 => return sinks.is_stderr_tty(),
            _ => {}
        }
    }
    isatty(fd)
}

#[op2(fast)]
pub(crate) fn op_node_net_is_ip(#[string] input: String) -> u8 {
    is_ip(&input)
}

#[op2(fast)]
pub(crate) fn op_node_net_ip_in_subnet(
    #[string] ip_str: String,
    #[string] net_str: String,
    prefix: u8,
) -> Result<bool, NetOpError> {
    let ip: IpAddr = ip_str
        .parse()
        .map_err(|_| node_err("ERR_INVALID_IP_ADDRESS", "Invalid IP address"))?;
    let net: IpAddr = net_str
        .parse()
        .map_err(|_| node_err("ERR_INVALID_IP_ADDRESS", "Invalid network IP address"))?;
    ip_in_subnet(ip, net, prefix).map_err(|e| node_err("ERR_INVALID_ARG_VALUE", e.to_string()))
}

#[op2(fast)]
pub(crate) fn op_node_net_ip_in_range(
    #[string] ip_str: String,
    #[string] start_str: String,
    #[string] end_str: String,
) -> Result<bool, NetOpError> {
    let ip: IpAddr = ip_str
        .parse()
        .map_err(|_| node_err("ERR_INVALID_IP_ADDRESS", "Invalid IP address"))?;
    let start: IpAddr = start_str
        .parse()
        .map_err(|_| node_err("ERR_INVALID_IP_ADDRESS", "Invalid range start IP"))?;
    let end: IpAddr = end_str
        .parse()
        .map_err(|_| node_err("ERR_INVALID_IP_ADDRESS", "Invalid range end IP"))?;
    ip_in_range(ip, start, end).map_err(|e| node_err("ERR_INVALID_ARG_VALUE", e.to_string()))
}

// ---------------------------------------------------------------------------
// `node:net` TCP & Unix Socket Ops
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NetConnectOpts {
    #[serde(default)]
    family: Option<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NetListenOpts {
    #[serde(default)]
    #[allow(dead_code)]
    ipv6_only: Option<bool>,
}

fn insert_tcp_socket(inner: &Arc<NetInner>, stream: TcpStream) -> Result<u32, NetOpError> {
    // Match `node:net`: Nagle's algorithm remains enabled unless requested.
    let _ = stream.set_nodelay(false);
    let addr = tcp_socket_addr_info(&stream);
    let (r, w) = stream.into_split();
    let (cancel, _) = watch::channel(false);
    let id = inner.alloc_id();
    let entry = NetSocketEntry {
        reader: Arc::new(AsyncMutex::new(Some(NetReadHalf::Tcp(r)))),
        writer: Arc::new(AsyncMutex::new(Some(NetWriteHalf::Tcp(w)))),
        tcp_ctrl: Some(Arc::new(StdMutex::new(TcpSocketCtrl {
            nodelay: false,
            nodelay_pending: false,
            keepalive: false,
            keepalive_delay_ms: 0,
        }))),
        addr,
        cancel,
    };
    let mut map = inner
        .sockets
        .lock()
        .map_err(|_| node_err("EIO", "socket table poisoned"))?;
    if map.len() >= MAX_OPEN_SOCKETS {
        return Err(node_err("EMFILE", "maximum open sockets reached"));
    }
    map.insert(id, entry);
    Ok(id)
}

fn apply_pending_nodelay(entry: &NetSocketEntry, stream: &TcpStream) {
    let Some(ctrl) = &entry.tcp_ctrl else { return };
    let Ok(mut ctrl) = ctrl.lock() else { return };
    if !ctrl.nodelay_pending {
        return;
    }
    let _ = stream.set_nodelay(ctrl.nodelay);
    ctrl.nodelay_pending = false;
}

fn set_tcp_socket_nodelay(entry: &NetSocketEntry, nodelay: bool) {
    let Some(ref ctrl) = entry.tcp_ctrl else {
        return;
    };
    let Ok(mut c) = ctrl.lock() else { return };
    c.nodelay = nodelay;
    let mut applied = false;
    if let Ok(guard) = entry.reader.try_lock()
        && let Some(NetReadHalf::Tcp(ref r)) = *guard
    {
        let _ = r.as_ref().set_nodelay(nodelay);
        applied = true;
    }
    if let Ok(guard) = entry.writer.try_lock()
        && let Some(NetWriteHalf::Tcp(ref w)) = *guard
    {
        let _ = w.as_ref().set_nodelay(nodelay);
        applied = true;
    }
    c.nodelay_pending = !applied;
}

fn check_table_cap<T>(
    map: &StdMutex<HashMap<u32, T>>,
    cap: usize,
    msg: &'static str,
) -> Result<(), NetOpError> {
    let guard = map
        .lock()
        .map_err(|_| node_err("EIO", "handle table poisoned"))?;
    if guard.len() >= cap {
        return Err(node_err("EMFILE", msg));
    }
    Ok(())
}

#[op2]
pub(crate) async fn op_node_net_tcp_connect(
    state: Rc<RefCell<OpState>>,
    #[string] host: String,
    port: u16,
    #[serde] opts: Option<NetConnectOpts>,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.sockets,
        MAX_OPEN_SOCKETS,
        "maximum open sockets reached",
    )?;
    if port == 0 {
        return Err(node_err(
            "ERR_SOCKET_BAD_PORT",
            "Port should be > 0 and < 65536",
        ));
    }
    let family = opts.and_then(|o| o.family);
    let addrs: Vec<SocketAddr> = tokio::time::timeout(
        DNS_LOOKUP_TIMEOUT,
        tokio::net::lookup_host((host.as_str(), port)),
    )
    .await
    .map_err(|_| node_err("ETIMEDOUT", "DNS lookup timed out"))?
    .map_err(|e| io_err("getaddrinfo ENOTFOUND", &e))?
    .filter(|a| match family {
        Some(4) => a.is_ipv4(),
        Some(6) => a.is_ipv6(),
        _ => true,
    })
    .collect();
    if addrs.is_empty() {
        return Err(node_err("ENOTFOUND", "getaddrinfo ENOTFOUND"));
    }

    let mut last_err = None;
    for addr in addrs {
        match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => return insert_tcp_socket(&inner, stream),
            Ok(Err(e)) => last_err = Some(io_err("TCP connect failed", &e)),
            Err(_) => last_err = Some(node_err("ETIMEDOUT", "TCP connect timed out")),
        }
    }
    Err(last_err.unwrap_or_else(|| node_err("ECONNREFUSED", "TCP connect failed")))
}

#[cfg(unix)]
#[op2]
pub(crate) async fn op_node_net_unix_connect(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.sockets,
        MAX_OPEN_SOCKETS,
        "maximum open sockets reached",
    )?;
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, UnixStream::connect(&path))
        .await
        .map_err(|_| node_err("ETIMEDOUT", "Unix socket connect timed out"))?
        .map_err(|e| io_err("Unix socket connect failed", &e))?;
    let (r, w) = tokio::io::split(stream);
    let (cancel, _) = watch::channel(false);
    let id = inner.alloc_id();
    let entry = NetSocketEntry {
        reader: Arc::new(AsyncMutex::new(Some(NetReadHalf::Unix(r)))),
        writer: Arc::new(AsyncMutex::new(Some(NetWriteHalf::Unix(w)))),
        tcp_ctrl: None,
        addr: SocketAddressInfo::default(),
        cancel,
    };
    let mut map = inner
        .sockets
        .lock()
        .map_err(|_| node_err("EIO", "socket table poisoned"))?;
    if map.len() >= MAX_OPEN_SOCKETS {
        return Err(node_err("EMFILE", "maximum open sockets reached"));
    }
    map.insert(id, entry);
    Ok(id)
}

#[cfg(not(unix))]
#[op2]
pub(crate) async fn op_node_net_unix_connect(#[string] _path: String) -> Result<u32, NetOpError> {
    Err(node_err(
        "ENOTSUP",
        "Unix domain sockets are not supported on this platform",
    ))
}

#[op2]
pub(crate) async fn op_node_net_socket_read(
    state: Rc<RefCell<OpState>>,
    socket_id: u32,
) -> Result<ReadBytesOutcome, NetOpError> {
    let entry = {
        let inner = net_state(&state);
        let map = inner
            .sockets
            .lock()
            .map_err(|_| node_err("EIO", "socket table poisoned"))?;
        map.get(&socket_id).cloned()
    };
    let Some(entry) = entry else {
        return Ok(ReadBytesOutcome::Eof);
    };
    let mut rx = entry.cancel.subscribe();
    let mut reader_guard = entry.reader.lock().await;
    let Some(ref mut half) = *reader_guard else {
        return Ok(ReadBytesOutcome::Eof);
    };
    match half {
        NetReadHalf::Tcp(r) => {
            apply_pending_nodelay(&entry, r.as_ref());
            read_with_cancel(r, &mut rx).await
        }
        #[cfg(unix)]
        NetReadHalf::Unix(r) => read_with_cancel(r, &mut rx).await,
    }
}

#[op2]
pub(crate) async fn op_node_net_socket_write(
    state: Rc<RefCell<OpState>>,
    socket_id: u32,
    #[buffer(copy)] bytes: Vec<u8>,
) -> Result<u32, NetOpError> {
    if bytes.len() > MAX_WRITE_CHUNK {
        return Err(node_err(
            "ERR_OUT_OF_RANGE",
            "write chunk exceeds 16 MiB limit",
        ));
    }
    let entry = {
        let inner = net_state(&state);
        let map = inner
            .sockets
            .lock()
            .map_err(|_| node_err("EIO", "socket table poisoned"))?;
        map.get(&socket_id).cloned()
    };
    let Some(entry) = entry else {
        return Err(node_err("ERR_STREAM_DESTROYED", "Socket is closed"));
    };
    let mut writer_guard = entry.writer.lock().await;
    let Some(ref mut half) = *writer_guard else {
        return Err(node_err(
            "ERR_STREAM_DESTROYED",
            "Socket write half is closed",
        ));
    };
    match half {
        NetWriteHalf::Tcp(w) => {
            apply_pending_nodelay(&entry, w.as_ref());
            write_all_stream(w, &bytes).await
        }
        #[cfg(unix)]
        NetWriteHalf::Unix(w) => write_all_stream(w, &bytes).await,
    }
}

#[op2]
pub(crate) async fn op_node_net_socket_end(
    state: Rc<RefCell<OpState>>,
    socket_id: u32,
) -> Result<(), NetOpError> {
    let entry = {
        let inner = net_state(&state);
        let map = inner
            .sockets
            .lock()
            .map_err(|_| node_err("EIO", "socket table poisoned"))?;
        map.get(&socket_id).cloned()
    };
    let Some(entry) = entry else {
        return Ok(());
    };
    let mut writer_guard = entry.writer.lock().await;
    if let Some(ref mut half) = *writer_guard {
        match half {
            NetWriteHalf::Tcp(w) => {
                let _ = w.shutdown().await;
            }
            #[cfg(unix)]
            NetWriteHalf::Unix(w) => {
                let _ = w.shutdown().await;
            }
        }
    }
    Ok(())
}

#[op2(fast)]
pub(crate) fn op_node_net_socket_destroy(state: &mut OpState, socket_id: u32) {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    if let Ok(mut map) = inner.sockets.lock()
        && let Some(entry) = map.remove(&socket_id)
    {
        let _ = entry.cancel.send(true);
    }
}

#[op2(fast)]
pub(crate) fn op_node_net_socket_set_nodelay(state: &mut OpState, socket_id: u32, nodelay: bool) {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    let entry = inner
        .sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&socket_id).cloned());
    if let Some(entry) = entry {
        set_tcp_socket_nodelay(&entry, nodelay);
    }
}

#[op2(fast)]
pub(crate) fn op_node_net_socket_set_keepalive(
    state: &mut OpState,
    socket_id: u32,
    enable: bool,
    #[number] delay_ms: u64,
) {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    let entry = inner
        .sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&socket_id).cloned());
    if let Some(entry) = entry
        && let Some(ref ctrl) = entry.tcp_ctrl
        && let Ok(mut c) = ctrl.lock()
    {
        c.keepalive = enable;
        c.keepalive_delay_ms = delay_ms;
    }
}

#[op2]
#[serde]
pub(crate) fn op_node_net_socket_address(
    state: &mut OpState,
    socket_id: u32,
) -> Option<SocketAddressInfo> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    inner
        .sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&socket_id).map(|e| e.addr.clone()))
}

#[op2]
pub(crate) async fn op_node_net_tcp_listen(
    state: Rc<RefCell<OpState>>,
    #[string] host: String,
    port: u16,
    _backlog: u32,
    #[serde] _opts: Option<NetListenOpts>,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.servers,
        MAX_OPEN_SERVERS,
        "maximum open servers reached",
    )?;
    let listener = TcpListener::bind((host.as_str(), port))
        .await
        .map_err(|e| io_err("TCP listen failed", &e))?;
    let local = listener
        .local_addr()
        .map_err(|e| io_err("local_addr failed", &e))?;
    let (cancel, _) = watch::channel(false);
    let id = inner.alloc_id();
    let entry = NetServerEntry {
        listener: ListenerKind::Tcp(Arc::new(AsyncMutex::new(listener))),
        tcp_addr: Some(ServerAddressInfo {
            address: local.ip().to_string(),
            family: family_name(&local),
            port: local.port(),
        }),
        #[cfg(unix)]
        unix_path: None,
        cancel,
    };
    let mut map = inner
        .servers
        .lock()
        .map_err(|_| node_err("EIO", "server table poisoned"))?;
    if map.len() >= MAX_OPEN_SERVERS {
        return Err(node_err("EMFILE", "maximum open servers reached"));
    }
    map.insert(id, entry);
    Ok(id)
}

#[cfg(unix)]
#[op2]
pub(crate) async fn op_node_net_unix_listen(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
    _backlog: u32,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.servers,
        MAX_OPEN_SERVERS,
        "maximum open servers reached",
    )?;
    let listener = UnixListener::bind(&path).map_err(|e| io_err("Unix listen failed", &e))?;
    let (cancel, _) = watch::channel(false);
    let id = inner.alloc_id();
    let entry = NetServerEntry {
        listener: ListenerKind::Unix(Arc::new(AsyncMutex::new(listener))),
        tcp_addr: None,
        unix_path: Some(path),
        cancel,
    };
    let mut map = inner
        .servers
        .lock()
        .map_err(|_| node_err("EIO", "server table poisoned"))?;
    if map.len() >= MAX_OPEN_SERVERS {
        return Err(node_err("EMFILE", "maximum open servers reached"));
    }
    map.insert(id, entry);
    Ok(id)
}

#[cfg(not(unix))]
#[op2]
pub(crate) async fn op_node_net_unix_listen(
    #[string] _path: String,
    _backlog: u32,
) -> Result<u32, NetOpError> {
    Err(node_err(
        "ENOTSUP",
        "Unix domain sockets are not supported on this platform",
    ))
}

#[op2]
pub(crate) async fn op_node_net_server_accept(
    state: Rc<RefCell<OpState>>,
    server_id: u32,
) -> Result<Option<u32>, NetOpError> {
    let inner = net_state(&state);
    let entry = {
        let map = inner
            .servers
            .lock()
            .map_err(|_| node_err("EIO", "server table poisoned"))?;
        map.get(&server_id).cloned()
    };
    let Some(entry) = entry else {
        return Ok(None);
    };
    let mut rx = entry.cancel.subscribe();
    match entry.listener {
        ListenerKind::Tcp(listener) => {
            let guard = listener.lock().await;
            if *rx.borrow() {
                return Ok(None);
            }
            tokio::select! {
                biased;
                _ = rx.changed() => Ok(None),
                res = guard.accept() => {
                    let (stream, _) = res.map_err(|e| io_err("TCP accept failed", &e))?;
                    let sock_id = insert_tcp_socket(&inner, stream)?;
                    Ok(Some(sock_id))
                }
            }
        }
        #[cfg(unix)]
        ListenerKind::Unix(listener) => {
            let guard = listener.lock().await;
            if *rx.borrow() {
                return Ok(None);
            }
            tokio::select! {
                biased;
                _ = rx.changed() => Ok(None),
                res = guard.accept() => {
                    let (stream, _) = res.map_err(|e| io_err("Unix accept failed", &e))?;
                    let (r, w) = tokio::io::split(stream);
                    let (cancel, _) = watch::channel(false);
                    let sock_id = inner.alloc_id();
                    let sock_entry = NetSocketEntry {
                        reader: Arc::new(AsyncMutex::new(Some(NetReadHalf::Unix(r)))),
                        writer: Arc::new(AsyncMutex::new(Some(NetWriteHalf::Unix(w)))),
                        tcp_ctrl: None,
                        addr: SocketAddressInfo::default(),
                        cancel,
                    };
                    let mut map = inner
                        .sockets
                        .lock()
                        .map_err(|_| node_err("EIO", "socket table poisoned"))?;
                    if map.len() >= MAX_OPEN_SOCKETS {
                        return Err(node_err("EMFILE", "maximum open sockets reached"));
                    }
                    map.insert(sock_id, sock_entry);
                    Ok(Some(sock_id))
                }
            }
        }
    }
}

#[op2(fast)]
pub(crate) fn op_node_net_server_close(state: &mut OpState, server_id: u32) {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    if let Ok(mut map) = inner.servers.lock()
        && let Some(entry) = map.remove(&server_id)
    {
        let _ = entry.cancel.send(true);
    }
}

#[op2]
#[serde]
pub(crate) fn op_node_net_server_address(
    state: &mut OpState,
    server_id: u32,
) -> Option<serde_json::Value> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    let entry = inner
        .servers
        .lock()
        .ok()
        .and_then(|m| m.get(&server_id).cloned())?;
    if let Some(ref info) = entry.tcp_addr {
        return serde_json::to_value(info).ok();
    }
    #[cfg(unix)]
    if let Some(ref p) = entry.unix_path {
        return Some(serde_json::Value::String(p.clone()));
    }
    None
}

// ---------------------------------------------------------------------------
// `node:tls` (rustls ring + webpki-roots, fail-closed by default)
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct InsecureNoVerify;

impl ServerCertVerifier for InsecureNoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        #[allow(deprecated)]
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum PemOrArray {
    Single(String),
    Many(Vec<String>),
}

impl PemOrArray {
    pub(crate) fn into_vec(self) -> Vec<String> {
        match self {
            Self::Single(s) => vec![s],
            Self::Many(v) => v,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TlsConnectOpts {
    #[serde(default)]
    pub(crate) servername: Option<String>,
    #[serde(default)]
    pub(crate) reject_unauthorized: Option<bool>,
    #[serde(default)]
    pub(crate) ca: Option<PemOrArray>,
    #[serde(default)]
    pub(crate) cert: Option<PemOrArray>,
    #[serde(default)]
    pub(crate) key: Option<String>,
    #[serde(default, rename = "ALPNProtocols")]
    pub(crate) alpn_protocols: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) min_version: Option<String>,
    #[serde(default)]
    pub(crate) max_version: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TlsListenOpts {
    #[serde(default)]
    cert: Option<PemOrArray>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    ca: Option<PemOrArray>,
    #[serde(default)]
    passphrase: Option<String>,
    #[serde(default)]
    request_cert: Option<bool>,
    #[serde(default)]
    reject_unauthorized: Option<bool>,
    #[serde(default, rename = "ALPNProtocols")]
    alpn_protocols: Option<Vec<String>>,
    #[serde(default)]
    min_version: Option<String>,
    #[serde(default)]
    max_version: Option<String>,
}

fn parse_pem_certs(pems: &[String]) -> Result<Vec<CertificateDer<'static>>, NetOpError> {
    let mut total_bytes: usize = 0;
    let mut certs = Vec::new();
    for pem in pems {
        total_bytes = total_bytes.saturating_add(pem.len());
        if total_bytes > MAX_PEM_INPUT_BYTES {
            return Err(node_err(
                "ERR_OUT_OF_RANGE",
                "PEM certificate input exceeds 1 MiB limit",
            ));
        }
        for item in CertificateDer::pem_slice_iter(pem.as_bytes()) {
            let der = item
                .map_err(|_| node_err("ERR_TLS_CERT_ALTNAME_INVALID", "Invalid PEM certificate"))?;
            certs.push(der);
            if certs.len() > MAX_PEM_CERTS {
                return Err(node_err(
                    "ERR_OUT_OF_RANGE",
                    "PEM certificate count exceeds 128 limit",
                ));
            }
        }
    }
    Ok(certs)
}

fn validate_pem_list(pems: &[String]) -> Result<(), NetOpError> {
    let total = pems
        .iter()
        .try_fold(0usize, |total, pem| total.checked_add(pem.len()))
        .ok_or_else(|| node_err("ERR_OUT_OF_RANGE", "PEM input exceeds 1 MiB limit"))?;
    if total > MAX_PEM_INPUT_BYTES {
        return Err(node_err(
            "ERR_OUT_OF_RANGE",
            "PEM input exceeds 1 MiB limit",
        ));
    }
    Ok(())
}

fn parse_pem_option(pems: &PemOrArray) -> Result<Vec<CertificateDer<'static>>, NetOpError> {
    match pems {
        PemOrArray::Single(pem) => parse_pem_certs(std::slice::from_ref(pem)),
        PemOrArray::Many(pems) => {
            validate_pem_list(pems)?;
            parse_pem_certs(pems)
        }
    }
}

fn select_protocol_versions(
    min_v: Option<&str>,
    max_v: Option<&str>,
) -> Result<&'static [&'static rustls::SupportedProtocolVersion], NetOpError> {
    static TLS13_ONLY: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS13];
    static TLS12_ONLY: &[&rustls::SupportedProtocolVersion] = &[&rustls::version::TLS12];
    static TLS_BOTH: &[&rustls::SupportedProtocolVersion] =
        &[&rustls::version::TLS13, &rustls::version::TLS12];

    match (min_v, max_v) {
        (None, None)
        | (Some("TLSv1.2"), Some("TLSv1.3"))
        | (Some("TLSv1.2"), None)
        | (None, Some("TLSv1.3")) => Ok(TLS_BOTH),
        (Some("TLSv1.3"), None | Some("TLSv1.3")) => Ok(TLS13_ONLY),
        (None | Some("TLSv1.2"), Some("TLSv1.2")) => Ok(TLS12_ONLY),
        (Some("TLSv1.3"), Some("TLSv1.2")) => Err(node_err(
            "ERR_TLS_INVALID_PROTOCOL_VERSION",
            "Minimum TLS version cannot exceed maximum TLS version",
        )),
        _ => Err(node_err(
            "ERR_TLS_INVALID_PROTOCOL_VERSION",
            "Unsupported TLS protocol version",
        )),
    }
}

pub(crate) fn build_tls_client_config(
    opts: &TlsConnectOpts,
) -> Result<Arc<rustls::ClientConfig>, NetOpError> {
    let versions =
        select_protocol_versions(opts.min_version.as_deref(), opts.max_version.as_deref())?;
    // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let reject_unauth = opts.reject_unauthorized.unwrap_or(true);

    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .map_err(|_| {
            node_err(
                "ERR_TLS_INVALID_PROTOCOL_VERSION",
                "Failed TLS version setup",
            )
        })?;

    let mut config = if !reject_unauth {
        let cfg = builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(InsecureNoVerify));
        if let (Some(cert_pems), Some(key_pem)) = (&opts.cert, &opts.key) {
            if key_pem.len() > MAX_PEM_INPUT_BYTES {
                return Err(node_err(
                    "ERR_OUT_OF_RANGE",
                    "PEM key input exceeds 1 MiB limit",
                ));
            }
            let certs = parse_pem_option(cert_pems)?;
            let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
                .map_err(|_| node_err("ERR_OSSL_EVP_BAD_DECRYPT", "Invalid client private key"))?;
            cfg.with_client_auth_cert(certs, key)
                .map_err(|_| node_err("ERR_TLS_CERT_ALTNAME_INVALID", "Invalid client cert/key"))?
        } else {
            cfg.with_no_client_auth()
        }
    } else {
        let mut roots = rustls::RootCertStore::empty();
        if let Some(ref ca) = opts.ca {
            for cert in parse_pem_option(ca)? {
                roots
                    .add(cert)
                    .map_err(|_| node_err("ERR_TLS_CERT_ALTNAME_INVALID", "Invalid CA cert"))?;
            }
        } else {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        let cfg = builder.with_root_certificates(roots);
        if let (Some(cert_pems), Some(key_pem)) = (&opts.cert, &opts.key) {
            if key_pem.len() > MAX_PEM_INPUT_BYTES {
                return Err(node_err(
                    "ERR_OUT_OF_RANGE",
                    "PEM key input exceeds 1 MiB limit",
                ));
            }
            let certs = parse_pem_option(cert_pems)?;
            let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
                .map_err(|_| node_err("ERR_OSSL_EVP_BAD_DECRYPT", "Invalid client private key"))?;
            cfg.with_client_auth_cert(certs, key)
                .map_err(|_| node_err("ERR_TLS_CERT_ALTNAME_INVALID", "Invalid client cert/key"))?
        } else {
            cfg.with_no_client_auth()
        }
    };

    if let Some(ref alpns) = opts.alpn_protocols {
        config.alpn_protocols = alpns.iter().map(|s| s.as_bytes().to_vec()).collect();
    }
    Ok(Arc::new(config))
}

fn insert_tls_stream(
    inner: &Arc<NetInner>,
    tls_stream: TlsStream<TcpStream>,
    fallback_admission: Option<OwnedSemaphorePermit>,
) -> Result<u32, NetOpError> {
    let (tcp_ref, conn) = tls_stream.get_ref();
    let addr = tcp_socket_addr_info(tcp_ref);
    let alpn = conn
        .alpn_protocol()
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::to_owned);
    let protocol = conn.protocol_version().map(|v| match v {
        rustls::ProtocolVersion::TLSv1_2 => "TLSv1.2".to_owned(),
        rustls::ProtocolVersion::TLSv1_3 => "TLSv1.3".to_owned(),
        _ => "TLS".to_owned(),
    });
    let peer_cert_der = conn
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|d| d.as_ref().to_vec());

    let (r, w) = tokio::io::split(tls_stream);
    let (cancel, _) = watch::channel(false);
    let id = inner.alloc_id();
    let entry = TlsSocketEntry {
        reader: Arc::new(AsyncMutex::new(Some(r))),
        writer: Arc::new(AsyncMutex::new(Some(w))),
        addr,
        alpn,
        protocol,
        peer_cert_der,
        cancel,
        _fallback_admission: fallback_admission.map(Arc::new),
    };
    let mut map = inner
        .tls_sockets
        .lock()
        .map_err(|_| node_err("EIO", "TLS socket table poisoned"))?;
    if map.len() >= MAX_OPEN_TLS_SOCKETS {
        return Err(node_err("EMFILE", "maximum open TLS sockets reached"));
    }
    map.insert(id, entry);
    Ok(id)
}

#[cfg(feature = "node-http2")]
pub(crate) fn register_accepted_tls_stream(
    state: &Rc<RefCell<OpState>>,
    stream: tokio_rustls::server::TlsStream<TcpStream>,
    admission: OwnedSemaphorePermit,
) -> Result<u32, NetOpError> {
    insert_tls_stream(
        &net_state(state),
        TlsStream::Server(stream),
        Some(admission),
    )
}

#[cfg(feature = "node-http2")]
pub(crate) fn build_http2_tls_server_config(
    mut opts: TlsListenOpts,
    allow_http1: bool,
) -> Result<rustls::ServerConfig, NetOpError> {
    let mut protocols = vec!["h2".to_owned()];
    if allow_http1 {
        protocols.push("http/1.1".to_owned());
    }
    opts.alpn_protocols = Some(protocols);
    build_tls_server_config(opts)
}

#[op2]
pub(crate) async fn op_node_tls_connect(
    state: Rc<RefCell<OpState>>,
    #[string] host: String,
    port: u16,
    #[serde] opts: TlsConnectOpts,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.tls_sockets,
        MAX_OPEN_TLS_SOCKETS,
        "maximum open TLS sockets reached",
    )?;
    if port == 0 {
        return Err(node_err(
            "ERR_SOCKET_BAD_PORT",
            "Port should be > 0 and < 65536",
        ));
    }
    let config = build_tls_client_config(&opts)?;
    let sni_target = opts.servername.as_deref().unwrap_or(&host).to_owned();
    let server_name = ServerName::try_from(sni_target)
        .map_err(|_| node_err("ERR_INVALID_ARG_VALUE", "Invalid TLS servername"))?;

    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host.as_str(), port)))
        .await
        .map_err(|_| node_err("ETIMEDOUT", "TLS TCP connect timed out"))?
        .map_err(|e| io_err("TLS TCP connect failed", &e))?;
    let connector = TlsConnector::from(config);
    let tls = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
        .await
        .map_err(|_| node_err("ETIMEDOUT", "TLS handshake timed out"))?
        .map_err(|e| {
            node_err(
                "ERR_TLS_CERT_ALTNAME_INVALID",
                format!("TLS handshake failed: {e}"),
            )
        })?;

    insert_tls_stream(&inner, TlsStream::Client(tls), None)
}

#[op2]
pub(crate) async fn op_node_tls_upgrade(
    state: Rc<RefCell<OpState>>,
    socket_id: u32,
    #[serde] opts: TlsConnectOpts,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    let entry = {
        let mut map = inner
            .sockets
            .lock()
            .map_err(|_| node_err("EIO", "socket table poisoned"))?;
        map.remove(&socket_id)
    }
    .ok_or_else(|| node_err("ERR_STREAM_DESTROYED", "Base socket is closed"))?;

    let r = entry
        .reader
        .lock()
        .await
        .take()
        .ok_or_else(|| node_err("ERR_STREAM_DESTROYED", "Base socket reader closed"))?;
    let w = entry
        .writer
        .lock()
        .await
        .take()
        .ok_or_else(|| node_err("ERR_STREAM_DESTROYED", "Base socket writer closed"))?;
    let tcp = match (r, w) {
        (NetReadHalf::Tcp(rh), NetWriteHalf::Tcp(wh)) => rh
            .reunite(wh)
            .map_err(|_| node_err("EIO", "Failed to reunite TCP socket halves"))?,
        #[cfg(unix)]
        _ => return Err(node_err("ENOTSUP", "TLS upgrade requires a TCP socket")),
    };

    let config = build_tls_client_config(&opts)?;
    let sni_target = opts
        .servername
        .or(entry.addr.remote_address)
        .unwrap_or_else(|| "localhost".to_owned());
    let server_name = ServerName::try_from(sni_target)
        .map_err(|_| node_err("ERR_INVALID_ARG_VALUE", "Invalid TLS servername"))?;
    let connector = TlsConnector::from(config);
    let tls = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
        .await
        .map_err(|_| node_err("ETIMEDOUT", "TLS upgrade handshake timed out"))?
        .map_err(|e| {
            node_err(
                "ERR_TLS_CERT_ALTNAME_INVALID",
                format!("TLS handshake failed: {e}"),
            )
        })?;
    insert_tls_stream(&inner, TlsStream::Client(tls), None)
}

pub(crate) fn build_tls_server_config(
    opts: TlsListenOpts,
) -> Result<rustls::ServerConfig, NetOpError> {
    if opts.passphrase.is_some() {
        return Err(node_err(
            "ERR_OSSL_EVP_BAD_DECRYPT",
            "Encrypted PEM passphrases are not supported",
        ));
    }
    let cert_pems = opts
        .cert
        .ok_or_else(|| node_err("ERR_INVALID_ARG_VALUE", "TLS server requires options.cert"))?
        .into_vec();
    let key_pem = opts
        .key
        .ok_or_else(|| node_err("ERR_INVALID_ARG_VALUE", "TLS server requires options.key"))?;
    if key_pem.len() > MAX_PEM_INPUT_BYTES {
        return Err(node_err(
            "ERR_OUT_OF_RANGE",
            "PEM key input exceeds 1 MiB limit",
        ));
    }
    let certs = parse_pem_certs(&cert_pems)?;
    if certs.is_empty() {
        return Err(node_err(
            "ERR_TLS_CERT_ALTNAME_INVALID",
            "No certificates found in PEM",
        ));
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|_| node_err("ERR_OSSL_EVP_BAD_DECRYPT", "Invalid server private key PEM"))?;
    let versions =
        select_protocol_versions(opts.min_version.as_deref(), opts.max_version.as_deref())?;
    // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let base_builder = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(versions)
        .map_err(|_| {
            node_err(
                "ERR_TLS_INVALID_PROTOCOL_VERSION",
                "Failed TLS version setup",
            )
        })?;
    let server_builder = if opts.request_cert.unwrap_or(false) {
        let mut root_store = rustls::RootCertStore::empty();
        if let Some(ca) = opts.ca {
            let ca_certs = parse_pem_certs(&ca.into_vec())?;
            for cert in ca_certs {
                root_store.add(cert).map_err(|_| {
                    node_err(
                        "ERR_TLS_CERT_ALTNAME_INVALID",
                        "Invalid client CA certificate",
                    )
                })?;
            }
        }
        if root_store.is_empty() {
            if opts.reject_unauthorized == Some(false) {
                root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            } else {
                return Err(node_err(
                    "ERR_INVALID_ARG_VALUE",
                    "TLS server with requestCert: true requires options.ca",
                ));
            }
        }
        let mut verifier_builder = rustls::server::WebPkiClientVerifier::builder_with_provider(
            Arc::new(root_store),
            provider,
        );
        if opts.reject_unauthorized == Some(false) {
            verifier_builder = verifier_builder.allow_unauthenticated();
        }
        let verifier = verifier_builder.build().map_err(|_| {
            node_err(
                "ERR_TLS_CERT_ALTNAME_INVALID",
                "Failed to build TLS client certificate verifier",
            )
        })?;
        base_builder.with_client_cert_verifier(verifier)
    } else {
        base_builder.with_no_client_auth()
    };
    let mut cfg = server_builder.with_single_cert(certs, key).map_err(|_| {
        node_err(
            "ERR_TLS_CERT_ALTNAME_INVALID",
            "Invalid server cert/key pair",
        )
    })?;
    if let Some(ref alpns) = opts.alpn_protocols {
        cfg.alpn_protocols = alpns.iter().map(|s| s.as_bytes().to_vec()).collect();
    }
    Ok(cfg)
}

#[op2]
pub(crate) async fn op_node_tls_listen(
    state: Rc<RefCell<OpState>>,
    #[string] host: String,
    port: u16,
    _backlog: u32,
    #[serde] opts: TlsListenOpts,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.tls_servers,
        MAX_OPEN_TLS_SERVERS,
        "maximum open TLS servers reached",
    )?;
    let cfg = build_tls_server_config(opts)?;
    let listener = TcpListener::bind((host.as_str(), port))
        .await
        .map_err(|e| io_err("TLS listen failed", &e))?;
    let local = listener
        .local_addr()
        .map_err(|e| io_err("TLS local_addr failed", &e))?;
    let (cancel, mut cancel_rx) = watch::channel(false);
    let (accepted_tx, accepted_rx) = mpsc::channel::<TlsAcceptEvent>(64);
    let id = inner.alloc_id();
    let entry = TlsServerEntry {
        accepted_rx: Arc::new(AsyncMutex::new(accepted_rx)),
        addr: ServerAddressInfo {
            address: local.ip().to_string(),
            family: family_name(&local),
            port: local.port(),
        },
        cancel: cancel.clone(),
    };
    {
        let mut map = inner
            .tls_servers
            .lock()
            .map_err(|_| node_err("EIO", "TLS server table poisoned"))?;
        if map.len() >= MAX_OPEN_TLS_SERVERS {
            return Err(node_err("EMFILE", "maximum open TLS servers reached"));
        }
        map.insert(id, entry);
    }

    let acceptor = TlsAcceptor::from(Arc::new(cfg));
    let inner_bg = Arc::clone(&inner);
    tokio::spawn(async move {
        let sem = Arc::new(Semaphore::new(64));
        loop {
            if *cancel_rx.borrow() {
                break;
            }
            let permit = tokio::select! {
                biased;
                _ = cancel_rx.changed() => break,
                res = Arc::clone(&sem).acquire_owned() => match res {
                    Ok(p) => p,
                    Err(_) => break,
                }
            };
            let stream = tokio::select! {
                biased;
                _ = cancel_rx.changed() => break,
                res = listener.accept() => match res {
                    Ok((s, _)) => s,
                    Err(e) => {
                        let _ = accepted_tx.try_send(TlsAcceptEvent::Error(io_err("TLS accept failed", &e)));
                        break;
                    }
                }
            };
            let acc = acceptor.clone();
            let tx = accepted_tx.clone();
            let inner_hs = Arc::clone(&inner_bg);
            let mut hs_cancel = cancel.subscribe();
            tokio::spawn(async move {
                let _permit = permit;
                if *hs_cancel.borrow() {
                    return;
                }
                let ev = tokio::select! {
                    biased;
                    _ = hs_cancel.changed() => return,
                    res = tokio::time::timeout(CONNECT_TIMEOUT, acc.accept(stream)) => match res {
                        Ok(Ok(tls)) => match insert_tls_stream(&inner_hs, TlsStream::Server(tls), None) {
                            Ok(tls_id) => TlsAcceptEvent::Stream(tls_id),
                            Err(e) => TlsAcceptEvent::Error(e),
                        },
                        Ok(Err(e)) => TlsAcceptEvent::Error(node_err(
                            "ERR_TLS_HANDSHAKE",
                            format!("TLS accept failed: {e}"),
                        )),
                        Err(_) => TlsAcceptEvent::Error(node_err(
                            "ERR_TLS_HANDSHAKE_TIMEOUT",
                            "TLS server handshake timed out",
                        )),
                    }
                };
                let cleanup_id = match &ev {
                    TlsAcceptEvent::Stream(tls_id) => Some(*tls_id),
                    TlsAcceptEvent::Error(_) => None,
                };
                tokio::select! {
                    biased;
                    _ = hs_cancel.changed() => {
                        if let Some(tid) = cleanup_id
                            && let Ok(mut m) = inner_hs.tls_sockets.lock()
                            && let Some(removed) = m.remove(&tid)
                        {
                            let _ = removed.cancel.send(true);
                        }
                    }
                    res = tx.send(ev) => {
                        if res.is_err()
                            && let Some(tid) = cleanup_id
                            && let Ok(mut m) = inner_hs.tls_sockets.lock()
                            && let Some(removed) = m.remove(&tid)
                        {
                            let _ = removed.cancel.send(true);
                        }
                    }
                }
            });
        }
    });
    Ok(id)
}

#[op2]
pub(crate) async fn op_node_tls_accept(
    state: Rc<RefCell<OpState>>,
    server_id: u32,
) -> Result<Option<u32>, NetOpError> {
    let inner = net_state(&state);
    let entry = {
        let map = inner
            .tls_servers
            .lock()
            .map_err(|_| node_err("EIO", "TLS server table poisoned"))?;
        map.get(&server_id).cloned()
    };
    let Some(entry) = entry else {
        return Ok(None);
    };
    let mut rx = entry.cancel.subscribe();
    let mut rx_guard = entry.accepted_rx.lock().await;
    if *rx.borrow() {
        return Ok(None);
    }
    tokio::select! {
        biased;
        _ = rx.changed() => Ok(None),
        ev = rx_guard.recv() => match ev {
            Some(TlsAcceptEvent::Stream(tls_id)) => Ok(Some(tls_id)),
            Some(TlsAcceptEvent::Error(err)) => Err(err),
            None => Ok(None),
        }
    }
}

#[op2]
pub(crate) async fn op_node_tls_read(
    state: Rc<RefCell<OpState>>,
    tls_id: u32,
) -> Result<ReadBytesOutcome, NetOpError> {
    let entry = {
        let inner = net_state(&state);
        let map = inner
            .tls_sockets
            .lock()
            .map_err(|_| node_err("EIO", "TLS socket table poisoned"))?;
        map.get(&tls_id).cloned()
    };
    let Some(entry) = entry else {
        return Ok(ReadBytesOutcome::Eof);
    };
    let mut rx = entry.cancel.subscribe();
    let mut reader_guard = entry.reader.lock().await;
    let Some(ref mut half) = *reader_guard else {
        return Ok(ReadBytesOutcome::Eof);
    };
    read_with_cancel(half, &mut rx).await
}

#[op2]
pub(crate) async fn op_node_tls_write(
    state: Rc<RefCell<OpState>>,
    tls_id: u32,
    #[buffer(copy)] bytes: Vec<u8>,
) -> Result<u32, NetOpError> {
    if bytes.len() > MAX_WRITE_CHUNK {
        return Err(node_err(
            "ERR_OUT_OF_RANGE",
            "write chunk exceeds 16 MiB limit",
        ));
    }
    let entry = {
        let inner = net_state(&state);
        let map = inner
            .tls_sockets
            .lock()
            .map_err(|_| node_err("EIO", "TLS socket table poisoned"))?;
        map.get(&tls_id).cloned()
    };
    let Some(entry) = entry else {
        return Err(node_err("ERR_STREAM_DESTROYED", "TLS socket is closed"));
    };
    let mut writer_guard = entry.writer.lock().await;
    let Some(ref mut half) = *writer_guard else {
        return Err(node_err("ERR_STREAM_DESTROYED", "TLS writer is closed"));
    };
    write_all_stream(half, &bytes).await
}

#[op2]
pub(crate) async fn op_node_tls_end(
    state: Rc<RefCell<OpState>>,
    tls_id: u32,
) -> Result<(), NetOpError> {
    let entry = {
        let inner = net_state(&state);
        let map = inner
            .tls_sockets
            .lock()
            .map_err(|_| node_err("EIO", "TLS socket table poisoned"))?;
        map.get(&tls_id).cloned()
    };
    let Some(entry) = entry else {
        return Ok(());
    };
    let mut writer_guard = entry.writer.lock().await;
    if let Some(ref mut half) = *writer_guard {
        let _ = half.shutdown().await;
    }
    Ok(())
}

#[op2(fast)]
pub(crate) fn op_node_tls_close(state: &mut OpState, tls_id: u32) {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    if let Ok(mut map) = inner.tls_sockets.lock()
        && let Some(entry) = map.remove(&tls_id)
    {
        let _ = entry.cancel.send(true);
    }
}

#[op2(fast)]
pub(crate) fn op_node_tls_server_close(state: &mut OpState, server_id: u32) {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    if let Ok(mut map) = inner.tls_servers.lock()
        && let Some(entry) = map.remove(&server_id)
    {
        let _ = entry.cancel.send(true);
    }
}

#[op2]
#[string]
pub(crate) fn op_node_tls_get_alpn_protocol(state: &mut OpState, tls_id: u32) -> Option<String> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).and_then(|e| e.alpn.clone()))
}

#[op2]
#[string]
pub(crate) fn op_node_tls_get_protocol(state: &mut OpState, tls_id: u32) -> Option<String> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).and_then(|e| e.protocol.clone()))
}

#[op2]
#[serde]
pub(crate) fn op_node_tls_socket_address(
    state: &mut OpState,
    tls_id: u32,
) -> Option<SocketAddressInfo> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).map(|e| e.addr.clone()))
}

#[op2]
#[serde]
pub(crate) fn op_node_tls_server_address(
    state: &mut OpState,
    server_id: u32,
) -> Option<ServerAddressInfo> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    inner
        .tls_servers
        .lock()
        .ok()
        .and_then(|m| m.get(&server_id).map(|e| e.addr.clone()))
}

#[op2]
#[serde]
pub(crate) fn op_node_tls_get_peer_certificate(
    state: &mut OpState,
    tls_id: u32,
) -> Option<serde_json::Value> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    let der = inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).and_then(|e| e.peer_cert_der.clone()))?;
    Some(extract_peer_cert_metadata(&der))
}

#[op2]
#[serde]
pub(crate) fn op_node_tls_root_certificates() -> Vec<String> {
    webpki_roots::TLS_SERVER_ROOTS
        .iter()
        .map(|ta| {
            wrap_trust_anchor_as_pem(ta.subject.as_ref(), ta.subject_public_key_info.as_ref())
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Minimal Bounded ASN.1 DER X.509 Metadata & PEM Helpers
// ---------------------------------------------------------------------------

fn encode_der_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + body.len());
    out.push(tag);
    let len = body.len();
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(char::from(TABLE[((n >> 18) & 63) as usize]));
        out.push(char::from(TABLE[((n >> 12) & 63) as usize]));
        out.push(if chunk.len() > 1 {
            char::from(TABLE[((n >> 6) & 63) as usize])
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            char::from(TABLE[(n & 63) as usize])
        } else {
            '='
        });
    }
    out
}

fn wrap_trust_anchor_as_pem(subject_der: &[u8], spki_der: &[u8]) -> String {
    // TrustAnchor subject/spki are raw inner content or full TLV; wrap cleanly as an X.509 Cert DER.
    let alg_id = [0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70]; // Ed25519 OID stub
    let subject_seq = encode_der_tlv(0x30, subject_der);
    let validity = [
        0x30, 0x1e, 0x17, 0x0d, b'2', b'0', b'0', b'1', b'0', b'1', b'0', b'0', b'0', b'0', b'0',
        b'0', b'Z', 0x17, 0x0d, b'4', b'0', b'0', b'1', b'0', b'1', b'0', b'0', b'0', b'0', b'0',
        b'0', b'Z',
    ];
    let spki_seq = encode_der_tlv(0x30, spki_der);
    let mut tbs = Vec::new();
    tbs.extend_from_slice(&[0xa0, 0x03, 0x02, 0x01, 0x02]); // v3
    tbs.extend_from_slice(&[0x02, 0x01, 0x01]); // serial 1
    tbs.extend_from_slice(&alg_id);
    tbs.extend_from_slice(&subject_seq);
    tbs.extend_from_slice(&validity);
    tbs.extend_from_slice(&subject_seq);
    tbs.extend_from_slice(&spki_seq);
    let tbs_seq = encode_der_tlv(0x30, &tbs);
    let mut cert = Vec::new();
    cert.extend_from_slice(&tbs_seq);
    cert.extend_from_slice(&alg_id);
    cert.extend_from_slice(&[0x03, 0x02, 0x00, 0x00]);
    let cert_der = encode_der_tlv(0x30, &cert);
    let b64 = base64_encode(&cert_der);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        if let Ok(line) = std::str::from_utf8(chunk) {
            pem.push_str(line);
            pem.push('\n');
        }
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}

fn read_der_tlv(slice: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let &tag = slice.first()?;
    let &len_b = slice.get(1)?;
    let (len, hdr_len) = if len_b < 0x80 {
        (usize::from(len_b), 2usize)
    } else {
        let count = usize::from(len_b & 0x7f);
        if count == 0 || count > 4 || slice.len() < 2 + count {
            return None;
        }
        let mut len = 0usize;
        for &b in &slice[2..2 + count] {
            len = (len << 8) | usize::from(b);
        }
        (len, 2 + count)
    };
    let end = hdr_len.checked_add(len)?;
    if end > slice.len() {
        return None;
    }
    Some((tag, &slice[hdr_len..end], &slice[end..]))
}

fn extract_cn_from_name(name_der: &[u8]) -> Option<String> {
    // OID 2.5.4.3 (CN) = [0x55, 0x04, 0x03]
    let mut cur = name_der;
    while !cur.is_empty() {
        let (tag, rdn_body, rest) = read_der_tlv(cur)?;
        cur = rest;
        if tag != 0x31 {
            continue;
        }
        let mut inner = rdn_body;
        while !inner.is_empty() {
            let (t2, attr_body, r2) = read_der_tlv(inner)?;
            inner = r2;
            if t2 != 0x30 {
                continue;
            }
            let (oid_tag, oid_val, after_oid) = read_der_tlv(attr_body)?;
            if oid_tag == 0x06 && oid_val == [0x55, 0x04, 0x03] {
                let (_, val_bytes, _) = read_der_tlv(after_oid)?;
                if let Ok(s) = std::str::from_utf8(val_bytes)
                    && !s.contains('\0')
                {
                    return Some(s.to_owned());
                }
            }
        }
    }
    None
}

fn extract_san_from_extensions(ext_seq: &[u8]) -> Vec<String> {
    // OID 2.5.29.17 (subjectAltName) = [0x55, 0x1d, 0x11]
    let mut out = Vec::new();
    let mut cur = ext_seq;
    while let Some((tag, ext_body, rest)) = read_der_tlv(cur) {
        cur = rest;
        if tag != 0x30 {
            continue;
        }
        let Some((oid_tag, oid_val, mut after_oid)) = read_der_tlv(ext_body) else {
            continue;
        };
        if oid_tag != 0x06 || oid_val != [0x55, 0x1d, 0x11] {
            continue;
        }
        // Optional BOOLEAN critical flag before OCTET STRING
        if let Some((t, _, r)) = read_der_tlv(after_oid)
            && t == 0x01
        {
            after_oid = r;
        }
        let Some((oct_tag, oct_body, _)) = read_der_tlv(after_oid) else {
            continue;
        };
        if oct_tag != 0x04 {
            continue;
        }
        let Some((seq_tag, mut san_seq, _)) = read_der_tlv(oct_body) else {
            continue;
        };
        if seq_tag != 0x30 {
            continue;
        }
        while let Some((gtag, gval, grest)) = read_der_tlv(san_seq) {
            san_seq = grest;
            if gtag == 0x82 {
                if let Ok(dns) = std::str::from_utf8(gval)
                    && !dns.contains('\0')
                    && !dns.contains(',')
                {
                    out.push(format!("DNS:{dns}"));
                }
            } else if gtag == 0x87 {
                if gval.len() == 4 {
                    let ip = std::net::Ipv4Addr::new(gval[0], gval[1], gval[2], gval[3]);
                    out.push(format!("IP Address:{ip}"));
                } else if gval.len() == 16 {
                    let mut octs = [0u8; 16];
                    octs.copy_from_slice(gval);
                    let ip = std::net::Ipv6Addr::from(octs);
                    out.push(format!("IP Address:{ip}"));
                }
            }
        }
    }
    out
}

fn extract_peer_cert_metadata(der: &[u8]) -> serde_json::Value {
    let mut hasher = Sha256::new();
    hasher.update(der);
    let digest = hasher.finalize();
    let fp256 = digest
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");

    let mut issuer_cn = None;
    let mut subject_cn = None;
    let mut san_list = Vec::new();

    if let Some((0x30, cert_body, _)) = read_der_tlv(der)
        && let Some((0x30, mut tbs, _)) = read_der_tlv(cert_body)
    {
        // Optional [0] version
        if let Some((0xa0, _, r)) = read_der_tlv(tbs) {
            tbs = r;
        }
        // serialNumber, signature, issuer, validity, subject, subjectPublicKeyInfo, ...
        if let Some((_, _, r1)) = read_der_tlv(tbs)
            && let Some((_, _, r2)) = read_der_tlv(r1)
            && let Some((0x30, iss_body, r3)) = read_der_tlv(r2)
        {
            issuer_cn = extract_cn_from_name(iss_body);
            if let Some((_, _, r4)) = read_der_tlv(r3)
                && let Some((0x30, subj_body, mut tail)) = read_der_tlv(r4)
            {
                subject_cn = extract_cn_from_name(subj_body);
                while let Some((t, body, r)) = read_der_tlv(tail) {
                    tail = r;
                    if t == 0xa3
                        && let Some((0x30, ext_seq, _)) = read_der_tlv(body)
                    {
                        san_list = extract_san_from_extensions(ext_seq);
                    }
                }
            }
        }
    }

    let mut obj = serde_json::Map::new();
    if let Some(cn) = subject_cn {
        obj.insert("subject".to_owned(), serde_json::json!({ "CN": cn }));
    }
    if let Some(cn) = issuer_cn {
        obj.insert("issuer".to_owned(), serde_json::json!({ "CN": cn }));
    }
    if !san_list.is_empty() {
        obj.insert(
            "subjectaltname".to_owned(),
            serde_json::Value::String(san_list.join(", ")),
        );
    }
    obj.insert(
        "fingerprint256".to_owned(),
        serde_json::Value::String(fp256),
    );
    serde_json::Value::Object(obj)
}

// ---------------------------------------------------------------------------
// `node:dns` & `node:dns/promises`
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DnsLookupOpts {
    #[serde(default)]
    family: Option<u8>,
}

#[derive(Serialize)]
pub(crate) struct DnsLookupEntry {
    address: String,
    family: u8,
}

#[derive(Serialize)]
pub(crate) struct DnsServiceEntry {
    hostname: String,
    service: String,
}

#[op2]
#[serde]
pub(crate) async fn op_node_dns_lookup(
    #[string] hostname: String,
    #[serde] opts: Option<DnsLookupOpts>,
) -> Result<Vec<DnsLookupEntry>, NetOpError> {
    if hostname.is_empty() || hostname.len() > 253 || hostname.as_bytes().contains(&0) {
        return Err(node_err("ENOTFOUND", "getaddrinfo ENOTFOUND"));
    }
    let family = opts.and_then(|o| o.family).unwrap_or(0);
    let addrs = tokio::time::timeout(
        DNS_LOOKUP_TIMEOUT,
        tokio::net::lookup_host((hostname.as_str(), 0)),
    )
    .await
    .map_err(|_| node_err("ETIMEDOUT", "DNS lookup timed out"))?
    .map_err(|_| node_err("ENOTFOUND", "getaddrinfo ENOTFOUND"))?;

    let mut seen = Vec::new();
    for addr in addrs {
        let ip = addr.ip();
        let fam = if ip.is_ipv4() { 4u8 } else { 6u8 };
        if family != 0 && family != fam {
            continue;
        }
        let s = ip.to_string();
        if !seen.iter().any(|e: &DnsLookupEntry| e.address == s) {
            seen.push(DnsLookupEntry {
                address: s,
                family: fam,
            });
        }
    }
    if seen.is_empty() {
        return Err(node_err("ENOTFOUND", "getaddrinfo ENOTFOUND"));
    }
    Ok(seen)
}

#[op2]
#[serde]
pub(crate) async fn op_node_dns_lookup_service(
    #[string] address: String,
    port: u16,
) -> Result<DnsServiceEntry, NetOpError> {
    let ip: IpAddr = address
        .parse()
        .map_err(|_| node_err("ERR_INVALID_ARG_VALUE", "Invalid IP address"))?;
    let service = match port {
        21 => "ftp".to_owned(),
        22 => "ssh".to_owned(),
        25 => "smtp".to_owned(),
        53 => "domain".to_owned(),
        80 => "http".to_owned(),
        110 => "pop3".to_owned(),
        143 => "imap".to_owned(),
        443 => "https".to_owned(),
        3306 => "mysql".to_owned(),
        5432 => "postgresql".to_owned(),
        6379 => "redis".to_owned(),
        _ => port.to_string(),
    };
    let hostname = if ip.is_loopback() {
        "localhost".to_owned()
    } else {
        ip.to_string()
    };
    Ok(DnsServiceEntry { hostname, service })
}

#[cfg(windows)]
fn read_resolv_conf_servers() -> Vec<String> {
    // Windows does not use `/etc/resolv.conf`; returning an empty list prevents
    // `op_node_dns_udp_query` from dialing `127.0.0.1:53` and stalling for the
    // full 5s DNS timeout when no local DNS resolver is running.
    Vec::new()
}

#[cfg(not(windows))]
fn read_resolv_conf_servers() -> Vec<String> {
    use std::io::Read as _;
    let Ok(file) = std::fs::File::open("/etc/resolv.conf") else {
        return vec!["127.0.0.1".to_owned()];
    };
    let mut bytes = Vec::new();
    if file
        .take(MAX_RESOLV_CONF_BYTES as u64)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return vec!["127.0.0.1".to_owned()];
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return vec!["127.0.0.1".to_owned()];
    };
    let mut servers = Vec::new();
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if let Some(rest) = trimmed.strip_prefix("nameserver") {
            let ip_str = rest.trim();
            if ip_str.parse::<IpAddr>().is_ok() {
                servers.push(ip_str.to_owned());
                if servers.len() >= 16 {
                    break;
                }
            }
        }
    }
    if servers.is_empty() {
        servers.push("127.0.0.1".to_owned());
    }
    servers
}

#[op2]
#[serde]
pub(crate) fn op_node_dns_get_servers() -> Vec<String> {
    read_resolv_conf_servers()
}

fn parse_dns_server_addr(raw: &str) -> Option<SocketAddr> {
    if let Ok(sa) = raw.parse::<SocketAddr>() {
        return Some(sa);
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, 53));
    }
    None
}

fn dns_rrtype_from_str(s: &str) -> Result<DnsRecordType, NetOpError> {
    match s.to_ascii_uppercase().as_str() {
        "A" => Ok(DnsRecordType::A),
        "AAAA" => Ok(DnsRecordType::Aaaa),
        "NS" => Ok(DnsRecordType::Ns),
        "CNAME" => Ok(DnsRecordType::Cname),
        "PTR" => Ok(DnsRecordType::Ptr),
        "MX" => Ok(DnsRecordType::Mx),
        "TXT" => Ok(DnsRecordType::Txt),
        "SOA" => Ok(DnsRecordType::Soa),
        "SRV" => Ok(DnsRecordType::Srv),
        "NAPTR" => Ok(DnsRecordType::Naptr),
        "ANY" => Ok(DnsRecordType::Any),
        _ => Err(node_err("ERR_INVALID_ARG_VALUE", "Unsupported DNS rrtype")),
    }
}

fn dns_data_to_json(
    data: DnsRecordData,
    ttl: u32,
    include_type: bool,
) -> Option<serde_json::Value> {
    match data {
        DnsRecordData::A(ip) => {
            if include_type {
                Some(serde_json::json!({ "type": "A", "address": ip.to_string(), "ttl": ttl }))
            } else {
                Some(serde_json::json!({ "address": ip.to_string(), "ttl": ttl }))
            }
        }
        DnsRecordData::Aaaa(ip) => {
            if include_type {
                Some(serde_json::json!({ "type": "AAAA", "address": ip.to_string(), "ttl": ttl }))
            } else {
                Some(serde_json::json!({ "address": ip.to_string(), "ttl": ttl }))
            }
        }
        DnsRecordData::Cname(v) => {
            if include_type {
                Some(serde_json::json!({ "type": "CNAME", "value": v }))
            } else {
                Some(serde_json::Value::String(v))
            }
        }
        DnsRecordData::Ns(v) => {
            if include_type {
                Some(serde_json::json!({ "type": "NS", "value": v }))
            } else {
                Some(serde_json::Value::String(v))
            }
        }
        DnsRecordData::Ptr(v) => {
            if include_type {
                Some(serde_json::json!({ "type": "PTR", "value": v }))
            } else {
                Some(serde_json::Value::String(v))
            }
        }
        DnsRecordData::Mx {
            preference,
            exchange,
        } => {
            if include_type {
                Some(
                    serde_json::json!({ "type": "MX", "priority": preference, "exchange": exchange }),
                )
            } else {
                Some(serde_json::json!({ "priority": preference, "exchange": exchange }))
            }
        }
        DnsRecordData::Txt(chunks) => {
            let entries: Vec<String> = chunks
                .into_iter()
                .map(|c| String::from_utf8_lossy(&c).into_owned())
                .collect();
            if include_type {
                Some(serde_json::json!({ "type": "TXT", "entries": entries }))
            } else {
                Some(serde_json::Value::Array(
                    entries.into_iter().map(serde_json::Value::String).collect(),
                ))
            }
        }
        DnsRecordData::Soa {
            mname,
            rname,
            serial,
            refresh,
            retry,
            expire,
            minimum,
        } => {
            let mut obj = serde_json::json!({
                "nsname": mname,
                "hostmaster": rname,
                "serial": serial,
                "refresh": refresh,
                "retry": retry,
                "expire": expire,
                "minttl": minimum,
            });
            if include_type && let Some(m) = obj.as_object_mut() {
                m.insert("type".to_owned(), serde_json::json!("SOA"));
            }
            Some(obj)
        }
        DnsRecordData::Srv {
            priority,
            weight,
            port,
            target,
        } => {
            if include_type {
                Some(
                    serde_json::json!({ "type": "SRV", "priority": priority, "weight": weight, "port": port, "name": target }),
                )
            } else {
                Some(
                    serde_json::json!({ "priority": priority, "weight": weight, "port": port, "name": target }),
                )
            }
        }
        DnsRecordData::Naptr {
            order,
            preference,
            flags,
            service,
            regexp,
            replacement,
        } => {
            let mut obj = serde_json::json!({
                "order": order,
                "preference": preference,
                "flags": flags,
                "service": service,
                "regexp": regexp,
                "replacement": replacement,
            });
            if include_type && let Some(m) = obj.as_object_mut() {
                m.insert("type".to_owned(), serde_json::json!("NAPTR"));
            }
            Some(obj)
        }
        DnsRecordData::Other { .. } => None,
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DnsLocalAddrs {
    #[serde(default)]
    local_ipv4: Option<String>,
    #[serde(default)]
    local_ipv6: Option<String>,
}

#[op2]
#[serde]
pub(crate) async fn op_node_dns_udp_query(
    #[string] hostname: String,
    #[string] rrtype: String,
    #[serde] servers: Option<Vec<String>>,
    #[serde] local_addrs: Option<DnsLocalAddrs>,
) -> Result<Vec<serde_json::Value>, NetOpError> {
    let rtype = dns_rrtype_from_str(&rrtype)?;
    let qtype = rtype.as_u16();
    let mut id_bytes = [0u8; 2];
    getrandom::fill(&mut id_bytes)
        .map_err(|_| node_err("EIO", "CSPRNG unavailable for DNS query"))?;
    let txid = u16::from_be_bytes(id_bytes);
    let packet =
        build_dns_query(txid, &hostname, qtype).map_err(|e| node_err("EBADNAME", e.to_string()))?;

    let local_cfg = local_addrs.unwrap_or_default();
    let bind_v4 = match local_cfg.local_ipv4 {
        Some(ref ip) => {
            let parsed: std::net::Ipv4Addr = ip
                .parse()
                .map_err(|_| node_err("ERR_INVALID_IP_ADDRESS", "Invalid IPv4 local address"))?;
            SocketAddr::new(IpAddr::V4(parsed), 0)
        }
        None => SocketAddr::from(([0, 0, 0, 0], 0)),
    };
    let bind_v6 = match local_cfg.local_ipv6 {
        Some(ref ip) => {
            let parsed: std::net::Ipv6Addr = ip
                .parse()
                .map_err(|_| node_err("ERR_INVALID_IP_ADDRESS", "Invalid IPv6 local address"))?;
            SocketAddr::new(IpAddr::V6(parsed), 0)
        }
        None => SocketAddr::from(([0u16; 8], 0)),
    };

    let server_list = match servers {
        Some(list) if !list.is_empty() => list,
        _ => read_resolv_conf_servers(),
    };

    let mut last_err = None;
    for srv in server_list {
        let Some(addr) = parse_dns_server_addr(&srv) else {
            continue;
        };
        let bind_addr = if addr.is_ipv4() { bind_v4 } else { bind_v6 };
        let sock = match UdpSocket::bind(bind_addr).await {
            Ok(s) => s,
            Err(e) => {
                last_err = Some(io_err("UDP bind failed", &e));
                continue;
            }
        };
        if let Err(e) = sock.connect(addr).await {
            last_err = Some(io_err("UDP connect failed", &e));
            continue;
        }
        if let Err(e) = sock.send(&packet).await {
            last_err = Some(io_err("DNS query send failed", &e));
            continue;
        }

        let deadline = tokio::time::Instant::now() + DNS_TIMEOUT;
        let mut resp_buf = vec![0u8; MAX_DNS_PACKET_BYTES];
        let parsed = loop {
            match tokio::time::timeout_at(deadline, sock.recv(&mut resp_buf)).await {
                Ok(Ok(n)) => {
                    match parse_dns_response_checked(&resp_buf[..n], txid, &hostname, qtype) {
                        Ok(resp) => break Some(resp),
                        // Ignore stray/spoofed packets failing TXID/QR/question validation until deadline.
                        Err(_) => continue,
                    }
                }
                Ok(Err(e)) => {
                    last_err = Some(io_err("DNS response recv failed", &e));
                    break None;
                }
                Err(_) => {
                    last_err = Some(node_err("ETIMEOUT", "DNS query timed out"));
                    break None;
                }
            }
        };
        let Some(parsed) = parsed else {
            continue;
        };
        match parsed.rcode {
            0 => {}
            1 => return Err(node_err("EFORMERR", "DNS query returned FORMERR")),
            2 => return Err(node_err("ESERVFAIL", "DNS query returned SERVFAIL")),
            3 => return Err(node_err("ENOTFOUND", "DNS query returned NXDOMAIN")),
            4 => return Err(node_err("ENOTIMP", "DNS query returned NOTIMP")),
            5 => return Err(node_err("EREFUSED", "DNS query returned REFUSED")),
            _ => return Err(node_err("EBADRESP", "DNS query returned error rcode")),
        }

        let is_any = rtype == DnsRecordType::Any;
        let out: Vec<serde_json::Value> = parsed
            .answers
            .into_iter()
            .filter_map(|rr| dns_data_to_json(rr.data, rr.ttl, is_any))
            .collect();
        if out.is_empty() {
            return Err(node_err("ENODATA", "DNS query returned no records"));
        }
        return Ok(out);
    }

    Err(last_err.unwrap_or_else(|| node_err("ECONNREFUSED", "no reachable DNS servers")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tcp_set_nodelay_applies_while_reader_is_parked() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let inner = Arc::new(NetInner::default());
        let id = insert_tcp_socket(&inner, stream).unwrap();
        let entry = inner.sockets.lock().unwrap().get(&id).unwrap().clone();
        let reader = entry.reader.lock().await;
        for value in [true, false, true] {
            set_tcp_socket_nodelay(&entry, value);
            let Some(NetReadHalf::Tcp(reader_tcp)) = reader.as_ref() else {
                panic!("expected TCP reader");
            };
            assert_eq!(reader_tcp.as_ref().nodelay().unwrap(), value);
        }
        drop(reader);
        drop(peer);
    }

    #[tokio::test]
    async fn tcp_set_nodelay_replays_after_simultaneous_locks() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let inner = Arc::new(NetInner::default());
        let id = insert_tcp_socket(&inner, stream).unwrap();
        let entry = inner.sockets.lock().unwrap().get(&id).unwrap().clone();
        let reader = entry.reader.lock().await;
        let writer = entry.writer.lock().await;

        set_tcp_socket_nodelay(&entry, true);
        {
            let ctrl = entry.tcp_ctrl.as_ref().unwrap().lock().unwrap();
            assert!(ctrl.nodelay_pending);
        }
        let Some(NetReadHalf::Tcp(r)) = reader.as_ref() else {
            panic!("expected TCP reader");
        };
        assert!(!r.as_ref().nodelay().unwrap());

        drop(writer);
        apply_pending_nodelay(&entry, r.as_ref());
        assert!(r.as_ref().nodelay().unwrap());
        {
            let ctrl = entry.tcp_ctrl.as_ref().unwrap().lock().unwrap();
            assert!(!ctrl.nodelay_pending);
        }

        drop(reader);
        drop(peer);
    }
}
