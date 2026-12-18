//! Tokio-backed `node:net`, `node:tls`, `node:dns`, and `node:tty` ops for V8.
//!
//! Enforces bounded socket/server tables, bounded read/write chunks, timeouts,
//! `SharedArrayBuffer` rejection, and fail-closed TLS verification via `rustls`
//! (`ring` provider + `webpki-roots` by default).

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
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
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};
pub(crate) use vaeljs_node_core::net::ServerAddressInfo;
use vaeljs_node_core::net::{
    DnsLookupEntry, DnsRecordType, DnsServiceEntry, SocketAddressInfo, build_dns_query,
    dns_data_to_json, dns_lookup_rows, dns_service, extract_peer_cert_metadata, ip_in_range,
    ip_in_subnet, is_ip, parse_dns_response_checked,
};
use vaeljs_node_core::tty::isatty;

/// Socket identifiers stay in the low half of `u32`; pending-dial cancel
/// tokens use the high-bit namespace so the two can never collide.
const CANCEL_TOKEN_NAMESPACE: u32 = 0x8000_0000;
const MAX_OPEN_SOCKETS: usize = 512;
const MAX_OPEN_SERVERS: usize = 64;
const MAX_OPEN_TLS_SOCKETS: usize = 512;
const MAX_OPEN_TLS_SERVERS: usize = 64;
const MAX_READ_CHUNK: usize = 64 * 1024;
const MAX_WRITE_CHUNK: usize = 16 * 1024 * 1024;
const MAX_DNS_PACKET_BYTES: usize = 4096;
const DNS_TIMEOUT: Duration = Duration::from_secs(5);
const DNS_LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONCURRENT_DNS_LOOKUPS: usize = 16;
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
    authorized: bool,
    authorization_error: Option<String>,
    cancel: watch::Sender<bool>,
    _fallback_admission: Option<Arc<OwnedSemaphorePermit>>,
}

enum TlsAcceptEvent {
    Stream(QueuedTlsSocket),
    Error(NetOpError),
}

/// RAII guard for an accepted TLS socket queued for delivery to JS `accept`.
///
/// The socket is registered in the global table before it enters the accept
/// channel. If the event is dropped without being delivered (listener closed,
/// receiver dropped, channel send failed, or the accept caller observed a
/// concurrent cancellation), `Drop` removes the socket and signals its
/// cancellation token so the socket cannot leak in the table.
///
/// The back-reference to [`NetInner`] is weak: the listener holds the accept
/// channel, which holds queued guards, so a strong reference here would form a
/// cycle (`NetInner` -> listener channel -> guard -> `NetInner`) and prevent
/// both the guard's `Drop` and [`NodeNetState`] teardown from running.
struct QueuedTlsSocket {
    inner: Weak<NetInner>,
    tls_id: u32,
    delivered: bool,
}

impl QueuedTlsSocket {
    fn new(inner: Arc<NetInner>, tls_id: u32) -> Self {
        Self {
            inner: Arc::downgrade(&inner),
            tls_id,
            delivered: false,
        }
    }

    /// Transfers ownership to JS as a live socket ID; disarms cleanup.
    fn deliver(mut self) -> u32 {
        self.delivered = true;
        self.tls_id
    }
}

impl Drop for QueuedTlsSocket {
    fn drop(&mut self) {
        if !self.delivered
            && let Some(inner) = self.inner.upgrade()
        {
            close_tls_socket(&inner, self.tls_id);
        }
    }
}

#[derive(Clone)]
struct TlsServerEntry {
    accepted_rx: Arc<AsyncMutex<mpsc::Receiver<TlsAcceptEvent>>>,
    addr: ServerAddressInfo,
    cancel: watch::Sender<bool>,
}

struct NetInner {
    next_id: AtomicU32,
    sockets: StdMutex<HashMap<u32, NetSocketEntry>>,
    servers: StdMutex<HashMap<u32, NetServerEntry>>,
    tls_sockets: StdMutex<HashMap<u32, TlsSocketEntry>>,
    tls_servers: StdMutex<HashMap<u32, TlsServerEntry>>,
    pending_dials: AtomicU32,
    dial_cancels: StdMutex<HashMap<u32, watch::Sender<bool>>>,
    cancelled_dials: StdMutex<HashSet<u32>>,
    dns_lookups: Arc<Semaphore>,
}

impl Default for NetInner {
    fn default() -> Self {
        Self {
            next_id: AtomicU32::new(0),
            sockets: StdMutex::new(HashMap::new()),
            servers: StdMutex::new(HashMap::new()),
            tls_sockets: StdMutex::new(HashMap::new()),
            tls_servers: StdMutex::new(HashMap::new()),
            pending_dials: AtomicU32::new(0),
            dial_cancels: StdMutex::new(HashMap::new()),
            cancelled_dials: StdMutex::new(HashSet::new()),
            dns_lookups: Arc::new(Semaphore::new(MAX_CONCURRENT_DNS_LOOKUPS)),
        }
    }
}

