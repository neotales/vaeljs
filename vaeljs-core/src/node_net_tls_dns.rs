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
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpSocket, TcpStream, UdpSocket};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Mutex as AsyncMutex, OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};
pub(crate) use vaeljs_node_core::net::ServerAddressInfo;
use vaeljs_node_core::net::{
    DnsLookupEntry, DnsRecordType, DnsResponse, DnsServiceEntry, SocketAddressInfo,
    build_dns_query, dns_answers_to_json, dns_lookup_rows_hints, dns_service,
    extract_peer_cert_metadata, ip_in_range, ip_in_subnet, is_ip, parse_dns_response_checked,
};
use vaeljs_node_core::tty::isatty;
use zeroize::Zeroize as _;

/// Socket identifiers stay in the low half of `u32`; pending-dial cancel
/// tokens use the high-bit namespace so the two can never collide.
const CANCEL_TOKEN_NAMESPACE: u32 = 0x8000_0000;

/// Per-isolate socket cap, sized from the process fd limit in node-core.
fn max_open_sockets() -> usize {
    vaeljs_node_core::net::max_open_sockets()
}

/// Per-isolate listener cap, sized from the process fd limit in node-core.
fn max_open_servers() -> usize {
    vaeljs_node_core::net::max_open_servers()
}
const MAX_READ_CHUNK: usize = 64 * 1024;
const MAX_WRITE_CHUNK: usize = 16 * 1024 * 1024;
const MAX_DNS_PACKET_BYTES: usize = 4096;
const DNS_TIMEOUT: Duration = Duration::from_secs(5);
const DNS_LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONCURRENT_DNS_LOOKUPS: usize = 16;
/// Maximum concurrent DNS wire queries per isolate (matches Lite).
const MAX_DNS: usize = 64;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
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
    /// Bumped by a TLS upgrade to cancel only the parked read so the socket
    /// halves can be transferred without destroying the plain socket.
    transfer: watch::Sender<u64>,
}

struct TcpSocketCtrl {
    nodelay: bool,
    nodelay_pending: bool,
    keepalive: bool,
    keepalive_delay_ms: u64,
    keepalive_pending: bool,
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
    #[cfg(unix)]
    unix_inode: Option<(u64, u64)>,
    cancel: watch::Sender<bool>,
}

#[derive(Clone)]
struct TlsSocketEntry {
    reader: Arc<AsyncMutex<Option<ReadHalf<TlsStream<TcpStream>>>>>,
    writer: Arc<AsyncMutex<Option<WriteHalf<TlsStream<TcpStream>>>>>,
    tcp_ctrl: Arc<StdMutex<TcpSocketCtrl>>,
    /// Dup'd underlying TCP socket for control options (keepalive/nodelay/
    /// linger) that cannot be reached through the split TLS halves.
    tcp_handle: Option<Arc<std::net::TcpStream>>,
    addr: SocketAddressInfo,
    alpn: Option<String>,
    protocol: Option<String>,
    peer_chain_der: Vec<Vec<u8>>,
    peer_metadata: Option<Arc<serde_json::Value>>,
    own_metadata: Option<Arc<serde_json::Value>>,
    cipher: Option<String>,
    cipher_standard: Option<String>,
    resumed: bool,
    session_token: Vec<u8>,
    servername: Option<String>,
    ephemeral_key: Option<String>,
    authorized: bool,
    authorization_error: Option<String>,
    cancel: watch::Sender<bool>,
    _fallback_admission: Option<Arc<OwnedSemaphorePermit>>,
}

/// Verification inputs captured when a client config is built, used to
/// re-verify `conn.peer_certificates()` directly at handshake completion
/// (C1). There is deliberately NO shared side-channel outcome map: rustls
/// skips the verifier callback on session resumption, and a leaf-keyed map
/// races between concurrent handshakes presenting the same cert — both
/// cases previously fell back to `authorized: true` for untrusted certs.
/// Holding the *inner* native verifier lets finalization re-run the exact
/// same WebPKI check against the completed connection's peer chain.
#[derive(Clone)]
struct ClientAuthContext {
    reject_unauthorized: bool,
    skip_name_check: bool,
    verifier: Arc<dyn ServerCertVerifier>,
    /// Per-connection name to verify against (configs are cached across
    /// server names, so this cannot live in the cached context).
    server_name: Option<ServerName<'static>>,
}

/// Server-side verification inputs captured at listen time (C1): the same
/// verifier the handshake used, retained per listener for re-verification
/// of `conn.peer_certificates()` when handshakes are permissive.
#[derive(Clone)]
pub(crate) struct ServerAuthContext {
    request_cert: bool,
    verifier: Option<Arc<dyn ClientCertVerifier>>,
    /// True only for the `requestCert` + no-CA + `rejectUnauthorized:
    /// false` shape, where the handshake verifier accepts any cert and
    /// finalization must re-verify to report `authorized` honestly. For a
    /// configured CA, rustls already rejects invalid presented certs, so a
    /// completed strict handshake with a peer cert means verified.
    permissive_accept_any: bool,
}

/// Bounded TLS client-config cache (H5): SHA-256 fingerprint keys, FIFO
/// eviction at [`MAX_TLS_CLIENT_CONFIGS`] entries.
struct TlsClientConfigCacheInner {
    map: HashMap<String, (Arc<rustls::ClientConfig>, Arc<ClientAuthContext>)>,
    order: std::collections::VecDeque<String>,
}

type TlsClientConfigCache = Arc<StdMutex<TlsClientConfigCacheInner>>;

const MAX_TLS_CLIENT_CONFIGS: usize = 64;
const MAX_TLS_SNI_CONTEXTS: usize = 64;
const MAX_TLS_SNI_PEM_BYTES: usize = 4 * 1024 * 1024;
const MAX_TLS_SESSION_STORES: usize = 64;

/// Per-isolate session stores keyed by the opaque token `getSession()`
/// returned for a completed connection (REV-3). A supplied `session` only
/// resumes when its token is present here; omitted/bogus sessions get a
/// fresh store and never resume someone else's session.
type TlsSessionStores = Arc<
    StdMutex<std::collections::HashMap<Vec<u8>, Arc<rustls::client::ClientSessionMemoryCache>>>,
>;

fn fresh_session_store() -> Arc<rustls::client::ClientSessionMemoryCache> {
    Arc::new(rustls::client::ClientSessionMemoryCache::new(1024))
}

fn select_session_store(
    stores: &TlsSessionStores,
    session: Option<&[u8]>,
) -> Arc<rustls::client::ClientSessionMemoryCache> {
    if let Some(token) = session
        && let Ok(map) = stores.lock()
        && let Some(store) = map.get(token)
    {
        return store.clone();
    }
    fresh_session_store()
}

fn register_session_store(
    stores: &TlsSessionStores,
    token: &[u8],
    store: Arc<rustls::client::ClientSessionMemoryCache>,
) {
    if token.is_empty() {
        return;
    }
    if let Ok(mut map) = stores.lock() {
        if !map.contains_key(token)
            && map.len() >= MAX_TLS_SESSION_STORES
            && let Some(oldest) = map.keys().next().cloned()
        {
            map.remove(&oldest);
        }
        map.insert(token.to_vec(), store);
    }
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
    /// NDNS-01: bounds concurrent `dnsUdpQuery` operations (sockets,
    /// tasks, response buffers) per isolate, mirroring Lite's MAX_DNS.
    dns_queries: Arc<Semaphore>,
    /// NDNS-04: in-flight wire queries by JS-supplied cancel token.
    dns_cancels: StdMutex<HashMap<u32, watch::Sender<bool>>>,
    tls_client_configs: TlsClientConfigCache,
    tls_session_stores: TlsSessionStores,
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
            dns_queries: Arc::new(Semaphore::new(MAX_DNS)),
            dns_cancels: StdMutex::new(HashMap::new()),
            tls_client_configs: Arc::new(StdMutex::new(TlsClientConfigCacheInner {
                map: HashMap::new(),
                order: std::collections::VecDeque::new(),
            })),
            tls_session_stores: Arc::new(StdMutex::new(HashMap::new())),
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
                close_net_server_entry(&entry);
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
        // Teardown must not depend on the `Arc` strong count: TLS listener
        // tasks legitimately hold clones for the listener's lifetime, which
        // would otherwise skip the cancel sweep entirely (NTLS-12). Closing
        // drains the tables and signals every entry; background tasks then
        // observe cancellation and exit, releasing their clones.
        self.inner.close_all();
    }
}

