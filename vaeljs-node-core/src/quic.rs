//! Sans-I/O QUIC transport engine for `node:quic` (Phase 1, transport only).
//!
//! Built on [`quinn_proto`] 0.11 (RFC 9000 QUIC, RFC 9001 TLS 1.3, RFC 9221
//! unreliable datagrams) with the `ring` provider from `rustls` 0.23. This
//! module performs **no I/O and starts no threads**. Engines bind a UDP socket,
//! feed received datagrams to [`Engine::handle_datagram`], transmit the
//! [`Transmit`] values returned by [`Engine::poll`], and call
//! [`Engine::next_timeout`] to schedule retransmission and idle timers.
//!
//! Resource use is bounded from the first release:
//!
//! * at most [`MAX_ENDPOINTS`] endpoints,
//! * at most [`MAX_SESSIONS_PER_ENDPOINT`] sessions per endpoint,
//! * at most [`MAX_STREAMS_PER_SESSION`] tracked streams per session, with at
//!   most [`MAX_CONCURRENT_REMOTE_BIDI_STREAMS`] +
//!   [`MAX_CONCURRENT_REMOTE_UNI_STREAMS`] +
//!   [`MAX_CONCURRENT_LOCAL_BIDI_STREAMS`] (24) concurrent receive-capable
//!   streams per session,
//! * a bounded pending event queue per endpoint,
//! * a shared [`MAX_ENDPOINT_RECEIVE_BUFFER`] (64 MiB) aggregate receive
//!   budget covering configured transport flow-control receive windows,
//!   per-session datagram receive buffers, and datagrams queued in the
//!   undrained event queue. It does not cap third-party Quinn internal
//!   assembler allocations, and
//! * at most [`MAX_STREAM_BUFFER`] bytes of application write backlog per
//!   stream, with datagram send buffers capped at [`MAX_DATAGRAM_BUFFER`].
//!
//! Closed sessions and finished streams are removed as soon as both directions
//! complete, so a long-lived session can carry an unbounded number of
//! sequential streams without leaking slots.
//!
//! # Example
//!
//! ```
//! use std::time::Instant;
//! use vaeljs_node_core::quic::Engine;
//!
//! let mut engine = Engine::new();
//! let id = engine
//!     .add_endpoint(None)
//!     .expect("endpoint slots are available");
//! assert_eq!(engine.endpoint_count(), 1);
//! assert!(engine.next_timeout(id, Instant::now()).is_none());
//! ```

use std::any::Any;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use quinn_proto::congestion::{BbrConfig, CubicConfig, NewRenoConfig};
use quinn_proto::crypto::rustls::{HandshakeData, QuicClientConfig, QuicServerConfig};
use quinn_proto::{
    ClientConfig, Connection, ConnectionError, ConnectionHandle, DatagramEvent, Dir, Endpoint,
    EndpointConfig, EndpointEvent, IdleTimeout, ServerConfig, StreamEvent, StreamId,
    TransportConfig, VarInt,
};
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
};
use serde::Deserialize;
use serde_json::json;

use crate::buffer::{Encoding, decode as decode_bytes};

/// Maximum concurrently tracked endpoints per runtime.
pub const MAX_ENDPOINTS: usize = 16;
/// Maximum sessions multiplexed on one endpoint.
///
/// Sized so the configured per-session flow-control windows, datagram receive
/// buffers, and queued datagram events fit in the 64 MiB endpoint budget. It
/// is not a cap on Quinn's internal allocator or assembler overhead.
pub const MAX_SESSIONS_PER_ENDPOINT: usize = 32;
/// Maximum tracked streams (both directions) on one session.
pub const MAX_STREAMS_PER_SESSION: usize = 256;
/// Maximum concurrently open peer-initiated bidirectional streams per session.
pub const MAX_CONCURRENT_REMOTE_BIDI_STREAMS: usize = 8;
/// Maximum concurrently open peer-initiated unidirectional streams per session.
pub const MAX_CONCURRENT_REMOTE_UNI_STREAMS: usize = 8;
/// Maximum concurrently open locally initiated bidirectional streams per
/// session.
///
/// Locally initiated bidirectional streams also have a receive half, so they
/// count toward the per-session receive-capable stream budget alongside the
/// peer-initiated bidirectional and unidirectional streams.
pub const MAX_CONCURRENT_LOCAL_BIDI_STREAMS: usize = 8;
/// Alias for [`MAX_CONCURRENT_REMOTE_BIDI_STREAMS`].
pub const MAX_CONCURRENT_BIDI_STREAMS: usize = MAX_CONCURRENT_REMOTE_BIDI_STREAMS;
/// Alias for [`MAX_CONCURRENT_REMOTE_UNI_STREAMS`].
pub const MAX_CONCURRENT_UNI_STREAMS: usize = MAX_CONCURRENT_REMOTE_UNI_STREAMS;
/// Maximum receive-capable streams that can be open at once on one session:
/// peer bidi + peer uni + local bidi = 8 + 8 + 8 = 24. Locally initiated
/// unidirectional streams have no receive half and do not count here.
const MAX_RECEIVE_CAPABLE_STREAMS: usize = MAX_CONCURRENT_REMOTE_BIDI_STREAMS
    + MAX_CONCURRENT_REMOTE_UNI_STREAMS
    + MAX_CONCURRENT_LOCAL_BIDI_STREAMS;
/// Maximum datagrams drained from a session before yielding to the driver.
pub const MAX_DATAGRAMS_PER_POLL: usize = 256;
/// Maximum queued events per endpoint; polling pauses when the queue is full.
pub const MAX_PENDING_EVENTS: usize = 1024;
/// Maximum events one session may add in a single poll pass, so a noisy
/// session cannot starve its siblings of the shared endpoint event budget.
pub const MAX_EVENTS_PER_SESSION_POLL: usize = 128;
/// Maximum application write backlog per stream (16 MiB).
pub const MAX_STREAM_BUFFER: usize = 16 * 1024 * 1024;
/// Datagram send buffer (16 MiB).
pub const MAX_DATAGRAM_BUFFER: usize = 16 * 1024 * 1024;
/// Maximum aggregate QUIC receive budget per endpoint (64 MiB).
///
/// The budget bounds configured transport flow-control receive windows,
/// per-session datagram receive buffers, stream reassembly headroom, and
/// received datagrams copied into the endpoint's undrained event queue.
/// It excludes third-party allocator overhead and Quinn's internal chunk
/// metadata.
pub const MAX_ENDPOINT_RECEIVE_BUFFER: usize = 64 * 1024 * 1024;
/// Alias kept for callers that describe the cap as buffered bytes.
pub const MAX_ENDPOINT_BUFFERED_BYTES: usize = MAX_ENDPOINT_RECEIVE_BUFFER;
/// Share of the endpoint receive budget reserved for datagrams queued in the
/// endpoint event queue. Datagrams beyond this are dropped (unreliable).
pub const MAX_ENDPOINT_QUEUED_DATAGRAM_BYTES: usize = 8 * 1024 * 1024;
/// Alias kept for callers that describe the same queued-datagram budget.
pub const MAX_ENDPOINT_EVENT_DATAGRAM_BUDGET: usize = MAX_ENDPOINT_QUEUED_DATAGRAM_BYTES;
/// Quinn's minimum assembler compaction threshold (32 KiB).
///
/// Documents Quinn's compaction floor only. It is not a bound on retained
/// assembler capacity, allocator overhead, or internal chunk metadata. The
/// endpoint budget charges configured [`MAX_STREAM_RECEIVE_WINDOW`] values
/// and queued datagram events; it does not cap third-party Quinn allocations.
pub const QUINN_STREAM_ASSEMBLER_OVERHEAD: usize = 32 * 1024;
/// Per-session share of the endpoint receive budget after reserving the
/// endpoint-wide queued-datagram budget.
///
/// `(64 MiB - 8 MiB) / 32 sessions = 1.75 MiB` per session.
const MAX_SESSION_RECEIVE_SHARE: usize =
    (MAX_ENDPOINT_RECEIVE_BUFFER - MAX_ENDPOINT_QUEUED_DATAGRAM_BYTES) / MAX_SESSIONS_PER_ENDPOINT;
/// Datagram receive buffer cap (64 KiB per session); unreliable datagrams are
/// dropped on pressure. Bounds both the configured Quinn transport datagram
/// receive buffer and per-session datagrams queued as adapter events. This is
/// independent of the 16 MiB datagram *send* buffer ([`MAX_DATAGRAM_BUFFER`]).
pub const MAX_DATAGRAM_RECEIVE_BUFFER: usize = 64 * 1024;
/// Connection-wide stream receive window.
///
/// [`MAX_ENDPOINT_RECEIVE_BUFFER`] (64 MiB) bounds configured transport
/// flow-control receive windows, per-session datagram receive buffers, and
/// datagram events queued for the adapter. It does not cap third-party Quinn
/// internal assembler allocations.
///
/// The configured per-session windows are:
///
/// ```text
///   connection_receive_window
/// + datagram_receive_buffer
/// + (remote_bidi + remote_uni + local_bidi) * stream_receive_window
/// = C + 64 KiB + 24 * W
/// ```
///
/// Quinn's configured connection flow-control window (`receive_window`) limits
/// how much stream data the transport will accept, and each receive-capable
/// stream is given its own configured `stream_receive_window`. With
/// `W = C / 8` and 24 receive-capable streams, one session's configured share
/// is `C + 64 KiB + 3C = 4C + 64 KiB`. Solving for the 1.75 MiB per-session
/// share gives `C = (1.75 MiB - 64 KiB) / 4 = 442,368 bytes` (432 KiB) and
/// `W = 55,296 bytes` (54 KiB).
///
/// Those configured windows, across 32 sessions, plus the 8 MiB queued-datagram
/// budget, equal the 64 MiB endpoint cap:
///
/// ```text
///   32 * (442,368 + 65,536 + 24 * 55,296) + 8 MiB = 64 MiB
/// ```
pub const MAX_CONNECTION_RECEIVE_WINDOW: usize =
    (MAX_SESSION_RECEIVE_SHARE - MAX_DATAGRAM_RECEIVE_BUFFER) / 4;
/// Per-stream receive window (one eighth of the connection window).
///
/// This is the configured flow-control window advertised for one
/// receive-capable stream. It is not a cap on Quinn's internal assembler
/// allocations.
pub const MAX_STREAM_RECEIVE_WINDOW: usize = MAX_CONNECTION_RECEIVE_WINDOW / 8;
/// Total stream receive/assembler headroom reserved across the maximum number
/// of concurrent receive-capable streams on one session.
pub const MAX_STREAM_REASSEMBLY_HEADROOM: usize =
    MAX_RECEIVE_CAPABLE_STREAMS * MAX_STREAM_RECEIVE_WINDOW;
/// Per-session receive-memory reservation: the connection receive window plus
/// the datagram receive buffer plus one per-stream receive window for each of
/// the 24 receive-capable streams (remote bidi, remote uni, local bidi).
pub const MAX_SESSION_RECEIVE_MEMORY: usize =
    MAX_CONNECTION_RECEIVE_WINDOW + MAX_DATAGRAM_RECEIVE_BUFFER + MAX_STREAM_REASSEMBLY_HEADROOM;
/// Alias kept for callers that used the previous per-session budget name.
pub const MAX_SESSION_RECEIVE_BUFFER: usize = MAX_SESSION_RECEIVE_MEMORY;
/// Default QUIC idle timeout (30 s), matching RFC 9308 guidance.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Default handshake timeout (10 s).
pub const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Default ALPN used when the caller omits `alpn` on both sides.
pub const DEFAULT_ALPN: &[u8] = b"vjs";
/// How long a closed connection is retained to flush its CONNECTION_CLOSE.
const DRAIN_LINGER: Duration = Duration::from_secs(3);
/// Maximum accepted ALPN list length and identifier length.
const MAX_ALPN_PROTOCOLS: usize = 16;
const MAX_ALPN_LEN: usize = 255;

/// Coded engine error with a stable Node-style code.
#[derive(Debug, Clone)]
pub struct QuicError {
    /// Stable `ERR_*` code.
    pub code: &'static str,
    /// Human-readable message (never echoes secrets).
    pub message: String,
}

impl QuicError {
    /// Creates a coded error.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Invalid option value.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("ERR_INVALID_ARG_VALUE", message)
    }

    /// The referenced endpoint or session does not exist.
    pub fn closed() -> Self {
        Self::new("ERR_QUIC_CLOSED", "QUIC endpoint or session is closed")
    }
}

impl std::fmt::Display for QuicError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for QuicError {}

impl From<crate::NodeCoreError> for QuicError {
    fn from(error: crate::NodeCoreError) -> Self {
        Self::invalid(error.to_string())
    }
}

/// One UDP datagram the driver must transmit.
#[derive(Debug, Clone)]
pub struct Transmit {
    /// Destination address.
    pub destination: SocketAddr,
    /// Encoded QUIC datagram.
    pub data: Vec<u8>,
}

/// Option value accepted as a single ALPN identifier or a preference list.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum AlpnValue {
    /// One protocol identifier.
    One(String),
    /// Ordered list of protocol identifiers.
    Many(Vec<String>),
}

/// `node:quic` endpoint/session options after JS normalization.
///
/// Binary TLS material is carried as base64-encoded PEM (or DER) text so the
/// same JSON contract works on both engines.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    /// Local bind address (`host:port`), default `0.0.0.0:0`.
    pub address: Option<String>,
    /// ALPN identifier or ordered identifier list.
    pub alpn: Option<AlpnValue>,
    /// Server certificate chain, base64-encoded PEM/DER entries.
    pub certs: Option<Vec<String>>,
    /// Server private key, base64-encoded PEM/DER entries.
    pub keys: Option<Vec<String>>,
    /// Client trust anchors, base64-encoded PEM/DER entries.
    pub ca: Option<Vec<String>>,
    /// TLS SNI / expected certificate name.
    pub servername: Option<String>,
    /// Verify the peer certificate (default `true`, fail closed).
    pub reject_unauthorized: Option<bool>,
    /// Congestion controller: `reno`, `cubic`, or `bbr`.
    pub cc: Option<String>,
    /// Idle timeout in milliseconds (default 30 000).
    pub max_idle_timeout: Option<u64>,
    /// Maximum concurrent peer-initiated bidirectional streams.
    pub max_streams_bidi: Option<u64>,
    /// Maximum concurrent peer-initiated unidirectional streams.
    pub max_streams_uni: Option<u64>,
    // Locally initiated bidirectional streams are capped separately by
    // `MAX_CONCURRENT_LOCAL_BIDI_STREAMS`.
    /// Handshake timeout in milliseconds (default 10 000).
    pub handshake_timeout: Option<u64>,
}

impl Options {
    /// Parses the JSON option string produced by the shared JS facade.
    pub fn parse(json: &str) -> Result<Self, QuicError> {
        serde_json::from_str(json)
            .map_err(|error| QuicError::invalid(format!("Invalid QUIC options: {error}")))
    }

    /// Normalized ALPN identifiers. An omitted value defaults to [`DEFAULT_ALPN`].
    pub fn alpn_protocols(&self) -> Result<Vec<Vec<u8>>, QuicError> {
        let raw = match &self.alpn {
            None => return Ok(vec![DEFAULT_ALPN.to_vec()]),
            Some(AlpnValue::One(value)) => vec![value.clone()],
            Some(AlpnValue::Many(values)) => values.clone(),
        };
        if raw.is_empty() || raw.len() > MAX_ALPN_PROTOCOLS {
            return Err(QuicError::invalid(
                "alpn must contain between 1 and 16 protocol identifiers",
            ));
        }
        let mut out = Vec::with_capacity(raw.len());
        for value in raw {
            if value.is_empty() || value.len() > MAX_ALPN_LEN {
                return Err(QuicError::invalid(
                    "alpn identifiers must be 1 to 255 bytes",
                ));
            }
            out.push(value.into_bytes());
        }
        Ok(out)
    }

    /// Effective handshake timeout.
    pub fn handshake_timeout(&self) -> Duration {
        match self.handshake_timeout {
            Some(ms) if ms > 0 => Duration::from_millis(ms.min(300_000)),
            _ => DEFAULT_HANDSHAKE_TIMEOUT,
        }
    }

    /// Server name for a connection to `address`.
    ///
    /// An explicit `servername` always wins. Otherwise the host component of
    /// the target address is used, so SNI and certificate verification bind to
    /// the host actually being connected to instead of a fixed placeholder.
    pub fn server_name_for(&self, address: &str) -> String {
        if let Some(name) = self.servername.as_ref().filter(|name| !name.is_empty()) {
            return name.clone();
        }
        host_of(address).unwrap_or_else(|| "localhost".to_owned())
    }
}