impl NetInner {
    fn alloc_id(&self) -> u32 {
        loop {
            let raw = self.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            let id = raw & !CANCEL_TOKEN_NAMESPACE;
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

fn os_limit_code(err: &io::Error) -> Option<&'static str> {
    // Values match the common Unix targets (Linux/BSD/macOS) and Winsock.
    match err.raw_os_error() {
        #[cfg(unix)]
        Some(24) => Some("EMFILE"),
        #[cfg(unix)]
        Some(23) => Some("ENFILE"),
        #[cfg(windows)]
        Some(10024) => Some("EMFILE"),
        #[cfg(windows)]
        Some(10023) => Some("ENFILE"),
        _ => None,
    }
}

fn io_err(context: &str, err: &io::Error) -> NetOpError {
    if let Some(code) = os_limit_code(err) {
        return NetOpError::new("Error", code, format!("{context} ({code})"));
    }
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

fn tcp_socket_addr_info(stream: &TcpStream) -> SocketAddressInfo {
    SocketAddressInfo::new(stream.local_addr().ok(), stream.peer_addr().ok())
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

async fn wait_for_watch_cancel(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Locks a writer half and shuts it down, racing both the lock acquisition and
/// the shutdown flush against socket cancellation.
///
/// If cancellation wins while the half holds the lock (for example a stalled
/// TLS `close_notify` flush), the writer half is dropped immediately so a
/// concurrent destroy can never leave the socket pinned open by this task.
async fn shutdown_writer_with_cancel<W: AsyncWrite + Unpin>(
    writer: &AsyncMutex<Option<W>>,
    cancel_rx: &mut watch::Receiver<bool>,
) {
    if *cancel_rx.borrow() {
        return;
    }
    let mut guard = tokio::select! {
        biased;
        _ = wait_for_watch_cancel(cancel_rx) => return,
        guard = writer.lock() => guard,
    };
    let cancelled = match *guard {
        Some(ref mut half) => {
            let shutdown = half.shutdown();
            tokio::pin!(shutdown);
            tokio::select! {
                biased;
                _ = wait_for_watch_cancel(cancel_rx) => true,
                _ = &mut shutdown => false,
            }
        }
        None => false,
    };
    if cancelled || *cancel_rx.borrow() {
        let _ = guard.take();
    }
}

async fn write_all_stream<W: AsyncWrite + Unpin>(
    writer: &mut W,
    data: &[u8],
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<u32, NetOpError> {
    if *cancel_rx.borrow() {
        return Err(node_err("ERR_STREAM_DESTROYED", "Socket is closed"));
    }
    {
        let write = writer.write_all(data);
        tokio::pin!(write);
        tokio::select! {
            biased;
            _ = wait_for_watch_cancel(cancel_rx) => {
                return Err(node_err("ERR_STREAM_DESTROYED", "Socket is closed"));
            }
            res = &mut write => {
                res.map_err(|e| io_err("socket write failed", &e))?;
            }
        }
    }
    {
        let flush = writer.flush();
        tokio::pin!(flush);
        tokio::select! {
            biased;
            _ = wait_for_watch_cancel(cancel_rx) => {
                return Err(node_err("ERR_STREAM_DESTROYED", "Socket is closed"));
            }
            res = &mut flush => {
                res.map_err(|e| io_err("socket flush failed", &e))?;
            }
        }
    }
    u32::try_from(data.len()).map_err(|_| node_err("ERR_OUT_OF_RANGE", "write length exceeds u32"))
}

// ---------------------------------------------------------------------------
// TTY & IP Classification Ops
// ---------------------------------------------------------------------------

#[op2(fast)]
pub(crate) fn op_node_tty_isatty(state: &mut OpState, fd: i32) -> bool {
    // The JS layer validates the full fd range before calling, so this
    // i32 conversion can never wrap an out-of-range value onto stdio.
    if let Some(sinks) = state.try_borrow::<crate::host_bridge::HostIoSinks>() {
        match fd {
            0 => {
                if let Some(forced) = sinks.force_tty {
                    return forced;
                }
                if let Some(stdin) = state.try_borrow::<vaeljs_builtins::stdio::Stdin>() {
                    return stdin.is_terminal();
                }
            }
            1 => return sinks.is_stdout_tty(),
            2 => return sinks.is_stderr_tty(),
            _ => {}
        }
    }
    isatty(i64::from(fd))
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
    #[serde(default)]
    cancel_token: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NetListenOpts {
    #[serde(default)]
    #[allow(dead_code)]
    ipv6_only: Option<bool>,
}

fn insert_tcp_socket(
    inner: &Arc<NetInner>,
    stream: TcpStream,
    reserved: bool,
) -> Result<u32, NetOpError> {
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
    let pending = inner.pending_dials.load(Ordering::Acquire) as usize;
    let total = map.len().saturating_add(pending);
    // A reserved dial already owns a slot in `pending_dials`, so insertion
    // merely converts it to an open socket; an accepted socket must still fit.
    if (reserved && total > MAX_OPEN_SOCKETS) || (!reserved && total >= MAX_OPEN_SOCKETS) {
        return Err(node_err("EMFILE", "maximum open sockets reached"));
    }
    map.insert(id, entry);
    if reserved {
        // The reservation is now represented by the open socket entry.
        inner.pending_dials.fetch_sub(1, Ordering::Release);
    }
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

/// Reserves one slot against the global socket cap before a dial starts so
/// thousands of in-flight connects cannot exhaust process file descriptors.
struct SocketReservation {
    inner: Arc<NetInner>,
    committed: bool,
}

impl SocketReservation {
    /// Converts the in-flight dial slot into the open socket that now holds it.
    fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for SocketReservation {
    fn drop(&mut self) {
        if !self.committed {
            self.inner.pending_dials.fetch_sub(1, Ordering::Release);
        }
    }
}

fn reserve_socket_slot(inner: &Arc<NetInner>) -> Result<SocketReservation, NetOpError> {
    let map = inner
        .sockets
        .lock()
        .map_err(|_| node_err("EIO", "socket table poisoned"))?;
    let pending = inner.pending_dials.load(Ordering::Acquire) as usize;
    if map.len().saturating_add(pending) >= MAX_OPEN_SOCKETS {
        return Err(node_err("EMFILE", "maximum open sockets reached"));
    }
    inner.pending_dials.fetch_add(1, Ordering::Release);
    Ok(SocketReservation {
        inner: Arc::clone(inner),
        committed: false,
    })
}

struct DialCancelGuard {
    inner: Arc<NetInner>,
    token: Option<u32>,
}

impl Drop for DialCancelGuard {
    fn drop(&mut self) {
        if let Some(token) = self.token {
            if let Ok(mut map) = self.inner.dial_cancels.lock() {
                map.remove(&token);
            }
            if let Ok(mut set) = self.inner.cancelled_dials.lock() {
                set.remove(&token);
            }
        }
    }
}

fn register_dial_cancel(
    inner: &Arc<NetInner>,
    token: Option<u32>,
) -> Result<(DialCancelGuard, Option<watch::Receiver<bool>>), NetOpError> {
    let Some(token) = token.filter(|token| *token >= CANCEL_TOKEN_NAMESPACE) else {
        return Ok((
            DialCancelGuard {
                inner: Arc::clone(inner),
                token: None,
            },
            None,
        ));
    };
    let already_cancelled = inner
        .cancelled_dials
        .lock()
        .map_err(|_| node_err("EIO", "dial cancel table poisoned"))?
        .remove(&token);
    if already_cancelled {
        let (tx, rx) = watch::channel(true);
        drop(tx);
        return Ok((
            DialCancelGuard {
                inner: Arc::clone(inner),
                token: None,
            },
            Some(rx),
        ));
    }
    let (tx, rx) = watch::channel(false);
    let mut map = inner
        .dial_cancels
        .lock()
        .map_err(|_| node_err("EIO", "dial cancel table poisoned"))?;
    if map.len() >= 4096 {
        return Ok((
            DialCancelGuard {
                inner: Arc::clone(inner),
                token: None,
            },
            None,
        ));
    }
    map.insert(token, tx);
    Ok((
        DialCancelGuard {
            inner: Arc::clone(inner),
            token: Some(token),
        },
        Some(rx),
    ))
}

fn cancel_pending_dial(inner: &Arc<NetInner>, token: u32) {
    if token < CANCEL_TOKEN_NAMESPACE {
        return;
    }
    let sender = inner
        .dial_cancels
        .lock()
        .ok()
        .and_then(|map| map.get(&token).cloned());
    if let Some(sender) = sender {
        let _ = sender.send(true);
    } else if let Ok(mut set) = inner.cancelled_dials.lock()
        && set.len() < 4096
    {
        set.insert(token);
    }
}

async fn wait_for_dial_cancel(rx: &mut Option<watch::Receiver<bool>>) {
    if let Some(rx) = rx {
        wait_for_watch_cancel(rx).await;
    } else {
        std::future::pending::<()>().await;
    }
}

async fn resolve_host_bounded(
    inner: &Arc<NetInner>,
    host: String,
    port: u16,
    cancel_rx: &mut Option<watch::Receiver<bool>>,
) -> Result<Vec<SocketAddr>, NetOpError> {
    let cancelled = || node_err("ECONNABORTED", "connect cancelled");
    let permit = tokio::select! {
        biased;
        _ = wait_for_dial_cancel(cancel_rx) => return Err(cancelled()),
        permit = inner.dns_lookups.clone().acquire_owned() => {
            permit.map_err(|_| node_err("EIO", "DNS resolver is unavailable"))?
        }
    };
    let join = tokio::task::spawn_blocking(move || {
        // The permit lives inside the blocking job: cancelling or timing out
        // the awaiting connect cannot release the slot while getaddrinfo is
        // still running on a blocking worker thread.
        let _permit = permit;
        use std::net::ToSocketAddrs as _;
        (host.as_str(), port)
            .to_socket_addrs()
            .map(|addrs| addrs.collect::<Vec<SocketAddr>>())
    });
    let lookup = tokio::time::timeout(DNS_LOOKUP_TIMEOUT, join);
    let resolved = tokio::select! {
        biased;
        _ = wait_for_dial_cancel(cancel_rx) => return Err(cancelled()),
        res = lookup => res,
    };
    match resolved {
        Err(_) => Err(node_err("ETIMEDOUT", "DNS lookup timed out")),
        Ok(Err(_)) => Err(node_err("EIO", "DNS lookup task failed")),
        Ok(Ok(Err(e))) => Err(io_err("getaddrinfo ENOTFOUND", &e)),
        Ok(Ok(Ok(addrs))) => Ok(addrs),
    }
}

#[op2]
pub(crate) async fn op_node_net_tcp_connect(
    state: Rc<RefCell<OpState>>,
    #[string] host: String,
    port: u16,
    #[serde] opts: Option<NetConnectOpts>,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    let reservation = reserve_socket_slot(&inner)?;
    if port == 0 {
        return Err(node_err(
            "ERR_SOCKET_BAD_PORT",
            "Port should be > 0 and < 65536",
        ));
    }
    let (family, cancel_token) = match &opts {
        Some(o) => (o.family, o.cancel_token),
        None => (None, None),
    };
    let (_cancel_guard, mut cancel_rx) = register_dial_cancel(&inner, cancel_token)?;
    let cancelled = || node_err("ECONNABORTED", "connect cancelled");
    if cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
        return Err(cancelled());
    }
    let addrs: Vec<SocketAddr> = resolve_host_bounded(&inner, host, port, &mut cancel_rx)
        .await?
        .into_iter()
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
        let attempt = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr));
        let result = tokio::select! {
            biased;
            _ = wait_for_dial_cancel(&mut cancel_rx) => return Err(cancelled()),
            res = attempt => res,
        };
        match result {
            Ok(Ok(stream)) => {
                let id = insert_tcp_socket(&inner, stream, true)?;
                // Convert the pending-dial reservation into this open socket
                // slot before the guard releases it.
                reservation.commit();
                return Ok(id);
            }
            Ok(Err(e)) => last_err = Some(io_err("TCP connect failed", &e)),
            Err(_) => last_err = Some(node_err("ETIMEDOUT", "TCP connect timed out")),
        }
    }
    Err(last_err.unwrap_or_else(|| node_err("ECONNREFUSED", "TCP connect failed")))
}

#[cfg(unix)]
fn insert_unix_stream(
    inner: &Arc<NetInner>,
    stream: UnixStream,
    reserved: bool,
) -> Result<u32, NetOpError> {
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
    let pending = inner.pending_dials.load(Ordering::Acquire) as usize;
    let total = map.len().saturating_add(pending);
    if (reserved && total > MAX_OPEN_SOCKETS) || (!reserved && total >= MAX_OPEN_SOCKETS) {
        return Err(node_err("EMFILE", "maximum open sockets reached"));
    }
    map.insert(id, entry);
    if reserved {
        inner.pending_dials.fetch_sub(1, Ordering::Release);
    }
    Ok(id)
}

#[cfg(unix)]
#[op2]
pub(crate) async fn op_node_net_unix_connect(
    state: Rc<RefCell<OpState>>,
    #[string] path: String,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    let reservation = reserve_socket_slot(&inner)?;
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, UnixStream::connect(&path))
        .await
        .map_err(|_| node_err("ETIMEDOUT", "Unix socket connect timed out"))?
        .map_err(|e| io_err("Unix socket connect failed", &e))?;
    let id = insert_unix_stream(&inner, stream, true)?;
    reservation.commit();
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

fn drop_net_socket_halves(entry: &NetSocketEntry) {
    if let Ok(mut guard) = entry.writer.try_lock() {
        let _ = guard.take();
    }
    if let Ok(mut guard) = entry.reader.try_lock() {
        let _ = guard.take();
    }
}

fn drop_tls_socket_halves(entry: &TlsSocketEntry) {
    if let Ok(mut guard) = entry.writer.try_lock() {
        let _ = guard.take();
    }
    if let Ok(mut guard) = entry.reader.try_lock() {
        let _ = guard.take();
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
    let mut cancel_rx = entry.cancel.subscribe();
    if *cancel_rx.borrow() {
        return Err(node_err("ERR_STREAM_DESTROYED", "Socket is closed"));
    }
    let mut writer_guard = tokio::select! {
        biased;
        _ = wait_for_watch_cancel(&mut cancel_rx) => {
            return Err(node_err("ERR_STREAM_DESTROYED", "Socket is closed"));
        }
        guard = entry.writer.lock() => guard,
    };
    let result = {
        let Some(ref mut half) = *writer_guard else {
            return Err(node_err(
                "ERR_STREAM_DESTROYED",
                "Socket write half is closed",
            ));
        };
        match half {
            NetWriteHalf::Tcp(w) => {
                apply_pending_nodelay(&entry, w.as_ref());
                write_all_stream(w, &bytes, &mut cancel_rx).await
            }
            #[cfg(unix)]
            NetWriteHalf::Unix(w) => write_all_stream(w, &bytes, &mut cancel_rx).await,
        }
    };
    if result.is_err() && *cancel_rx.borrow() {
        let _ = writer_guard.take();
    }
    result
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
    let removed = inner
        .sockets
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&socket_id));
    if let Some(entry) = removed {
        let _ = entry.cancel.send(true);
        drop_net_socket_halves(&entry);
    } else if socket_id >= 0x8000_0000 {
        // JS uses the high-bit dial-token namespace while connecting, before a
        // socket id exists, to cancel an in-flight dial through this op.
        cancel_pending_dial(&inner, socket_id);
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
        tcp_addr: Some(local.into()),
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
                    let sock_id = insert_tcp_socket(&inner, stream, false)?;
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
                    let sock_id = insert_unix_stream(&inner, stream, false)?;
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

#[derive(Debug, Default, Clone)]
struct VerifyOutcome {
    authorized: bool,
    authorization_error: Option<String>,
}

/// Records the real WebPKI verification result while optionally letting the
/// handshake continue when `rejectUnauthorized: false` was requested.
#[derive(Debug)]
struct RecordingVerifier {
    inner: Arc<dyn ServerCertVerifier>,
    allow_invalid: bool,
    outcome: Arc<StdMutex<VerifyOutcome>>,
}

impl RecordingVerifier {
    fn record(&self, authorized: bool, error: Option<&rustls::Error>) {
        if let Ok(mut outcome) = self.outcome.lock() {
            outcome.authorized = authorized;
            outcome.authorization_error = error.map(|err| authorization_error_code(err).to_owned());
        }
    }
}

impl ServerCertVerifier for RecordingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(verified) => {
                self.record(true, None);
                Ok(verified)
            }
            Err(err) => {
                self.record(false, Some(&err));
                if self.allow_invalid {
                    Ok(ServerCertVerified::assertion())
                } else {
                    Err(err)
                }
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

fn authorization_error_code(err: &rustls::Error) -> &'static str {
    use rustls::{CertificateError, Error};
    match err {
        Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
        ) => "ERR_TLS_CERT_ALTNAME_INVALID",
        Error::InvalidCertificate(CertificateError::UnknownIssuer) => {
            "UNABLE_TO_VERIFY_LEAF_SIGNATURE"
        }
        Error::InvalidCertificate(
            CertificateError::Expired | CertificateError::ExpiredContext { .. },
        ) => "CERT_HAS_EXPIRED",
        Error::InvalidCertificate(
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. },
        ) => "CERT_NOT_YET_VALID",
        Error::InvalidCertificate(CertificateError::Revoked) => "CERT_REVOKED",
        Error::InvalidCertificate(_) => "ERR_TLS_CERT_INVALID",
        _ => "ERR_TLS_HANDSHAKE_FAILED",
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
    pub(crate) peer_identity: Option<String>,
    pub(crate) ciphers: Option<String>,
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

fn build_tls_client_config_with_outcome(
    opts: &TlsConnectOpts,
) -> Result<(Arc<rustls::ClientConfig>, Arc<StdMutex<VerifyOutcome>>), NetOpError> {
    if opts.ciphers.is_some() {
        return Err(node_err(
            "ERR_NOT_IMPLEMENTED",
            "Custom TLS ciphers are unsupported",
        ));
    }
    let versions =
        select_protocol_versions(opts.min_version.as_deref(), opts.max_version.as_deref())?;
    // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let reject_unauth = opts.reject_unauthorized.unwrap_or(true);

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
    let native_verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::clone(&provider),
    )
    .build()
    .map_err(|_| {
        node_err(
            "ERR_TLS_CERT_ALTNAME_INVALID",
            "Failed to build TLS certificate verifier",
        )
    })?;
    let outcome = Arc::new(StdMutex::new(VerifyOutcome::default()));
    let inner: Arc<dyn ServerCertVerifier> = native_verifier;
    let verifier = Arc::new(RecordingVerifier {
        inner,
        allow_invalid: !reject_unauth,
        outcome: Arc::clone(&outcome),
    });

    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .map_err(|_| {
            node_err(
                "ERR_TLS_INVALID_PROTOCOL_VERSION",
                "Failed TLS version setup",
            )
        })?;
    let cfg = builder
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let mut config = if let (Some(cert_pems), Some(key_pem)) = (&opts.cert, &opts.key) {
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
    };

    if let Some(ref alpns) = opts.alpn_protocols {
        config.alpn_protocols = alpns.iter().map(|s| s.as_bytes().to_vec()).collect();
    }
    config.enable_sni = opts.servername.as_deref() != Some("");
    Ok((Arc::new(config), outcome))
}

#[cfg(feature = "node-http2")]
pub(crate) fn build_tls_client_config(
    opts: &TlsConnectOpts,
) -> Result<Arc<rustls::ClientConfig>, NetOpError> {
    build_tls_client_config_with_outcome(opts).map(|(config, _)| config)
}

fn insert_tls_stream(
    inner: &Arc<NetInner>,
    tls_stream: TlsStream<TcpStream>,
    fallback_admission: Option<OwnedSemaphorePermit>,
    client_outcome: Option<Arc<StdMutex<VerifyOutcome>>>,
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
    // A server peer certificate only reaches us through the configured client
    // verifier; a client reports the actual WebPKI outcome recorded during the
    // handshake, including when verification was optional.
    let (authorized, authorization_error) = match &tls_stream {
        TlsStream::Server(_) => (peer_cert_der.is_some(), None),
        TlsStream::Client(_) => client_outcome
            .as_ref()
            .and_then(|outcome| outcome.lock().ok().map(|state| state.clone()))
            .map(|state| (state.authorized, state.authorization_error))
            .unwrap_or((false, None)),
    };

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
        authorized,
        authorization_error,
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
        None,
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
    let (config, outcome) = build_tls_client_config_with_outcome(&opts)?;
    let identity = opts
        .peer_identity
        .or_else(|| opts.servername.filter(|name| !name.is_empty()));
    let server_name = ServerName::try_from(identity.unwrap_or_else(|| host.clone()))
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

    insert_tls_stream(&inner, TlsStream::Client(tls), None, Some(outcome))
}

#[op2]
pub(crate) async fn op_node_tls_upgrade(
    state: Rc<RefCell<OpState>>,
    socket_id: u32,
    #[serde] opts: TlsConnectOpts,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.tls_sockets,
        MAX_OPEN_TLS_SOCKETS,
        "maximum open TLS sockets reached",
    )?;
    let (config, outcome) = build_tls_client_config_with_outcome(&opts)?;
    let (r, w, server_name) = {
        let mut map = inner
            .sockets
            .lock()
            .map_err(|_| node_err("EIO", "socket table poisoned"))?;
        let entry = map
            .get(&socket_id)
            .cloned()
            .ok_or_else(|| node_err("ERR_STREAM_DESTROYED", "Base socket is closed"))?;
        let busy = |_| node_err("EBUSY", "Base socket has pending I/O");
        let mut reader = entry.reader.try_lock().map_err(busy)?;
        let mut writer = entry.writer.try_lock().map_err(busy)?;
        if !matches!(reader.as_ref(), Some(NetReadHalf::Tcp(_)))
            || !matches!(writer.as_ref(), Some(NetWriteHalf::Tcp(_)))
        {
            return Err(node_err(
                "ENOTSUP",
                "TLS upgrade requires a live TCP socket",
            ));
        }
        let identity = opts
            .peer_identity
            .or_else(|| opts.servername.filter(|name| !name.is_empty()))
            .or_else(|| entry.addr.into_remote_address())
            .ok_or_else(|| node_err("ERR_INVALID_ARG_VALUE", "TLS peer identity is unavailable"))?;
        let server_name = ServerName::try_from(identity)
            .map_err(|_| node_err("ERR_INVALID_ARG_VALUE", "Invalid TLS servername"))?;
        // Admission is the capability transition. No await or fallible
        // config/identity validation occurs between the check and withdrawal.
        map.remove(&socket_id);
        (reader.take(), writer.take(), server_name)
    };
    let tcp = match (r, w) {
        (Some(NetReadHalf::Tcp(rh)), Some(NetWriteHalf::Tcp(wh))) => rh
            .reunite(wh)
            .map_err(|_| node_err("EIO", "Failed to reunite TCP socket halves"))?,
        _ => unreachable!("live TCP halves checked before admission"),
    };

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
    insert_tls_stream(&inner, TlsStream::Client(tls), None, Some(outcome))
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
        addr: local.into(),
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
                        let err = io_err("TLS accept failed", &e);
                        let capacity_limited = matches!(err.code, "EMFILE" | "ENFILE");
                        let _ = accepted_tx.try_send(TlsAcceptEvent::Error(err));
                        if capacity_limited {
                            // Descriptor exhaustion is transient: keep the
                            // accept loop alive like Node's TCP loop instead of
                            // exiting permanently, with a short backoff.
                            tokio::select! {
                                biased;
                                _ = cancel_rx.changed() => break,
                                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                            }
                            continue;
                        }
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
                        Ok(Ok(tls)) => match insert_tls_stream(&inner_hs, TlsStream::Server(tls), None, None) {
                            Ok(tls_id) => TlsAcceptEvent::Stream(QueuedTlsSocket::new(
                                Arc::clone(&inner_hs),
                                tls_id,
                            )),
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
                tokio::select! {
                    biased;
                    // Dropping the pending send future drops `ev`; a queued
                    // socket guard removes and cancels the socket on drop.
                    _ = hs_cancel.changed() => {}
                    // On a closed receiver `SendError` owns and drops `ev`,
                    // so the same guard performs cleanup in every failure path.
                    res = tx.send(ev) => {
                        let _ = res;
                    }
                }
            });
        }
    });
    Ok(id)
}