/// Cancels a removed net server entry and unlinks its Unix socket file when
/// the path still refers to the inode captured at bind time.
fn close_net_server_entry(entry: &NetServerEntry) {
    let _ = entry.cancel.send(true);
    #[cfg(unix)]
    if let Some(path) = &entry.unix_path {
        vaeljs_node_core::net::unlink_unix_socket_if_same(path, entry.unix_inode);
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
    remote_address: Option<String>,
    remote_port: Option<u16>,
}

impl NetOpError {
    fn new(class: &'static str, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            code,
            message: message.into(),
            remote_address: None,
            remote_port: None,
        }
    }

    /// Attaches the remote peer endpoint (used for `tlsClientError` sockets).
    fn with_remote(mut self, remote: Option<SocketAddr>) -> Self {
        if let Some(addr) = remote {
            self.remote_address = Some(addr.ip().to_string());
            self.remote_port = Some(addr.port());
        }
        self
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
        let mut properties: Vec<(Cow<'static, str>, PropertyValue)> = vec![(
            Cow::Borrowed("code"),
            PropertyValue::String(Cow::Borrowed(self.code)),
        )];
        if let Some(remote) = &self.remote_address {
            properties.push((
                Cow::Borrowed("remoteAddress"),
                PropertyValue::String(Cow::Owned(remote.clone())),
            ));
        }
        if let Some(port) = self.remote_port {
            properties.push((
                Cow::Borrowed("remotePort"),
                PropertyValue::Number(f64::from(port)),
            ));
        }
        Box::new(properties.into_iter())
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
    mut transfer_rx: Option<&mut watch::Receiver<u64>>,
) -> Result<ReadBytesOutcome, NetOpError> {
    // Uninitialized spare capacity: the kernel copy overwrites the received
    // prefix, so the 64 KiB buffer is neither zero-filled nor shrunk per read.
    let mut buf: Vec<u8> = Vec::with_capacity(MAX_READ_CHUNK);
    let mut read_buf = tokio::io::ReadBuf::uninit(buf.spare_capacity_mut());
    let transfer_generation = transfer_rx.as_ref().map(|rx| *rx.borrow());
    loop {
        if *cancel_rx.borrow() {
            return Ok(ReadBytesOutcome::Eof);
        }
        if let (Some(rx), Some(generation)) = (transfer_rx.as_ref(), transfer_generation)
            && *rx.borrow() != generation
        {
            return Err(node_err(
                "ERR_TLS_TRANSFERRED",
                "Socket read transferred to TLS upgrade",
            ));
        }
        tokio::select! {
            biased;
            _ = cancel_rx.changed() => {
                return Ok(ReadBytesOutcome::Eof);
            }
            _ = async {
                match transfer_rx.as_mut() {
                    Some(rx) => { let _ = rx.changed().await; }
                    None => std::future::pending::<()>().await,
                }
            } => {
                return Err(node_err(
                    "ERR_TLS_TRANSFERRED",
                    "Socket read transferred to TLS upgrade",
                ));
            }
            res = reader.read_buf(&mut read_buf) => {
                match res {
                    Ok(n) => {
                        if n == 0 {
                            return Ok(ReadBytesOutcome::Eof);
                        }
                        // Copy exactly the filled prefix into a right-sized
                        // allocation (no 64 KiB zero-fill, no shrink copy).
                        let chunk = read_buf.filled().to_vec();
                        let _ = buf;
                        return Ok(ReadBytesOutcome::Chunk(chunk));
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
    #[serde(default)]
    local_address: Option<String>,
    #[serde(default)]
    local_port: Option<u16>,
    #[serde(default)]
    auto_select_family: Option<bool>,
    #[serde(default)]
    auto_select_family_attempt_timeout: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UnixListenOpts {
    // Only the Unix listener reads these (to widen socket permissions);
    // on other platforms the opts are accepted and ignored.
    #[cfg(unix)]
    #[serde(default)]
    readable_all: Option<bool>,
    #[cfg(unix)]
    #[serde(default)]
    writable_all: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NetListenOpts {
    #[serde(default)]
    ipv6_only: Option<bool>,
}

fn insert_tcp_socket(
    inner: &Arc<NetInner>,
    stream: TcpStream,
    reserved: bool,
    attempted: Vec<String>,
) -> Result<u32, NetOpError> {
    // Match `node:net`: Nagle's algorithm remains enabled unless requested.
    let _ = stream.set_nodelay(false);
    let addr = tcp_socket_addr_info(&stream).with_attempted_addresses(attempted);
    let (r, w) = stream.into_split();
    let (cancel, _) = watch::channel(false);
    let (transfer, _) = watch::channel(0u64);
    let id = inner.alloc_id();
    let entry = NetSocketEntry {
        reader: Arc::new(AsyncMutex::new(Some(NetReadHalf::Tcp(r)))),
        writer: Arc::new(AsyncMutex::new(Some(NetWriteHalf::Tcp(w)))),
        tcp_ctrl: Some(Arc::new(StdMutex::new(TcpSocketCtrl {
            nodelay: false,
            nodelay_pending: false,
            keepalive: false,
            keepalive_delay_ms: 0,
            keepalive_pending: false,
        }))),
        addr,
        cancel,
        transfer,
    };
    let mut map = inner
        .sockets
        .lock()
        .map_err(|_| node_err("EIO", "socket table poisoned"))?;
    let pending = inner.pending_dials.load(Ordering::Acquire) as usize;
    let total = map.len().saturating_add(pending);
    // A reserved dial already owns a slot in `pending_dials`, so insertion
    // merely converts it to an open socket; an accepted socket must still fit.
    if (reserved && total > max_open_sockets()) || (!reserved && total >= max_open_sockets()) {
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
    apply_pending_tcp_ctrl(entry.tcp_ctrl.as_ref(), stream);
}

/// Replays pending `TCP_NODELAY` / `SO_KEEPALIVE` settings recorded while
/// both socket halves were locked by in-flight I/O.
fn apply_pending_tcp_ctrl_impl(
    ctrl: &Arc<StdMutex<TcpSocketCtrl>>,
    apply_nodelay: &dyn Fn(bool),
    apply_keepalive: &dyn Fn(bool, u64),
) {
    let Ok(mut ctrl) = ctrl.lock() else { return };
    if ctrl.nodelay_pending {
        apply_nodelay(ctrl.nodelay);
        ctrl.nodelay_pending = false;
    }
    if ctrl.keepalive_pending {
        apply_keepalive(ctrl.keepalive, ctrl.keepalive_delay_ms);
        ctrl.keepalive_pending = false;
    }
}

fn apply_pending_tcp_ctrl(ctrl: Option<&Arc<StdMutex<TcpSocketCtrl>>>, stream: &TcpStream) {
    let Some(ctrl) = ctrl else { return };
    apply_pending_tcp_ctrl_impl(
        ctrl,
        &|nodelay| {
            let _ = stream.set_nodelay(nodelay);
        },
        &|enable, delay_ms| {
            let _ = vaeljs_node_core::net::tcp_set_keepalive(stream, enable, delay_ms);
        },
    );
}

fn apply_pending_tcp_ctrl_std(
    ctrl: Option<&Arc<StdMutex<TcpSocketCtrl>>>,
    stream: &std::net::TcpStream,
) {
    let Some(ctrl) = ctrl else { return };
    apply_pending_tcp_ctrl_impl(
        ctrl,
        &|nodelay| {
            let _ = vaeljs_node_core::net::tcp_set_nodelay(stream, nodelay);
        },
        &|enable, delay_ms| {
            let _ = vaeljs_node_core::net::tcp_set_keepalive(stream, enable, delay_ms);
        },
    );
}

/// Records TCP keep-alive settings and marks them pending; the caller then
/// applies them to whichever half it can lock.
fn set_tcp_socket_keepalive(ctrl: &Arc<StdMutex<TcpSocketCtrl>>, enable: bool, delay_ms: u64) {
    if let Ok(mut c) = ctrl.lock() {
        c.keepalive = enable;
        c.keepalive_delay_ms = delay_ms;
        c.keepalive_pending = true;
    }
}

fn finish_tcp_keepalive(ctrl: &Arc<StdMutex<TcpSocketCtrl>>, enable: bool, delay_ms: u64) {
    if let Ok(mut c) = ctrl.lock()
        && c.keepalive == enable
        && c.keepalive_delay_ms == delay_ms
    {
        c.keepalive_pending = false;
    }
}

fn set_net_socket_keepalive(entry: &NetSocketEntry, enable: bool, delay_ms: u64) {
    let Some(ctrl) = &entry.tcp_ctrl else { return };
    set_tcp_socket_keepalive(ctrl, enable, delay_ms);
    let mut applied = false;
    if let Ok(guard) = entry.reader.try_lock()
        && let Some(NetReadHalf::Tcp(ref r)) = *guard
    {
        let _ = vaeljs_node_core::net::tcp_set_keepalive(r.as_ref(), enable, delay_ms);
        applied = true;
    }
    if let Ok(guard) = entry.writer.try_lock()
        && let Some(NetWriteHalf::Tcp(ref w)) = *guard
    {
        let _ = vaeljs_node_core::net::tcp_set_keepalive(w.as_ref(), enable, delay_ms);
        applied = true;
    }
    if applied {
        finish_tcp_keepalive(ctrl, enable, delay_ms);
    }
}

fn set_tls_socket_keepalive(entry: &TlsSocketEntry, enable: bool, delay_ms: u64) {
    set_tcp_socket_keepalive(&entry.tcp_ctrl, enable, delay_ms);
    if let Some(handle) = &entry.tcp_handle {
        let _ = vaeljs_node_core::net::tcp_set_keepalive(&**handle, enable, delay_ms);
        finish_tcp_keepalive(&entry.tcp_ctrl, enable, delay_ms);
    }
}

fn set_tls_socket_nodelay(entry: &TlsSocketEntry, nodelay: bool) {
    if let Ok(mut c) = entry.tcp_ctrl.lock() {
        c.nodelay = nodelay;
        c.nodelay_pending = true;
    }
    if let Some(handle) = &entry.tcp_handle {
        let _ = handle.set_nodelay(nodelay);
        if let Ok(mut c) = entry.tcp_ctrl.lock()
            && c.nodelay == nodelay
        {
            c.nodelay_pending = false;
        }
    }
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
    if map.len().saturating_add(pending) >= max_open_sockets() {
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
        Ok(Ok(Err(_))) => Err(node_err("ENOTFOUND", "getaddrinfo ENOTFOUND")),
        // H3: cap dial candidates (interleaving v4/v6 so neither family
        // starves the other) so a DNS response/`/etc/hosts` cannot spawn
        // an unbounded number of Happy Eyeballs connection attempts.
        Ok(Ok(Ok(addrs))) => Ok(cap_dial_addresses(addrs)),
    }
}

/// Caps dial candidates at 16, interleaving IPv4 and IPv6 addresses.
fn cap_dial_addresses(addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    const MAX_DIAL_ADDRESSES: usize = 16;
    if addrs.len() <= MAX_DIAL_ADDRESSES {
        return addrs;
    }
    let mut v4 = addrs.iter().filter(|a| a.is_ipv4()).copied();
    let mut v6 = addrs.iter().filter(|a| a.is_ipv6()).copied();
    let mut out = Vec::with_capacity(MAX_DIAL_ADDRESSES);
    loop {
        if out.len() >= MAX_DIAL_ADDRESSES {
            break;
        }
        match (v4.next(), v6.next()) {
            (Some(a), Some(b)) => {
                out.push(a);
                if out.len() < MAX_DIAL_ADDRESSES {
                    out.push(b);
                }
            }
            (Some(a), None) => out.push(a),
            (None, Some(b)) => out.push(b),
            (None, None) => break,
        }
    }
    out
}

/// Builds the per-attempt local bind address for `localAddress`/`localPort`.
/// A wildcard local address follows the remote family when only a port was
/// given; a family mismatch is reported as `EADDRNOTAVAIL` like Node.
fn local_bind_addr(
    local_address: &Option<String>,
    local_port: Option<u16>,
    remote: SocketAddr,
) -> Result<Option<SocketAddr>, NetOpError> {
    if local_address.is_none() && local_port.is_none() {
        return Ok(None);
    }
    let port = local_port.unwrap_or(0);
    match local_address {
        Some(text) => {
            let ip: IpAddr = text
                .parse()
                .map_err(|_| node_err("ERR_INVALID_ADDRESS", "Invalid localAddress"))?;
            if ip.is_ipv4() != remote.is_ipv4() {
                return Err(node_err(
                    "EADDRNOTAVAIL",
                    "Local address family does not match remote family (EADDRNOTAVAIL)",
                ));
            }
            Ok(Some(SocketAddr::new(ip, port)))
        }
        None => Ok(Some(SocketAddr::new(
            if remote.is_ipv6() {
                IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED)
            } else {
                IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED)
            },
            port,
        ))),
    }
}

/// One connect attempt: plain `TcpStream::connect`, or a blocking
/// bound-connect on a helper thread when a local address was requested.
/// Cancellation abandons the attempt promptly (a blocking bound connect may
/// linger on its helper thread until the OS answers, as with DNS).
async fn connect_one_tcp(
    addr: SocketAddr,
    local: Option<SocketAddr>,
    timeout_dur: Duration,
    mut cancel_rx: Option<watch::Receiver<bool>>,
) -> Result<TcpStream, NetOpError> {
    let cancelled = || node_err("ECONNABORTED", "connect cancelled");
    if let Some(rx) = cancel_rx.as_ref()
        && *rx.borrow()
    {
        return Err(cancelled());
    }
    let attempt = async {
        if let Some(local) = local {
            if local.ip().is_ipv4() != addr.is_ipv4() {
                return Err(node_err(
                    "EADDRNOTAVAIL",
                    "Local address family does not match remote family (EADDRNOTAVAIL)",
                ));
            }
            let joined = tokio::task::spawn_blocking(move || {
                vaeljs_node_core::net::connect_tcp_bound(local, addr, timeout_dur)
            })
            .await
            .map_err(|_| node_err("EIO", "TCP connect task failed"))?
            .map_err(|e| io_err("TCP connect failed", &e))?;
            joined
                .set_nonblocking(true)
                .map_err(|e| io_err("TCP connect failed", &e))?;
            TcpStream::from_std(joined).map_err(|e| io_err("TCP connect failed", &e))
        } else {
            TcpStream::connect(addr)
                .await
                .map_err(|e| io_err("TCP connect failed", &e))
        }
    };
    tokio::pin!(attempt);
    tokio::select! {
        biased;
        _ = async {
            match cancel_rx.as_mut() {
                Some(rx) => { wait_for_watch_cancel(rx).await; }
                None => std::future::pending::<()>().await,
            }
        } => Err(cancelled()),
        res = tokio::time::timeout(timeout_dur, &mut attempt) => {
            match res {
                Ok(result) => result,
                Err(_) => Err(node_err("ETIMEDOUT", "TCP connect timed out")),
            }
        }
    }
}

fn subscribe_dial_cancel(
    inner: &Arc<NetInner>,
    token: Option<u32>,
) -> Option<watch::Receiver<bool>> {
    let token = token?;
    let sender = inner.dial_cancels.lock().ok()?.get(&token)?.clone();
    Some(sender.subscribe())
}

/// Connects to the first successful address. With Happy Eyeballs enabled,
/// attempts start staggered by `attempt_ms` and race; the attempted list
/// records every started `ip:port` in start order.
#[allow(clippy::too_many_arguments)]
async fn connect_tcp_candidates(
    inner: &Arc<NetInner>,
    addrs: Vec<SocketAddr>,
    local_address: &Option<String>,
    local_port: Option<u16>,
    auto_select: bool,
    attempt_ms: u32,
    cancel_token: Option<u32>,
    base_cancel_rx: &mut Option<watch::Receiver<bool>>,
) -> Result<(TcpStream, Vec<String>), NetOpError> {
    let cancelled = || node_err("ECONNABORTED", "connect cancelled");
    let started_at = tokio::time::Instant::now();
    let deadline = started_at + CONNECT_TIMEOUT;
    let has_local = local_address.is_some() || local_port.is_some();
    if has_local || !auto_select || addrs.len() == 1 {
        let mut attempted = Vec::new();
        let mut last_err = None;
        for addr in addrs {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(node_err("ETIMEDOUT", "TCP connect timed out"));
            }
            let local = match local_bind_addr(local_address, local_port, addr) {
                Ok(local) => local,
                Err(e) => {
                    attempted.push(format!("{}:{}", addr.ip(), addr.port()));
                    last_err = Some(e);
                    continue;
                }
            };
            attempted.push(format!("{}:{}", addr.ip(), addr.port()));
            match connect_one_tcp(
                addr,
                local,
                remaining,
                subscribe_dial_cancel(inner, cancel_token),
            )
            .await
            {
                Ok(stream) => return Ok((stream, attempted)),
                Err(e) => {
                    if e.code == "ECONNABORTED" {
                        return Err(e);
                    }
                    last_err = Some(e);
                }
            }
        }
        let _ = base_cancel_rx;
        return Err(last_err.unwrap_or_else(|| node_err("ECONNREFUSED", "TCP connect failed")));
    }

    // Happy Eyeballs: staggered parallel attempts over a channel, with at
    // most 4 connection attempts in flight at once (H3) so FD/task usage
    // is bounded regardless of the candidate count.
    const MAX_CONCURRENT_ATTEMPTS: usize = 4;
    let attempt_dur = Duration::from_millis(u64::from(attempt_ms.max(10)));
    let (tx, mut rx) = mpsc::channel::<Result<TcpStream, NetOpError>>(addrs.len());
    let mut started: Vec<SocketAddr> = Vec::new();
    let mut failures = 0usize;
    let mut last_err: Option<NetOpError> = None;
    loop {
        // Spawn the next attempt if its stagger slot has arrived (or every
        // started attempt has failed) and the concurrency cap allows it.
        let in_flight = started.len() - failures;
        let due = started.len() < addrs.len()
            && in_flight < MAX_CONCURRENT_ATTEMPTS
            && (started.is_empty()
                || failures == started.len()
                || tokio::time::Instant::now() >= started_at + attempt_dur * started.len() as u32);
        if due {
            let addr = addrs[started.len()];
            started.push(addr);
            let attempt_tx = tx.clone();
            let attempt_cancel = subscribe_dial_cancel(inner, cancel_token);
            let per_attempt = deadline.saturating_duration_since(tokio::time::Instant::now());
            tokio::spawn(async move {
                let _ = attempt_tx
                    .send(connect_one_tcp(addr, None, per_attempt, attempt_cancel).await)
                    .await;
            });
            continue;
        }
        if failures == started.len() && started.len() == addrs.len() {
            break;
        }
        let next_spawn = if started.len() < addrs.len() && in_flight < MAX_CONCURRENT_ATTEMPTS {
            started_at + attempt_dur * started.len() as u32
        } else {
            deadline
        };
        tokio::select! {
            biased;
            _ = wait_for_dial_cancel(base_cancel_rx) => return Err(cancelled()),
            _ = tokio::time::sleep_until(next_spawn) => {}
            message = rx.recv() => {
                match message {
                    Some(Ok(stream)) => {
                        let attempted = started
                            .iter()
                            .map(|a| format!("{}:{}", a.ip(), a.port()))
                            .collect();
                        return Ok((stream, attempted));
                    }
                    Some(Err(e)) => {
                        if e.code == "ECONNABORTED" {
                            return Err(e);
                        }
                        failures += 1;
                        last_err = Some(e);
                    }
                    None => break,
                }
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(node_err("ETIMEDOUT", "TCP connect timed out"));
        }
    }
    Err(last_err.unwrap_or_else(|| node_err("ECONNREFUSED", "TCP connect failed")))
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
    let (family, cancel_token, local_address, local_port, auto_select, attempt_ms) = match &opts {
        Some(o) => (
            o.family,
            o.cancel_token,
            o.local_address.clone(),
            o.local_port,
            o.auto_select_family.unwrap_or(true),
            o.auto_select_family_attempt_timeout.unwrap_or(250),
        ),
        None => (None, None, None, None, true, 250),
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
    let (stream, attempted) = connect_tcp_candidates(
        &inner,
        addrs,
        &local_address,
        local_port,
        auto_select,
        attempt_ms,
        cancel_token,
        &mut cancel_rx,
    )
    .await?;
    let id = insert_tcp_socket(&inner, stream, true, attempted)?;
    // Convert the pending-dial reservation into this open socket slot before
    // the guard releases it.
    reservation.commit();
    Ok(id)
}

#[cfg(unix)]
fn insert_unix_stream(
    inner: &Arc<NetInner>,
    stream: UnixStream,
    reserved: bool,
) -> Result<u32, NetOpError> {
    let (r, w) = tokio::io::split(stream);
    let (cancel, _) = watch::channel(false);
    let (transfer, _) = watch::channel(0u64);
    let id = inner.alloc_id();
    let entry = NetSocketEntry {
        reader: Arc::new(AsyncMutex::new(Some(NetReadHalf::Unix(r)))),
        writer: Arc::new(AsyncMutex::new(Some(NetWriteHalf::Unix(w)))),
        tcp_ctrl: None,
        addr: SocketAddressInfo::default(),
        cancel,
        transfer,
    };
    let mut map = inner
        .sockets
        .lock()
        .map_err(|_| node_err("EIO", "socket table poisoned"))?;
    let pending = inner.pending_dials.load(Ordering::Acquire) as usize;
    let total = map.len().saturating_add(pending);
    if (reserved && total > max_open_sockets()) || (!reserved && total >= max_open_sockets()) {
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
    cancel_token: Option<u32>,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    let reservation = reserve_socket_slot(&inner)?;
    let (_cancel_guard, mut cancel_rx) = register_dial_cancel(&inner, cancel_token)?;
    if cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
        return Err(node_err("ECONNABORTED", "connect cancelled"));
    }
    let attempt = tokio::time::timeout(CONNECT_TIMEOUT, UnixStream::connect(&path));
    tokio::pin!(attempt);
    let stream = tokio::select! {
        biased;
        _ = wait_for_dial_cancel(&mut cancel_rx) => {
            return Err(node_err("ECONNABORTED", "connect cancelled"));
        }
        res = &mut attempt => {
            res.map_err(|_| node_err("ETIMEDOUT", "Unix socket connect timed out"))?
                .map_err(|e| io_err("Unix socket connect failed", &e))?
        }
    };
    let id = insert_unix_stream(&inner, stream, true)?;
    reservation.commit();
    Ok(id)
}

#[cfg(not(unix))]
#[op2]
pub(crate) async fn op_node_net_unix_connect(
    #[string] _path: String,
    _cancel_token: Option<u32>,
) -> Result<u32, NetOpError> {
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
    let mut transfer_rx = entry.transfer.subscribe();
    let mut reader_guard = entry.reader.lock().await;
    let Some(ref mut half) = *reader_guard else {
        return Ok(ReadBytesOutcome::Eof);
    };
    match half {
        NetReadHalf::Tcp(r) => {
            apply_pending_nodelay(&entry, r.as_ref());
            read_with_cancel(r, &mut rx, Some(&mut transfer_rx)).await
        }
        #[cfg(unix)]
        NetReadHalf::Unix(r) => read_with_cancel(r, &mut rx, Some(&mut transfer_rx)).await,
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
    let mut cancel_rx = entry.cancel.subscribe();
    if *cancel_rx.borrow() {
        return Ok(());
    }
    // Race lock acquisition and the shutdown flush against destroy(): a
    // stalled `end()` must settle (and drop the half) when cancelled.
    let mut writer_guard = tokio::select! {
        biased;
        _ = wait_for_watch_cancel(&mut cancel_rx) => return Ok(()),
        guard = entry.writer.lock() => guard,
    };
    let cancelled = match *writer_guard {
        Some(ref mut half) => match half {
            NetWriteHalf::Tcp(w) => {
                let shutdown = w.shutdown();
                tokio::pin!(shutdown);
                tokio::select! {
                    biased;
                    _ = wait_for_watch_cancel(&mut cancel_rx) => true,
                    _ = &mut shutdown => *cancel_rx.borrow(),
                }
            }
            #[cfg(unix)]
            NetWriteHalf::Unix(w) => {
                let shutdown = w.shutdown();
                tokio::pin!(shutdown);
                tokio::select! {
                    biased;
                    _ = wait_for_watch_cancel(&mut cancel_rx) => true,
                    _ = &mut shutdown => *cancel_rx.borrow(),
                }
            }
        },
        None => false,
    };
    if cancelled {
        let _ = writer_guard.take();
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
        return;
    }
    // TLS sockets share this op (NTLS-26): ids live in the TLS table.
    let tls_entry = inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&socket_id).cloned());
    if let Some(entry) = tls_entry {
        set_tls_socket_nodelay(&entry, nodelay);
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
    if let Some(entry) = entry {
        set_net_socket_keepalive(&entry, enable, delay_ms);
        return;
    }
    let tls_entry = inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&socket_id).cloned());
    if let Some(entry) = tls_entry {
        set_tls_socket_keepalive(&entry, enable, delay_ms);
    }
}

/// `Socket.resetAndDestroy()`: arms `SO_LINGER {on,0}` on the live halves
/// (so the kernel sends RST on close) and then destroys the entry. TLS ids
/// are handled through the TLS table; dial tokens cancel the pending dial.
#[op2(fast)]
pub(crate) fn op_node_net_socket_reset(state: &mut OpState, socket_id: u32) {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    let entry = inner
        .sockets
        .lock()
        .ok()
        .and_then(|mut m| m.remove(&socket_id));
    if let Some(entry) = entry {
        if let Ok(guard) = entry.reader.try_lock()
            && let Some(NetReadHalf::Tcp(ref r)) = *guard
        {
            let _ = vaeljs_node_core::net::tcp_reset_linger(r.as_ref());
        }
        if let Ok(guard) = entry.writer.try_lock()
            && let Some(NetWriteHalf::Tcp(ref w)) = *guard
        {
            let _ = vaeljs_node_core::net::tcp_reset_linger(w.as_ref());
        }
        let _ = entry.cancel.send(true);
        drop_net_socket_halves(&entry);
        return;
    }
    let tls_entry = inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|mut m| m.remove(&socket_id));
    if let Some(entry) = tls_entry {
        if let Some(handle) = &entry.tcp_handle {
            let _ = vaeljs_node_core::net::tcp_reset_linger(&**handle);
        }
        let _ = entry.cancel.send(true);
        drop_tls_socket_halves(&entry);
        return;
    }
    if socket_id >= CANCEL_TOKEN_NAMESPACE {
        cancel_pending_dial(&inner, socket_id);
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

/// Binds a TCP listener honoring backlog and `ipv6Only`. The JS default
/// host is `::`; when IPv6 is unavailable and the caller did not demand
/// IPv6-only, fall back to `0.0.0.0` like Node's dual-stack default does on
/// hosts without IPv6.
async fn bind_tcp_listener_async(
    inner: &Arc<NetInner>,
    host: &str,
    port: u16,
    backlog: u32,
    ipv6_only: Option<bool>,
) -> Result<TcpListener, NetOpError> {
    let mut cancel_rx: Option<watch::Receiver<bool>> = None;
    let addrs = resolve_host_bounded(inner, host.to_owned(), port, &mut cancel_rx).await?;
    let mut last_err: Option<NetOpError> = None;
    for addr in &addrs {
        match vaeljs_node_core::net::bind_tcp_listener(*addr, backlog, ipv6_only) {
            Ok(std_listener) => {
                std_listener
                    .set_nonblocking(true)
                    .map_err(|e| io_err("TCP listen failed", &e))?;
                return TcpListener::from_std(std_listener)
                    .map_err(|e| io_err("TCP listen failed", &e));
            }
            Err(e) => last_err = Some(io_err("TCP listen failed", &e)),
        }
    }
    if host == "::" && ipv6_only != Some(true) {
        let fallback = SocketAddr::from(([0, 0, 0, 0], port));
        if let Ok(std_listener) =
            vaeljs_node_core::net::bind_tcp_listener(fallback, backlog, ipv6_only)
            && std_listener.set_nonblocking(true).is_ok()
            && let Ok(listener) = TcpListener::from_std(std_listener)
        {
            return Ok(listener);
        }
    }
    Err(last_err.unwrap_or_else(|| node_err("EADDRNOTAVAIL", "TCP listen failed (EADDRNOTAVAIL)")))
}

#[op2]
pub(crate) async fn op_node_net_tcp_listen(
    state: Rc<RefCell<OpState>>,
    #[string] host: String,
    port: u16,
    backlog: u32,
    #[serde] opts: Option<NetListenOpts>,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.servers,
        max_open_servers(),
        "maximum open servers reached",
    )?;
    let ipv6_only = opts.and_then(|o| o.ipv6_only);
    let listener = bind_tcp_listener_async(&inner, &host, port, backlog, ipv6_only).await?;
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
        #[cfg(unix)]
        unix_inode: None,
        cancel,
    };
    let mut map = inner
        .servers
        .lock()
        .map_err(|_| node_err("EIO", "server table poisoned"))?;
    if map.len() >= max_open_servers() {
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
    #[serde] opts: Option<UnixListenOpts>,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.servers,
        max_open_servers(),
        "maximum open servers reached",
    )?;
    let listener = UnixListener::bind(&path).map_err(|e| io_err("Unix listen failed", &e))?;
    // `readableAll` / `writableAll` widen the socket file permissions.
    // M1: the cleanup inode is captured via symlink_metadata (socket
    // files only, never following symlinks) and chmod re-verifies it.
    let readable_all = opts.as_ref().and_then(|o| o.readable_all).unwrap_or(false);
    let writable_all = opts.as_ref().and_then(|o| o.writable_all).unwrap_or(false);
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
    let unix_inode = vaeljs_node_core::net::unix_socket_inode(&path);
    if let Some(mode) = chmod_mode {
        let _ = vaeljs_node_core::net::chmod_unix_socket_if_same(&path, mode, unix_inode);
    }
    let (cancel, _) = watch::channel(false);
    let id = inner.alloc_id();
    let entry = NetServerEntry {
        listener: ListenerKind::Unix(Arc::new(AsyncMutex::new(listener))),
        tcp_addr: None,
        unix_path: Some(path.clone()),
        unix_inode,
        cancel,
    };
    let mut map = inner
        .servers
        .lock()
        .map_err(|_| node_err("EIO", "server table poisoned"))?;
    if map.len() >= max_open_servers() {
        // M1: registration failed after bind — remove the socket file we
        // just created (inode-checked) instead of leaking it.
        drop(map);
        vaeljs_node_core::net::unlink_unix_socket_if_same(&path, unix_inode);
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
    #[serde] _opts: Option<UnixListenOpts>,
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
                    let sock_id = insert_tcp_socket(&inner, stream, false, Vec::new())?;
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
        close_net_server_entry(&entry);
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

/// Lets the handshake continue when `rejectUnauthorized: false` was
/// requested (or a user `checkServerIdentity` replaces the name check),
/// without recording anything: `authorized` is re-derived at handshake
/// completion by re-running the inner verifier against
/// `conn.peer_certificates()` (C1), which also covers session resumption
/// where this callback never fires.
#[derive(Debug)]
struct RecordingVerifier {
    inner: Arc<dyn ServerCertVerifier>,
    allow_invalid: bool,
    /// A user `checkServerIdentity` replaces the built-in name check (Node
    /// semantics): name-only failures are accepted here and the JS callback
    /// makes the final identity decision.
    skip_name_check: bool,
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
            Ok(verified) => Ok(verified),
            Err(err) => {
                if self.skip_name_check && is_name_mismatch(&err) {
                    return Ok(ServerCertVerified::assertion());
                }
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

fn is_name_mismatch(err: &rustls::Error) -> bool {
    use rustls::{CertificateError, Error};
    matches!(
        err,
        Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. }
        )
    )
}

/// Maps a tokio-rustls handshake failure to the Node/Lite error codes.
fn tls_handshake_error(context: &str, error: io::Error) -> NetOpError {
    if let Some(rustls_error) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    {
        return node_err(
            authorization_error_code(rustls_error),
            format!("{context}: {rustls_error}"),
        );
    }
    node_err("ERR_TLS_HANDSHAKE_FAILED", format!("{context}: {error}"))
}

fn cipher_suite_name(suite: &rustls::SupportedCipherSuite) -> String {
    let raw = format!("{:?}", suite.suite());
    match raw.strip_prefix("TLS13_") {
        Some(rest) => format!("TLS_{rest}"),
        None => raw,
    }
}

fn normalize_suite_name(name: &str) -> String {
    match name.strip_prefix("TLS13_") {
        Some(rest) => format!("TLS_{rest}"),
        None => name.to_owned(),
    }
}

fn openssl_cipher_name(iana: &str) -> String {
    let compact = |rest: &str| {
        rest.replace('_', "-")
            .replace("AES-128-", "AES128-")
            .replace("AES-256-", "AES256-")
    };
    if let Some(rest) = iana.strip_prefix("TLS_ECDHE_RSA_WITH_") {
        format!("ECDHE-RSA-{}", compact(rest))
    } else if let Some(rest) = iana.strip_prefix("TLS_ECDHE_ECDSA_WITH_") {
        format!("ECDHE-ECDSA-{}", compact(rest))
    } else if let Some(rest) = iana.strip_prefix("TLS_RSA_WITH_") {
        format!("RSA-{}", compact(rest))
    } else {
        iana.to_owned()
    }
}

/// Builds the ring provider, optionally restricting cipher suites to the
/// OpenSSL names in `ciphers` (NTLS-05). Unknown suite names fail closed
/// instead of being silently dropped; benign OpenSSL selection tokens
/// (`DEFAULT`, `@SECLEVEL=n`, negations) are ignored.
fn provider_with_ciphers(
    ciphers: Option<&str>,
) -> Result<Arc<rustls::crypto::CryptoProvider>, NetOpError> {
    #[allow(deprecated)]
    let base = rustls::crypto::ring::default_provider();
    let Some(spec) = ciphers else {
        return Ok(Arc::new(base));
    };
    fn iana_candidates(openssl: &str) -> Vec<String> {
        let mut candidates = vec![openssl.to_owned()];
        let push_with = |candidates: &mut Vec<String>, prefix: &str, rest: &str| {
            let underscored = rest.replace('-', "_");
            candidates.push(format!("{prefix}{underscored}"));
            if underscored.ends_with("_CHACHA20_POLY1305") {
                candidates.push(format!("{prefix}{underscored}_SHA256"));
            }
        };
        if let Some(rest) = openssl.strip_prefix("ECDHE-RSA-") {
            push_with(&mut candidates, "TLS_ECDHE_RSA_WITH_", rest);
        }
        if let Some(rest) = openssl.strip_prefix("ECDHE-ECDSA-") {
            push_with(&mut candidates, "TLS_ECDHE_ECDSA_WITH_", rest);
        }
        if let Some(rest) = openssl.strip_prefix("RSA-") {
            push_with(&mut candidates, "TLS_RSA_WITH_", rest);
        }
        let mapped = match openssl {
            "ECDHE-RSA-AES128-GCM-SHA256" => Some("TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256"),
            "ECDHE-RSA-AES256-GCM-SHA384" => Some("TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384"),
            "ECDHE-RSA-CHACHA20-POLY1305" => Some("TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256"),
            "ECDHE-ECDSA-AES128-GCM-SHA256" => Some("TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256"),
            "ECDHE-ECDSA-AES256-GCM-SHA384" => Some("TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384"),
            "ECDHE-ECDSA-CHACHA20-POLY1305" => {
                Some("TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256")
            }
            "AES128-GCM-SHA256" => Some("TLS_RSA_WITH_AES_128_GCM_SHA256"),
            "AES256-GCM-SHA384" => Some("TLS_RSA_WITH_AES_256_GCM_SHA384"),
            "CHACHA20-POLY1305" => Some("TLS_RSA_WITH_CHACHA20_POLY1305_SHA256"),
            _ => None,
        };
        if let Some(mapped) = mapped {
            candidates.push(mapped.to_owned());
        }
        candidates
    }
    let mut suites: Vec<rustls::SupportedCipherSuite> = Vec::new();
    // OpenSSL `!suite` exclusions (M5): collected by normalized IANA name
    // and applied to the resolved list, so `DEFAULT:!X` and `X:!X` both
    // remove X instead of silently ignoring the negation.
    let mut excluded: Vec<String> = Vec::new();
    for token in spec.split(':') {
        let token = token.trim();
        if token.is_empty()
            || matches!(token, "DEFAULT" | "ALL" | "HIGH" | "MEDIUM" | "LOW" | "EXP")
            || token.starts_with('@')
        {
            continue;
        }
        let (token, negated) = match token.strip_prefix('!') {
            Some(rest) => (rest.trim(), true),
            None => (token, false),
        };
        if token.is_empty()
            || matches!(token, "DEFAULT" | "ALL" | "HIGH" | "MEDIUM" | "LOW" | "EXP")
            || token.starts_with('@')
        {
            continue;
        }
        let candidates = iana_candidates(token);
        let found = base.cipher_suites.iter().find(|suite| {
            let suite_name = cipher_suite_name(suite);
            candidates
                .iter()
                .any(|name| suite_name == normalize_suite_name(name))
        });
        match found {
            Some(suite) => {
                if negated {
                    excluded.push(cipher_suite_name(suite));
                } else if !suites
                    .iter()
                    .any(|existing| cipher_suite_name(existing) == cipher_suite_name(suite))
                {
                    suites.push(*suite);
                }
            }
            None => {
                return Err(node_err(
                    "ERR_NOT_IMPLEMENTED",
                    format!("Unsupported TLS cipher suite: {token}"),
                ));
            }
        }
    }
    if !excluded.is_empty() {
        suites.retain(|suite| !excluded.contains(&cipher_suite_name(suite)));
    }
    if suites.is_empty() {
        return Err(node_err(
            "ERR_NOT_IMPLEMENTED",
            "No supported TLS cipher suites in ciphers option",
        ));
    }
    Ok(Arc::new(rustls::crypto::CryptoProvider {
        cipher_suites: suites,
        kx_groups: base.kx_groups.clone(),
        signature_verification_algorithms: base.signature_verification_algorithms,
        secure_random: base.secure_random,
        key_provider: base.key_provider,
    }))
}

/// RFC 5077 ticketer driven by a 48-byte OpenSSL ticket key (NTLS-15).
/// The key material is zeroized on drop (M6).
#[derive(Clone)]
struct Rfc5077Ticketer {
    key: zeroize::Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for Rfc5077Ticketer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rfc5077Ticketer(..)")
    }
}

impl rustls::server::ProducesTickets for Rfc5077Ticketer {
    fn enabled(&self) -> bool {
        true
    }
    fn lifetime(&self) -> u32 {
        86_400
    }
    fn encrypt(&self, plain: &[u8]) -> Option<Vec<u8>> {
        vaeljs_node_core::net::rfc5077_encrypt_ticket(&self.key, plain)
    }
    fn decrypt(&self, cipher: &[u8]) -> Option<Vec<u8>> {
        vaeljs_node_core::net::rfc5077_decrypt_ticket(&self.key, cipher)
    }
}

/// Server-side client-certificate verifier used for `requestCert` without a
/// configured `ca` when `rejectUnauthorized: false` (NTLS-02): any presented
/// certificate may complete the handshake. Nothing is recorded here —
/// `authorized`/`authorizationError` are re-derived at completion by
/// re-running the inner verifier against `conn.peer_certificates()`
/// (C1), so resumption and concurrent same-leaf handshakes are honest.
#[derive(Debug)]
struct AcceptAnyClientVerifier {
    inner: Arc<dyn ClientCertVerifier>,
}

impl ClientCertVerifier for AcceptAnyClientVerifier {
    fn client_auth_mandatory(&self) -> bool {
        false
    }
    fn root_hint_subjects(&self) -> &[rustls::DistinguishedName] {
        self.inner.root_hint_subjects()
    }
    fn verify_client_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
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

/// Per-SNI certificate selection (`addContext`): exact hostname wins, then a
/// single-label `*.example.com` wildcard, then the default certificate.
#[derive(Debug)]
struct SniCertResolver {
    default: Arc<rustls::sign::CertifiedKey>,
    by_name: HashMap<String, Arc<rustls::sign::CertifiedKey>>,
}

impl rustls::server::ResolvesServerCert for SniCertResolver {
    fn resolve(
        &self,
        client_hello: rustls::server::ClientHello<'_>,
    ) -> Option<Arc<rustls::sign::CertifiedKey>> {
        // Non-SNI clients (no server_name, e.g. IP literals) get the
        // default certificate instead of a handshake failure (M5).
        let Some(name) = client_hello.server_name() else {
            return Some(self.default.clone());
        };
        let name = name.to_ascii_lowercase();
        if let Some(key) = self.by_name.get(&name) {
            return Some(key.clone());
        }
        let mut labels = name.splitn(2, '.');
        if let (Some(_first), Some(rest)) = (labels.next(), labels.next())
            && let Some(key) = self.by_name.get(&format!("*.{rest}"))
        {
            return Some(key.clone());
        }
        Some(self.default.clone())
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

#[derive(Debug, Clone, Deserialize)]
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
    #[serde(default)]
    pub(crate) passphrase: Option<String>,
    #[serde(default)]
    pub(crate) check_server_identity: Option<bool>,
    #[serde(default)]
    pub(crate) session: Option<Vec<u8>>,
    #[serde(default)]
    pub(crate) local_address: Option<String>,
    #[serde(default)]
    pub(crate) local_port: Option<u16>,
    #[serde(default)]
    pub(crate) family: Option<u8>,
    #[serde(default, rename = "ALPNProtocols")]
    pub(crate) alpn_protocols: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) min_version: Option<String>,
    #[serde(default)]
    pub(crate) max_version: Option<String>,
    /// High-bit pending-dial cancel token allocated by the JS facade for
    /// `tls.connect` (H2); `TLSSocket._destroy` cancels through it.
    #[serde(default)]
    pub(crate) cancel_token: Option<u32>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SniContextOpts {
    hostname: String,
    #[serde(default)]
    cert: Option<PemOrArray>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    passphrase: Option<String>,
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
    #[serde(default)]
    ciphers: Option<String>,
    #[serde(default)]
    ipv6_only: Option<bool>,
    #[serde(default)]
    ticket_keys: Option<Vec<u8>>,
    #[serde(default)]
    sni_contexts: Option<Vec<SniContextOpts>>,
    #[serde(default, rename = "ALPNProtocols")]
    alpn_protocols: Option<Vec<String>>,
    #[serde(default)]
    min_version: Option<String>,
    #[serde(default)]
    max_version: Option<String>,
}

// L2-R2: zeroize secret material on EVERY exit path (normal and error),
// including early returns before any explicit `take()`+scrub runs.
impl Drop for TlsConnectOpts {
    fn drop(&mut self) {
        if let Some(mut key) = self.key.take() {
            key.zeroize();
        }
        if let Some(mut passphrase) = self.passphrase.take() {
            passphrase.zeroize();
        }
    }
}

impl Drop for SniContextOpts {
    fn drop(&mut self) {
        if let Some(mut key) = self.key.take() {
            key.zeroize();
        }
        if let Some(mut passphrase) = self.passphrase.take() {
            passphrase.zeroize();
        }
    }
}

impl Drop for TlsListenOpts {
    fn drop(&mut self) {
        if let Some(mut key) = self.key.take() {
            key.zeroize();
        }
        if let Some(mut passphrase) = self.passphrase.take() {
            passphrase.zeroize();
        }
        if let Some(mut ticket_keys) = self.ticket_keys.take() {
            ticket_keys.zeroize();
        }
        // `sni_contexts` keys are zeroized by `SniContextOpts::drop` when
        // the vector drops (including unzeroized clones made by callers).
    }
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

fn tls_client_config_fingerprint(opts: &TlsConnectOpts) -> Result<String, NetOpError> {
    use sha2::{Digest as _, Sha256};
    // Domain-separated, length-prefixed SHA-256 over exactly the inputs
    // that shape the built ClientConfig (H5). `servername`/`peerIdentity`
    // are excluded (only the derived `enable_sni` bool matters), `ca:
    // None` is discriminated from an empty CA list, and the private key
    // contributes only its own SHA-256 digest — never raw key bytes.
    let mut hasher = Sha256::new();
    let feed = |hasher: &mut Sha256, label: &str, value: &[u8]| {
        hasher.update(label.as_bytes());
        hasher.update([0u8]);
        hasher.update((value.len() as u64).to_le_bytes());
        hasher.update(value);
    };
    let feed_text = |hasher: &mut Sha256, label: &str, value: Option<&str>| {
        feed(hasher, label, value.unwrap_or("").as_bytes());
    };
    feed_text(&mut hasher, "ciphers", opts.ciphers.as_deref());
    feed_text(&mut hasher, "minVersion", opts.min_version.as_deref());
    feed_text(&mut hasher, "maxVersion", opts.max_version.as_deref());
    feed(
        &mut hasher,
        "enable_sni",
        &[u8::from(opts.servername.as_deref() != Some(""))],
    );
    feed(
        &mut hasher,
        "rejectUnauthorized",
        &[u8::from(opts.reject_unauthorized.unwrap_or(true))],
    );
    feed(
        &mut hasher,
        "checkServerIdentity",
        &[u8::from(opts.check_server_identity.unwrap_or(false))],
    );
    if let Some(alpns) = &opts.alpn_protocols {
        for alpn in alpns {
            feed_text(&mut hasher, "alpn", Some(alpn));
        }
    }
    feed(&mut hasher, "has_ca", &[u8::from(opts.ca.is_some())]);
    if let Some(ca) = &opts.ca {
        for cert in parse_pem_option(ca)? {
            feed(&mut hasher, "ca_cert", cert.as_ref());
        }
    }
    feed(&mut hasher, "has_cert", &[u8::from(opts.cert.is_some())]);
    if let Some(cert) = &opts.cert {
        for der in parse_pem_option(cert)? {
            feed(&mut hasher, "client_cert", der.as_ref());
        }
    }
    feed(&mut hasher, "has_key", &[u8::from(opts.key.is_some())]);
    if let Some(key) = &opts.key {
        let key_hash = zeroize::Zeroizing::new(Sha256::digest(key.as_bytes()));
        feed(&mut hasher, "key_sha256", &key_hash[..]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn build_tls_client_config_with_outcome(
    opts: &TlsConnectOpts,
    config_cache: Option<&TlsClientConfigCache>,
) -> Result<(Arc<rustls::ClientConfig>, Arc<ClientAuthContext>), NetOpError> {
    // rustls only resumes sessions when the verifier and client-credentials
    // resolver are the *same instances* as when the session was saved, so
    // equivalent configs are cached per isolate and reused (NTLS-08).
    // Callers clone the cached config and swap in the per-connection
    // session store selected from the supplied `session` token (REV-3);
    // the clone shares the verifier/credentials Arcs, preserving identity.
    let fingerprint = match config_cache {
        Some(_) => Some(tls_client_config_fingerprint(opts)?),
        None => None,
    };
    if let (Some(cache), Some(fingerprint)) = (config_cache, fingerprint.as_ref())
        && let Ok(cache) = cache.lock()
        && let Some((config, auth)) = cache.map.get(fingerprint)
    {
        return Ok((config.clone(), auth.clone()));
    }
    let versions =
        select_protocol_versions(opts.min_version.as_deref(), opts.max_version.as_deref())?;
    // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
    let provider = provider_with_ciphers(opts.ciphers.as_deref())?;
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
    let inner: Arc<dyn ServerCertVerifier> = native_verifier;
    let auth = Arc::new(ClientAuthContext {
        reject_unauthorized: reject_unauth,
        skip_name_check: opts.check_server_identity.unwrap_or(false),
        verifier: Arc::clone(&inner),
        server_name: None,
    });
    let verifier = Arc::new(RecordingVerifier {
        inner,
        allow_invalid: !reject_unauth,
        skip_name_check: opts.check_server_identity.unwrap_or(false),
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
        let key_pem = zeroize::Zeroizing::new(key_pem.clone());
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
    // The session store is selected per connection by the caller (REV-3)
    // and swapped into a clone of this config; the cached base config
    // carries a throwaway store so uncached callers (http2) still work.
    config.resumption = rustls::client::Resumption::store(fresh_session_store());
    let config = Arc::new(config);
    if let (Some(cache), Some(fingerprint)) = (config_cache, fingerprint)
        && let Ok(mut cache) = cache.lock()
        && !cache.map.contains_key(&fingerprint)
    {
        cache.order.push_back(fingerprint.clone());
        while cache.map.len() >= MAX_TLS_CLIENT_CONFIGS
            && let Some(oldest) = cache.order.pop_front()
        {
            cache.map.remove(&oldest);
        }
        cache
            .map
            .insert(fingerprint, (config.clone(), auth.clone()));
    }
    Ok((config, auth))
}

#[cfg(feature = "node-http2")]
pub(crate) fn build_tls_client_config(
    opts: &TlsConnectOpts,
) -> Result<Arc<rustls::ClientConfig>, NetOpError> {
    build_tls_client_config_with_outcome(opts, None).map(|(config, _)| config)
}

#[allow(clippy::too_many_arguments)]
fn insert_tls_stream(
    inner: &Arc<NetInner>,
    tls_stream: TlsStream<TcpStream>,
    fallback_admission: Option<OwnedSemaphorePermit>,
    client_auth: Option<ClientAuthContext>,
    server_auth: Option<Arc<ServerAuthContext>>,
    own_cert_der: Option<Vec<u8>>,
    session_store: Option<Arc<rustls::client::ClientSessionMemoryCache>>,
) -> Result<u32, NetOpError> {
    let (tcp_ref, conn) = tls_stream.get_ref();
    let addr = tcp_socket_addr_info(tcp_ref);
    let tcp_handle = vaeljs_node_core::net::dup_tcp_handle(tcp_ref)
        .ok()
        .map(Arc::new);
    let alpn = conn
        .alpn_protocol()
        .and_then(|b| std::str::from_utf8(b).ok())
        .map(str::to_owned);
    let protocol = conn.protocol_version().map(|v| match v {
        rustls::ProtocolVersion::TLSv1_2 => "TLSv1.2".to_owned(),
        rustls::ProtocolVersion::TLSv1_3 => "TLSv1.3".to_owned(),
        _ => "TLS".to_owned(),
    });
    let peer_chain_der: Vec<Vec<u8>> = conn
        .peer_certificates()
        .map(|chain| chain.iter().map(|d| d.as_ref().to_vec()).collect())
        .unwrap_or_default();
    let peer_cert_der = peer_chain_der.first().cloned();
    // Certificate metadata is computed once here (NTLS-11), not per getter.
    let peer_metadata = peer_cert_der
        .as_ref()
        .map(|der| Arc::new(vaeljs_node_core::net::extract_peer_cert_metadata(der)));
    let (cipher, cipher_standard) = match conn.negotiated_cipher_suite() {
        Some(suite) => {
            let iana = cipher_suite_name(&suite);
            (Some(openssl_cipher_name(&iana)), Some(iana))
        }
        None => (None, None),
    };
    let resumed = matches!(conn.handshake_kind(), Some(rustls::HandshakeKind::Resumed));
    let ephemeral_key = conn
        .negotiated_key_exchange_group()
        .map(|group| format!("{:?}", group.name()));
    // Client-side SNI is recorded by the JS facade from the connect options;
    // the backend only knows the name the peer actually presented to us.
    let servername = match &tls_stream {
        TlsStream::Client(_) => None,
        TlsStream::Server(server) => server.get_ref().1.server_name().map(str::to_owned),
    };
    // REV-1: opaque per-connection session token from the CSPRNG, never
    // derived from public handshake metadata (identical metadata on two
    // connections must not share a token or overwrite each other's store).
    let mut session_token = vec![0u8; 32];
    getrandom::fill(&mut session_token)
        .map_err(|_| node_err("EIO", "CSPRNG unavailable for TLS session token"))?;
    // `authorized` is derived here, at handshake completion, never from a
    // shared side-channel map (C1):
    // - strict (`rejectUnauthorized: true`) handshakes only complete when
    //   rustls verification succeeded, so a present peer cert is authorized
    //   (this also fixes resumed trusted sessions reporting `false`);
    // - permissive handshakes re-verify `conn.peer_certificates()` directly
    //   with the exact inner verifier captured at config build time, which
    //   covers session/ticket resumption (verifier callback skipped) and
    //   concurrent handshakes presenting the same leaf cert.
    let (authorized, authorization_error) = match &tls_stream {
        TlsStream::Server(_) => match server_auth.as_deref() {
            Some(ctx) if !ctx.request_cert => (false, None),
            Some(ctx) if ctx.permissive_accept_any => {
                match (ctx.verifier.as_ref(), conn.peer_certificates()) {
                    (_, None) => (false, None),
                    (Some(verifier), Some(chain)) => match chain.split_first() {
                        None => (false, None),
                        Some((leaf, intermediates)) => {
                            match verifier.verify_client_cert(leaf, intermediates, UnixTime::now())
                            {
                                Ok(_) => (true, None),
                                Err(err) => {
                                    (false, Some(authorization_error_code(&err).to_owned()))
                                }
                            }
                        }
                    },
                    (None, Some(_)) => {
                        if peer_cert_der.is_some() {
                            (false, Some("ERR_TLS_CERT_INVALID".to_owned()))
                        } else {
                            (false, None)
                        }
                    }
                }
            }
            Some(_) => (peer_cert_der.is_some(), None),
            // C1-R2: fail closed. A server socket without an auth context
            // (legacy internal paths) must never report a presented peer
            // cert as authorized without re-verification.
            None => {
                if peer_cert_der.is_some() {
                    (false, Some("ERR_TLS_CERT_INVALID".to_owned()))
                } else {
                    (false, None)
                }
            }
        },
        TlsStream::Client(_) => match client_auth.as_ref() {
            Some(ctx) if ctx.reject_unauthorized => (peer_cert_der.is_some(), None),
            Some(ctx) => match (ctx.server_name.as_ref(), conn.peer_certificates()) {
                (_, None) => (false, None),
                (Some(server_name), Some(chain)) => match chain.split_first() {
                    None => (false, None),
                    Some((leaf, intermediates)) => {
                        match ctx.verifier.verify_server_cert(
                            leaf,
                            intermediates,
                            server_name,
                            &[],
                            UnixTime::now(),
                        ) {
                            Ok(_) => (true, None),
                            Err(err) if ctx.skip_name_check && is_name_mismatch(&err) => {
                                (true, None)
                            }
                            Err(err) => (false, Some(authorization_error_code(&err).to_owned())),
                        }
                    }
                },
                (None, Some(_)) => (false, None),
            },
            None => (false, None),
        },
    };
    // REV-3: the token handed out by `getSession()` now keys the exact
    // session store this connection used, so presenting it back resumes
    // while omitted/bogus sessions (fresh stores) cannot.
    if matches!(tls_stream, TlsStream::Client(_))
        && let Some(store) = session_store
    {
        register_session_store(&inner.tls_session_stores, &session_token, store);
    }

    let (r, w) = tokio::io::split(tls_stream);
    let (cancel, _) = watch::channel(false);
    let id = inner.alloc_id();
    let entry = TlsSocketEntry {
        reader: Arc::new(AsyncMutex::new(Some(r))),
        writer: Arc::new(AsyncMutex::new(Some(w))),
        tcp_ctrl: Arc::new(StdMutex::new(TcpSocketCtrl {
            nodelay: false,
            nodelay_pending: false,
            keepalive: false,
            keepalive_delay_ms: 0,
            keepalive_pending: false,
        })),
        tcp_handle,
        addr,
        alpn,
        protocol,
        peer_chain_der,
        peer_metadata,
        own_metadata: own_cert_der
            .as_ref()
            .map(|der| Arc::new(vaeljs_node_core::net::extract_peer_cert_metadata(der))),
        cipher,
        cipher_standard,
        resumed,
        session_token,
        servername,
        ephemeral_key,
        authorized,
        authorization_error,
        cancel,
        _fallback_admission: fallback_admission.map(Arc::new),
    };
    let mut map = inner
        .tls_sockets
        .lock()
        .map_err(|_| node_err("EIO", "TLS socket table poisoned"))?;
    if map.len() >= max_open_sockets() {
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
    server_auth: Option<Arc<ServerAuthContext>>,
    own_cert_der: Option<Vec<u8>>,
) -> Result<u32, NetOpError> {
    insert_tls_stream(
        &net_state(state),
        TlsStream::Server(stream),
        Some(admission),
        None,
        server_auth,
        own_cert_der,
        None,
    )
}

#[cfg(feature = "node-http2")]
pub(crate) fn build_http2_tls_server_config(
    mut opts: TlsListenOpts,
    allow_http1: bool,
) -> Result<TlsServerConfigParts, NetOpError> {
    let mut protocols = vec!["h2".to_owned()];
    if allow_http1 {
        protocols.push("http/1.1".to_owned());
    }
    opts.alpn_protocols = Some(protocols);
    // C1-R2: retain the auth context and own leaf DER so the HTTP/1.1
    // fallback socket (`register_accepted_tls_stream`) verifies peer
    // certificates identically to a `node:tls` server socket.
    build_tls_server_config_inner(opts)
}

#[op2]
pub(crate) async fn op_node_tls_connect(
    state: Rc<RefCell<OpState>>,
    #[string] host: String,
    port: u16,
    #[serde] mut opts: TlsConnectOpts,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.tls_sockets,
        max_open_sockets(),
        "maximum open TLS sockets reached",
    )?;
    // H2: reserve an in-flight dial slot (RAII — released on every error
    // path, including cancellation) and wire the JS cancel token through
    // DNS, TCP connect, and the TLS handshake below.
    let _dial_slot = reserve_socket_slot(&inner)?;
    if port == 0 {
        return Err(node_err(
            "ERR_SOCKET_BAD_PORT",
            "Port should be > 0 and < 65536",
        ));
    }
    let (base_config, auth) =
        build_tls_client_config_with_outcome(&opts, Some(&inner.tls_client_configs))?;
    if let Some(mut key_field) = opts.key.take() {
        key_field.zeroize();
    }
    if let Some(mut passphrase) = opts.passphrase.take() {
        passphrase.zeroize();
    }
    // REV-3: clone the cached config (shares verifier/credentials Arcs)
    // and swap in the session store selected by the supplied token.
    let session_store = select_session_store(&inner.tls_session_stores, opts.session.as_deref());
    let mut config = (*base_config).clone();
    config.resumption = rustls::client::Resumption::store(session_store.clone());
    let config = Arc::new(config);
    let identity = opts
        .peer_identity
        .clone()
        .or_else(|| opts.servername.clone().filter(|name| !name.is_empty()));
    let server_name = ServerName::try_from(identity.unwrap_or_else(|| host.clone()))
        .map_err(|_| node_err("ERR_INVALID_ARG_VALUE", "Invalid TLS servername"))?;

    let (_cancel_guard, mut cancel_rx) = register_dial_cancel(&inner, opts.cancel_token)?;
    if cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
        return Err(node_err("ECONNABORTED", "connect cancelled"));
    }
    let addrs = resolve_host_bounded(&inner, host.clone(), port, &mut cancel_rx).await?;
    let mut last_err: Option<NetOpError> = None;
    let mut tcp: Option<TcpStream> = None;
    for addr in addrs {
        if let Some(family) = opts.family
            && ((family == 4 && !addr.is_ipv4()) || (family == 6 && !addr.is_ipv6()))
        {
            continue;
        }
        let local = match local_bind_addr(&opts.local_address, opts.local_port, addr) {
            Ok(local) => local,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        match connect_one_tcp(
            addr,
            local,
            CONNECT_TIMEOUT,
            subscribe_dial_cancel(&inner, opts.cancel_token),
        )
        .await
        {
            Ok(stream) => {
                tcp = Some(stream);
                break;
            }
            Err(e) => {
                if e.code == "ECONNABORTED" {
                    return Err(e);
                }
                last_err = Some(e);
            }
        }
    }
    let tcp = tcp.ok_or_else(|| {
        last_err.unwrap_or_else(|| node_err("ENOTFOUND", "getaddrinfo ENOTFOUND"))
    })?;
    let connector = TlsConnector::from(config);
    let handshake = connector.connect(server_name.clone(), tcp);
    tokio::pin!(handshake);
    let tls = tokio::select! {
        biased;
        _ = wait_for_dial_cancel(&mut cancel_rx) => {
            return Err(node_err("ECONNABORTED", "connect cancelled"));
        }
        res = tokio::time::timeout(CONNECT_TIMEOUT, &mut handshake) => res
            .map_err(|_| node_err("ETIMEDOUT", "TLS handshake timed out"))?
            .map_err(|e| tls_handshake_error("TLS handshake failed", e))?,
    };

    let mut auth = (*auth).clone();
    auth.server_name = Some(server_name);
    insert_tls_stream(
        &inner,
        TlsStream::Client(tls),
        None,
        Some(auth),
        None,
        None,
        Some(session_store),
    )
}

#[op2]
pub(crate) async fn op_node_tls_upgrade(
    state: Rc<RefCell<OpState>>,
    socket_id: u32,
    #[serde] mut opts: TlsConnectOpts,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.tls_sockets,
        max_open_sockets(),
        "maximum open TLS sockets reached",
    )?;
    let (base_config, auth) =
        build_tls_client_config_with_outcome(&opts, Some(&inner.tls_client_configs))?;
    if let Some(mut key_field) = opts.key.take() {
        key_field.zeroize();
    }
    if let Some(mut passphrase) = opts.passphrase.take() {
        passphrase.zeroize();
    }
    let session_store = select_session_store(&inner.tls_session_stores, opts.session.as_deref());
    let mut config = (*base_config).clone();
    config.resumption = rustls::client::Resumption::store(session_store.clone());
    let config = Arc::new(config);
    let (r, w, server_name) = {
        // Clone the entry out of the table first: the transfer wait below
        // must not hold the std mutex across an await.
        let entry = {
            let map = inner
                .sockets
                .lock()
                .map_err(|_| node_err("EIO", "socket table poisoned"))?;
            map.get(&socket_id)
                .cloned()
                .ok_or_else(|| node_err("ERR_STREAM_DESTROYED", "Base socket is closed"))?
        };
        let busy = |_| node_err("EBUSY", "Base socket has pending I/O");
        // A pending write is a genuine busy condition; a parked read is not —
        // signal it to release the half and then take ownership (NTLS-23).
        // The JS `_tlsTransferring` flag serializes concurrent upgrades of
        // the same socket, so no second admission can race this withdrawal.
        {
            let writer_probe = entry.writer.try_lock().map_err(busy)?;
            if !matches!(writer_probe.as_ref(), Some(NetWriteHalf::Tcp(_))) {
                return Err(node_err(
                    "ENOTSUP",
                    "TLS upgrade requires a live TCP socket",
                ));
            }
        }
        entry.transfer.send_modify(|generation| *generation += 1);
        let mut reader = tokio::time::timeout(Duration::from_secs(5), entry.reader.lock())
            .await
            .map_err(|_| node_err("EBUSY", "Base socket has pending I/O"))?;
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
            .clone()
            .or_else(|| opts.servername.clone().filter(|name| !name.is_empty()))
            .or_else(|| entry.addr.clone().into_remote_address())
            .ok_or_else(|| node_err("ERR_INVALID_ARG_VALUE", "TLS peer identity is unavailable"))?;
        let server_name = ServerName::try_from(identity)
            .map_err(|_| node_err("ERR_INVALID_ARG_VALUE", "Invalid TLS servername"))?;
        // Admission is the capability transition: withdraw the entry only
        // after every fallible check above has passed.
        {
            let mut map = inner
                .sockets
                .lock()
                .map_err(|_| node_err("EIO", "socket table poisoned"))?;
            if map.remove(&socket_id).is_none() {
                return Err(node_err("ERR_STREAM_DESTROYED", "Base socket is closed"));
            }
        }
        (reader.take(), writer.take(), server_name)
    };
    let tcp = match (r, w) {
        (Some(NetReadHalf::Tcp(rh)), Some(NetWriteHalf::Tcp(wh))) => rh
            .reunite(wh)
            .map_err(|_| node_err("EIO", "Failed to reunite TCP socket halves"))?,
        _ => unreachable!("live TCP halves checked before admission"),
    };

    let connector = TlsConnector::from(config);
    let tls = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(server_name.clone(), tcp))
        .await
        .map_err(|_| node_err("ETIMEDOUT", "TLS upgrade handshake timed out"))?
        .map_err(|e| tls_handshake_error("TLS upgrade handshake failed", e))?;
    let mut auth = (*auth).clone();
    auth.server_name = Some(server_name);
    insert_tls_stream(
        &inner,
        TlsStream::Client(tls),
        None,
        Some(auth),
        None,
        None,
        Some(session_store),
    )
}

#[allow(dead_code)] // used by the node-http2 transport when that feature is on
pub(crate) fn build_tls_server_config(
    opts: TlsListenOpts,
) -> Result<rustls::ServerConfig, NetOpError> {
    build_tls_server_config_inner(opts).map(|(config, _, _)| config)
}

fn certified_key_for(
    provider: &Arc<rustls::crypto::CryptoProvider>,
    cert_pems: &[String],
    key_pem: &str,
) -> Result<Arc<rustls::sign::CertifiedKey>, NetOpError> {
    if key_pem.len() > MAX_PEM_INPUT_BYTES {
        return Err(node_err(
            "ERR_OUT_OF_RANGE",
            "PEM key input exceeds 1 MiB limit",
        ));
    }
    let certs = parse_pem_certs(cert_pems)?;
    if certs.is_empty() {
        return Err(node_err(
            "ERR_TLS_CERT_ALTNAME_INVALID",
            "No certificates found in PEM",
        ));
    }
    let key_pem = zeroize::Zeroizing::new(key_pem.to_owned());
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|_| node_err("ERR_OSSL_EVP_BAD_DECRYPT", "Invalid server private key PEM"))?;
    let signing_key = provider.key_provider.load_private_key(key).map_err(|_| {
        node_err(
            "ERR_TLS_CERT_ALTNAME_INVALID",
            "Invalid server cert/key pair",
        )
    })?;
    Ok(Arc::new(rustls::sign::CertifiedKey::new(
        certs,
        signing_key,
    )))
}

pub(crate) type TlsServerConfigParts = (
    rustls::ServerConfig,
    Option<Arc<ServerAuthContext>>,
    Option<Vec<u8>>,
);

#[allow(unused_assignments)]
fn build_tls_server_config_inner(
    mut opts: TlsListenOpts,
) -> Result<TlsServerConfigParts, NetOpError> {
    if opts.passphrase.is_some()
        && opts.key.as_deref().is_some_and(|key| {
            key.contains("ENCRYPTED PRIVATE KEY") || key.contains("Proc-Type: 4,ENCRYPTED")
        })
    {
        return Err(node_err(
            "ERR_OSSL_EVP_BAD_DECRYPT",
            "Encrypted PEM passphrases are not supported",
        ));
    }
    let cert_pems = opts
        .cert
        .take()
        .ok_or_else(|| node_err("ERR_INVALID_ARG_VALUE", "TLS server requires options.cert"))?
        .into_vec();
    let key_pem = zeroize::Zeroizing::new(
        opts.key
            .take()
            .ok_or_else(|| node_err("ERR_INVALID_ARG_VALUE", "TLS server requires options.key"))?,
    );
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
    let own_leaf_der = certs.first().map(|cert| cert.as_ref().to_vec());
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|_| node_err("ERR_OSSL_EVP_BAD_DECRYPT", "Invalid server private key PEM"))?;
    if let Some(mut passphrase) = opts.passphrase.take() {
        passphrase.zeroize();
    }
    let versions =
        select_protocol_versions(opts.min_version.as_deref(), opts.max_version.as_deref())?;
    // Deliberately use the pure-Rust `ring` provider (`rustls 0.23.48` deprecated it in favor of `aws-lc-rs`).
    let provider = provider_with_ciphers(opts.ciphers.as_deref())?;
    let base_builder = rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(versions)
        .map_err(|_| {
            node_err(
                "ERR_TLS_INVALID_PROTOCOL_VERSION",
                "Failed TLS version setup",
            )
        })?;
    let request_cert = opts.request_cert.unwrap_or(false);
    let mut server_auth: Option<Arc<ServerAuthContext>> = None;
    let server_builder = if request_cert {
        let ca_certs = match &opts.ca {
            Some(ca) => parse_pem_certs(&ca.clone().into_vec())?,
            None => Vec::new(),
        };
        if ca_certs.is_empty() {
            if opts.reject_unauthorized != Some(false) {
                return Err(node_err(
                    "ERR_INVALID_ARG_VALUE",
                    "TLS server with requestCert: true requires options.ca",
                ));
            }
            // NTLS-02: no client CA configured and unauthorized peers are
            // tolerated — accept any presented certificate for the handshake;
            // `authorized` is re-derived at completion from the inner
            // verifier retained in `server_auth` (C1).
            let mut root_store = rustls::RootCertStore::empty();
            root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let inner_verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(root_store),
                Arc::clone(&provider),
            )
            .allow_unauthenticated()
            .build()
            .map_err(|_| {
                node_err(
                    "ERR_TLS_CERT_ALTNAME_INVALID",
                    "Failed to build TLS client certificate verifier",
                )
            })?;
            let inner_dyn: Arc<dyn ClientCertVerifier> = inner_verifier;
            server_auth = Some(Arc::new(ServerAuthContext {
                request_cert: true,
                verifier: Some(inner_dyn.clone()),
                permissive_accept_any: true,
            }));
            let verifier = Arc::new(AcceptAnyClientVerifier { inner: inner_dyn });
            base_builder.with_client_cert_verifier(verifier)
        } else {
            let mut root_store = rustls::RootCertStore::empty();
            for cert in ca_certs {
                root_store.add(cert).map_err(|_| {
                    node_err(
                        "ERR_TLS_CERT_ALTNAME_INVALID",
                        "Invalid client CA certificate",
                    )
                })?;
            }
            let mut verifier_builder = rustls::server::WebPkiClientVerifier::builder_with_provider(
                Arc::new(root_store),
                Arc::clone(&provider),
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
            server_auth = Some(Arc::new(ServerAuthContext {
                request_cert: true,
                verifier: Some(verifier.clone()),
                permissive_accept_any: false,
            }));
            base_builder.with_client_cert_verifier(verifier)
        }
    } else {
        server_auth = Some(Arc::new(ServerAuthContext {
            request_cert: false,
            verifier: None,
            permissive_accept_any: false,
        }));
        base_builder.with_no_client_auth()
    };
    let sni_contexts = opts.sni_contexts.clone();
    let mut cfg = if let Some(contexts) = &sni_contexts.filter(|list| !list.is_empty()) {
        // M5: bound SNI context count and cumulative PEM bytes.
        if contexts.len() > MAX_TLS_SNI_CONTEXTS {
            return Err(node_err(
                "ERR_OUT_OF_RANGE",
                "TLS SNI context count exceeds 64 limit",
            ));
        }
        let mut sni_pem_bytes: usize = 0;
        for context in contexts {
            if let Some(cert) = &context.cert {
                for pem in cert.clone().into_vec() {
                    sni_pem_bytes = sni_pem_bytes.saturating_add(pem.len());
                }
            }
            if let Some(key) = &context.key {
                sni_pem_bytes = sni_pem_bytes.saturating_add(key.len());
            }
            if sni_pem_bytes > MAX_TLS_SNI_PEM_BYTES {
                return Err(node_err(
                    "ERR_OUT_OF_RANGE",
                    "TLS SNI PEM input exceeds 4 MiB limit",
                ));
            }
        }
        let default_key = certified_key_for(&provider, &cert_pems, &key_pem)?;
        let mut by_name: HashMap<String, Arc<rustls::sign::CertifiedKey>> = HashMap::new();
        for context in contexts {
            let context_certs = context
                .cert
                .clone()
                .ok_or_else(|| node_err("ERR_INVALID_ARG_VALUE", "SNI context requires cert"))?
                .into_vec();
            let context_key =
                zeroize::Zeroizing::new(context.key.clone().ok_or_else(|| {
                    node_err("ERR_INVALID_ARG_VALUE", "SNI context requires key")
                })?);
            if context.passphrase.is_some() && context_key.contains("ENCRYPTED") {
                return Err(node_err(
                    "ERR_OSSL_EVP_BAD_DECRYPT",
                    "Encrypted PEM passphrases are not supported",
                ));
            }
            let certified = certified_key_for(&provider, &context_certs, &context_key)?;
            by_name.insert(context.hostname.trim().to_ascii_lowercase(), certified);
        }
        server_builder.with_cert_resolver(Arc::new(SniCertResolver {
            default: default_key,
            by_name,
        }))
    } else {
        server_builder.with_single_cert(certs, key).map_err(|_| {
            node_err(
                "ERR_TLS_CERT_ALTNAME_INVALID",
                "Invalid server cert/key pair",
            )
        })?
    };
    if let Some(ref alpns) = opts.alpn_protocols {
        cfg.alpn_protocols = alpns.iter().map(|s| s.as_bytes().to_vec()).collect();
    }
    if let Some(mut ticket_keys) = opts.ticket_keys.take() {
        if ticket_keys.len() != 48 {
            return Err(node_err(
                "ERR_OUT_OF_RANGE",
                "TLS ticket keys must be exactly 48 bytes",
            ));
        }
        cfg.ticketer = Arc::new(Rfc5077Ticketer {
            key: zeroize::Zeroizing::new(ticket_keys.clone()),
        });
        ticket_keys.zeroize();
    }
    // `key_pem` is a `Zeroizing` wrapper: dropped (and zeroized) here.
    Ok((cfg, server_auth, own_leaf_der))
}

#[op2]
pub(crate) async fn op_node_tls_listen(
    state: Rc<RefCell<OpState>>,
    #[string] host: String,
    port: u16,
    backlog: u32,
    #[serde] opts: TlsListenOpts,
) -> Result<u32, NetOpError> {
    let inner = net_state(&state);
    check_table_cap(
        &inner.tls_servers,
        max_open_servers(),
        "maximum open TLS servers reached",
    )?;
    let ipv6_only = opts.ipv6_only;
    let (cfg, server_auth, own_leaf_der) = build_tls_server_config_inner(opts)?;
    let listener = bind_tcp_listener_async(&inner, &host, port, backlog, ipv6_only).await?;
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
        if map.len() >= max_open_servers() {
            return Err(node_err("EMFILE", "maximum open TLS servers reached"));
        }
        map.insert(id, entry);
    }

    let acceptor = TlsAcceptor::from(Arc::new(cfg));
    let server_auth_bg = server_auth.clone();
    let own_leaf_bg = own_leaf_der.clone();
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
            let server_auth_hs = server_auth_bg.clone();
            let own_leaf_hs = own_leaf_bg.clone();
            let peer_addr = stream.peer_addr().ok();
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
                        Ok(Ok(tls)) => match insert_tls_stream(
                            &inner_hs,
                            TlsStream::Server(tls),
                            None,
                            None,
                            server_auth_hs.clone(),
                            own_leaf_hs.clone(),
                            None,
                        ) {
                            Ok(tls_id) => TlsAcceptEvent::Stream(QueuedTlsSocket::new(
                                Arc::clone(&inner_hs),
                                tls_id,
                            )),
                            Err(e) => TlsAcceptEvent::Error(e.with_remote(peer_addr)),
                        },
                        Ok(Err(e)) => TlsAcceptEvent::Error(
                            tls_handshake_error("TLS accept failed", e).with_remote(peer_addr),
                        ),
                        Err(_) => TlsAcceptEvent::Error(node_err(
                            "ERR_TLS_HANDSHAKE_TIMEOUT",
                            "TLS server handshake timed out",
                        ).with_remote(peer_addr)),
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
    if let Some(handle) = &entry.tcp_handle {
        apply_pending_tcp_ctrl_std(Some(&entry.tcp_ctrl), handle);
    }
    let Some(ref mut half) = *reader_guard else {
        return Ok(ReadBytesOutcome::Eof);
    };
    read_with_cancel(half, &mut rx, None).await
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
    } else if tls_id >= CANCEL_TOKEN_NAMESPACE {
        // H2: `tlsClose` on a high-bit dial token cancels the pending
        // `tls.connect` dial (no socket id exists yet).
        cancel_pending_dial(&inner, tls_id);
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
    // Metadata was computed once at insertion (NTLS-11); clone the cached
    // JSON instead of re-walking and re-hashing the DER per call.
    inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).and_then(|e| e.peer_metadata.clone()))
        .map(|meta| (*meta).clone())
}

#[op2]
#[serde]
pub(crate) fn op_node_tls_get_peer_certificate_chain(
    state: &mut OpState,
    tls_id: u32,
) -> Option<Vec<serde_json::Value>> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    let chain = inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).map(|e| e.peer_chain_der.clone()))?;
    if chain.is_empty() {
        return None;
    }
    Some(vaeljs_node_core::net::extract_peer_cert_chain_metadata(
        &chain,
    ))
}

/// Negotiated cipher suite in Node's `{name, standardName, version}` shape.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TlsCipherInfo {
    name: Option<String>,
    standard_name: Option<String>,
    version: Option<String>,
}

#[op2]
#[serde]
pub(crate) fn op_node_tls_get_cipher(state: &mut OpState, tls_id: u32) -> Option<TlsCipherInfo> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    inner.tls_sockets.lock().ok().and_then(|m| {
        m.get(&tls_id).map(|e| TlsCipherInfo {
            name: e.cipher.clone(),
            standard_name: e.cipher_standard.clone(),
            version: e.protocol.clone(),
        })
    })
}

#[op2]
pub(crate) fn op_node_tls_get_session(state: &mut OpState, tls_id: u32) -> ReadBytesOutcome {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    match inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).map(|e| e.session_token.clone()))
    {
        Some(token) if !token.is_empty() => ReadBytesOutcome::Chunk(token),
        _ => ReadBytesOutcome::Eof,
    }
}