/// Extracts the host component of a `host:port` or `[v6]:port` address.
fn host_of(address: &str) -> Option<String> {
    let address = address.trim();
    if let Ok(addr) = address.parse::<SocketAddr>() {
        return Some(addr.ip().to_string());
    }
    if let Some(rest) = address.strip_prefix('[')
        && let Some((host, _)) = rest.split_once(']')
        && !host.is_empty()
    {
        return Some(host.to_owned());
    }
    address
        .rsplit_once(':')
        .map(|(host, _)| host.to_owned())
        .filter(|host| !host.is_empty())
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    // Deliberately the pure-Rust `ring` provider: it shares the workspace's
    // existing rustls 0.23 graph and avoids an `aws-lc-sys` C build.
    #[allow(deprecated)]
    {
        Arc::new(rustls::crypto::ring::default_provider())
    }
}

fn decode_material(item: &str) -> Result<Vec<u8>, QuicError> {
    decode_bytes(item, Encoding::Base64)
        .map_err(|_| QuicError::invalid("TLS material must be valid base64"))
}

fn is_pem(raw: &[u8]) -> bool {
    let head = raw
        .iter()
        .copied()
        .skip_while(u8::is_ascii_whitespace)
        .take(11)
        .collect::<Vec<_>>();
    head == b"-----BEGIN "
}

/// Extracts `(label, der)` pairs from one or more PEM blocks.
fn pem_blocks(raw: &[u8]) -> Result<Vec<(String, Vec<u8>)>, QuicError> {
    let text = std::str::from_utf8(raw)
        .map_err(|_| QuicError::invalid("TLS PEM material must be UTF-8"))?;
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(begin) = rest.find("-----BEGIN ") {
        let after_begin = &rest[begin + "-----BEGIN ".len()..];
        let Some(label_end) = after_begin.find("-----") else {
            return Err(QuicError::invalid("Malformed PEM BEGIN line"));
        };
        let label = &after_begin[..label_end];
        let body_start = &after_begin[label_end + 5..];
        let end_marker = format!("-----END {label}-----");
        let Some(end) = body_start.find(&end_marker) else {
            return Err(QuicError::invalid("Malformed PEM END line"));
        };
        let body: String = body_start[..end]
            .chars()
            .filter(|ch| !ch.is_ascii_whitespace())
            .collect();
        let der = decode_bytes(&body, Encoding::Base64)
            .map_err(|_| QuicError::invalid("PEM body must be valid base64"))?;
        out.push((label.to_owned(), der));
        rest = &body_start[end + end_marker.len()..];
    }
    if out.is_empty() {
        return Err(QuicError::invalid("No PEM blocks found"));
    }
    Ok(out)
}

/// Parses configured certificate material into DER chains.
pub fn certificates(
    items: &[String],
    what: &str,
) -> Result<Vec<CertificateDer<'static>>, QuicError> {
    let mut out = Vec::new();
    for item in items {
        let raw = decode_material(item)?;
        if is_pem(&raw) {
            for (label, der) in pem_blocks(&raw)? {
                if label == "CERTIFICATE" {
                    out.push(CertificateDer::from(der));
                }
            }
        } else {
            out.push(CertificateDer::from(raw));
        }
    }
    if out.is_empty() {
        return Err(QuicError::invalid(format!(
            "{what} must contain a certificate"
        )));
    }
    Ok(out)
}

fn private_key(items: &[String]) -> Result<PrivateKeyDer<'static>, QuicError> {
    let first = items
        .first()
        .ok_or_else(|| QuicError::invalid("keys must contain a private key"))?;
    let raw = decode_material(first)?;
    if !is_pem(&raw) {
        return Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(raw)));
    }
    let blocks = pem_blocks(&raw)?;
    for (label, der) in blocks {
        match label.as_str() {
            "PRIVATE KEY" => return Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der))),
            "RSA PRIVATE KEY" => return Ok(PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(der))),
            "EC PRIVATE KEY" => return Ok(PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(der))),
            _ => {}
        }
    }
    Err(QuicError::invalid("Unsupported private key PEM label"))
}

fn congestion_factory(
    cc: Option<&str>,
) -> Result<Arc<dyn quinn_proto::congestion::ControllerFactory + Send + Sync>, QuicError> {
    match cc.unwrap_or("cubic").to_ascii_lowercase().as_str() {
        "reno" | "newreno" | "new_reno" => Ok(Arc::new(NewRenoConfig::default())),
        "cubic" => Ok(Arc::new(CubicConfig::default())),
        "bbr" => Ok(Arc::new(BbrConfig::default())),
        other => Err(QuicError::invalid(format!(
            "Unsupported congestion control algorithm: {other}"
        ))),
    }
}

fn transport_config(options: &Options) -> Result<TransportConfig, QuicError> {
    let mut config = TransportConfig::default();
    let bidi = options
        .max_streams_bidi
        .unwrap_or(MAX_CONCURRENT_REMOTE_BIDI_STREAMS as u64)
        .clamp(1, MAX_CONCURRENT_REMOTE_BIDI_STREAMS as u64);
    let uni = options
        .max_streams_uni
        .unwrap_or(MAX_CONCURRENT_REMOTE_UNI_STREAMS as u64)
        .clamp(1, MAX_CONCURRENT_REMOTE_UNI_STREAMS as u64);
    config
        .max_concurrent_bidi_streams(
            VarInt::from_u64(bidi)
                .map_err(|_| QuicError::invalid("maxStreamsBidi is out of range"))?,
        )
        .max_concurrent_uni_streams(
            VarInt::from_u64(uni)
                .map_err(|_| QuicError::invalid("maxStreamsUni is out of range"))?,
        )
        .max_idle_timeout(Some(
            IdleTimeout::try_from(match options.max_idle_timeout {
                Some(ms) if ms > 0 => Duration::from_millis(ms.min(86_400_000)),
                _ => DEFAULT_IDLE_TIMEOUT,
            })
            .map_err(|_| QuicError::invalid("maxIdleTimeout is out of range"))?,
        ))
        .stream_receive_window(VarInt::from_u32(MAX_STREAM_RECEIVE_WINDOW as u32))
        .receive_window(VarInt::from_u32(MAX_CONNECTION_RECEIVE_WINDOW as u32))
        .datagram_receive_buffer_size(Some(MAX_DATAGRAM_RECEIVE_BUFFER))
        .datagram_send_buffer_size(MAX_DATAGRAM_BUFFER)
        .congestion_controller_factory(congestion_factory(options.cc.as_deref())?);
    Ok(config)
}

/// Builds a QUIC server configuration (TLS 1.3 + rustls `ring`).
pub fn server_config(options: &Options) -> Result<Arc<ServerConfig>, QuicError> {
    let certs = options
        .certs
        .as_deref()
        .ok_or_else(|| QuicError::invalid("listen() requires certs"))?;
    let keys = options
        .keys
        .as_deref()
        .ok_or_else(|| QuicError::invalid("listen() requires keys"))?;
    let chain = certificates(certs, "certs")?;
    let key = private_key(keys)?;
    let alpn = options.alpn_protocols()?;
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| QuicError::invalid(format!("TLS 1.3 is unavailable: {error}")))?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|error| {
            QuicError::invalid(format!("Invalid server certificate or key: {error}"))
        })?;
    tls.alpn_protocols = alpn;
    let crypto = QuicServerConfig::try_from(Arc::new(tls))
        .map_err(|error| QuicError::invalid(format!("QUIC TLS configuration failed: {error}")))?;
    let mut config = ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(Arc::new(transport_config(options)?));
    Ok(Arc::new(config))
}

/// Trusts every certificate. Only selected when `rejectUnauthorized` is
/// explicitly `false`; the default client path verifies against the system or
/// caller-supplied CA roots.
#[derive(Debug)]
struct NoCertificateVerification {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Builds a QUIC client configuration and its expected server name.
///
/// The returned name is `options.server_name_for(address)`: an explicit
/// `servername` wins, otherwise SNI/verification bind to the host actually
/// being connected to. There is deliberately no address-free default
/// (NQUIC-17) — a fixed `"localhost"` fallback would silently weaken
/// hostname binding for embedders that used the returned name directly.
pub fn client_config(
    options: &Options,
    address: &str,
) -> Result<(ClientConfig, String), QuicError> {
    let alpn = options.alpn_protocols()?;
    let mut roots = rustls::RootCertStore::empty();
    match options.ca.as_deref() {
        Some(ca) if !ca.is_empty() => {
            for cert in certificates(ca, "ca")? {
                roots.add(cert).map_err(|error| {
                    QuicError::invalid(format!("Invalid CA certificate: {error}"))
                })?;
            }
        }
        _ => roots
            .roots
            .extend_from_slice(webpki_roots::TLS_SERVER_ROOTS),
    }
    let builder = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| QuicError::invalid(format!("TLS 1.3 is unavailable: {error}")))?;
    let mut tls = if options.reject_unauthorized.unwrap_or(true) {
        builder.with_root_certificates(roots).with_no_client_auth()
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoCertificateVerification {
                provider: provider(),
            }))
            .with_no_client_auth()
    };
    tls.alpn_protocols = alpn;
    let crypto = QuicClientConfig::try_from(tls)
        .map_err(|error| QuicError::invalid(format!("QUIC TLS configuration failed: {error}")))?;
    let mut config = ClientConfig::new(Arc::new(crypto));
    config.transport_config(Arc::new(transport_config(options)?));
    Ok((config, options.server_name_for(address)))
}

struct StreamSlot {
    bidi: bool,
    local: bool,
    fin_read: bool,
    reset_received: Option<u64>,
    send_finished: bool,
    end_requested: bool,
    reset_sent: bool,
    /// Peer `STOP_SENDING` code for our send half (NQUIC-13). Recording the
    /// stop closes only the send half: the receive half stays open inside
    /// Quinn's flow-controlled receive window until the peer sends
    /// FIN/RESET or the local application explicitly stops/destroys it.
    /// Bytes are never copied into an engine-side backlog, so repeated
    /// unconsumed stopped streams stay bounded by Quinn's per-stream
    /// receive window and per-session stream limit instead of an
    /// unbudgeted `VecDeque` per stream.
    send_stopped: Option<u64>,
    pending: VecDeque<Vec<u8>>,
    pending_bytes: usize,
    readable_signaled: bool,
    bytes_sent: u64,
    bytes_received: u64,
}

impl StreamSlot {
    fn new(bidi: bool, local: bool) -> Self {
        Self {
            bidi,
            local,
            fin_read: false,
            reset_received: None,
            send_finished: false,
            end_requested: false,
            reset_sent: false,
            send_stopped: None,
            pending: VecDeque::new(),
            pending_bytes: 0,
            readable_signaled: false,
            bytes_sent: 0,
            bytes_received: 0,
        }
    }

    fn done(&self) -> bool {
        let recv_done = if !self.bidi && self.local {
            true
        } else {
            // A peer STOP_SENDING does not finish the receive half: the
            // slot stays alive (bounded by Quinn's receive window and the
            // per-session stream limit) until the peer's FIN/RESET or a
            // local stop/destroy (NQUIC-13).
            self.fin_read || self.reset_received.is_some()
        };
        let send_done = if !self.bidi && !self.local {
            true
        } else {
            self.send_finished || self.reset_sent || self.send_stopped.is_some()
        };
        recv_done && send_done
    }
}

struct SessionSlot {
    conn: Connection,
    handle: usize,
    remote: SocketAddr,
    servername: String,
    streams: HashMap<u64, StreamSlot>,
    connected: bool,
    lost_emitted: bool,
    closed_at: Option<Instant>,
    handshake_deadline: Option<Instant>,
    timeout: Option<Instant>,
    datagram_backlog: bool,
    /// Payload bytes admitted since the last quiet period. Stops a paced burst
    /// from refilling the 64 KiB cap while the application is still draining.
    datagram_admitted: usize,
    /// Earliest time a new datagram may be admitted after the cap was hit.
    datagram_resume_at: Option<Instant>,
    /// Streams with a caller parked in [`Engine::read_stream`].
    pending_reads: HashSet<u64>,
    /// Set when this session closed or was lost and adapters have not yet
    /// drained the notice. Independent of the event queue.
    close_notice: bool,
    /// Set once a close has been recorded for [`Engine::drain_closed_sessions`].
    ///
    /// Stays set after that drain so a later poll does not report the same
    /// close again. Distinct from [`SessionSlot::lost_emitted`], which is set
    /// only when `ConnectionLost` itself fits in the event queue.
    close_latched: bool,
    created_at: Instant,
}

struct EndpointSlot {
    endpoint: Endpoint,
    server_config: Option<Arc<ServerConfig>>,
    handshake_timeout: Duration,
    sessions: HashMap<u32, SessionSlot>,
    by_handle: HashMap<usize, u32>,
    events: VecDeque<EngineEvent>,
    /// Sessions closed or lost since the adapter last drained them.
    ///
    /// Independent of `events`, so a full adapter FIFO cannot delay datagram
    /// purge. [`Engine::drain_closed_sessions`] takes the list.
    closed_sessions: Vec<u32>,
    queued_datagram_bytes: usize,
    /// Per-session bytes charged for datagram events still in `events`.
    session_datagram_bytes: HashMap<u32, usize>,
    /// Bytes the adapter already holds for each session. Ingress will not queue
    /// a datagram that would make `hold + queued + len` exceed
    /// [`MAX_DATAGRAM_RECEIVE_BUFFER`].
    session_datagram_hold: HashMap<u32, usize>,
    scratch: Vec<u8>,
    draining: bool,
    packets_sent: u64,
    packets_received: u64,
    bytes_sent: u64,
    bytes_received: u64,
    client_sessions: u64,
    server_sessions: u64,
    poll_cursor: usize,
    created_at: Instant,
}

/// Application-facing event produced by the sans-I/O engine.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    /// A peer opened a new session on a listening endpoint.
    IncomingSession {
        /// Endpoint identifier.
        endpoint: u32,
        /// Session identifier.
        session: u32,
        /// Peer address.
        remote: SocketAddr,
        /// Negotiated ALPN, when known.
        protocol: Option<String>,
    },
    /// The TLS handshake completed.
    Connected {
        /// Endpoint identifier.
        endpoint: u32,
        /// Session identifier.
        session: u32,
        /// Negotiated ALPN.
        protocol: Option<String>,
        /// SNI hostname.
        servername: String,
    },
    /// The session closed or failed.
    ConnectionLost {
        /// Endpoint identifier.
        endpoint: u32,
        /// Session identifier.
        session: u32,
        /// Stable error code.
        code: &'static str,
        /// Human-readable message.
        message: String,
        /// QUIC or TLS error code when available.
        error_code: u64,
        /// Whether the close originated with the peer.
        remote: bool,
    },
    /// A stream was opened locally or by the peer.
    StreamOpened {
        /// Endpoint identifier.
        endpoint: u32,
        /// Session identifier.
        session: u32,
        /// Stream identifier.
        stream: u64,
        /// Whether the stream is bidirectional.
        bidi: bool,
        /// Whether this side initiated the stream.
        local: bool,
    },
    /// The peer reset a stream.
    StreamReset {
        /// Endpoint identifier.
        endpoint: u32,
        /// Session identifier.
        session: u32,
        /// Stream identifier.
        stream: u64,
        /// Peer application error code.
        error_code: u64,
    },
    /// A stream has data, a FIN, or a reset to observe.
    Readable {
        /// Endpoint identifier.
        endpoint: u32,
        /// Session identifier.
        session: u32,
        /// Stream identifier.
        stream: u64,
    },
    /// A blocked send queue made progress.
    Writable {
        /// Endpoint identifier.
        endpoint: u32,
        /// Session identifier.
        session: u32,
        /// Stream identifier.
        stream: u64,
        /// Bytes still queued for transmission.
        buffered: usize,
    },
    /// All locally sent data was acknowledged.
    Finished {
        /// Endpoint identifier.
        endpoint: u32,
        /// Session identifier.
        session: u32,
        /// Stream identifier.
        stream: u64,
    },
    /// The peer asked this side to stop sending.
    Stopped {
        /// Endpoint identifier.
        endpoint: u32,
        /// Session identifier.
        session: u32,
        /// Stream identifier.
        stream: u64,
        /// Peer error code.
        error_code: u64,
    },
    /// An unreliable datagram arrived.
    Datagram {
        /// Endpoint identifier.
        endpoint: u32,
        /// Session identifier.
        session: u32,
        /// Datagram payload.
        data: Vec<u8>,
    },
}