fn close_tls_socket(inner: &Arc<NetInner>, tls_id: u32) {
    if let Ok(mut map) = inner.tls_sockets.lock()
        && let Some(entry) = map.remove(&tls_id)
    {
        let _ = entry.cancel.send(true);
    }
}

fn drain_tls_accept_queue(_inner: &Arc<NetInner>, rx: &mut mpsc::Receiver<TlsAcceptEvent>) {
    // Close the receiver first so a concurrent handshake task cannot publish a
    // new event after this drain (a pending send fails or is cancelled). Every
    // queued socket is an RAII guard, so dropping each event removes it from
    // the table; a permit holder that wins a multithreaded race still drops
    // its event with the receiver/channel and cleans up the same way.
    rx.close();
    while let Ok(event) = rx.try_recv() {
        drop(event);
    }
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
        drain_tls_accept_queue(&inner, &mut rx_guard);
        return Ok(None);
    }
    let result = tokio::select! {
        biased;
        _ = rx.changed() => Ok(None),
        ev = rx_guard.recv() => match ev {
            Some(TlsAcceptEvent::Stream(socket)) => Ok(Some(socket)),
            Some(TlsAcceptEvent::Error(err)) => Err(err),
            None => Ok(None),
        },
    };
    if *rx.borrow() {
        // Dropping an undelivered `QueuedTlsSocket` removes and cancels it.
        drop(result);
        drain_tls_accept_queue(&inner, &mut rx_guard);
        return Ok(None);
    }
    match result {
        Ok(Some(socket)) => Ok(Some(socket.deliver())),
        Ok(None) => Ok(None),
        Err(err) => Err(err),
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
    let mut cancel_rx = entry.cancel.subscribe();
    if *cancel_rx.borrow() {
        return Err(node_err("ERR_STREAM_DESTROYED", "TLS socket is closed"));
    }
    let mut writer_guard = tokio::select! {
        biased;
        _ = wait_for_watch_cancel(&mut cancel_rx) => {
            return Err(node_err("ERR_STREAM_DESTROYED", "TLS socket is closed"));
        }
        guard = entry.writer.lock() => guard,
    };
    let result = {
        let Some(ref mut half) = *writer_guard else {
            return Err(node_err("ERR_STREAM_DESTROYED", "TLS writer is closed"));
        };
        write_all_stream(half, &bytes, &mut cancel_rx).await
    };
    if result.is_err() && *cancel_rx.borrow() {
        let _ = writer_guard.take();
    }
    result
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
    let mut cancel_rx = entry.cancel.subscribe();
    shutdown_writer_with_cancel(&entry.writer, &mut cancel_rx).await;
    Ok(())
}