#[op2(fast)]
pub(crate) fn op_node_tls_is_session_reused(state: &mut OpState, tls_id: u32) -> bool {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).map(|e| e.resumed))
        .unwrap_or(false)
}

#[op2]
#[string]
pub(crate) fn op_node_tls_get_servername(state: &mut OpState, tls_id: u32) -> Option<String> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).and_then(|e| e.servername.clone()))
}

#[op2]
#[string]
pub(crate) fn op_node_tls_get_ephemeral_key_info(
    state: &mut OpState,
    tls_id: u32,
) -> Option<String> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).and_then(|e| e.ephemeral_key.clone()))
}

/// Parses one PEM certificate into Node peer-certificate metadata (used for
/// `TLSSocket.getCertificate()` on the server side).
#[op2]
#[serde]
pub(crate) fn op_node_tls_parse_certificate(#[string] pem: String) -> Option<serde_json::Value> {
    let der = CertificateDer::pem_slice_iter(pem.as_bytes())
        .next()?
        .ok()?;
    Some(extract_peer_cert_metadata(der.as_ref()))
}

#[op2]
#[serde]
pub(crate) fn op_node_tls_get_own_certificate(
    state: &mut OpState,
    tls_id: u32,
) -> Option<serde_json::Value> {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    inner
        .tls_sockets
        .lock()
        .ok()
        .and_then(|m| m.get(&tls_id).and_then(|e| e.own_metadata.clone()))
        .map(|meta| (*meta).clone())
}