impl EngineEvent {
    /// Renders the event as a JSON string for the shared JS facade.
    pub fn to_json(&self) -> String {
        let value = match self {
            EngineEvent::IncomingSession {
                endpoint,
                session,
                remote,
                protocol,
            } => json!({
                "type": "session",
                "endpoint": endpoint,
                "session": session,
                "remote": remote.to_string(),
                "protocol": protocol,
            }),
            EngineEvent::Connected {
                endpoint,
                session,
                protocol,
                servername,
            } => json!({
                "type": "connected",
                "endpoint": endpoint,
                "session": session,
                "protocol": protocol,
                "servername": servername,
            }),
            EngineEvent::ConnectionLost {
                endpoint,
                session,
                code,
                message,
                error_code,
                remote,
            } => json!({
                "type": "close",
                "endpoint": endpoint,
                "session": session,
                "code": code,
                "message": message,
                "errorCode": error_code,
                "remote": remote,
            }),
            EngineEvent::StreamOpened {
                endpoint,
                session,
                stream,
                bidi,
                local,
            } => json!({
                "type": "stream",
                "endpoint": endpoint,
                "session": session,
                "stream": stream,
                "direction": if *bidi { "bidi" } else { "uni" },
                "local": local,
            }),
            EngineEvent::StreamReset {
                endpoint,
                session,
                stream,
                error_code,
            } => json!({
                "type": "reset",
                "endpoint": endpoint,
                "session": session,
                "stream": stream,
                "errorCode": error_code,
            }),
            EngineEvent::Readable {
                endpoint,
                session,
                stream,
            } => json!({
                "type": "readable",
                "endpoint": endpoint,
                "session": session,
                "stream": stream,
            }),
            EngineEvent::Writable {
                endpoint,
                session,
                stream,
                buffered,
            } => json!({
                "type": "writable",
                "endpoint": endpoint,
                "session": session,
                "stream": stream,
                "buffered": buffered,
            }),
            EngineEvent::Finished {
                endpoint,
                session,
                stream,
            } => json!({
                "type": "finished",
                "endpoint": endpoint,
                "session": session,
                "stream": stream,
            }),
            EngineEvent::Stopped {
                endpoint,
                session,
                stream,
                error_code,
            } => json!({
                "type": "stopped",
                "endpoint": endpoint,
                "session": session,
                "stream": stream,
                "errorCode": error_code,
            }),
            EngineEvent::Datagram {
                endpoint,
                session,
                data,
            } => json!({
                "type": "datagram",
                "endpoint": endpoint,
                "session": session,
                "data": crate::buffer::encode(data, Encoding::Base64),
            }),
        };
        value.to_string()
    }
}

/// Result of reading one stream chunk.
#[derive(Debug)]
pub enum ReadResult {
    /// Data bytes.
    Data(Vec<u8>),
    /// Clean end of stream.
    Finished,
    /// The peer reset the stream.
    Reset(u64),
    /// The peer stopped our send side; the stream is unusable.
    Stopped(u64),
    /// No data is currently available.
    Blocked,
}

/// Result of one write attempt.
#[derive(Debug, Clone, Copy)]
pub struct WriteResult {
    /// Bytes still queued in the engine after the call.
    pub buffered: usize,
}

/// Sans-I/O QUIC engine shared by the V8 and Lite drivers.
pub struct Engine {
    endpoints: HashMap<u32, EndpointSlot>,
    next_endpoint: u32,
    next_session: u32,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    /// Creates an empty engine.
    pub fn new() -> Self {
        Self {
            endpoints: HashMap::new(),
            next_endpoint: 1,
            next_session: 1,
        }
    }

    /// Registers an endpoint. `server` enables listening; outgoing sessions are
    /// started with [`Engine::connect`], which carries a per-session client
    /// configuration and server name.
    pub fn add_endpoint(&mut self, server: Option<Arc<ServerConfig>>) -> Result<u32, QuicError> {
        if self.endpoints.len() >= MAX_ENDPOINTS {
            return Err(QuicError::new(
                "ERR_QUIC_ENDPOINT_LIMIT",
                "Too many QUIC endpoints",
            ));
        }
        let endpoint = Endpoint::new(
            Arc::new(EndpointConfig::default()),
            server.clone(),
            false,
            None,
        );
        let id = self.next_endpoint;
        self.next_endpoint = self.next_endpoint.saturating_add(1);
        self.endpoints.insert(
            id,
            EndpointSlot {
                endpoint,
                server_config: server,
                handshake_timeout: DEFAULT_HANDSHAKE_TIMEOUT,
                sessions: HashMap::new(),
                by_handle: HashMap::new(),
                events: VecDeque::new(),
                closed_sessions: Vec::new(),
                queued_datagram_bytes: 0,
                session_datagram_bytes: HashMap::new(),
                session_datagram_hold: HashMap::new(),
                scratch: Vec::with_capacity(2048),
                draining: false,
                packets_sent: 0,
                packets_received: 0,
                bytes_sent: 0,
                bytes_received: 0,
                client_sessions: 0,
                server_sessions: 0,
                poll_cursor: 0,
                created_at: Instant::now(),
            },
        );
        Ok(id)
    }

    /// Sets the handshake deadline used for sessions accepted by an endpoint.
    pub fn set_handshake_timeout(&mut self, endpoint: u32, timeout: Duration) -> bool {
        if let Some(entry) = self.endpoints.get_mut(&endpoint) {
            entry.handshake_timeout = timeout;
            true
        } else {
            false
        }
    }

    /// Number of live endpoints.
    pub fn endpoint_count(&self) -> usize {
        self.endpoints.len()
    }

    /// Marks an endpoint closed and drops all of its sessions.
    pub fn remove_endpoint(&mut self, endpoint: u32) -> bool {
        self.endpoints.remove(&endpoint).is_some()
    }

    /// Whether an endpoint identifier is live.
    pub fn has_endpoint(&self, endpoint: u32) -> bool {
        self.endpoints.contains_key(&endpoint)
    }

    /// Finds the endpoint that owns a session.
    pub fn endpoint_for_session(&self, session: u32) -> Option<u32> {
        self.endpoints
            .iter()
            .find_map(|(&id, entry)| entry.sessions.contains_key(&session).then_some(id))
    }

    /// Enables server-side acceptance on an existing endpoint.
    pub fn enable_server(
        &mut self,
        endpoint: u32,
        server: Arc<ServerConfig>,
    ) -> Result<(), QuicError> {
        let entry = self
            .endpoints
            .get_mut(&endpoint)
            .ok_or_else(QuicError::closed)?;
        entry.server_config = Some(server.clone());
        entry.endpoint.set_server_config(Some(server));
        Ok(())
    }

    /// Closes every session on an endpoint with an application close.
    ///
    /// The endpoint is marked draining rather than closed so the driver can
    /// still poll and transmit the queued `CONNECTION_CLOSE` frames.
    pub fn close_endpoint(&mut self, endpoint: u32, code: u64, reason: &str, now: Instant) {
        let Some(entry) = self.endpoints.get_mut(&endpoint) else {
            return;
        };
        entry.draining = true;
        let sessions: Vec<u32> = entry.sessions.keys().copied().collect();
        for session in sessions {
            if let Some(slot) = entry.sessions.get_mut(&session) {
                slot.conn.close(
                    now,
                    VarInt::from_u64(code).unwrap_or(VarInt::MAX),
                    Bytes::copy_from_slice(reason.as_bytes()),
                );
                slot.closed_at = Some(now);
            }
        }
    }

    /// Number of live sessions on an endpoint.
    pub fn session_count(&self, endpoint: u32) -> usize {
        self.endpoints
            .get(&endpoint)
            .map_or(0, |entry| entry.sessions.len())
    }

    /// Receive-buffer bytes reserved by an endpoint's live sessions plus
    /// datagrams still queued in its event queue.
    ///
    /// Each session reserves [`MAX_SESSION_RECEIVE_MEMORY`] (connection
    /// receive window, datagram receive buffer, and one per-stream receive
    /// window per receive-capable stream), and queued datagrams are charged up
    /// to [`MAX_ENDPOINT_QUEUED_DATAGRAM_BYTES`], so the total never exceeds
    /// [`MAX_ENDPOINT_RECEIVE_BUFFER`].
    pub fn endpoint_receive_budget_used(&self, endpoint: u32) -> usize {
        self.endpoints.get(&endpoint).map_or(0, |entry| {
            entry
                .sessions
                .len()
                .saturating_mul(MAX_SESSION_RECEIVE_MEMORY)
                .saturating_add(entry.queued_datagram_bytes)
        })
    }

    /// Bytes currently charged for datagrams queued in an endpoint event queue.
    pub fn endpoint_queued_datagram_bytes(&self, endpoint: u32) -> usize {
        self.endpoints
            .get(&endpoint)
            .map_or(0, |entry| entry.queued_datagram_bytes)
    }

    /// Bytes of datagram events still queued for one session.
    ///
    /// Adapters share this charge with their own undrained queue. A datagram may
    /// be buffered only when `adapter_used + this + len` stays within
    /// [`MAX_DATAGRAM_RECEIVE_BUFFER`]. Call [`Engine::set_session_datagram_hold`]
    /// before ingress so the engine reserves bytes the adapter already holds.
    pub fn session_queued_datagram_bytes(&self, endpoint: u32, session: u32) -> usize {
        self.endpoints
            .get(&endpoint)
            .and_then(|entry| entry.session_datagram_bytes.get(&session))
            .copied()
            .unwrap_or(0)
    }

    /// Reserves bytes an adapter already holds so ingress shares the 64 KiB cap.
    ///
    /// `bytes == 0` clears the reservation. Adapters must set this before
    /// [`Engine::handle_datagram`] / [`Engine::poll`] and before test helpers
    /// that enqueue datagrams, or the engine will treat the whole 64 KiB as free.
    pub fn set_session_datagram_hold(&mut self, endpoint: u32, session: u32, bytes: usize) {
        let Some(entry) = self.endpoints.get_mut(&endpoint) else {
            return;
        };
        if bytes == 0 {
            entry.session_datagram_hold.remove(&session);
        } else {
            entry.session_datagram_hold.insert(session, bytes);
        }
    }

    /// Clears every adapter hold on an endpoint.
    pub fn clear_session_datagram_holds(&mut self, endpoint: u32) {
        if let Some(entry) = self.endpoints.get_mut(&endpoint) {
            entry.session_datagram_hold.clear();
        }
    }

    /// Drops queued datagram events for `session` and releases their charges.
    ///
    /// Local close, destroy, and peer connection loss all call this so undrained
    /// datagrams cannot outlive the session. Safe when the session is already
    /// gone: any leftover events are still released.
    fn release_session_datagrams(&mut self, session: u32) {
        for entry in self.endpoints.values_mut() {
            entry.session_datagram_hold.remove(&session);
            purge_session_datagram_events(
                &mut entry.events,
                &mut entry.session_datagram_bytes,
                &mut entry.queued_datagram_bytes,
                session,
            );
        }
    }

    /// Queues a datagram event under the same caps as a received datagram.
    ///
    /// Returns `false` when the endpoint is missing or the datagram is dropped.
    /// Production ingress applies the same charge in `drain_datagrams`. Exposed
    /// so adapter tests can fill the queue without depending on UDP loss.
    #[doc(hidden)]
    pub fn testing_enqueue_datagram(&mut self, endpoint: u32, session: u32, data: Vec<u8>) -> bool {
        let Some(entry) = self.endpoints.get_mut(&endpoint) else {
            return false;
        };
        if !charge_session_datagram(
            &mut entry.session_datagram_bytes,
            &entry.session_datagram_hold,
            &mut entry.queued_datagram_bytes,
            session,
            data.len(),
        ) {
            return false;
        }
        entry.events.push_back(EngineEvent::Datagram {
            endpoint,
            session,
            data,
        });
        true
    }

    /// Records a peer close and drops that session's queued datagrams.
    ///
    /// Mirrors the production `ConnectionLost` purge so adapter tests can
    /// observe cleanup without a live handshake. Returns `false` when the
    /// endpoint is missing.
    #[doc(hidden)]
    pub fn testing_push_connection_lost(&mut self, endpoint: u32, session: u32) -> bool {
        self.release_session_datagrams(session);
        let Some(entry) = self.endpoints.get_mut(&endpoint) else {
            return false;
        };
        remember_closed(&mut entry.closed_sessions, session);
        entry.events.push_back(EngineEvent::ConnectionLost {
            endpoint,
            session,
            code: "ERR_QUIC_APPLICATION_CLOSED",
            message: "peer closed".to_owned(),
            error_code: 0,
            remote: true,
        });
        true
    }

    /// Appends non-datagram padding until the endpoint event queue reaches `len`.
    ///
    /// Returns the resulting queue length. Padding is not a datagram and is not
    /// charged against the receive budget, so tests can hold the queue at
    /// [`MAX_PENDING_EVENTS`] while a real peer close is processed.
    #[doc(hidden)]
    pub fn testing_fill_event_queue(&mut self, endpoint: u32, len: usize) -> usize {
        let Some(entry) = self.endpoints.get_mut(&endpoint) else {
            return 0;
        };
        while entry.events.len() < len {
            entry.events.push_back(EngineEvent::Writable {
                endpoint,
                session: 0,
                stream: 0,
                buffered: 0,
            });
        }
        entry.events.len()
    }

    /// Number of events currently queued for an endpoint.
    #[doc(hidden)]
    pub fn testing_pending_event_count(&self, endpoint: u32) -> usize {
        self.endpoints
            .get(&endpoint)
            .map(|entry| entry.events.len())
            .unwrap_or(0)
    }

    /// Session ids closed or lost since the last drain.
    ///
    /// Adapters must call this before consulting their event FIFO. The ids are
    /// recorded when Quinn reports the connection closed, including when the
    /// engine event queue is already full and `ConnectionLost` cannot be
    /// queued. A full adapter queue cannot delay datagram purge either. Each
    /// id is returned once.
    pub fn drain_closed_sessions(&mut self, endpoint: u32) -> Vec<u32> {
        let Some(entry) = self.endpoints.get_mut(&endpoint) else {
            return Vec::new();
        };
        let mut closed = std::mem::take(&mut entry.closed_sessions);
        for (id, slot) in entry.sessions.iter_mut() {
            if slot.close_notice {
                slot.close_notice = false;
                remember_closed(&mut closed, *id);
            }
        }
        closed
    }

    /// Marks `stream` as having a caller parked in [`Engine::read_stream`].
    ///
    /// The mark is adapter wake accounting only: since NQUIC-13 a peer
    /// `STOP_SENDING` no longer retires the receive half, so a parked read
    /// stays parked on the live slot until peer data, FIN, or RESET
    /// arrives. Calling again is idempotent.
    pub fn note_pending_read(&mut self, session: u32, stream: u64) {
        if let Some(slot) = self.session_mut(session) {
            slot.pending_reads.insert(stream);
        }
    }

    /// Clears a parked-read mark.
    pub fn clear_pending_read(&mut self, session: u32, stream: u64) {
        if let Some(slot) = self.session_mut(session) {
            slot.pending_reads.remove(&stream);
        }
    }

    /// Drops a parked-read mark when the parked read is cancelled.
    pub fn abandon_pending_read(&mut self, session: u32, stream: u64) {
        if let Some(slot) = self.session_mut(session) {
            slot.pending_reads.remove(&stream);
        }
    }

    /// Number of tracked streams on a session.
    pub fn stream_count(&self, session: u32) -> usize {
        self.endpoints
            .values()
            .find_map(|entry| entry.sessions.get(&session))
            .map_or(0, |slot| slot.streams.len())
    }

    /// Whether a session identifier is still live.
    pub fn has_session(&self, session: u32) -> bool {
        self.endpoints
            .values()
            .any(|entry| entry.sessions.contains_key(&session))
    }

    /// Starts a client session using a per-session TLS configuration.
    ///
    /// The caller supplies the `ClientConfig` and server name derived from the
    /// individual `connect`/`connectOn` options so that reusing an endpoint can
    /// never silently downgrade verification or reuse another session's SNI.
    pub fn connect(
        &mut self,
        endpoint: u32,
        remote: SocketAddr,
        client: ClientConfig,
        servername: &str,
        now: Instant,
    ) -> Result<u32, QuicError> {
        let Engine {
            endpoints,
            next_session,
            ..
        } = self;
        let entry = endpoints.get_mut(&endpoint).ok_or_else(QuicError::closed)?;
        if entry.sessions.len() >= MAX_SESSIONS_PER_ENDPOINT
            || entry.queued_datagram_bytes.saturating_add(
                entry
                    .sessions
                    .len()
                    .saturating_add(1)
                    .saturating_mul(MAX_SESSION_RECEIVE_MEMORY),
            ) > MAX_ENDPOINT_RECEIVE_BUFFER
        {
            return Err(QuicError::new(
                "ERR_QUIC_SESSION_LIMIT",
                "Too many QUIC sessions on this endpoint",
            ));
        }
        let (handle, conn) = entry
            .endpoint
            .connect(now, client, remote, servername)
            .map_err(|error| QuicError::invalid(format!("QUIC connect failed: {error}")))?;
        let session = *next_session;
        *next_session = next_session.saturating_add(1);
        entry.client_sessions = entry.client_sessions.saturating_add(1);
        entry.by_handle.insert(handle.0, session);
        entry.sessions.insert(
            session,
            SessionSlot {
                conn,
                handle: handle.0,
                remote,
                servername: servername.to_owned(),
                streams: HashMap::new(),
                connected: false,
                lost_emitted: false,
                closed_at: None,
                handshake_deadline: None,
                timeout: None,
                datagram_backlog: false,
                datagram_admitted: 0,
                datagram_resume_at: None,
                pending_reads: HashSet::new(),
                close_notice: false,
                close_latched: false,
                created_at: now,
            },
        );
        Ok(session)
    }