#[op2(fast)]
pub(crate) fn op_node_tls_close(state: &mut OpState, tls_id: u32) {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    if let Ok(mut map) = inner.tls_sockets.lock()
        && let Some(entry) = map.remove(&tls_id)
    {
        let _ = entry.cancel.send(true);
        drop_tls_socket_halves(&entry);
    }
}

#[op2(fast)]
pub(crate) fn op_node_tls_server_close(state: &mut OpState, server_id: u32) {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    let removed = inner
        .tls_servers
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&server_id));
    if let Some(entry) = removed {
        let _ = entry.cancel.send(true);
        // Accepted TLS sockets already queued in the channel must be
        // removed from the global table after the server is gone.
        if let Ok(mut rx) = entry.accepted_rx.try_lock() {
            drain_tls_accept_queue(&inner, &mut rx);
        }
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

/// TLS verification result exposed to the `node:tls` socket facade.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TlsAuthorizationInfo {
    authorized: bool,
    authorization_error: Option<String>,
}

#[op2]
#[serde]
pub(crate) fn op_node_tls_get_authorized(
    state: &mut OpState,
    tls_id: u32,
) -> Option<TlsAuthorizationInfo> {
    state
        .borrow::<NodeNetState>()
        .inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|sockets| {
            sockets.get(&tls_id).map(|entry| TlsAuthorizationInfo {
                authorized: entry.authorized,
                authorization_error: entry.authorization_error.clone(),
            })
        })
}