/// Validates secure-context material by building real client and (when a
/// cert/key pair is present) server configurations without connecting.
#[op2]
pub(crate) fn op_node_tls_validate_secure_context(
    #[serde] opts: TlsConnectOpts,
) -> Result<bool, NetOpError> {
    if opts.cert.is_some() != opts.key.is_some() {
        return Err(node_err(
            "ERR_INVALID_ARG_VALUE",
            "TLS cert and key must be provided together",
        ));
    }
    build_tls_client_config_with_outcome(&opts, None)?;
    if opts.cert.is_some() {
        let cert_pems = opts
            .cert
            .clone()
            .map(|cert| cert.into_vec())
            .unwrap_or_default();
        let key_pem = zeroize::Zeroizing::new(opts.key.clone().unwrap_or_default());
        certified_key_for(
            &provider_with_ciphers(opts.ciphers.as_deref())?,
            &cert_pems,
            &key_pem,
        )?;
    }
    Ok(true)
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
    /// NDNS-12: `getaddrinfo` hint flags forwarded from JS
    /// (`ADDRCONFIG`/`V4MAPPED`/`ALL`); only the observable
    /// `V4MAPPED` synthesis is applied (see `dns_lookup_rows_hints`).
    #[serde(default)]
    hints: Option<u32>,
}