    /// Sets the handshake deadline for a session (driver calls after connect or
    /// when a peer session is reported).
    pub fn arm_handshake_timeout(&mut self, session: u32, timeout: Duration, now: Instant) -> bool {
        for entry in self.endpoints.values_mut() {
            if let Some(slot) = entry.sessions.get_mut(&session) {
                slot.handshake_deadline = Some(now + timeout);
                return true;
            }
        }
        false
    }

    /// Feeds one received UDP datagram to an endpoint.
    pub fn handle_datagram(
        &mut self,
        endpoint: u32,
        data: Vec<u8>,
        remote: SocketAddr,
        now: Instant,
    ) -> Result<Vec<Transmit>, QuicError> {
        let Engine {
            endpoints,
            next_session,
            ..
        } = self;
        let entry = endpoints.get_mut(&endpoint).ok_or_else(QuicError::closed)?;
        if entry.draining {
            return Ok(Vec::new());
        }
        entry.bytes_received = entry.bytes_received.saturating_add(data.len() as u64);
        entry.packets_received = entry.packets_received.saturating_add(1);
        let mut out = Vec::new();
        let EndpointSlot {
            endpoint: quinn_endpoint,
            server_config,
            handshake_timeout,
            sessions,
            by_handle,
            events,
            queued_datagram_bytes,
            session_datagram_bytes,
            session_datagram_hold,
            scratch,
            server_sessions,
            closed_sessions,
            ..
        } = entry;
        let event = quinn_endpoint.handle(
            now,
            remote,
            None,
            None,
            BytesMut::from(data.as_slice()),
            scratch,
        );
        match event {
            None => {}
            Some(DatagramEvent::Response(transmit)) => {
                out.push(Transmit {
                    destination: transmit.destination,
                    data: scratch[..transmit.size.min(scratch.len())].to_vec(),
                });
                scratch.clear();
            }
            Some(DatagramEvent::ConnectionEvent(handle, event)) => {
                if let Some(&session) = by_handle.get(&handle.0)
                    && let Some(slot) = sessions.get_mut(&session)
                {
                    slot.conn.handle_event(event);
                    poll_session(
                        endpoint,
                        session,
                        quinn_endpoint,
                        slot,
                        events,
                        &mut DatagramBudget {
                            endpoint_bytes: queued_datagram_bytes,
                            session_bytes: session_datagram_bytes,
                            holds: session_datagram_hold,
                            closed_sessions,
                        },
                        now,
                    );
                }
            }
            Some(DatagramEvent::NewConnection(incoming)) => {
                let Some(server) = server_config.clone() else {
                    // Dropping an `Incoming` without `ignore()` leaks a slot in
                    // quinn's `incoming_buffers` and can eventually brick the
                    // endpoint, so always release it explicitly.
                    quinn_endpoint.ignore(incoming);
                    return Ok(out);
                };
                if sessions.len() >= MAX_SESSIONS_PER_ENDPOINT
                    || queued_datagram_bytes.saturating_add(
                        sessions
                            .len()
                            .saturating_add(1)
                            .saturating_mul(MAX_SESSION_RECEIVE_MEMORY),
                    ) > MAX_ENDPOINT_RECEIVE_BUFFER
                {
                    quinn_endpoint.ignore(incoming);
                    return Ok(out);
                }
                match quinn_endpoint.accept(incoming, now, scratch, Some(server)) {
                    Ok((handle, conn)) => {
                        let session = *next_session;
                        *next_session = next_session.saturating_add(1);
                        *server_sessions = server_sessions.saturating_add(1);
                        let protocol = protocol_of(&conn);
                        by_handle.insert(handle.0, session);
                        sessions.insert(
                            session,
                            SessionSlot {
                                conn,
                                handle: handle.0,
                                remote,
                                servername: String::new(),
                                streams: HashMap::new(),
                                connected: false,
                                lost_emitted: false,
                                closed_at: None,
                                // Server sessions are never armed by a driver
                                // `connect`, so the endpoint-wide handshake
                                // timeout is applied here.
                                handshake_deadline: Some(now + *handshake_timeout),
                                timeout: None,
                                datagram_backlog: false,
                                datagram_admitted: 0,
                                datagram_resume_at: None,
                                pending_reads: HashSet::new(),
                                close_notice: false,
                                close_latched: false,
                                created_at: now,
                            },
                        );
                        events.push_back(EngineEvent::IncomingSession {
                            endpoint,
                            session,
                            remote,
                            protocol,
                        });
                        if let Some(slot) = sessions.get_mut(&session) {
                            poll_session(
                                endpoint,
                                session,
                                quinn_endpoint,
                                slot,
                                events,
                                &mut DatagramBudget {
                                    endpoint_bytes: queued_datagram_bytes,
                                    session_bytes: session_datagram_bytes,
                                    holds: session_datagram_hold,
                                    closed_sessions,
                                },
                                now,
                            );
                        }
                    }
                    Err(error) => {
                        if let Some(response) = error.response {
                            out.push(Transmit {
                                destination: response.destination,
                                data: scratch[..response.size.min(scratch.len())].to_vec(),
                            });
                            scratch.clear();
                        }
                    }
                }
            }
        }
        // The endpoint may have produced identifier events while accepting.
        Ok(out)
    }

    /// Polls all sessions on an endpoint, returning datagrams to transmit.
    pub fn poll(&mut self, endpoint: u32, now: Instant) -> Result<Vec<Transmit>, QuicError> {
        let Engine { endpoints, .. } = self;
        let entry = endpoints.get_mut(&endpoint).ok_or_else(QuicError::closed)?;
        let mut out = Vec::new();
        let EndpointSlot {
            endpoint: quinn_endpoint,
            server_config: _,
            handshake_timeout: _,
            sessions,
            by_handle,
            events,
            queued_datagram_bytes,
            session_datagram_bytes,
            session_datagram_hold,
            scratch,
            poll_cursor,
            closed_sessions,
            ..
        } = entry;

        let mut ids: Vec<u32> = sessions.keys().copied().collect();
        if !ids.is_empty() {
            // Round-robin the start of each poll pass so a busy session
            // cannot starve its siblings of the shared event budget.
            let start = *poll_cursor % ids.len();
            ids.rotate_left(start);
            *poll_cursor = poll_cursor.wrapping_add(1);
        }
        for id in ids {
            let Some(slot) = sessions.get_mut(&id) else {
                continue;
            };
            // Handshake timeout is enforced before quinn's idle timer.
            if let Some(deadline) = slot.handshake_deadline
                && now >= deadline
                && slot.conn.is_handshaking()
            {
                slot.conn.close(
                    now,
                    VarInt::from_u32(0),
                    Bytes::from_static(b"handshake timeout"),
                );
                slot.handshake_deadline = None;
                if !slot.lost_emitted {
                    slot.lost_emitted = true;
                    slot.close_notice = true;
                    slot.close_latched = true;
                    events.push_back(EngineEvent::ConnectionLost {
                        endpoint,
                        session: id,
                        code: "ERR_QUIC_HANDSHAKE_TIMEOUT",
                        message: "QUIC handshake timed out".to_owned(),
                        error_code: 0,
                        remote: false,
                    });
                }
            }
            if slot.timeout.is_some_and(|deadline| deadline <= now) {
                slot.conn.handle_timeout(now);
            }
            poll_session(
                endpoint,
                id,
                quinn_endpoint,
                slot,
                events,
                &mut DatagramBudget {
                    endpoint_bytes: queued_datagram_bytes,
                    session_bytes: session_datagram_bytes,
                    holds: session_datagram_hold,
                    closed_sessions,
                },
                now,
            );
            flush_all_writes(endpoint, id, slot, events);
            announce_freed_stream_credit(slot);
            poll_transmits(slot, scratch, &mut out, now);
            slot.timeout = slot.conn.poll_timeout();
            // A completed handshake must stop contributing a deadline, or
            // `next_timeout` keeps reporting the past deadline forever.
            if !slot.conn.is_handshaking() {
                slot.handshake_deadline = None;
            }
            if slot.conn.is_drained() {
                slot.closed_at.get_or_insert(now);
            }
            // Quinn can be closed before `ConnectionLost` fits in the event
            // FIFO. Record the close and drop datagrams here, not only inside
            // `poll_session`, so a full queue cannot hide the peer close.
            if slot.conn.is_closed() && slot.closed_at.is_none() {
                observe_closed_session(
                    slot,
                    closed_sessions,
                    events,
                    session_datagram_bytes,
                    queued_datagram_bytes,
                    id,
                    now,
                );
            } else if slot.conn.is_closed() {
                slot.closed_at.get_or_insert(now);
            }
        }

        // Drop closed sessions after their CONNECTION_CLOSE has had time to
        // leave and all QUIC state has drained.
        let remove: Vec<u32> = sessions
            .iter()
            .filter(|(_, slot)| {
                slot.closed_at
                    .is_some_and(|closed| now.duration_since(closed) >= DRAIN_LINGER)
                    || slot.conn.is_drained()
            })
            .map(|(&id, _)| id)
            .collect();
        for id in remove {
            if sessions.get(&id).is_some_and(|slot| {
                slot.close_notice || slot.lost_emitted || slot.closed_at.is_some()
            }) {
                remember_closed(closed_sessions, id);
            }
            purge_session_datagram_events(
                events,
                session_datagram_bytes,
                queued_datagram_bytes,
                id,
            );
            if let Some(slot) = sessions.remove(&id) {
                by_handle.remove(&slot.handle);
                // `quinn-proto` only releases connection/CID/address state on
                // `EndpointEvent::drained`.
                quinn_endpoint
                    .handle_event(ConnectionHandle(slot.handle), EndpointEvent::drained());
            }
        }
        Ok(out)
    }

    /// Earliest timer deadline across the endpoint's sessions.
    pub fn next_timeout(&self, endpoint: u32, now: Instant) -> Option<Instant> {
        let entry = self.endpoints.get(&endpoint)?;
        let mut next: Option<Instant> = None;
        for slot in entry.sessions.values() {
            let handshake = slot
                .handshake_deadline
                .filter(|_| slot.conn.is_handshaking());
            for candidate in [slot.timeout, handshake].into_iter().flatten() {
                if candidate <= now {
                    return Some(now);
                }
                next = Some(next.map_or(candidate, |current| current.min(candidate)));
            }
        }
        next
    }

    /// Pops the next queued event for an endpoint, releasing any datagram byte
    /// charge held in the endpoint receive budget.
    pub fn take_event(&mut self, endpoint: u32) -> Option<EngineEvent> {
        let entry = self.endpoints.get_mut(&endpoint)?;
        let event = entry.events.pop_front()?;
        if let EngineEvent::Datagram { session, data, .. } = &event {
            release_session_datagram_charge(
                &mut entry.session_datagram_bytes,
                &mut entry.queued_datagram_bytes,
                *session,
                data.len(),
            );
        }
        Some(event)
    }

    fn session_mut(&mut self, session: u32) -> Option<&mut SessionSlot> {
        self.endpoints
            .values_mut()
            .find_map(|entry| entry.sessions.get_mut(&session))
    }

    /// Opens a locally initiated stream.
    pub fn open_stream(
        &mut self,
        session: u32,
        bidi: bool,
        now: Instant,
    ) -> Result<u64, QuicError> {
        let Some(slot) = self.session_mut(session) else {
            return Err(QuicError::closed());
        };
        if slot.streams.len() >= MAX_STREAMS_PER_SESSION {
            return Err(QuicError::new(
                "ERR_QUIC_STREAM_LIMIT",
                "Too many open streams on this session",
            ));
        }
        if bidi {
            let active_local_bidi = slot
                .streams
                .values()
                .filter(|state| state.bidi && state.local)
                .count();
            if active_local_bidi >= MAX_CONCURRENT_LOCAL_BIDI_STREAMS {
                return Err(QuicError::new(
                    "ERR_QUIC_STREAM_LIMIT",
                    "Too many locally opened bidirectional streams on this session",
                ));
            }
        }
        let dir = if bidi { Dir::Bi } else { Dir::Uni };
        let id =
            slot.conn.streams().open(dir).ok_or_else(|| {
                QuicError::new("ERR_QUIC_STREAM_LIMIT", "Peer stream limit reached")
            })?;
        let key = u64::from(id);
        slot.streams.insert(key, StreamSlot::new(bidi, true));
        // Open streams are immediately writable; no event is needed for the
        // local caller because it already holds the stream object.
        let _ = now;
        Ok(key)
    }

    /// Queues application data on a stream. Returns the number of bytes still
    /// queued after the call. Data is never dropped; exceeding the bounded
    /// backlog is an error.
    pub fn write_stream(
        &mut self,
        session: u32,
        stream: u64,
        data: &[u8],
    ) -> Result<WriteResult, QuicError> {
        let Some(slot) = self.session_mut(session) else {
            return Err(QuicError::closed());
        };
        let Some(state) = slot.streams.get_mut(&stream) else {
            // The slot is retired (both halves finished), so the stop
            // reason Quinn still remembers is transient: once our
            // RESET_STREAM is ACKed, Quinn forgets the stream and
            // `stopped()` reports `ClosedStream` instead. While Quinn
            // still remembers the stop, report `ERR_QUIC_STOPPED`.
            let id = stream_id(stream);
            if (id.dir() == Dir::Bi || id.initiator() == slot.conn.side())
                && let Ok(Some(code)) = slot.conn.send_stream(id).stopped()
            {
                return Err(QuicError::new(
                    "ERR_QUIC_STOPPED",
                    format!("Peer stopped the stream with code {}", code.into_inner()),
                ));
            }
            return Err(QuicError::new("ERR_QUIC_STREAM_CLOSED", "Stream is closed"));
        };
        if let Some(code) = state.send_stopped {
            return Err(QuicError::new(
                "ERR_QUIC_STOPPED",
                format!("Peer stopped the stream with code {code}"),
            ));
        }
        if !state.bidi && !state.local {
            return Err(QuicError::new(
                "ERR_QUIC_STREAM_CLOSED",
                "Unidirectional peer stream has no send side",
            ));
        }
        if state.reset_sent || state.send_finished {
            return Err(QuicError::new("ERR_QUIC_STREAM_CLOSED", "Stream is closed"));
        }
        if state.pending_bytes + data.len() > MAX_STREAM_BUFFER {
            return Err(QuicError::new(
                "ERR_QUIC_BACKPRESSURE",
                "QUIC stream send buffer is full",
            ));
        }
        let id = stream_id(stream);
        let mut written = 0usize;
        if state.pending.is_empty() {
            let result = {
                let mut send = slot.conn.send_stream(id);
                send.write(data)
            };
            match result {
                Ok(accepted) => written = accepted,
                Err(quinn_proto::WriteError::Blocked) => {}
                Err(quinn_proto::WriteError::Stopped(code)) => {
                    let code = code.into_inner();
                    state.send_stopped = Some(code);
                    state.reset_sent = true;
                    state.pending.clear();
                    state.pending_bytes = 0;
                    let _ = slot
                        .conn
                        .send_stream(id)
                        .reset(VarInt::from_u64(code).unwrap_or(VarInt::MAX));
                    return Err(QuicError::new(
                        "ERR_QUIC_STOPPED",
                        "Peer stopped the stream",
                    ));
                }
                Err(_) => {
                    return Err(QuicError::new("ERR_QUIC_STREAM_CLOSED", "Stream is closed"));
                }
            }
        }
        if written < data.len() {
            state.pending.push_back(data[written..].to_vec());
            state.pending_bytes += data.len() - written;
        }
        Ok(WriteResult {
            buffered: state.pending_bytes,
        })
    }

    /// Marks the local send side finished, flushing queued data first.
    pub fn end_stream(&mut self, session: u32, stream: u64, now: Instant) -> Result<(), QuicError> {
        let Some(slot) = self.session_mut(session) else {
            return Err(QuicError::closed());
        };
        let Some(state) = slot.streams.get_mut(&stream) else {
            return Err(QuicError::new("ERR_QUIC_STREAM_CLOSED", "Stream is closed"));
        };
        if !state.bidi && !state.local {
            return Err(QuicError::new(
                "ERR_QUIC_STREAM_CLOSED",
                "Unidirectional peer stream has no send side",
            ));
        }
        state.end_requested = true;
        if state.pending_bytes == 0 && !state.send_finished {
            let id = stream_id(stream);
            match slot.conn.send_stream(id).finish() {
                Ok(()) => state.send_finished = true,
                Err(quinn_proto::FinishError::Stopped(code)) => {
                    state.send_stopped = Some(code.into_inner());
                    state.reset_sent = true;
                }
                Err(quinn_proto::FinishError::ClosedStream) => state.reset_sent = true,
            }
        }
        let _ = now;
        Ok(())
    }