#[op2]
#[serde]
pub(crate) fn op_node_tls_root_certificates() -> Vec<String> {
    vaeljs_node_core::net::tls_root_certificates_pem()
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

    let seen = dns_lookup_rows(addrs, family);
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
    Ok(dns_service(ip, port))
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

    #[test]
    fn in_flight_dial_slots_are_capped_and_reusable() {
        let inner = Arc::new(NetInner::default());
        let mut reservations = Vec::new();
        for _ in 0..MAX_OPEN_SOCKETS {
            reservations.push(reserve_socket_slot(&inner).expect("slot within cap"));
        }
        let err = match reserve_socket_slot(&inner) {
            Ok(_) => panic!("slot beyond cap must be rejected"),
            Err(err) => err,
        };
        assert_eq!(err.code, "EMFILE");
        reservations.pop();
        let extra = reserve_socket_slot(&inner).expect("slot freed after drop");
        drop(extra);
    }

    #[tokio::test]
    async fn accepted_sockets_share_cap_with_pending_dials() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let inner = Arc::new(NetInner::default());
        let mut reservations = Vec::new();
        for _ in 0..(MAX_OPEN_SOCKETS - 1) {
            reservations.push(reserve_socket_slot(&inner).expect("slot within cap"));
        }
        let peer = TcpStream::connect(addr).await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let id = insert_tcp_socket(&inner, stream, false).expect("last shared slot accepted");
        assert_eq!(
            inner.pending_dials.load(Ordering::Acquire),
            (MAX_OPEN_SOCKETS - 1) as u32
        );
        let peer2 = TcpStream::connect(addr).await.unwrap();
        let (stream2, _) = listener.accept().await.unwrap();
        let err = match insert_tcp_socket(&inner, stream2, false) {
            Ok(_) => panic!("accepted socket must respect pending dials"),
            Err(err) => err,
        };
        assert_eq!(err.code, "EMFILE");
        drop(reservations);
        let peer3 = TcpStream::connect(addr).await.unwrap();
        let (stream3, _) = listener.accept().await.unwrap();
        let id3 =
            insert_tcp_socket(&inner, stream3, false).expect("slot recovered after dials end");
        assert_ne!(id, id3);
        drop((peer, peer2, peer3));
    }

    #[tokio::test]
    async fn dial_reservation_converts_to_open_socket_without_leaking_a_slot() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let inner = Arc::new(NetInner::default());
        let reservation = reserve_socket_slot(&inner).expect("reserve dial");
        assert_eq!(inner.pending_dials.load(Ordering::Acquire), 1);
        let id = insert_tcp_socket(&inner, stream, true).expect("dial insert");
        reservation.commit();
        assert_eq!(inner.pending_dials.load(Ordering::Acquire), 0);
        assert!(inner.sockets.lock().unwrap().contains_key(&id));
        let mut reservations = Vec::new();
        for _ in 0..(MAX_OPEN_SOCKETS - 1) {
            reservations.push(reserve_socket_slot(&inner).expect("remaining slot"));
        }
        assert!(reserve_socket_slot(&inner).is_err());
        drop(peer);
    }

    #[tokio::test]
    async fn pending_dial_cancellation_is_observable_before_and_after_registration() {
        let inner = Arc::new(NetInner::default());
        let low = CANCEL_TOKEN_NAMESPACE - 1;
        let (guard, rx) = register_dial_cancel(&inner, Some(low)).expect("register");
        assert!(
            rx.is_none(),
            "low-bit socket namespace cannot be a cancel token"
        );
        drop(guard);

        let first = CANCEL_TOKEN_NAMESPACE + 41;
        cancel_pending_dial(&inner, first);
        let (guard, rx) = register_dial_cancel(&inner, Some(first)).expect("register");
        assert!(rx.as_ref().is_some_and(|rx| *rx.borrow()));
        drop(guard);

        let second = CANCEL_TOKEN_NAMESPACE + 42;
        let (guard, mut rx) = register_dial_cancel(&inner, Some(second)).expect("register");
        cancel_pending_dial(&inner, second);
        tokio::time::timeout(Duration::from_secs(1), wait_for_dial_cancel(&mut rx))
            .await
            .expect("cancellation observed");
        drop(guard);
    }

    #[test]
    fn socket_ids_never_enter_the_cancel_token_namespace() {
        let inner = Arc::new(NetInner::default());
        inner.next_id.store(0x7fff_fffe, Ordering::Relaxed);
        let last_low = inner.alloc_id();
        assert_eq!(last_low, 0x7fff_ffff);
        let wrapped = inner.alloc_id();
        assert_eq!(wrapped, 1);
        assert!(wrapped < CANCEL_TOKEN_NAMESPACE);
    }

    #[test]
    fn os_descriptor_exhaustion_maps_to_emfile_or_enfile() {
        #[cfg(unix)]
        {
            assert_eq!(
                io_err("accept failed", &io::Error::from_raw_os_error(24)).code,
                "EMFILE"
            );
            assert_eq!(
                io_err("accept failed", &io::Error::from_raw_os_error(23)).code,
                "ENFILE"
            );
        }
        assert_eq!(
            io_err("other", &io::Error::from_raw_os_error(0)).code,
            "EIO"
        );
    }

    fn insert_fake_tls_socket(inner: &Arc<NetInner>, id: u32) -> watch::Receiver<bool> {
        let (cancel, cancel_rx) = watch::channel(false);
        inner.tls_sockets.lock().unwrap().insert(
            id,
            TlsSocketEntry {
                reader: Arc::new(AsyncMutex::new(None)),
                writer: Arc::new(AsyncMutex::new(None)),
                addr: SocketAddressInfo::default(),
                alpn: None,
                protocol: None,
                peer_cert_der: None,
                authorized: false,
                authorization_error: None,
                cancel,
                _fallback_admission: None,
            },
        );
        cancel_rx
    }

    #[test]
    fn closing_tls_listener_drains_queued_accepts_and_rejects_late_sends() {
        let inner = Arc::new(NetInner::default());
        let id = inner.alloc_id();
        let mut cancel_rx = insert_fake_tls_socket(&inner, id);
        let (tx, mut rx) = mpsc::channel(2);
        tx.try_send(TlsAcceptEvent::Stream(QueuedTlsSocket::new(
            Arc::clone(&inner),
            id,
        )))
        .unwrap();
        tx.try_send(TlsAcceptEvent::Error(node_err("EMFILE", "limit")))
            .unwrap();
        drain_tls_accept_queue(&inner, &mut rx);
        assert!(!inner.tls_sockets.lock().unwrap().contains_key(&id));
        assert!(*cancel_rx.borrow_and_update());
        let late = inner.alloc_id();
        let _late_cancel = insert_fake_tls_socket(&inner, late);
        assert!(matches!(
            tx.try_send(TlsAcceptEvent::Stream(QueuedTlsSocket::new(
                Arc::clone(&inner),
                late,
            ))),
            Err(mpsc::error::TrySendError::Closed(_))
        ));
        // The rejected send error dropped the guard, which cleaned up `late`.
        assert!(!inner.tls_sockets.lock().unwrap().contains_key(&late));
    }

    #[test]
    fn dropping_net_state_with_queued_tls_socket_breaks_arc_cycle() {
        let inner = Arc::new(NetInner::default());
        let weak = Arc::downgrade(&inner);
        let tls_id = inner.alloc_id();
        let mut cancel_rx = insert_fake_tls_socket(&inner, tls_id);

        // Mirror the real listener layout: `NetInner::tls_servers` owns the
        // receiver whose channel holds the undelivered `QueuedTlsSocket`.
        let (tx, rx) = mpsc::channel(2);
        let (server_cancel, _server_cancel_rx) = watch::channel(false);
        inner.tls_servers.lock().unwrap().insert(
            1,
            TlsServerEntry {
                accepted_rx: Arc::new(AsyncMutex::new(rx)),
                addr: SocketAddr::from(([127, 0, 0, 1], 0)).into(),
                cancel: server_cancel,
            },
        );
        tx.try_send(TlsAcceptEvent::Stream(QueuedTlsSocket::new(
            Arc::clone(&inner),
            tls_id,
        )))
        .unwrap();
        drop(tx);

        let state = NodeNetState {
            inner: Arc::clone(&inner),
        };
        drop(inner);
        assert_eq!(
            weak.strong_count(),
            1,
            "queued guard must not strongly own NetInner"
        );
        drop(state);
        assert_eq!(
            weak.strong_count(),
            0,
            "dropping NodeNetState must release NetInner despite the queued accept"
        );
        assert!(*cancel_rx.borrow_and_update());
    }

    #[test]
    fn queued_tls_socket_guard_cleans_up_undelivered_and_disarms_when_delivered() {
        let inner = Arc::new(NetInner::default());
        let undelivered = inner.alloc_id();
        let mut undelivered_cancel = insert_fake_tls_socket(&inner, undelivered);
        drop(QueuedTlsSocket::new(Arc::clone(&inner), undelivered));
        assert!(!inner.tls_sockets.lock().unwrap().contains_key(&undelivered));
        assert!(*undelivered_cancel.borrow_and_update());

        let delivered = inner.alloc_id();
        let delivered_cancel = insert_fake_tls_socket(&inner, delivered);
        let guard = QueuedTlsSocket::new(Arc::clone(&inner), delivered);
        assert_eq!(guard.deliver(), delivered);
        assert!(inner.tls_sockets.lock().unwrap().contains_key(&delivered));
        assert!(!*delivered_cancel.borrow());
    }

    #[test]
    fn root_certificates_are_real_pem_certificates() {
        let roots = vaeljs_node_core::net::tls_root_certificates_pem();
        assert!(roots.len() > 50);
        for pem in roots.iter().take(8) {
            assert!(pem.starts_with("-----BEGIN CERTIFICATE-----\n"));
            assert!(
                CertificateDer::pem_slice_iter(pem.as_bytes())
                    .next()
                    .is_some_and(|cert| cert.is_ok())
            );
        }
    }

    struct StalledShutdown;

    impl AsyncWrite for StalledShutdown {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buf: &[u8],
        ) -> std::task::Poll<io::Result<usize>> {
            std::task::Poll::Pending
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Pending
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            std::task::Poll::Pending
        }
    }

    #[tokio::test]
    async fn cancelled_tls_shutdown_drops_locked_writer_promptly() {
        let writer = Arc::new(AsyncMutex::new(Some(StalledShutdown)));
        let task_writer = Arc::clone(&writer);
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        let task = tokio::spawn(async move {
            shutdown_writer_with_cancel(&task_writer, &mut cancel_rx).await;
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        cancel_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("cancelled shutdown must return promptly")
            .expect("shutdown task join");
        assert!(
            writer.lock().await.is_none(),
            "cancelled shutdown must drop the locked writer half"
        );
    }

    #[tokio::test]
    async fn cancelled_write_returns_promptly_instead_of_stalling() {
        let (mut writer, _reader) = tokio::io::duplex(8);
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        let data = vec![0x7au8; 1024 * 1024];
        let task =
            tokio::spawn(async move { write_all_stream(&mut writer, &data, &mut cancel_rx).await });
        tokio::time::sleep(Duration::from_millis(10)).await;
        cancel_tx.send(true).unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("cancelled write must return promptly")
            .expect("task join");
        let err = outcome.expect_err("cancelled write should fail");
        assert_eq!(err.code, "ERR_STREAM_DESTROYED");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_dial_reservation_shares_open_socket_cap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sock");
        let listener = UnixListener::bind(&path).unwrap();
        let peer = UnixStream::connect(&path).await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let inner = Arc::new(NetInner::default());
        let mut reservations = Vec::new();
        for _ in 0..(MAX_OPEN_SOCKETS - 1) {
            reservations.push(reserve_socket_slot(&inner).expect("slot within cap"));
        }
        let reservation = reserve_socket_slot(&inner).expect("last shared slot");
        let id = insert_unix_stream(&inner, stream, true).expect("reserved unix dial insert");
        reservation.commit();
        assert!(inner.sockets.lock().unwrap().contains_key(&id));
        assert_eq!(
            inner.pending_dials.load(Ordering::Acquire),
            (MAX_OPEN_SOCKETS - 1) as u32
        );
        let peer2 = UnixStream::connect(&path).await.unwrap();
        let (stream2, _) = listener.accept().await.unwrap();
        let err = match insert_unix_stream(&inner, stream2, false) {
            Ok(_) => panic!("accepted unix socket must respect cap"),
            Err(err) => err,
        };
        assert_eq!(err.code, "EMFILE");
        drop(reservations);
        drop(peer);
        drop(peer2);
    }

    #[tokio::test]
    async fn tcp_set_nodelay_applies_while_reader_is_parked() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let inner = Arc::new(NetInner::default());
        let id = insert_tcp_socket(&inner, stream, false).unwrap();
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
        let id = insert_tcp_socket(&inner, stream, false).unwrap();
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