#[op2]
pub(crate) async fn op_node_dns_lookup(
    #[string] hostname: String,
    #[serde] opts: Option<DnsLookupOpts>,
) -> Result<DnsLookupRows, NetOpError> {
    if hostname.is_empty() || hostname.len() > 253 || hostname.as_bytes().contains(&0) {
        return Err(node_err("ENOTFOUND", "getaddrinfo ENOTFOUND"));
    }
    let (family, hints) = opts
        .map(|o| (o.family.unwrap_or(0), o.hints.unwrap_or(0)))
        .unwrap_or((0, 0));
    let addrs = tokio::time::timeout(
        DNS_LOOKUP_TIMEOUT,
        tokio::net::lookup_host((hostname.as_str(), 0)),
    )
    .await
    .map_err(|_| node_err("ETIMEDOUT", "DNS lookup timed out"))?
    .map_err(|_| node_err("ENOTFOUND", "getaddrinfo ENOTFOUND"))?;

    let seen = dns_lookup_rows_hints(addrs, family, hints);
    if seen.is_empty() {
        return Err(node_err("ENOTFOUND", "getaddrinfo ENOTFOUND"));
    }
    Ok(DnsLookupRows(seen))
}

#[op2]
pub(crate) async fn op_node_dns_lookup_service(
    #[string] address: String,
    port: u16,
) -> Result<DnsServiceResult, NetOpError> {
    let ip: IpAddr = address
        .parse()
        .map_err(|_| node_err("ERR_INVALID_ARG_VALUE", "Invalid IP address"))?;
    Ok(DnsServiceResult(dns_service(ip, port)))
}