    /// Reads one chunk from a stream.
    pub fn read_stream(
        &mut self,
        session: u32,
        stream: u64,
        max: usize,
    ) -> Result<ReadResult, QuicError> {
        let Some(slot) = self.session_mut(session) else {
            return Err(QuicError::closed());
        };
        let Some(state) = slot.streams.get_mut(&stream) else {
            return Err(QuicError::new("ERR_QUIC_STREAM_CLOSED", "Stream is closed"));
        };
        if !state.bidi && state.local {
            return Err(QuicError::new(
                "ERR_QUIC_STREAM_CLOSED",
                "Unidirectional local stream has no receive side",
            ));
        }
        if let Some(code) = state.reset_received {
            return Ok(ReadResult::Reset(code));
        }
        // NQUIC-13: a peer STOP_SENDING (`send_stopped`) covers only our
        // send half. The receive half deliberately stays open inside
        // Quinn's flow-controlled receive window, so reads keep flowing
        // until the peer's FIN/RESET (or a local stop/destroy, which calls
        // `recv_stream.stop` in `stop_stream`). No data is copied into an
        // engine-side backlog: Quinn paces the peer with flow control
        // whenever the application is slow to read.
        state.readable_signaled = false;
        let id = stream_id(stream);
        let limit = max.clamp(1, MAX_STREAM_BUFFER);
        let outcome = {
            let mut recv = slot.conn.recv_stream(id);
            let mut chunks = match recv.read(true) {
                Ok(chunks) => chunks,
                Err(quinn_proto::ReadableError::ClosedStream) => {
                    if state.fin_read {
                        return Ok(ReadResult::Finished);
                    }
                    state.fin_read = true;
                    state.reset_received = Some(0);
                    return Ok(ReadResult::Reset(0));
                }
                Err(quinn_proto::ReadableError::IllegalOrderedRead) => {
                    return Err(QuicError::new(
                        "ERR_QUIC_INVALID_STATE",
                        "Stream was read unordered",
                    ));
                }
            };
            chunks.next(limit)
        };
        match outcome {
            Ok(Some(chunk)) => {
                state.bytes_received = state
                    .bytes_received
                    .saturating_add(chunk.bytes.len() as u64);
                Ok(ReadResult::Data(chunk.bytes.to_vec()))
            }
            Ok(None) => {
                state.fin_read = true;
                Ok(ReadResult::Finished)
            }
            Err(quinn_proto::ReadError::Blocked) => Ok(ReadResult::Blocked),
            Err(quinn_proto::ReadError::Reset(code)) => {
                state.fin_read = true;
                Ok(ReadResult::Reset(code.into_inner()))
            }
        }
    }

    /// Resets the local send side of a stream.
    pub fn reset_stream(
        &mut self,
        session: u32,
        stream: u64,
        code: u64,
        now: Instant,
    ) -> Result<(), QuicError> {
        let Some(slot) = self.session_mut(session) else {
            return Err(QuicError::closed());
        };
        let Some(state) = slot.streams.get_mut(&stream) else {
            return Err(QuicError::new("ERR_QUIC_STREAM_CLOSED", "Stream is closed"));
        };
        if !state.bidi && !state.local {
            return Err(QuicError::new(
                "ERR_QUIC_STREAM_CLOSED",
                "Unidirectional peer stream has no send side",
            ));
        }
        let id = stream_id(stream);
        let _ = slot
            .conn
            .send_stream(id)
            .reset(VarInt::from_u64(code).unwrap_or(VarInt::MAX));
        state.reset_sent = true;
        state.pending.clear();
        state.pending_bytes = 0;
        let _ = now;
        Ok(())
    }

    /// Asks the peer to stop sending on a stream.
    pub fn stop_stream(
        &mut self,
        session: u32,
        stream: u64,
        code: u64,
        now: Instant,
    ) -> Result<(), QuicError> {
        let Some(slot) = self.session_mut(session) else {
            return Err(QuicError::closed());
        };
        let Some(state) = slot.streams.get_mut(&stream) else {
            return Err(QuicError::new("ERR_QUIC_STREAM_CLOSED", "Stream is closed"));
        };
        if !state.bidi && state.local {
            return Err(QuicError::new(
                "ERR_QUIC_STREAM_CLOSED",
                "Unidirectional local stream has no receive side",
            ));
        }
        if state.fin_read || state.reset_received.is_some() {
            return Ok(());
        }
        let id = stream_id(stream);
        slot.conn
            .recv_stream(id)
            .stop(VarInt::from_u64(code).unwrap_or(VarInt::MAX))
            .map_err(|_| QuicError::new("ERR_QUIC_STREAM_CLOSED", "Stream is closed"))?;
        state.fin_read = true;
        let _ = now;
        Ok(())
    }

    /// Sends an unreliable datagram. Backpressure is reported as an error
    /// rather than silently dropping a queued datagram.
    pub fn send_datagram(&mut self, session: u32, data: &[u8]) -> Result<(), QuicError> {
        let Some(slot) = self.session_mut(session) else {
            return Err(QuicError::closed());
        };
        let mut datagrams = slot.conn.datagrams();
        datagrams
            .send(Bytes::copy_from_slice(data), false)
            .map_err(|error| match error {
                quinn_proto::SendDatagramError::Blocked(_) => {
                    QuicError::new("ERR_QUIC_BACKPRESSURE", "QUIC datagram send buffer is full")
                }
                quinn_proto::SendDatagramError::TooLarge => QuicError::new(
                    "ERR_QUIC_DATAGRAM_TOO_LARGE",
                    "Datagram exceeds the negotiated QUIC datagram size",
                ),
                quinn_proto::SendDatagramError::UnsupportedByPeer => QuicError::new(
                    "ERR_QUIC_DATAGRAM_UNSUPPORTED",
                    "Peer does not support QUIC datagrams",
                ),
                quinn_proto::SendDatagramError::Disabled => QuicError::new(
                    "ERR_QUIC_DATAGRAM_UNSUPPORTED",
                    "QUIC datagrams are disabled",
                ),
            })
    }

    /// Gracefully closes a session with an application error code and reason.
    pub fn close_session(
        &mut self,
        session: u32,
        code: u64,
        reason: &str,
        now: Instant,
    ) -> Result<(), QuicError> {
        // Release queued datagrams even when the session is already gone.
        self.release_session_datagrams(session);
        let Some(slot) = self.session_mut(session) else {
            return Err(QuicError::closed());
        };
        slot.conn.close(
            now,
            VarInt::from_u64(code).unwrap_or(VarInt::MAX),
            Bytes::copy_from_slice(reason.as_bytes()),
        );
        slot.closed_at = Some(now);
        // Adapters drain this notice even when their event FIFO is full.
        slot.close_notice = true;
        slot.close_latched = true;
        discard_quinn_datagrams(slot);
        Ok(())
    }

    /// Immediately destroys a session and its stream state.
    pub fn destroy_session(&mut self, session: u32) -> bool {
        self.release_session_datagrams(session);
        for entry in self.endpoints.values_mut() {
            if let Some(slot) = entry.sessions.remove(&session) {
                remember_closed(&mut entry.closed_sessions, session);
                entry.by_handle.remove(&slot.handle);
                entry
                    .endpoint
                    .handle_event(ConnectionHandle(slot.handle), EndpointEvent::drained());
                return true;
            }
        }
        false
    }

    /// Returns endpoint or session statistics as JSON.
    pub fn stats_json(&self, endpoint: u32, session: Option<u32>) -> Result<String, QuicError> {
        let entry = self
            .endpoints
            .get(&endpoint)
            .ok_or_else(QuicError::closed)?;
        if let Some(session) = session {
            let slot = entry.sessions.get(&session).ok_or_else(QuicError::closed)?;
            let stats = slot.conn.stats();
            let (bidi_in, bidi_out, uni_in, uni_out) = stream_counts(slot);
            return Ok(json!({
                "bytesSent": stats.udp_tx.bytes,
                "bytesReceived": stats.udp_rx.bytes,
                "packetsSent": stats.udp_tx.datagrams,
                "packetsReceived": stats.udp_rx.datagrams,
                "lostPackets": stats.path.lost_packets,
                "rtt": stats.path.rtt.as_millis() as u64,
                "minRtt": stats.path.min_rtt.as_millis() as u64,
                "cwnd": stats.path.cwnd,
                "bidiInStreamCount": bidi_in,
                "bidiOutStreamCount": bidi_out,
                "uniInStreamCount": uni_in,
                "uniOutStreamCount": uni_out,
                "openStreams": slot.streams.len(),
                "remote": slot.remote.to_string(),
                "createdAt": slot.created_at.elapsed().as_millis() as u64,
            })
            .to_string());
        }
        let mut bidi_in = 0;
        let mut bidi_out = 0;
        let mut uni_in = 0;
        let mut uni_out = 0;
        let mut open_streams = 0;
        for slot in entry.sessions.values() {
            let (bi, bo, ui, uo) = stream_counts(slot);
            bidi_in += bi;
            bidi_out += bo;
            uni_in += ui;
            uni_out += uo;
            open_streams += slot.streams.len() as u64;
        }
        Ok(json!({
            "bytesSent": entry.bytes_sent,
            "bytesReceived": entry.bytes_received,
            "packetsSent": entry.packets_sent,
            "packetsReceived": entry.packets_received,
            "clientSessions": entry.client_sessions,
            "serverSessions": entry.server_sessions,
            "activeSessions": entry.sessions.len(),
            "openStreams": open_streams,
            "bidiInStreamCount": bidi_in,
            "bidiOutStreamCount": bidi_out,
            "uniInStreamCount": uni_in,
            "uniOutStreamCount": uni_out,
            "createdAt": entry.created_at.elapsed().as_millis() as u64,
        })
        .to_string())
    }

    /// Called by drivers after transmitting datagrams, for endpoint counters.
    pub fn note_transmits(&mut self, endpoint: u32, transmits: &[Transmit]) {
        if let Some(entry) = self.endpoints.get_mut(&endpoint) {
            for transmit in transmits {
                entry.bytes_sent = entry.bytes_sent.saturating_add(transmit.data.len() as u64);
                entry.packets_sent = entry.packets_sent.saturating_add(1);
            }
        }
    }
}

fn stream_id(value: u64) -> StreamId {
    StreamId::from(VarInt::from_u64(value).unwrap_or(VarInt::MAX))
}

fn handshake_info(conn: &Connection) -> (Option<String>, Option<String>) {
    let Some(data) = conn.crypto_session().handshake_data() else {
        return (None, None);
    };
    let data: Box<dyn Any> = data;
    let Ok(data) = data.downcast::<HandshakeData>() else {
        return (None, None);
    };
    (
        data.protocol
            .as_ref()
            .map(|value| String::from_utf8_lossy(value).into_owned()),
        data.server_name.clone(),
    )
}

fn protocol_of(conn: &Connection) -> Option<String> {
    handshake_info(conn).0
}

fn stream_counts(slot: &SessionSlot) -> (u64, u64, u64, u64) {
    let mut bidi_in = 0;
    let mut bidi_out = 0;
    let mut uni_in = 0;
    let mut uni_out = 0;
    for state in slot.streams.values() {
        match (state.bidi, state.local) {
            (true, false) => bidi_in += 1,
            (true, true) => bidi_out += 1,
            (false, false) => uni_in += 1,
            (false, true) => uni_out += 1,
        }
    }
    (bidi_in, bidi_out, uni_in, uni_out)
}

fn connection_lost(event: &ConnectionError) -> (&'static str, String, u64, bool) {
    match event {
        ConnectionError::ApplicationClosed(close) => (
            "ERR_QUIC_APPLICATION_CLOSED",
            String::from_utf8_lossy(&close.reason).into_owned(),
            u64::from(close.error_code),
            true,
        ),
        ConnectionError::ConnectionClosed(close) => (
            "ERR_QUIC_CONNECTION_CLOSED",
            format!("{:?}", close.error_code),
            u64::from(close.error_code),
            true,
        ),
        ConnectionError::TransportError(error) => {
            ("ERR_QUIC_TRANSPORT_ERROR", error.to_string(), 0, false)
        }
        ConnectionError::TimedOut => (
            "ERR_QUIC_TIMED_OUT",
            "QUIC connection timed out".to_owned(),
            0,
            false,
        ),
        ConnectionError::Reset => (
            "ERR_QUIC_RESET",
            "QUIC connection reset by peer".to_owned(),
            0,
            true,
        ),
        ConnectionError::LocallyClosed => (
            "ERR_QUIC_LOCAL_CLOSE",
            "QUIC connection closed locally".to_owned(),
            0,
            false,
        ),
        ConnectionError::VersionMismatch => (
            "ERR_QUIC_VERSION_MISMATCH",
            "Peer does not support a common QUIC version".to_owned(),
            0,
            true,
        ),
        ConnectionError::CidsExhausted => (
            "ERR_QUIC_CIDS_EXHAUSTED",
            "QUIC connection IDs exhausted".to_owned(),
            0,
            false,
        ),
    }
}

struct DatagramBudget<'a> {
    endpoint_bytes: &'a mut usize,
    session_bytes: &'a mut HashMap<u32, usize>,
    holds: &'a HashMap<u32, usize>,
    /// Close notices recorded even when the event FIFO cannot accept
    /// `ConnectionLost`.
    closed_sessions: &'a mut Vec<u32>,
}

fn poll_session(
    endpoint: u32,
    session: u32,
    quinn_endpoint: &mut Endpoint,
    slot: &mut SessionSlot,
    events: &mut VecDeque<EngineEvent>,
    datagrams: &mut DatagramBudget<'_>,
    now: Instant,
) {
    // A full event FIFO must not delay datagram purge or the close side
    // channel. Quinn may already be closed before `ConnectionLost` can be
    // polled into `events`.
    if slot.conn.is_closed() {
        observe_closed_session(
            slot,
            datagrams.closed_sessions,
            events,
            datagrams.session_bytes,
            datagrams.endpoint_bytes,
            session,
            now,
        );
    }
    // Propagate connection-level identifier events back to the endpoint.
    while let Some(update) = slot.conn.poll_endpoint_events() {
        if let Some(event) = quinn_endpoint.handle_event(ConnectionHandle(slot.handle), update) {
            slot.conn.handle_event(event);
        }
    }
    let session_limit = events
        .len()
        .saturating_add(MAX_EVENTS_PER_SESSION_POLL)
        .min(MAX_PENDING_EVENTS);
    while events.len() < session_limit {
        let Some(event) = slot.conn.poll() else {
            break;
        };
        match event {
            quinn_proto::Event::Connected => {
                slot.connected = true;
                let (protocol, server_name) = handshake_info(&slot.conn);
                events.push_back(EngineEvent::Connected {
                    endpoint,
                    session,
                    protocol,
                    servername: if slot.servername.is_empty() {
                        server_name.unwrap_or_default()
                    } else {
                        slot.servername.clone()
                    },
                });
            }
            quinn_proto::Event::ConnectionLost { reason } => {
                if !slot.lost_emitted {
                    slot.lost_emitted = true;
                    slot.closed_at = Some(now);
                    let (code, message, error_code, remote) = connection_lost(&reason);
                    slot.close_notice = true;
                    slot.close_latched = true;
                    events.push_back(EngineEvent::ConnectionLost {
                        endpoint,
                        session,
                        code,
                        message,
                        error_code,
                        remote,
                    });
                }
            }
            quinn_proto::Event::Stream(StreamEvent::Opened { dir }) => {
                // Never overshoot the shared event cap: each accepted stream
                // queues at most two events, and remaining streams stay queued
                // in quinn for the next poll.
                while events.len() + 2 <= session_limit {
                    let Some(id) = slot.conn.streams().accept(dir) else {
                        break;
                    };
                    let key = u64::from(id);
                    if slot.streams.contains_key(&key) {
                        continue;
                    }
                    if slot.streams.len() >= MAX_STREAMS_PER_SESSION {
                        let _ = slot.conn.recv_stream(id).stop(VarInt::from_u32(0));
                        continue;
                    }
                    let mut state = StreamSlot::new(dir == Dir::Bi, false);
                    state.readable_signaled = true;
                    slot.streams.insert(key, state);
                    events.push_back(EngineEvent::StreamOpened {
                        endpoint,
                        session,
                        stream: key,
                        bidi: dir == Dir::Bi,
                        local: false,
                    });
                    // `Opened` covers the initial data (Quinn only emits a
                    // separate `Readable` for data arriving later).
                    events.push_back(EngineEvent::Readable {
                        endpoint,
                        session,
                        stream: key,
                    });
                }
            }
            quinn_proto::Event::Stream(StreamEvent::Readable { id }) => {
                let key = u64::from(id);
                // Quinn may report `Readable` before the matching
                // `StreamEvent::Opened`. Materialize the stream here so the
                // first data frame is never lost; the later `Opened` event
                // observes the existing slot and does not emit a duplicate.
                if !slot.streams.contains_key(&key) {
                    if slot.streams.len() >= MAX_STREAMS_PER_SESSION {
                        let _ = slot.conn.recv_stream(id).stop(VarInt::from_u32(0));
                        continue;
                    }
                    let bidi = id.dir() == Dir::Bi;
                    let local = id.initiator() == slot.conn.side();
                    slot.streams.insert(key, StreamSlot::new(bidi, local));
                    events.push_back(EngineEvent::StreamOpened {
                        endpoint,
                        session,
                        stream: key,
                        bidi,
                        local,
                    });
                }
                let reset = slot
                    .streams
                    .get(&key)
                    .is_some_and(|state| {
                        !state.reset_received.is_some() && (state.bidi || !state.local)
                    })
                    .then(|| {
                        slot.conn
                            .recv_stream(id)
                            .received_reset()
                            .ok()
                            .flatten()
                            .map(|code| code.into_inner())
                    })
                    .flatten();
                if let Some(code) = reset {
                    if let Some(state) = slot.streams.get_mut(&key) {
                        state.reset_received = Some(code);
                        state.fin_read = true;
                        state.readable_signaled = true;
                    }
                    events.push_back(EngineEvent::StreamReset {
                        endpoint,
                        session,
                        stream: key,
                        error_code: code,
                    });
                    continue;
                }
                if let Some(state) = slot.streams.get_mut(&key)
                    && !state.readable_signaled
                    && !state.fin_read
                {
                    state.readable_signaled = true;
                    events.push_back(EngineEvent::Readable {
                        endpoint,
                        session,
                        stream: key,
                    });
                }
            }
            quinn_proto::Event::Stream(StreamEvent::Writable { id }) => {
                let key = u64::from(id);
                let buffered = slot
                    .streams
                    .get(&key)
                    .map_or(0, |state| state.pending_bytes);
                if buffered > 0 {
                    events.push_back(EngineEvent::Writable {
                        endpoint,
                        session,
                        stream: key,
                        buffered,
                    });
                }
            }
            quinn_proto::Event::Stream(StreamEvent::Finished { id }) => {
                let key = u64::from(id);
                if let Some(state) = slot.streams.get_mut(&key) {
                    state.send_finished = true;
                }
                events.push_back(EngineEvent::Finished {
                    endpoint,
                    session,
                    stream: key,
                });
            }
            quinn_proto::Event::Stream(StreamEvent::Stopped { id, error_code }) => {
                let key = u64::from(id);
                let code = error_code.into_inner();
                // STOP_SENDING only covers our send half: record the stop
                // and reset the send half, but keep the receive half open
                // inside Quinn's flow-controlled window (NQUIC-13). The JS
                // wrapper closes only its write half on this event.
                note_send_stopped(slot, key, code);
                events.push_back(EngineEvent::Stopped {
                    endpoint,
                    session,
                    stream: key,
                    error_code: code,
                });
            }
            quinn_proto::Event::Stream(StreamEvent::Available { .. }) => {}
            quinn_proto::Event::DatagramReceived => {
                slot.datagram_backlog = true;
            }
            quinn_proto::Event::DatagramsUnblocked => {}
            quinn_proto::Event::HandshakeDataReady => {}
        }
    }
    if slot.conn.is_closed() || slot.lost_emitted || slot.closed_at.is_some() {
        // A closed session must not keep unreliable datagrams, including ones
        // already copied into the event queue before the close was observed.
        // This runs even when the event FIFO is full and `ConnectionLost` was
        // not polled above.
        observe_closed_session(
            slot,
            datagrams.closed_sessions,
            events,
            datagrams.session_bytes,
            datagrams.endpoint_bytes,
            session,
            now,
        );
    } else {
        drain_datagrams(endpoint, session, slot, events, datagrams, now);
    }
    slot.streams.retain(|_, state| !state.done());
}

fn drain_datagrams(
    endpoint: u32,
    session: u32,
    slot: &mut SessionSlot,
    events: &mut VecDeque<EngineEvent>,
    datagrams: &mut DatagramBudget<'_>,
    now: Instant,
) {
    let held = datagrams.holds.get(&session).copied().unwrap_or(0);
    let queued = datagrams.session_bytes.get(&session).copied().unwrap_or(0);
    let resume = slot
        .datagram_resume_at
        .is_some_and(|deadline| now >= deadline);
    if resume && held == 0 && queued == 0 {
        slot.datagram_resume_at = None;
        slot.datagram_admitted = 0;
    }
    if slot.datagram_resume_at.is_some() {
        while slot.conn.datagrams().recv().is_some() {}
        slot.datagram_backlog = false;
        return;
    }
    if !slot.datagram_backlog || events.len() >= MAX_PENDING_EVENTS {
        return;
    }
    let mut drained = 0;
    while drained < MAX_DATAGRAMS_PER_POLL && events.len() < MAX_PENDING_EVENTS {
        let Some(data) = slot.conn.datagrams().recv() else {
            slot.datagram_backlog = false;
            return;
        };
        drained += 1;
        let len = data.len();
        let over_admitted =
            slot.datagram_admitted.saturating_add(len) > MAX_DATAGRAM_RECEIVE_BUFFER;
        if over_admitted
            || !charge_session_datagram(
                datagrams.session_bytes,
                datagrams.holds,
                datagrams.endpoint_bytes,
                session,
                len,
            )
        {
            // Unreliable datagrams beyond the per-session receive buffer or
            // the endpoint queued-event budget are dropped. Hold the drop
            // across later polls so a paced burst cannot refill while the
            // application is still draining.
            slot.datagram_resume_at = Some(now + Duration::from_millis(200));
            continue;
        }
        slot.datagram_admitted = slot.datagram_admitted.saturating_add(len);
        events.push_back(EngineEvent::Datagram {
            endpoint,
            session,
            data: data.to_vec(),
        });
    }
}

/// Charges one datagram against the per-session 64 KiB cap and the endpoint
/// queued-datagram budget. Returns `false` when the datagram must be dropped.
fn charge_session_datagram(
    session_bytes: &mut HashMap<u32, usize>,
    holds: &HashMap<u32, usize>,
    endpoint_bytes: &mut usize,
    session: u32,
    len: usize,
) -> bool {
    let used = session_bytes.get(&session).copied().unwrap_or(0);
    let hold = holds.get(&session).copied().unwrap_or(0);
    if hold.saturating_add(used).saturating_add(len) > MAX_DATAGRAM_RECEIVE_BUFFER
        || endpoint_bytes.saturating_add(len) > MAX_ENDPOINT_QUEUED_DATAGRAM_BYTES
    {
        return false;
    }
    session_bytes.insert(session, used.saturating_add(len));
    *endpoint_bytes = endpoint_bytes.saturating_add(len);
    true
}

fn release_session_datagram_charge(
    session_bytes: &mut HashMap<u32, usize>,
    endpoint_bytes: &mut usize,
    session: u32,
    len: usize,
) {
    *endpoint_bytes = endpoint_bytes.saturating_sub(len);
    let remove = if let Some(total) = session_bytes.get_mut(&session) {
        *total = total.saturating_sub(len);
        *total == 0
    } else {
        false
    };
    if remove {
        session_bytes.remove(&session);
    }
}

/// Removes queued datagram events for `session` and releases both the
/// per-session and endpoint byte charges.
fn purge_session_datagram_events(
    events: &mut VecDeque<EngineEvent>,
    session_bytes: &mut HashMap<u32, usize>,
    endpoint_bytes: &mut usize,
    session: u32,
) {
    let charged = session_bytes.remove(&session).unwrap_or(0);
    let mut released = 0usize;
    events.retain(|event| match event {
        EngineEvent::Datagram {
            session: queued,
            data,
            ..
        } if *queued == session => {
            released = released.saturating_add(data.len());
            false
        }
        _ => true,
    });
    *endpoint_bytes = endpoint_bytes.saturating_sub(charged.max(released));
}

fn remember_closed(closed_sessions: &mut Vec<u32>, session: u32) {
    if !closed_sessions.contains(&session) {
        closed_sessions.push(session);
    }
}

/// Records a Quinn-closed session and drops its datagrams.
///
/// Independent of [`MAX_PENDING_EVENTS`]: `ConnectionLost` may stay buffered
/// in Quinn until the event FIFO has room, but adapters must still observe
/// the close and must not deliver datagrams queued before it.
fn observe_closed_session(
    slot: &mut SessionSlot,
    closed_sessions: &mut Vec<u32>,
    events: &mut VecDeque<EngineEvent>,
    session_bytes: &mut HashMap<u32, usize>,
    endpoint_bytes: &mut usize,
    session: u32,
    now: Instant,
) {
    slot.closed_at.get_or_insert(now);
    if !slot.close_latched {
        slot.close_latched = true;
        slot.close_notice = true;
        remember_closed(closed_sessions, session);
    }
    discard_quinn_datagrams(slot);
    purge_session_datagram_events(events, session_bytes, endpoint_bytes, session);
}

fn discard_quinn_datagrams(slot: &mut SessionSlot) {
    while slot.conn.datagrams().recv().is_some() {}
    slot.datagram_backlog = false;
}

/// Records a peer `STOP_SENDING` against our send half only (NQUIC-13).
///
/// The send half is reset with the peer's code and queued sends are
/// dropped, so local writes fail with `ERR_QUIC_STOPPED`. The receive
/// half is deliberately NOT stopped and peer bytes are NOT drained into
/// an engine-side backlog: Quinn keeps the receive half inside its
/// flow-controlled receive window (and the per-session stream limit
/// bounds how many such slots can exist), so data the peer sends after
/// `STOP_SENDING` remains readable until the peer's FIN/RESET or the
/// local application explicitly calls `stop_stream`/`destroy`.
fn note_send_stopped(slot: &mut SessionSlot, stream: u64, code: u64) {
    if let Some(state) = slot.streams.get_mut(&stream) {
        if state.send_stopped.is_none() {
            state.send_stopped = Some(code);
        }
        state.reset_sent = true;
        state.pending.clear();
        state.pending_bytes = 0;
    }
    let _ = slot
        .conn
        .send_stream(stream_id(stream))
        .reset(VarInt::from_u64(code).unwrap_or(VarInt::MAX));
}

fn flush_stream(
    endpoint: u32,
    session: u32,
    slot: &mut SessionSlot,
    stream: u64,
    events: &mut VecDeque<EngineEvent>,
) {
    let id = stream_id(stream);
    let (had_pending, stopped_code) = {
        let Some(state) = slot.streams.get_mut(&stream) else {
            return;
        };
        let had_pending = state.pending_bytes > 0;
        let mut stopped_code = None;
        while let Some(front) = state.pending.front_mut() {
            let result = {
                let mut send = slot.conn.send_stream(id);
                send.write(front)
            };
            match result {
                Ok(0) => break,
                Ok(written) => {
                    state.bytes_sent = state.bytes_sent.saturating_add(written as u64);
                    state.pending_bytes -= written;
                    if written == front.len() {
                        state.pending.pop_front();
                    } else {
                        front.drain(..written);
                    }
                }
                Err(quinn_proto::WriteError::Blocked) => break,
                Err(quinn_proto::WriteError::Stopped(code)) => {
                    stopped_code = Some(code.into_inner());
                    state.pending.clear();
                    state.pending_bytes = 0;
                    break;
                }
                Err(_) => {
                    state.reset_sent = true;
                    state.pending.clear();
                    state.pending_bytes = 0;
                    return;
                }
            }
        }
        if stopped_code.is_none()
            && state.pending_bytes == 0
            && state.end_requested
            && !state.send_finished
            && !state.reset_sent
            && state.send_stopped.is_none()
        {
            match slot.conn.send_stream(id).finish() {
                Ok(()) => state.send_finished = true,
                Err(quinn_proto::FinishError::Stopped(code)) => {
                    stopped_code = Some(code.into_inner());
                }
                Err(quinn_proto::FinishError::ClosedStream) => state.reset_sent = true,
            }
        }
        let pending_done = state.pending_bytes == 0;
        (had_pending && pending_done, stopped_code)
    };
    if let Some(code) = stopped_code {
        note_send_stopped(slot, stream, code);
        events.push_back(EngineEvent::Stopped {
            endpoint,
            session,
            stream,
            error_code: code,
        });
        return;
    }
    if had_pending && events.len() < MAX_PENDING_EVENTS {
        events.push_back(EngineEvent::Writable {
            endpoint,
            session,
            stream,
            buffered: 0,
        });
    }
}

/// Quinn batches `MAX_STREAMS` until more than 1/8 of the concurrent-stream
/// window has been consumed. With the documented 8-stream cap that requires
/// two finished streams before the peer learns a slot was released. Lower the
/// target for one synchronous step so any pending freed credit is queued, then
/// restore the configured limit; the announced value is still `max_remote`.
fn announce_freed_stream_credit(slot: &mut SessionSlot) {
    if slot.conn.is_handshaking() || slot.conn.is_closed() {
        return;
    }
    for dir in [Dir::Bi, Dir::Uni] {
        let Ok(cap) = VarInt::from_u64(slot.conn.max_concurrent_streams(dir)) else {
            continue;
        };
        if cap == VarInt::from_u32(0) {
            continue;
        }
        slot.conn
            .set_max_concurrent_streams(dir, VarInt::from_u32(0));
        slot.conn.set_max_concurrent_streams(dir, cap);
    }
}

fn flush_all_writes(
    endpoint: u32,
    session: u32,
    slot: &mut SessionSlot,
    events: &mut VecDeque<EngineEvent>,
) {
    let streams: Vec<u64> = slot.streams.keys().copied().collect();
    for stream in streams {
        let pending = slot.streams.get(&stream).is_some_and(|state| {
            !state.reset_sent
                && state.send_stopped.is_none()
                && (state.pending_bytes > 0 || state.end_requested)
        });
        if pending {
            flush_stream(endpoint, session, slot, stream, events);
        }
    }
    slot.streams.retain(|_, state| !state.done());
}