/// NDNS-21: system servers come from the shared mtime-cached reader in
/// node-core (empty on Windows, where `/etc/resolv.conf` does not apply).
fn read_resolv_conf_servers() -> Vec<String> {
    vaeljs_node_core::net::system_dns_servers_cached()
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
        "CAA" => Ok(DnsRecordType::Caa),
        "TLSA" => Ok(DnsRecordType::Tlsa),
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

/// NDNS-05: `Resolver({timeout, tries, maxTimeout})` budget, normalized
/// by the JS facade (milliseconds / rounds).
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DnsQueryOpts {
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    tries: Option<u32>,
    #[serde(default)]
    max_timeout_ms: Option<u64>,
    /// NDNS-04: cancel token from the JS Resolver (see `dnsCancels`).
    #[serde(default)]
    token: Option<u32>,
}

/// Removes a DNS cancel registration when the query future ends.
struct DnsCancelGuard {
    inner: Arc<NetInner>,
    token: Option<u32>,
}

impl Drop for DnsCancelGuard {
    fn drop(&mut self) {
        if let Some(token) = self.token
            && let Ok(mut map) = self.inner.dns_cancels.lock()
        {
            map.remove(&token);
        }
    }
}

/// Null-prototype `{ rows }` envelope for a wire-query result: the host
/// promise must never resolve to a bare `v8::Array`, whose inherited
/// `Object.prototype.then` a guest could pollute to hijack assimilation
/// (mirrors `Packet` in `node_dgram.rs`).
struct DnsRows(Vec<serde_json::Value>);

impl<'s> ToV8<'s> for DnsRows {
    type Error = NetOpError;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'s, 'i>,
    ) -> Result<v8::Local<'s, v8::Value>, Self::Error> {
        let failure = || node_err("EIO", "Failed to materialize DNS response");
        let rows = deno_core::serde_v8::to_v8(scope, &self.0).map_err(|_| failure())?;
        let key = v8::String::new(scope, "rows").ok_or_else(failure)?;
        let null = v8::null(scope);
        Ok(
            v8::Object::with_prototype_and_properties(scope, null.into(), &[key.into()], &[rows])
                .into(),
        )
    }
}

/// Null-prototype `{ rows }` envelope for a system lookup result: the
/// host promise must never resolve to a bare `v8::Array`, whose
/// inherited `Object.prototype.then` a guest could pollute (mirrors
/// [`DnsRows`]; `dns.js` unwraps `{ rows }`).
struct DnsLookupRows(Vec<DnsLookupEntry>);

impl<'s> ToV8<'s> for DnsLookupRows {
    type Error = NetOpError;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'s, 'i>,
    ) -> Result<v8::Local<'s, v8::Value>, Self::Error> {
        let failure = || node_err("EIO", "Failed to materialize DNS response");
        let rows = deno_core::serde_v8::to_v8(scope, &self.0).map_err(|_| failure())?;
        let key = v8::String::new(scope, "rows").ok_or_else(failure)?;
        let null = v8::null(scope);
        Ok(
            v8::Object::with_prototype_and_properties(scope, null.into(), &[key.into()], &[rows])
                .into(),
        )
    }
}

/// Null-prototype `{ hostname, service }` result for a service lookup:
/// the host promise must never resolve to a plain object whose
/// inherited `Object.prototype.then` a guest could pollute. `dns.js`
/// copies the fields into a shielded plain object for the caller.
struct DnsServiceResult(DnsServiceEntry);

impl<'s> ToV8<'s> for DnsServiceResult {
    type Error = NetOpError;

    fn to_v8<'i>(
        self,
        scope: &mut v8::PinScope<'s, 'i>,
    ) -> Result<v8::Local<'s, v8::Value>, Self::Error> {
        let failure = || node_err("EIO", "Failed to materialize DNS response");
        let value = serde_json::to_value(&self.0).map_err(|_| failure())?;
        let object = value.as_object().ok_or_else(failure)?;
        let hostname = object.get("hostname").ok_or_else(failure)?;
        let service = object.get("service").ok_or_else(failure)?;
        let hostname_key = v8::String::new(scope, "hostname").ok_or_else(failure)?;
        let service_key = v8::String::new(scope, "service").ok_or_else(failure)?;
        let hostname_value = deno_core::serde_v8::to_v8(scope, hostname).map_err(|_| failure())?;
        let service_value = deno_core::serde_v8::to_v8(scope, service).map_err(|_| failure())?;
        let null = v8::null(scope);
        Ok(v8::Object::with_prototype_and_properties(
            scope,
            null.into(),
            &[hostname_key.into(), service_key.into()],
            &[hostname_value, service_value],
        )
        .into())
    }
}

/// NDNS-04: cancels the in-flight wire query registered under `token`.
#[op2(fast)]
pub(crate) fn op_node_dns_cancel_query(state: &mut OpState, token: u32) {
    let inner = state.borrow::<NodeNetState>().inner.clone();
    if let Ok(map) = inner.dns_cancels.lock()
        && let Some(sender) = map.get(&token)
    {
        let _ = sender.send(true);
    }
}

/// NDNS-07: retries a truncated (TC=1) query over TCP to the same
/// server (RFC 1035 section 4.2.2), bounded by the attempt deadline.
async fn dns_tcp_query(
    addr: SocketAddr,
    bind_addr: SocketAddr,
    packet: &[u8],
    txid: u16,
    hostname: &str,
    qtype: u16,
    deadline: tokio::time::Instant,
) -> Result<DnsResponse, NetOpError> {
    let timeout = || node_err("ETIMEOUT", "DNS query timed out");
    // Honor setLocalAddress binds when one was configured; the default
    // unspecified bind needs no bound connect.
    let bound = !(bind_addr.ip().is_unspecified() && bind_addr.port() == 0);
    let stream = if bound {
        // Async bound connect: cancelling drops this future immediately
        // instead of parking a blocking thread until its connect ends.
        let socket = if addr.is_ipv6() {
            TcpSocket::new_v6()
        } else {
            TcpSocket::new_v4()
        }
        .map_err(|e| io_err("DNS TCP connect failed", &e))?;
        socket
            .bind(bind_addr)
            .map_err(|e| io_err("DNS TCP connect failed", &e))?;
        tokio::time::timeout_at(deadline, socket.connect(addr))
            .await
            .map_err(|_| timeout())?
            .map_err(|e| io_err("DNS TCP connect failed", &e))?
    } else {
        tokio::time::timeout_at(deadline, TcpStream::connect(addr))
            .await
            .map_err(|_| timeout())?
            .map_err(|e| io_err("DNS TCP connect failed", &e))?
    };
    let (mut reader, mut writer) = stream.into_split();
    let mut framed = Vec::with_capacity(packet.len() + 2);
    framed.extend_from_slice(
        &u16::try_from(packet.len())
            .unwrap_or(u16::MAX)
            .to_be_bytes(),
    );
    framed.extend_from_slice(packet);
    tokio::time::timeout_at(deadline, writer.write_all(&framed))
        .await
        .map_err(|_| timeout())?
        .map_err(|e| io_err("DNS TCP send failed", &e))?;
    let mut len_buf = [0u8; 2];
    tokio::time::timeout_at(deadline, reader.read_exact(&mut len_buf))
        .await
        .map_err(|_| timeout())?
        .map_err(|e| io_err("DNS TCP recv failed", &e))?;
    let len = usize::from(u16::from_be_bytes(len_buf));
    if len < 12 {
        return Err(node_err("EBADRESP", "Invalid DNS TCP response length"));
    }
    let mut buf = vec![0u8; len];
    tokio::time::timeout_at(deadline, reader.read_exact(&mut buf))
        .await
        .map_err(|_| timeout())?
        .map_err(|e| io_err("DNS TCP recv failed", &e))?;
    parse_dns_response_checked(&buf, txid, hostname, qtype)
        .map_err(|_| node_err("EBADRESP", "Invalid DNS TCP response"))
}