fn poll_transmits(
    slot: &mut SessionSlot,
    scratch: &mut Vec<u8>,
    out: &mut Vec<Transmit>,
    now: Instant,
) {
    loop {
        scratch.clear();
        let Some(transmit) = slot.conn.poll_transmit(now, 1, scratch) else {
            break;
        };
        out.push(Transmit {
            destination: transmit.destination,
            data: scratch[..transmit.size.min(scratch.len())].to_vec(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(pem: &str) -> String {
        crate::buffer::encode(pem.as_bytes(), Encoding::Base64)
    }

    struct Pki {
        ca_pem: String,
        cert_pem: String,
        key_pem: String,
        other_ca_pem: String,
    }

    fn pki() -> Pki {
        let mut ca_params = rcgen::CertificateParams::new(vec!["VaelJS QUIC Test CA".to_owned()])
            .expect("ca params");
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_key = rcgen::KeyPair::generate().expect("ca key");
        let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");
        let ca_issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);

        let mut other_params =
            rcgen::CertificateParams::new(vec!["Other QUIC CA".to_owned()]).expect("other params");
        other_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let other_key = rcgen::KeyPair::generate().expect("other key");
        let other_cert = other_params.self_signed(&other_key).expect("other cert");

        let srv_params =
            rcgen::CertificateParams::new(vec!["localhost".to_owned(), "127.0.0.1".to_owned()])
                .expect("server params");
        let srv_key = rcgen::KeyPair::generate().expect("server key");
        let srv_cert = srv_params
            .signed_by(&srv_key, &ca_issuer)
            .expect("server cert");

        Pki {
            ca_pem: ca_cert.pem(),
            cert_pem: srv_cert.pem(),
            key_pem: srv_key.serialize_pem(),
            other_ca_pem: other_cert.pem(),
        }
    }

    fn server_options(pki: &Pki, alpn: &[&str]) -> Options {
        Options {
            alpn: Some(AlpnValue::Many(
                alpn.iter().map(|value| (*value).to_owned()).collect(),
            )),
            certs: Some(vec![b64(&pki.cert_pem)]),
            keys: Some(vec![b64(&pki.key_pem)]),
            ..Options::default()
        }
    }

    fn client_options(
        pki: &Pki,
        alpn: &[&str],
        reject_unauthorized: bool,
        wrong_ca: bool,
    ) -> Options {
        Options {
            alpn: Some(AlpnValue::Many(
                alpn.iter().map(|value| (*value).to_owned()).collect(),
            )),
            ca: Some(vec![b64(if wrong_ca {
                &pki.other_ca_pem
            } else {
                &pki.ca_pem
            })]),
            reject_unauthorized: Some(reject_unauthorized),
            servername: Some("localhost".to_owned()),
            ..Options::default()
        }
    }

    const CLIENT_ADDR: &str = "127.0.0.1:50000";
    const SERVER_ADDR: &str = "127.0.0.1:4433";

    struct Harness {
        client: Engine,
        server: Engine,
        client_ep: u32,
        server_ep: u32,
        client_session: u32,
        server_session: Option<u32>,
        now: Instant,
        client_events: Vec<EngineEvent>,
        server_events: Vec<EngineEvent>,
    }

    impl Harness {
        fn new(server: Arc<ServerConfig>, client: ClientConfig) -> Self {
            let now = Instant::now();
            let mut client_engine = Engine::new();
            let client_ep = client_engine.add_endpoint(None).expect("client endpoint");
            let mut server_engine = Engine::new();
            let server_ep = server_engine
                .add_endpoint(Some(server))
                .expect("server endpoint");
            let client_session = client_engine
                .connect(
                    client_ep,
                    SERVER_ADDR.parse().expect("server addr"),
                    client,
                    "localhost",
                    now,
                )
                .expect("connect");
            client_engine.arm_handshake_timeout(client_session, DEFAULT_HANDSHAKE_TIMEOUT, now);
            Self {
                client: client_engine,
                server: server_engine,
                client_ep,
                server_ep,
                client_session,
                server_session: None,
                now,
                client_events: Vec::new(),
                server_events: Vec::new(),
            }
        }

        fn drain(&mut self) {
            while let Some(event) = self.client.take_event(self.client_ep) {
                if let EngineEvent::IncomingSession { session, .. } = &event {
                    self.client_session = *session;
                }
                self.client_events.push(event);
            }
            while let Some(event) = self.server.take_event(self.server_ep) {
                if let EngineEvent::IncomingSession { session, .. } = &event {
                    self.server_session = Some(*session);
                }
                self.server_events.push(event);
            }
            if let Some(session) = self.server_session {
                self.server
                    .arm_handshake_timeout(session, DEFAULT_HANDSHAKE_TIMEOUT, self.now);
            }
        }

        fn exchange(&mut self) {
            let client_out = self
                .client
                .poll(self.client_ep, self.now)
                .expect("client poll");
            self.client.note_transmits(self.client_ep, &client_out);
            for transmit in client_out {
                let replies = self
                    .server
                    .handle_datagram(
                        self.server_ep,
                        transmit.data,
                        CLIENT_ADDR.parse().unwrap(),
                        self.now,
                    )
                    .expect("server receive");
                for reply in replies {
                    self.client
                        .handle_datagram(
                            self.client_ep,
                            reply.data,
                            SERVER_ADDR.parse().unwrap(),
                            self.now,
                        )
                        .expect("client receive reply");
                }
            }
            let server_out = self
                .server
                .poll(self.server_ep, self.now)
                .expect("server poll");
            self.server.note_transmits(self.server_ep, &server_out);
            for transmit in server_out {
                let replies = self
                    .client
                    .handle_datagram(
                        self.client_ep,
                        transmit.data,
                        SERVER_ADDR.parse().unwrap(),
                        self.now,
                    )
                    .expect("client receive");
                for reply in replies {
                    self.server
                        .handle_datagram(
                            self.server_ep,
                            reply.data,
                            CLIENT_ADDR.parse().unwrap(),
                            self.now,
                        )
                        .expect("server receive reply");
                }
            }
        }

        fn pump(&mut self) {
            self.now += Duration::from_millis(1);
            self.exchange();
            self.drain();
        }

        fn handshake(&mut self) {
            let started = self.now;
            while self.now.duration_since(started) < Duration::from_secs(5) {
                let client_connected = self
                    .client_events
                    .iter()
                    .any(|event| matches!(event, EngineEvent::Connected { .. }));
                let server_connected = self
                    .server_events
                    .iter()
                    .any(|event| matches!(event, EngineEvent::Connected { .. }));
                if client_connected && server_connected {
                    return;
                }
                if self.lost() {
                    panic!(
                        "handshake failed: client={:?} server={:?}",
                        self.client_events, self.server_events
                    );
                }
                self.pump();
            }
            panic!("handshake did not complete: {:?}", self.client_events);
        }

        fn lost(&self) -> bool {
            self.client_events
                .iter()
                .chain(self.server_events.iter())
                .any(|event| matches!(event, EngineEvent::ConnectionLost { .. }))
        }

        fn await_event<F>(&mut self, mut found: F, label: &str) -> EngineEvent
        where
            F: FnMut(&EngineEvent) -> bool,
        {
            let started = self.now;
            loop {
                if let Some(index) = self.client_events.iter().position(&mut found) {
                    return self.client_events.remove(index);
                }
                if let Some(index) = self.server_events.iter().position(&mut found) {
                    return self.server_events.remove(index);
                }
                if self.now.duration_since(started) > Duration::from_secs(5) {
                    panic!("timed out waiting for {label}");
                }
                self.pump();
            }
        }
    }

    fn read_all(harness: &mut Harness, side: bool, session: u32, stream: u64) -> Vec<u8> {
        let mut out = Vec::new();
        let started = harness.now;
        loop {
            let engine = if side {
                &mut harness.server
            } else {
                &mut harness.client
            };
            match engine
                .read_stream(session, stream, 64 * 1024)
                .expect("read")
            {
                ReadResult::Data(data) => out.extend_from_slice(&data),
                ReadResult::Finished => return out,
                ReadResult::Reset(code) => panic!("unexpected reset {code}"),
                ReadResult::Stopped(code) => panic!("unexpected stop {code}"),
                ReadResult::Blocked => {
                    assert!(
                        harness.now.duration_since(started) < Duration::from_secs(5),
                        "timed out reading stream {stream}"
                    );
                    harness.pump();
                }
            }
        }
    }

    #[test]
    fn handshake_streams_datagrams_and_alpn() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        assert!(harness.client_events.iter().any(|event| matches!(
            event,
            EngineEvent::Connected { protocol: Some(protocol), .. } if protocol == "vael-quic-test"
        )));

        let session = harness.client_session;
        let stream = harness
            .client
            .open_stream(session, true, harness.now)
            .expect("open bidi");
        harness
            .client
            .write_stream(session, stream, b"ping from client")
            .expect("write");
        harness
            .client
            .end_stream(session, stream, harness.now)
            .expect("end");
        let server_session = harness.server_session.expect("server session");
        harness.await_event(
            |event| matches!(event, EngineEvent::StreamOpened { stream: id, .. } if *id == stream),
            "server stream",
        );
        assert_eq!(
            read_all(&mut harness, true, server_session, stream),
            b"ping from client"
        );

        harness
            .server
            .write_stream(server_session, stream, b"pong from server")
            .expect("server write");
        harness
            .server
            .end_stream(server_session, stream, harness.now)
            .expect("server end");
        assert_eq!(
            read_all(&mut harness, false, session, stream),
            b"pong from server"
        );

        let uni = harness
            .client
            .open_stream(session, false, harness.now)
            .expect("open uni");
        harness
            .client
            .write_stream(session, uni, b"uni")
            .expect("uni write");
        harness
            .client
            .end_stream(session, uni, harness.now)
            .expect("uni end");
        harness.await_event(
            |event| matches!(event, EngineEvent::StreamOpened { stream: id, bidi: false, .. } if *id == uni),
            "server uni stream",
        );
        assert_eq!(read_all(&mut harness, true, server_session, uni), b"uni");

        harness
            .client
            .send_datagram(session, b"unreliable")
            .expect("datagram");
        let datagram = harness.await_event(
            |event| matches!(event, EngineEvent::Datagram { .. }),
            "datagram",
        );
        match datagram {
            EngineEvent::Datagram { data, .. } => assert_eq!(data, b"unreliable"),
            _ => unreachable!(),
        }
    }

    #[test]
    fn alpn_mismatch_fails_the_handshake() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["server-proto"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["client-proto"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        let started = harness.now;
        while !harness.lost() {
            assert!(
                harness.now.duration_since(started) < Duration::from_secs(5),
                "expected an ALPN mismatch: client={:?} server={:?}",
                harness.client_events,
                harness.server_events,
            );
            harness.pump();
        }
    }

    #[test]
    fn untrusted_certificate_is_rejected_by_default() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, true),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        let started = harness.now;
        while !harness.lost() {
            assert!(
                harness.now.duration_since(started) < Duration::from_secs(5),
                "expected certificate verification failure"
            );
            harness.pump();
        }
        assert!(
            harness
                .client_events
                .iter()
                .any(|event| matches!(event, EngineEvent::ConnectionLost { code, .. } if *code != "ERR_QUIC_HANDSHAKE_TIMEOUT"))
        );
    }

    #[test]
    fn reject_unauthorized_false_accepts_an_untrusted_certificate() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], false, true),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
    }

    #[test]
    fn sequential_streams_do_not_leak_slots() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        let session = harness.client_session;
        let server_session = harness.server_session.expect("server session");
        for index in 0..1_000u32 {
            let stream = harness
                .client
                .open_stream(session, true, harness.now)
                .expect("open");
            let payload = index.to_le_bytes();
            harness
                .client
                .write_stream(session, stream, &payload)
                .expect("write");
            harness
                .client
                .end_stream(session, stream, harness.now)
                .expect("end");
            harness.await_event(
                |event| matches!(event, EngineEvent::StreamOpened { stream: id, .. } if *id == stream),
                "server stream",
            );
            assert_eq!(
                read_all(&mut harness, true, server_session, stream),
                payload
            );
            harness
                .server
                .end_stream(server_session, stream, harness.now)
                .expect("server end");
            // Drain the server's FIN on the client so both stream halves retire.
            let started = harness.now;
            loop {
                match harness
                    .client
                    .read_stream(session, stream, 1024)
                    .expect("read")
                {
                    ReadResult::Data(_) => continue,
                    ReadResult::Finished => break,
                    ReadResult::Blocked => {
                        assert!(
                            harness.now.duration_since(started) < Duration::from_secs(2),
                            "stream {index} did not finish"
                        );
                        harness.pump();
                    }
                    ReadResult::Reset(code) => panic!("unexpected reset {code}"),
                    ReadResult::Stopped(code) => panic!("unexpected stop {code}"),
                }
            }
            if index % 100 == 0 {
                harness.pump();
                assert!(
                    harness.client.stream_count(session) <= 4,
                    "client stream slots leaked: {}",
                    harness.client.stream_count(session)
                );
                assert!(
                    harness.server.stream_count(server_session) <= 4,
                    "server stream slots leaked: {}",
                    harness.server.stream_count(server_session)
                );
            }
        }
        harness.pump();
        assert!(harness.client.stream_count(session) <= 4);
        assert!(harness.server.stream_count(server_session) <= 4);
    }

    #[test]
    fn finished_stream_announces_replenished_credit_promptly() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        let session = harness.client_session;
        let server_session = harness.server_session.expect("server session");

        let first = harness
            .client
            .open_stream(session, true, harness.now)
            .expect("open first bidi");
        harness
            .client
            .write_stream(session, first, b"first")
            .expect("client write");
        harness
            .client
            .end_stream(session, first, harness.now)
            .expect("client end");
        harness.await_event(
            |event| matches!(event, EngineEvent::StreamOpened { stream: id, .. } if *id == first),
            "server stream",
        );
        assert_eq!(
            read_all(&mut harness, true, server_session, first),
            b"first"
        );
        harness
            .server
            .end_stream(server_session, first, harness.now)
            .expect("server end");
        let started = harness.now;
        loop {
            match harness
                .client
                .read_stream(session, first, 1024)
                .expect("read")
            {
                ReadResult::Data(_) => {}
                ReadResult::Finished => break,
                ReadResult::Blocked => {
                    assert!(
                        harness.now.duration_since(started) < Duration::from_secs(2),
                        "first stream did not finish"
                    );
                    harness.pump();
                }
                ReadResult::Reset(code) => panic!("unexpected reset {code}"),
                ReadResult::Stopped(code) => panic!("unexpected stop {code}"),
            }
        }
        // Let the delayed ACK and replenished MAX_STREAMS cross the link.
        for _ in 0..100 {
            harness.pump();
        }
        assert_eq!(
            harness.client.stream_count(session),
            0,
            "first stream slot must retire"
        );
        for index in 0..MAX_CONCURRENT_REMOTE_BIDI_STREAMS {
            harness
                .client
                .open_stream(session, true, harness.now)
                .unwrap_or_else(|error| {
                    panic!("replenished slot {index} was not available: {error}")
                });
        }
    }

    #[test]
    fn peer_data_after_stop_sending_is_read_until_fin_and_writes_fail_stopped() {
        // NQUIC-13 (root-cause fix): peer STOP_SENDING closes only our
        // send half. The receive half stays open inside Quinn's
        // flow-controlled window, so data sent AFTER the stop is still
        // readable until the peer's FIN, while local writes fail with
        // ERR_QUIC_STOPPED. No engine-side recv backlog is involved.
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        let session = harness.client_session;
        let server_session = harness.server_session.expect("server session");
        let stream = harness
            .client
            .open_stream(session, true, harness.now)
            .expect("open bidi");
        harness
            .client
            .write_stream(session, stream, b"hello")
            .expect("client write");
        harness.await_event(
            |event| matches!(event, EngineEvent::StreamOpened { stream: id, .. } if *id == stream),
            "server stream",
        );
        harness.client.note_pending_read(session, stream);

        // Peer STOP_SENDING stops only the client's send half.
        harness
            .server
            .stop_stream(server_session, stream, 7, harness.now)
            .expect("server stop");
        harness.await_event(
            |event| matches!(event, EngineEvent::Stopped { stream: id, error_code: 7, .. } if *id == stream),
            "client stopped",
        );

        // The parked read does not settle as Stopped: the receive half is
        // still open, so with no peer data yet it simply blocks.
        match harness
            .client
            .read_stream(session, stream, 1024)
            .expect("client read")
        {
            ReadResult::Blocked => {}
            other => panic!("expected Blocked after STOP_SENDING, got {other:?}"),
        }
        // Local writes fail deterministically with ERR_QUIC_STOPPED.
        let write_error = harness
            .client
            .write_stream(session, stream, b"late write")
            .expect_err("write after STOP_SENDING must fail");
        assert_eq!(write_error.code, "ERR_QUIC_STOPPED");
        // The slot is retained (bounded by the per-session stream limit),
        // not retired, until the receive half ends.
        assert_eq!(harness.client.stream_count(session), 1);

        // Peer data sent AFTER STOP_SENDING is received cleanly.
        harness
            .server
            .write_stream(server_session, stream, b"late data")
            .expect("server late write");
        harness.pump();
        match harness
            .client
            .read_stream(session, stream, 1024)
            .expect("client read of late data")
        {
            ReadResult::Data(bytes) => assert_eq!(bytes, b"late data"),
            other => panic!("expected late data, got {other:?}"),
        }

        // Peer FIN finishes the receive half cleanly and the slot retires.
        harness
            .server
            .end_stream(server_session, stream, harness.now)
            .expect("server late end");
        harness.pump();
        match harness
            .client
            .read_stream(session, stream, 1024)
            .expect("client read of peer FIN")
        {
            ReadResult::Finished => {}
            other => panic!("expected Finished after peer FIN, got {other:?}"),
        }
        harness.pump();
        assert_eq!(
            harness.client.stream_count(session),
            0,
            "local stream slot must retire once both halves finish"
        );
    }

    #[test]
    fn repeated_unconsumed_stop_sending_streams_stay_bounded_and_reclaim() {
        // NQUIC-13 (root-cause fix): repeated STOP_SENDING streams whose
        // receive halves are never read must not accumulate unbudgeted
        // engine-side receive state. Each stopped slot is bounded by
        // Quinn's stream limit and reclaims once the peer FINs and the
        // slot's read side finishes; the session map returns to empty.
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        let session = harness.client_session;
        let server_session = harness.server_session.expect("server session");

        for index in 0..8 {
            let stream = {
                let started = harness.now;
                loop {
                    match harness.client.open_stream(session, true, harness.now) {
                        Ok(stream) => break stream,
                        Err(_) => {
                            assert!(
                                harness.now.duration_since(started) < Duration::from_secs(2),
                                "could not reopen a stream after STOP_SENDING ({index})"
                            );
                            harness.pump();
                        }
                    }
                }
            };
            harness
                .client
                .write_stream(session, stream, b"again")
                .expect("write");
            harness.await_event(
                |event| {
                    matches!(event, EngineEvent::StreamOpened { stream: id, .. } if *id == stream)
                },
                "server stream",
            );
            harness
                .server
                .stop_stream(server_session, stream, 3, harness.now)
                .expect("stop");
            harness.await_event(
                |event| matches!(event, EngineEvent::Stopped { stream: id, .. } if *id == stream),
                "client stopped",
            );
            // Unconsumed: the stopped slot remains, but it is exactly one
            // bounded Quinn stream slot — no extra backlog state accrues.
            assert_eq!(
                harness.client.stream_count(session),
                1,
                "cycle {index}: stopped slot must stay bounded at one stream"
            );
            assert!(
                harness.client.stream_count(session) <= MAX_STREAMS_PER_SESSION,
                "cycle {index}: stopped slots must stay within the stream limit"
            );

            // Peer sends data after the stop and FINs; draining that data
            // plus the FIN reclaims the slot completely.
            harness
                .server
                .write_stream(server_session, stream, b"tail")
                .expect("server write after stop");
            harness
                .server
                .end_stream(server_session, stream, harness.now)
                .expect("server end after stop");
            harness.pump();
            loop {
                match harness
                    .client
                    .read_stream(session, stream, 1024)
                    .expect("drain stopped stream")
                {
                    ReadResult::Data(_) => {}
                    ReadResult::Finished => break,
                    other => panic!("cycle {index}: expected Data/Finished drain, got {other:?}"),
                }
            }
            harness.pump();
            assert_eq!(
                harness.client.stream_count(session),
                0,
                "cycle {index}: drained stopped stream must reclaim its slot"
            );
        }
    }

    #[test]
    fn datagram_queue_cap_dequeue_and_close_are_deterministic() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        let session = harness.client_session;
        let server_session = harness.server_session.expect("server session");
        let payload = vec![0x5au8; 1000];
        let mut accepted = 0usize;
        for _ in 0..70 {
            if harness
                .client
                .testing_enqueue_datagram(harness.client_ep, session, payload.clone())
            {
                accepted += 1;
            }
        }
        assert!(accepted < 70, "70 x 1000B must exceed the 64 KiB cap");
        assert!(accepted > 0);
        let queued = harness
            .client
            .session_queued_datagram_bytes(harness.client_ep, session);
        assert_eq!(queued, accepted * 1000);
        assert!(queued <= MAX_DATAGRAM_RECEIVE_BUFFER);
        assert_eq!(
            harness
                .client
                .endpoint_queued_datagram_bytes(harness.client_ep),
            queued
        );

        let event = harness
            .client
            .take_event(harness.client_ep)
            .expect("queued datagram");
        assert!(matches!(event, EngineEvent::Datagram { data, .. } if data.len() == 1000));
        assert_eq!(
            harness
                .client
                .session_queued_datagram_bytes(harness.client_ep, session),
            queued - 1000
        );
        assert!(
            harness
                .client
                .testing_enqueue_datagram(harness.client_ep, session, payload.clone()),
            "dequeue must free room for a subsequent datagram"
        );

        harness
            .client
            .close_session(session, 0, "done", harness.now)
            .expect("local close");
        assert_eq!(
            harness
                .client
                .session_queued_datagram_bytes(harness.client_ep, session),
            0
        );
        assert_eq!(
            harness
                .client
                .endpoint_queued_datagram_bytes(harness.client_ep),
            0
        );
        // Local close must purge queued datagrams: no Datagram event may
        // remain queued for the client endpoint.
        while let Some(event) = harness.client.take_event(harness.client_ep) {
            assert!(
                !matches!(event, EngineEvent::Datagram { .. }),
                "local close must purge queued datagrams"
            );
        }

        let mut server_accepted = 0usize;
        for _ in 0..70 {
            if harness.server.testing_enqueue_datagram(
                harness.server_ep,
                server_session,
                payload.clone(),
            ) {
                server_accepted += 1;
            }
        }
        assert!(server_accepted > 0);
        assert!(
            harness
                .server
                .session_queued_datagram_bytes(harness.server_ep, server_session)
                <= MAX_DATAGRAM_RECEIVE_BUFFER
        );
        harness.server.destroy_session(server_session);
        assert_eq!(
            harness
                .server
                .session_queued_datagram_bytes(harness.server_ep, server_session),
            0
        );
        assert_eq!(
            harness
                .server
                .endpoint_queued_datagram_bytes(harness.server_ep),
            0
        );

        // Peer close: re-handshake so a live server session can observe
        // ConnectionLost without the test draining datagrams first.
        let server = server_config(&server_options(&pki, &["vael-quic-test"])).expect("server");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        let server_session = harness.server_session.expect("server session");
        let mut peer_accepted = 0usize;
        for _ in 0..70 {
            if harness.server.testing_enqueue_datagram(
                harness.server_ep,
                server_session,
                payload.clone(),
            ) {
                peer_accepted += 1;
            }
        }
        assert!(peer_accepted > 0);
        assert!(
            harness
                .server
                .session_queued_datagram_bytes(harness.server_ep, server_session)
                > 0
        );
        harness
            .client
            .close_session(harness.client_session, 0, "peer close", harness.now)
            .expect("client close");
        let started = harness.now;
        let mut saw_close = false;
        loop {
            harness.now += Duration::from_millis(1);
            harness.exchange();
            while let Some(event) = harness.server.take_event(harness.server_ep) {
                if matches!(event, EngineEvent::ConnectionLost { remote: true, .. }) {
                    saw_close = true;
                }
            }
            let queued = harness
                .server
                .session_queued_datagram_bytes(harness.server_ep, server_session);
            if queued == 0 && saw_close {
                break;
            }
            if harness.now.duration_since(started) > Duration::from_secs(5) {
                panic!("peer close did not purge queued datagrams");
            }
        }
        assert_eq!(
            harness
                .server
                .endpoint_queued_datagram_bytes(harness.server_ep),
            0
        );
        let mut saw_datagram = false;
        while let Some(event) = harness.server.take_event(harness.server_ep) {
            // The ConnectionLost event was consumed by the loop above; any
            // datagram still queued here would prove the purge incomplete.
            if matches!(event, EngineEvent::Datagram { .. }) {
                saw_datagram = true;
            }
        }
        assert!(saw_close, "peer close must be observable");
        assert!(!saw_datagram, "peer close must purge queued datagrams");
    }

    #[test]
    fn undrained_datagram_event_queue_stays_within_receive_budget() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        let session = harness.client_session;
        let payload = vec![0x5au8; 1024];
        for _ in 0..120 {
            for _ in 0..32 {
                if harness.client.send_datagram(session, &payload).is_err() {
                    break;
                }
            }
            harness.now += Duration::from_millis(1);
            let client_out = harness
                .client
                .poll(harness.client_ep, harness.now)
                .expect("client poll");
            harness
                .client
                .note_transmits(harness.client_ep, &client_out);
            for transmit in client_out {
                let replies = harness
                    .server
                    .handle_datagram(
                        harness.server_ep,
                        transmit.data,
                        CLIENT_ADDR.parse().unwrap(),
                        harness.now,
                    )
                    .expect("server receive");
                for reply in replies {
                    harness
                        .client
                        .handle_datagram(
                            harness.client_ep,
                            reply.data,
                            SERVER_ADDR.parse().unwrap(),
                            harness.now,
                        )
                        .expect("client receive reply");
                }
            }
            let server_out = harness
                .server
                .poll(harness.server_ep, harness.now)
                .expect("server poll");
            harness
                .server
                .note_transmits(harness.server_ep, &server_out);
            for transmit in server_out {
                let replies = harness
                    .client
                    .handle_datagram(
                        harness.client_ep,
                        transmit.data,
                        SERVER_ADDR.parse().unwrap(),
                        harness.now,
                    )
                    .expect("client receive");
                for reply in replies {
                    harness
                        .server
                        .handle_datagram(
                            harness.server_ep,
                            reply.data,
                            CLIENT_ADDR.parse().unwrap(),
                            harness.now,
                        )
                        .expect("server receive reply");
                }
            }
            // Drain only client events; the server event queue stays undrained.
            while let Some(event) = harness.client.take_event(harness.client_ep) {
                harness.client_events.push(event);
            }
            assert!(
                harness
                    .server
                    .endpoint_receive_budget_used(harness.server_ep)
                    <= MAX_ENDPOINT_RECEIVE_BUFFER
            );
        }
        let queued = harness
            .server
            .endpoint_queued_datagram_bytes(harness.server_ep);
        let sessions = harness.server.session_count(harness.server_ep);
        assert!(
            queued > 0,
            "expected queued datagrams while events are undrained"
        );
        assert_eq!(
            harness
                .server
                .endpoint_receive_budget_used(harness.server_ep),
            sessions.saturating_mul(MAX_SESSION_RECEIVE_MEMORY) + queued
        );
        assert!(
            harness
                .server
                .endpoint_receive_budget_used(harness.server_ep)
                <= MAX_ENDPOINT_RECEIVE_BUFFER
        );
        let event = harness
            .server
            .take_event(harness.server_ep)
            .expect("server event");
        match event {
            EngineEvent::Datagram { data, .. } => {
                assert_eq!(
                    harness
                        .server
                        .endpoint_queued_datagram_bytes(harness.server_ep),
                    queued.saturating_sub(data.len())
                );
            }
            other => panic!("expected datagram event, got {other:?}"),
        }
    }

    #[test]
    fn local_bidi_receive_streams_are_capped_per_session() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        for _ in 0..MAX_CONCURRENT_LOCAL_BIDI_STREAMS {
            harness
                .client
                .open_stream(harness.client_session, true, harness.now)
                .expect("local bidi stream within cap");
        }
        let error = harness
            .client
            .open_stream(harness.client_session, true, harness.now)
            .expect_err("local bidi stream beyond cap must fail");
        assert_eq!(error.code, "ERR_QUIC_STREAM_LIMIT");
        assert!(error.message.contains("locally opened"));
        // Locally initiated unidirectional streams have no receive half and
        // remain independently available.
        harness
            .client
            .open_stream(harness.client_session, false, harness.now)
            .expect("local uni stream still allowed");
    }

    #[test]
    fn version_negotiation_reply_is_returned_for_unsupported_version() {
        // NQUIC-16 precondition: a >=1200-byte long-header packet with an
        // unsupported version gets a stateless VN reply from Quinn, which
        // both adapters must count in endpoint transmit stats.
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let mut engine = Engine::new();
        let endpoint = engine.add_endpoint(Some(server)).expect("server endpoint");
        let mut packet = vec![0u8; 1200];
        packet[0] = 0xc3;
        packet[4] = 2; // version 0x00000002: unsupported
        packet[5] = 8; // destination CID length
        packet[14] = 0; // source CID length
        let replies = engine
            .handle_datagram(
                endpoint,
                packet,
                "127.0.0.1:50000".parse().expect("client addr"),
                Instant::now(),
            )
            .expect("handle datagram");
        assert_eq!(replies.len(), 1, "expected one version-negotiation reply");
        assert!(!replies[0].data.is_empty());
        engine.note_transmits(endpoint, &replies);
        let stats: serde_json::Value =
            serde_json::from_str(&engine.stats_json(endpoint, None).expect("stats"))
                .expect("stats json");
        assert_eq!(stats["packetsSent"].as_u64(), Some(1));
    }

    #[test]
    fn closed_sessions_are_removed() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        harness
            .client
            .close_session(harness.client_session, 0, "done", harness.now)
            .expect("close");
        for _ in 0..5_000 {
            harness.pump();
            if harness.client.session_count(harness.client_ep) == 0
                && harness.server.session_count(harness.server_ep) == 0
            {
                return;
            }
        }
        panic!(
            "sessions leaked: client={} server={}",
            harness.client.session_count(harness.client_ep),
            harness.server.session_count(harness.server_ep)
        );
    }

    #[test]
    fn resource_limits_and_bounds_are_enforced() {
        assert_eq!(MAX_ENDPOINTS, 16);
        assert_eq!(MAX_SESSIONS_PER_ENDPOINT, 32);
        assert_eq!(MAX_STREAMS_PER_SESSION, 256);
        assert_eq!(MAX_CONCURRENT_REMOTE_BIDI_STREAMS, 8);
        assert_eq!(MAX_CONCURRENT_REMOTE_UNI_STREAMS, 8);
        assert_eq!(MAX_CONCURRENT_LOCAL_BIDI_STREAMS, 8);
        assert_eq!(MAX_CONCURRENT_BIDI_STREAMS, 8);
        assert_eq!(MAX_CONCURRENT_UNI_STREAMS, 8);
        assert_eq!(MAX_RECEIVE_CAPABLE_STREAMS, 24);
        assert_eq!(QUINN_STREAM_ASSEMBLER_OVERHEAD, 32 * 1024);
        assert_eq!(MAX_STREAM_BUFFER, 16 * 1024 * 1024);
        assert_eq!(MAX_DATAGRAM_BUFFER, 16 * 1024 * 1024);
        assert_eq!(MAX_DATAGRAM_RECEIVE_BUFFER, 64 * 1024);
        assert_eq!(MAX_ENDPOINT_RECEIVE_BUFFER, 64 * 1024 * 1024);
        const {
            assert!(
                MAX_CONCURRENT_REMOTE_BIDI_STREAMS
                    + MAX_CONCURRENT_REMOTE_UNI_STREAMS
                    + MAX_CONCURRENT_LOCAL_BIDI_STREAMS
                    == 24
            );
            assert!(
                MAX_SESSIONS_PER_ENDPOINT * MAX_SESSION_RECEIVE_MEMORY
                    + MAX_ENDPOINT_QUEUED_DATAGRAM_BYTES
                    <= 64 * 1024 * 1024
            );
            assert!(
                MAX_SESSION_RECEIVE_MEMORY
                    == MAX_CONNECTION_RECEIVE_WINDOW
                        + MAX_DATAGRAM_RECEIVE_BUFFER
                        + MAX_RECEIVE_CAPABLE_STREAMS * MAX_STREAM_RECEIVE_WINDOW
            );
            assert!(
                MAX_STREAM_REASSEMBLY_HEADROOM
                    == MAX_RECEIVE_CAPABLE_STREAMS * MAX_STREAM_RECEIVE_WINDOW
            );
            assert!(MAX_SESSION_RECEIVE_MEMORY == MAX_SESSION_RECEIVE_BUFFER);
            assert!(MAX_SESSION_RECEIVE_MEMORY == MAX_SESSION_RECEIVE_SHARE);
            assert!(MAX_CONNECTION_RECEIVE_WINDOW == 442_368);
            assert!(MAX_STREAM_RECEIVE_WINDOW == 55_296);
            assert!(
                MAX_SESSION_RECEIVE_MEMORY
                    == MAX_CONNECTION_RECEIVE_WINDOW
                        + MAX_DATAGRAM_RECEIVE_BUFFER
                        + MAX_STREAM_REASSEMBLY_HEADROOM
            );
            assert!(MAX_STREAM_RECEIVE_WINDOW > QUINN_STREAM_ASSEMBLER_OVERHEAD);
            assert!(MAX_STREAM_RECEIVE_WINDOW < MAX_CONNECTION_RECEIVE_WINDOW);
        }
        let options = Options::default();
        assert_eq!(
            options.alpn_protocols().unwrap(),
            vec![DEFAULT_ALPN.to_vec()]
        );
        assert!(Options::parse("{\"cc\":\"bbr\"}").is_ok());
        assert!(Options::parse("not json").is_err());
        assert!(congestion_factory(Some("reno")).is_ok());
        assert!(congestion_factory(Some("cubic")).is_ok());
        assert!(congestion_factory(Some("bbr")).is_ok());
        assert!(congestion_factory(Some("bogus")).is_err());
    }

    #[test]
    fn peer_close_purges_datagrams_when_engine_fifo_is_full() {
        let pki = pki();
        let server =
            server_config(&server_options(&pki, &["vael-quic-test"])).expect("server config");
        let (client, _) = client_config(
            &client_options(&pki, &["vael-quic-test"], true, false),
            SERVER_ADDR,
        )
        .expect("client config");
        let mut harness = Harness::new(server, client);
        harness.handshake();
        let session = harness.client_session;
        let server_session = harness.server_session.expect("server session");
        while harness.client.take_event(harness.client_ep).is_some() {}
        assert_eq!(
            harness
                .client
                .testing_fill_event_queue(harness.client_ep, MAX_PENDING_EVENTS),
            MAX_PENDING_EVENTS,
            "engine FIFO must be exactly full before the datagram"
        );
        assert!(
            harness
                .client
                .testing_enqueue_datagram(harness.client_ep, session, vec![0xab]),
            "one datagram must sit behind the full event FIFO"
        );
        assert_eq!(
            harness
                .client
                .testing_pending_event_count(harness.client_ep),
            MAX_PENDING_EVENTS + 1
        );
        assert_eq!(
            harness
                .client
                .session_queued_datagram_bytes(harness.client_ep, session),
            1
        );

        harness
            .server
            .close_session(server_session, 9, "peer", harness.now)
            .expect("peer close_session");
        let started = harness.now;
        loop {
            // Exchange only. `pump` would drain the FIFO and hide the bug.
            harness.exchange();
            harness.now += Duration::from_millis(1);
            if harness
                .client
                .session_queued_datagram_bytes(harness.client_ep, session)
                == 0
            {
                break;
            }
            assert!(
                harness.now.duration_since(started) < Duration::from_secs(2),
                "peer close packet was not applied while the engine FIFO was full"
            );
        }
        assert_eq!(
            harness
                .client
                .testing_pending_event_count(harness.client_ep),
            MAX_PENDING_EVENTS,
            "ConnectionLost must not be required; the FIFO stays full of padding"
        );
        let closed = harness.client.drain_closed_sessions(harness.client_ep);
        assert!(
            closed.contains(&session),
            "drain_closed_sessions must report {session} while the engine FIFO is full, got {closed:?}"
        );
        assert_eq!(
            harness
                .client
                .session_queued_datagram_bytes(harness.client_ep, session),
            0
        );
        while let Some(event) = harness.client.take_event(harness.client_ep) {
            if let EngineEvent::Datagram { session: id, .. } = event {
                panic!("stale datagram delivered for closed session {id}");
            }
        }
    }
}