#[op2]
pub(crate) async fn op_node_dns_udp_query(
    state: Rc<RefCell<OpState>>,
    #[string] hostname: String,
    #[string] rrtype: String,
    #[serde] servers: Option<Vec<String>>,
    #[serde] local_addrs: Option<DnsLocalAddrs>,
    #[serde] query_opts: Option<DnsQueryOpts>,
) -> Result<DnsRows, NetOpError> {
    // NDNS-01: bound concurrent wire queries per isolate so a script
    // cannot exhaust process-wide file descriptors with pending DNS.
    let inner = net_state(&state);
    drop(state);
    let _dns_permit = inner
        .dns_queries
        .clone()
        .try_acquire_owned()
        .map_err(|_| node_err("EBUSY", "Too many concurrent DNS queries"))?;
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

    // NDNS-14: an explicitly empty server list means "no resolvers"
    // (error, never a silent fall back to the system resolver), and the
    // same 16-server cap as Lite applies (NDNS-09).
    let server_list = match servers {
        Some(list) => {
            if list.is_empty() {
                return Err(node_err("UNKNOWN_ARES_ERROR", "No DNS servers configured"));
            }
            if list.len() > vaeljs_node_core::net::MAX_DNS_SERVERS {
                return Err(node_err(
                    "ERR_INVALID_ARG_VALUE",
                    "Too many DNS servers configured",
                ));
            }
            list
        }
        None => read_resolv_conf_servers(),
    };

    // NDNS-05/NDNS-09: one overall deadline per query (timeout x tries,
    // optionally capped by maxTimeout), shared across servers and rounds.
    let opts = query_opts.unwrap_or_default();
    // NDNS-04: register for `Resolver.cancel()` while this query runs.
    let mut cancel_rx: Option<watch::Receiver<bool>> = None;
    let _cancel_guard = match opts.token.filter(|token| *token != 0) {
        Some(token) => {
            let (sender, receiver) = watch::channel(false);
            if let Ok(mut map) = inner.dns_cancels.lock() {
                map.insert(token, sender);
                cancel_rx = Some(receiver);
            }
            DnsCancelGuard {
                inner: inner.clone(),
                token: Some(token),
            }
        }
        None => DnsCancelGuard {
            inner: inner.clone(),
            token: None,
        },
    };
    const MAX_DNS_BUDGET_MS: u64 = 2_147_483_647;
    let per_attempt_ms = match opts.timeout_ms {
        Some(0) | None => u64::try_from(DNS_TIMEOUT.as_millis()).unwrap_or(5000),
        Some(ms) => ms.min(MAX_DNS_BUDGET_MS),
    };
    let tries = opts.tries.unwrap_or(1).clamp(1, 32);
    let mut budget_ms = per_attempt_ms.saturating_mul(u64::from(tries));
    if let Some(max_ms) = opts.max_timeout_ms.filter(|ms| *ms > 0) {
        budget_ms = budget_ms.min(max_ms.min(MAX_DNS_BUDGET_MS));
    }
    budget_ms = budget_ms.min(MAX_DNS_BUDGET_MS);
    let overall_deadline = tokio::time::Instant::now()
        .checked_add(Duration::from_millis(budget_ms))
        .unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_millis(MAX_DNS_BUDGET_MS));

    let mut last_err: Option<NetOpError> = None;
    let mut cancelled_query = false;
    for _round in 0..tries {
        for (index, srv) in server_list.iter().enumerate() {
            if cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
                return Err(node_err("ECANCELLED", "DNS query cancelled"));
            }
            let now = tokio::time::Instant::now();
            if now >= overall_deadline {
                return Err(node_err("ETIMEOUT", "DNS query timed out"));
            }
            let Some(addr) = parse_dns_server_addr(srv) else {
                continue;
            };
            // Bound EVERY attempt by the per-attempt timeout (never the
            // whole timeout*tries budget), share the remaining budget
            // across servers left in this round, and keep the overall
            // deadline as the outer cap (NDNS-05/NDNS-09).
            let remaining_servers = u32::try_from(server_list.len() - index).unwrap_or(1);
            let per_attempt_deadline = now
                .checked_add(Duration::from_millis(per_attempt_ms))
                .unwrap_or(overall_deadline)
                .min(overall_deadline);
            let share_deadline = now
                .checked_add((overall_deadline - now) / remaining_servers)
                .unwrap_or(overall_deadline);
            let attempt_deadline = per_attempt_deadline
                .min(share_deadline)
                .min(overall_deadline);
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

            let mut resp_buf = vec![0u8; MAX_DNS_PACKET_BYTES];
            let parsed = loop {
                let outcome = tokio::select! {
                    biased;
                    _ = wait_for_dial_cancel(&mut cancel_rx) => {
                        cancelled_query = true;
                        None
                    }
                    res = tokio::time::timeout_at(attempt_deadline, sock.recv(&mut resp_buf)) => Some(res),
                };
                let Some(recv_outcome) = outcome else {
                    break None;
                };
                match recv_outcome {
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
            if cancelled_query {
                return Err(node_err("ECANCELLED", "DNS query cancelled"));
            }
            let Some(parsed) = parsed else {
                continue;
            };
            // NDNS-07: a truncated UDP answer is retried over TCP;
            // partial UDP data is never returned to the caller.
            let parsed = if parsed.truncated {
                // Cancellation aborts the TCP fallback immediately,
                // releasing the query permit and socket (NDNS-04/07).
                let tcp_fut = dns_tcp_query(
                    addr,
                    bind_addr,
                    &packet,
                    txid,
                    &hostname,
                    qtype,
                    attempt_deadline,
                );
                tokio::pin!(tcp_fut);
                let tcp_result = tokio::select! {
                    biased;
                    _ = wait_for_dial_cancel(&mut cancel_rx) => {
                        cancelled_query = true;
                        Err(node_err("ECANCELLED", "DNS query cancelled"))
                    }
                    res = &mut tcp_fut => res,
                };
                if cancelled_query {
                    return Err(node_err("ECANCELLED", "DNS query cancelled"));
                }
                match tcp_result {
                    Ok(resp) => resp,
                    Err(error) => {
                        last_err = Some(error);
                        continue;
                    }
                }
            } else {
                parsed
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

            // NDNS-02: filter by class and qtype (shared with Lite).
            return dns_answers_to_json(parsed, rtype)
                .map(DnsRows)
                .map_err(|code| node_err(code, "DNS query returned no records"));
        }
    }

    Err(last_err.unwrap_or_else(|| node_err("ETIMEOUT", "DNS query timed out")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_flight_dial_slots_are_capped_and_reusable() {
        let inner = Arc::new(NetInner::default());
        let mut reservations = Vec::new();
        for _ in 0..max_open_sockets() {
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
        for _ in 0..(max_open_sockets() - 1) {
            reservations.push(reserve_socket_slot(&inner).expect("slot within cap"));
        }
        let peer = TcpStream::connect(addr).await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let id = insert_tcp_socket(&inner, stream, false, Vec::new())
            .expect("last shared slot accepted");
        assert_eq!(
            inner.pending_dials.load(Ordering::Acquire),
            (max_open_sockets() - 1) as u32
        );
        let peer2 = TcpStream::connect(addr).await.unwrap();
        let (stream2, _) = listener.accept().await.unwrap();
        let err = match insert_tcp_socket(&inner, stream2, false, Vec::new()) {
            Ok(_) => panic!("accepted socket must respect pending dials"),
            Err(err) => err,
        };
        assert_eq!(err.code, "EMFILE");
        drop(reservations);
        let peer3 = TcpStream::connect(addr).await.unwrap();
        let (stream3, _) = listener.accept().await.unwrap();
        let id3 = insert_tcp_socket(&inner, stream3, false, Vec::new())
            .expect("slot recovered after dials end");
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
        let id = insert_tcp_socket(&inner, stream, true, Vec::new()).expect("dial insert");
        reservation.commit();
        assert_eq!(inner.pending_dials.load(Ordering::Acquire), 0);
        assert!(inner.sockets.lock().unwrap().contains_key(&id));
        let mut reservations = Vec::new();
        for _ in 0..(max_open_sockets() - 1) {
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

    #[tokio::test]
    async fn happy_eyeballs_terminates_over_many_unreachable_candidates() {
        // H1-R2: >=5 unreachable (refused) candidates ahead of one reachable
        // listener. Staggered parallel attempts (at most 4 in flight) must
        // terminate with the reachable winner — pre-fix, once 4 attempts
        // were in flight the stagger deadline stayed in the past and the
        // loop busy-spun at 100% CPU ahead of `rx.recv()`.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let winner = listener.local_addr().unwrap();
        let mut closed_addrs = Vec::new();
        for _ in 0..5 {
            let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let closed = probe.local_addr().unwrap();
            drop(probe);
            closed_addrs.push(closed);
        }
        let inner = Arc::new(NetInner::default());
        let mut addrs = closed_addrs.clone();
        addrs.push(winner);
        let mut base_cancel_rx: Option<watch::Receiver<bool>> = None;
        let (stream, attempted) = tokio::time::timeout(
            Duration::from_secs(10),
            connect_tcp_candidates(
                &inner,
                addrs,
                &None,
                None,
                true,
                10,
                None,
                &mut base_cancel_rx,
            ),
        )
        .await
        .expect("happy eyeballs must terminate promptly")
        .expect("reachable candidate must win");
        assert!(
            attempted.len() >= 6,
            "all candidates attempted in order, got {attempted:?}"
        );
        assert!(
            attempted
                .iter()
                .any(|a| a == &format!("{}:{}", winner.ip(), winner.port())),
            "attempted must include the winner, got {attempted:?}"
        );
        drop(stream);

        // All-unreachable variant terminates with an error, not a hang.
        let mut all_closed = closed_addrs.clone();
        all_closed.push(closed_addrs[0]);
        let mut base_cancel_rx: Option<watch::Receiver<bool>> = None;
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            connect_tcp_candidates(
                &inner,
                all_closed,
                &None,
                None,
                true,
                10,
                None,
                &mut base_cancel_rx,
            ),
        )
        .await
        .expect("all-unreachable happy eyeballs must terminate promptly");
        assert!(result.is_err(), "no reachable candidate must error");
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
                tcp_ctrl: Arc::new(StdMutex::new(TcpSocketCtrl {
                    nodelay: false,
                    nodelay_pending: false,
                    keepalive: false,
                    keepalive_delay_ms: 0,
                    keepalive_pending: false,
                })),
                tcp_handle: None,
                addr: SocketAddressInfo::default(),
                alpn: None,
                protocol: None,
                peer_chain_der: Vec::new(),
                peer_metadata: None,
                own_metadata: None,
                cipher: None,
                cipher_standard: None,
                resumed: false,
                session_token: Vec::new(),
                servername: None,
                ephemeral_key: None,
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
        for _ in 0..(max_open_sockets() - 1) {
            reservations.push(reserve_socket_slot(&inner).expect("slot within cap"));
        }
        let reservation = reserve_socket_slot(&inner).expect("last shared slot");
        let id = insert_unix_stream(&inner, stream, true).expect("reserved unix dial insert");
        reservation.commit();
        assert!(inner.sockets.lock().unwrap().contains_key(&id));
        assert_eq!(
            inner.pending_dials.load(Ordering::Acquire),
            (max_open_sockets() - 1) as u32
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
        let id = insert_tcp_socket(&inner, stream, false, Vec::new()).unwrap();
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
        let id = insert_tcp_socket(&inner, stream, false, Vec::new()).unwrap();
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
    #[test]
    fn cipher_selection_maps_openssl_names_and_rejects_unknown() {
        let provider = provider_with_ciphers(Some(
            "TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:TLS_AES_128_GCM_SHA256:\
             ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES128-GCM-SHA256",
        ))
        .expect("DEFAULT_CIPHERS set must map onto ring suites");
        assert_eq!(provider.cipher_suites.len(), 5);
        let names: Vec<String> = provider
            .cipher_suites
            .iter()
            .map(cipher_suite_name)
            .collect();
        assert!(names.contains(&"TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256".to_owned()));
        let err = provider_with_ciphers(Some("BOGUS-CIPHER-X"))
            .expect_err("unknown cipher must fail closed");
        assert_eq!(err.code, "ERR_NOT_IMPLEMENTED");
        assert_eq!(
            openssl_cipher_name("TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256"),
            "ECDHE-RSA-AES128-GCM-SHA256"
        );
        assert_eq!(
            openssl_cipher_name("TLS_AES_256_GCM_SHA384"),
            "TLS_AES_256_GCM_SHA384"
        );
    }

    #[tokio::test]
    async fn transfer_cancels_only_the_parked_read() {
        let (mut writer, _reader) = tokio::io::duplex(8);
        let (_cancel_tx, mut cancel_rx) = watch::channel(false);
        let (transfer_tx, mut transfer_rx) = watch::channel(0u64);
        let task = tokio::spawn(async move {
            read_with_cancel(&mut writer, &mut cancel_rx, Some(&mut transfer_rx)).await
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        transfer_tx.send_modify(|generation| *generation += 1);
        let outcome = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("transfer must return promptly")
            .expect("task join");
        match outcome {
            Err(err) => assert_eq!(err.code, "ERR_TLS_TRANSFERRED"),
            Ok(_) => panic!("transfer-cancelled read must error distinctly"),
        }
    }

    #[tokio::test]
    async fn tcp_keepalive_applies_real_socket_option() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let inner = Arc::new(NetInner::default());
        let id = insert_tcp_socket(&inner, stream, false, Vec::new()).unwrap();
        let entry = inner.sockets.lock().unwrap().get(&id).unwrap().clone();
        set_net_socket_keepalive(&entry, true, 60_000);
        let enabled = {
            let guard = entry.reader.try_lock().unwrap();
            let Some(NetReadHalf::Tcp(reader)) = guard.as_ref() else {
                panic!("expected TCP reader half");
            };
            vaeljs_node_core::net::tcp_keepalive_enabled(reader.as_ref()).unwrap()
        };
        assert!(enabled, "SO_KEEPALIVE must be set on the live socket");
        set_net_socket_keepalive(&entry, false, 0);
        let enabled = {
            let guard = entry.reader.try_lock().unwrap();
            let Some(NetReadHalf::Tcp(reader)) = guard.as_ref() else {
                panic!("expected TCP reader half");
            };
            vaeljs_node_core::net::tcp_keepalive_enabled(reader.as_ref()).unwrap()
        };
        assert!(!enabled);
        drop(peer);
    }

    #[test]
    fn dropping_net_state_closes_all_even_with_background_clone() {
        // NTLS-12: a live TLS listener task legitimately holds an
        // `Arc<NetInner>` clone, so strong_count is > 1 at drop time. The
        // cancel sweep must still run.
        let inner = Arc::new(NetInner::default());
        let tls_id = inner.alloc_id();
        let mut cancel_rx = insert_fake_tls_socket(&inner, tls_id);
        let background_clone = Arc::clone(&inner);
        let state = NodeNetState {
            inner: Arc::clone(&inner),
        };
        drop(state);
        assert!(
            *cancel_rx.borrow_and_update(),
            "drop must cancel entries even while a background clone lives"
        );
        assert!(inner.tls_sockets.lock().unwrap().is_empty());
        drop(background_clone);
    }
}
