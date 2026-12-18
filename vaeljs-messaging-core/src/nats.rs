//! Pure-Rust async NATS wire protocol client and JetStream (`$JS.API.*`) client.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, Notify, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use zeroize::Zeroizing;

use crate::error::MessagingError;
use crate::tls::{
    MAX_FRAME_BYTES, TlsClientOptions, TransportStream, connect_tcp, upgrade_tls_with,
    validate_host,
};

/// Default NATS TCP port.
pub const DEFAULT_NATS_PORT: u16 = 4222;
/// Maximum buffered messages per NATS subscription.
pub const MAX_PENDING_PER_SUB: usize = 10_000;
/// Maximum NATS control line length in bytes.
pub const MAX_CONTROL_LINE_BYTES: usize = 64 * 1024;
/// Default connect timeout in milliseconds.
pub const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;
/// Default request timeout in milliseconds.
pub const DEFAULT_REQUEST_TIMEOUT_MS: u64 = 10_000;
/// Maximum allowed timeout in milliseconds.
pub const MAX_TIMEOUT_MS: u64 = 300_000;
/// Maximum aggregate queued bytes per NATS subscription.
pub const MAX_SUB_QUEUE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum inbound HMSG header count.
pub const MAX_HEADERS: usize = 256;
/// Maximum inbound HMSG header block bytes.
pub const MAX_HEADER_BYTES: usize = 64 * 1024;

/// Configuration for connecting to a NATS server.
#[derive(Clone)]
pub struct NatsConfig {
    /// Target hostname or IP address.
    pub host: String,
    /// Target TCP port.
    pub port: u16,
    /// Optional username.
    pub user: Option<String>,
    /// Optional password held in a zeroizing buffer.
    pub pass: Option<Zeroizing<String>>,
    /// Optional auth token held in a zeroizing buffer.
    pub token: Option<Zeroizing<String>>,
    /// Optional client name sent in `CONNECT`.
    pub name: Option<String>,
    /// Whether to require verified TLS (`rustls` + `webpki-roots`).
    pub tls: bool,
    /// Connect + handshake timeout in milliseconds.
    pub connect_timeout_ms: u64,
    /// Default request-reply timeout in milliseconds.
    pub request_timeout_ms: u64,
    /// Caller-supplied TLS trust material (CA certs, mTLS cert/key, SNI override).
    pub tls_options: TlsClientOptions,
}

impl Default for NatsConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_owned(),
            port: DEFAULT_NATS_PORT,
            user: None,
            pass: None,
            token: None,
            name: None,
            tls: false,
            connect_timeout_ms: DEFAULT_CONNECT_TIMEOUT_MS,
            request_timeout_ms: DEFAULT_REQUEST_TIMEOUT_MS,
            tls_options: TlsClientOptions::default(),
        }
    }
}

impl fmt::Debug for NatsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NatsConfig")
            .field("host", &"[REDACTED]")
            .field("port", &self.port)
            .field("user", &self.user.as_ref().map(|_| "[REDACTED]"))
            .field("pass", &self.pass.as_ref().map(|_| "[REDACTED]"))
            .field("token", &self.token.as_ref().map(|_| "[REDACTED]"))
            .field("name", &self.name)
            .field("tls", &self.tls)
            .field("connect_timeout_ms", &self.connect_timeout_ms)
            .field("request_timeout_ms", &self.request_timeout_ms)
            .finish()
    }
}

impl NatsConfig {
    fn validate(&self) -> Result<(), MessagingError> {
        validate_host(&self.host)?;
        if self.port == 0 {
            return Err(MessagingError::config("port must be between 1 and 65535"));
        }
        if self.connect_timeout_ms == 0 || self.connect_timeout_ms > MAX_TIMEOUT_MS {
            return Err(MessagingError::config(
                "connectTimeoutMs must be between 1 and 300000",
            ));
        }
        if self.request_timeout_ms == 0 || self.request_timeout_ms > MAX_TIMEOUT_MS {
            return Err(MessagingError::config(
                "requestTimeoutMs must be between 1 and 300000",
            ));
        }
        self.tls_options.validate()?;
        for field in [
            self.user.as_deref(),
            self.pass.as_deref().map(String::as_str),
            self.token.as_deref().map(String::as_str),
            self.name.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if field.len() > 16 * 1024 || field.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n')
            {
                return Err(MessagingError::config(
                    "NATS configuration string contains invalid control characters",
                ));
            }
        }
        Ok(())
    }
}

/// A NATS message received from a subscription or request-reply.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NatsMessage {
    /// Subject the message was published to.
    pub subject: String,
    /// Optional reply-to subject.
    pub reply: Option<String>,
    /// Raw payload bytes.
    pub payload: Vec<u8>,
    /// Optional NATS 2.2+ headers.
    pub headers: Option<Vec<(String, String)>>,
    /// Optional inline NATS status code (e.g. `503` No Responders or `404`/`408`).
    pub status: Option<u16>,
}

/// Options for subscribing to a NATS subject.
#[derive(Clone, Debug, Default)]
pub struct NatsSubscribeOptions {
    /// Optional queue group name.
    pub queue: Option<String>,
    /// Optional automatic unsubscribe limit (`UNSUB <sid> <max>`).
    pub max: Option<u64>,
}

/// JetStream publish acknowledgment returned by `$JS.API` stream publish.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct JetStreamPubAck {
    /// Target stream name.
    pub stream: String,
    /// Assigned stream sequence number.
    pub seq: u64,
    /// True when the server deduplicated the message via `Nats-Msg-Id`.
    #[serde(default)]
    pub duplicate: bool,
}

fn validate_token_str(s: &str, max_len: usize, label: &'static str) -> Result<(), MessagingError> {
    if s.is_empty() || s.len() > max_len {
        return Err(MessagingError::config(label));
    }
    if s.bytes()
        .any(|b| b == 0 || b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(MessagingError::config(label));
    }
    Ok(())
}

fn validate_subject(subject: &str) -> Result<(), MessagingError> {
    validate_token_str(subject, 4096, "NATS subject is invalid")
}

fn validate_entity_name(name: &str) -> Result<(), MessagingError> {
    validate_token_str(name, 256, "JetStream entity name is invalid")?;
    if name.contains('.') || name.contains('*') || name.contains('>') {
        return Err(MessagingError::config(
            "JetStream stream/consumer name must not contain '.', '*', or '>'",
        ));
    }
    Ok(())
}

fn validate_headers(headers: &[(String, String)]) -> Result<(), MessagingError> {
    if headers.len() > 256 {
        return Err(MessagingError::limit("too many NATS headers (max 256)"));
    }
    for (k, v) in headers {
        if k.is_empty()
            || k.len() > 1024
            || k.bytes()
                .any(|b| b == 0 || b == b':' || b.is_ascii_control() || b.is_ascii_whitespace())
        {
            return Err(MessagingError::config("invalid NATS header key"));
        }
        if v.len() > 16 * 1024 || v.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
            return Err(MessagingError::config("invalid NATS header value"));
        }
    }
    Ok(())
}

fn encode_header_block(headers: &[(String, String)]) -> Vec<u8> {
    let mut block = Vec::with_capacity(64);
    block.extend_from_slice(b"NATS/1.0\r\n");
    for (k, v) in headers {
        block.extend_from_slice(k.as_bytes());
        block.extend_from_slice(b": ");
        block.extend_from_slice(v.as_bytes());
        block.extend_from_slice(b"\r\n");
    }
    block.extend_from_slice(b"\r\n");
    block
}

fn encode_pub_frame(
    subject: &str,
    reply: Option<&str>,
    headers: Option<&[(String, String)]>,
    payload: &[u8],
    server_max_payload: usize,
) -> Result<Vec<u8>, MessagingError> {
    validate_subject(subject)?;
    if let Some(r) = reply {
        validate_subject(r)?;
    }
    let effective_limit = server_max_payload.min(MAX_FRAME_BYTES);
    if payload.len() > MAX_FRAME_BYTES || payload.len() > effective_limit {
        return Err(MessagingError::limit(
            "NATS payload exceeds server max_payload limit",
        ));
    }
    let has_headers = headers.is_some_and(|h| !h.is_empty());
    let mut out = Vec::new();
    if let Some(hdrs) = headers
        && has_headers
    {
        validate_headers(hdrs)?;
        let hdr_bytes = encode_header_block(hdrs);
        let total = hdr_bytes
            .len()
            .checked_add(payload.len())
            .ok_or_else(|| MessagingError::limit("NATS frame size overflow"))?;
        if total > MAX_FRAME_BYTES || total > effective_limit {
            return Err(MessagingError::limit(
                "NATS message exceeds server max_payload limit",
            ));
        }
        let line = match reply {
            Some(r) => format!("HPUB {subject} {r} {} {total}\r\n", hdr_bytes.len()),
            None => format!("HPUB {subject} {} {total}\r\n", hdr_bytes.len()),
        };
        out.reserve(line.len() + total + 2);
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(&hdr_bytes);
        out.extend_from_slice(payload);
        out.extend_from_slice(b"\r\n");
    } else {
        let line = match reply {
            Some(r) => format!("PUB {subject} {r} {}\r\n", payload.len()),
            None => format!("PUB {subject} {}\r\n", payload.len()),
        };
        out.reserve(line.len() + payload.len() + 2);
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(payload);
        out.extend_from_slice(b"\r\n");
    }
    Ok(out)
}

async fn read_nats_line<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
) -> Result<String, MessagingError> {
    let mut buf = Vec::new();
    loop {
        let avail = reader
            .fill_buf()
            .await
            .map_err(|_| MessagingError::io("NATS socket read failed"))?;
        if avail.is_empty() {
            return Err(MessagingError::closed("NATS connection closed by peer"));
        }
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > MAX_CONTROL_LINE_BYTES {
                return Err(MessagingError::limit(
                    "NATS control line exceeds maximum size",
                ));
            }
            buf.extend_from_slice(&avail[..take]);
            reader.consume(take);
            break;
        }
        let len = avail.len();
        if buf.len() + len > MAX_CONTROL_LINE_BYTES {
            return Err(MessagingError::limit(
                "NATS control line exceeds maximum size",
            ));
        }
        buf.extend_from_slice(avail);
        reader.consume(len);
    }
    if buf.len() < 2 || buf[buf.len() - 2] != b'\r' {
        return Err(MessagingError::protocol(
            "malformed NATS line ending (expected CRLF)",
        ));
    }
    buf.truncate(buf.len() - 2);
    String::from_utf8(buf).map_err(|_| MessagingError::protocol("invalid UTF-8 in NATS line"))
}

fn sanitize_nats_err(raw: &str) -> MessagingError {
    let upper = raw.to_ascii_uppercase();
    if upper.contains("AUTHORIZATION")
        || upper.contains("AUTHENTICATION")
        || upper.contains("EXPIRED")
    {
        MessagingError::auth("NATS authentication failed")
    } else if upper.contains("PERMISSIONS") {
        MessagingError::server("NATS permissions violation")
    } else if upper.contains("INVALID SUBJECT") {
        MessagingError::config("NATS invalid subject")
    } else if upper.contains("MAXIMUM") {
        MessagingError::limit("NATS server limit exceeded")
    } else if upper.contains("STALE") {
        MessagingError::closed("NATS stale connection")
    } else {
        MessagingError::server("NATS server rejected operation")
    }
}

type ParsedHeaders = (Option<u16>, Vec<(String, String)>);

fn parse_hmsg_headers(raw: &[u8]) -> Result<ParsedHeaders, MessagingError> {
    if raw.len() > MAX_HEADER_BYTES {
        return Err(MessagingError::limit(
            "NATS header block exceeds maximum size",
        ));
    }
    let text = std::str::from_utf8(raw)
        .map_err(|_| MessagingError::protocol("invalid UTF-8 in NATS headers"))?;
    let mut lines = text.split("\r\n");
    let first = lines
        .next()
        .ok_or_else(|| MessagingError::protocol("missing NATS header version line"))?;
    let rest = first
        .strip_prefix("NATS/1.0")
        .ok_or_else(|| MessagingError::protocol("invalid NATS header prefix"))?
        .trim();
    let status = if rest.is_empty() {
        None
    } else {
        let code_str = rest.split_ascii_whitespace().next().unwrap_or("");
        let code = code_str
            .parse::<u16>()
            .map_err(|_| MessagingError::protocol("invalid NATS header status code"))?;
        Some(code)
    };
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if headers.len() >= MAX_HEADERS {
                return Err(MessagingError::limit("NATS header count exceeds maximum"));
            }
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    Ok((status, headers))
}

#[derive(Serialize)]
struct ConnectPacket<'a> {
    verbose: bool,
    pedantic: bool,
    tls_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pass: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    auth_token: Option<&'a str>,
    lang: &'static str,
    version: &'static str,
    protocol: u8,
    headers: bool,
    no_responders: bool,
}

fn random_hex_16() -> Result<String, MessagingError> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|_| MessagingError::io("OS CSPRNG unavailable"))?;
    let mut out = String::with_capacity(16);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    Ok(out)
}

enum WriterCmd {
    Frame(Vec<u8>),
    Flush(oneshot::Sender<Result<(), MessagingError>>),
    Close,
}

struct SubEntry {
    tx: mpsc::Sender<NatsMessage>,
    remaining: Option<u64>,
    is_inbox: bool,
    queued_bytes: Arc<AtomicUsize>,
    reason: Arc<StdMutex<Option<MessagingError>>>,
}

fn new_sub_reason() -> Arc<StdMutex<Option<MessagingError>>> {
    Arc::new(StdMutex::new(None))
}

fn set_sub_reason(reason: &Arc<StdMutex<Option<MessagingError>>>, err: MessagingError) {
    if let Ok(mut g) = reason.lock()
        && g.is_none()
    {
        *g = Some(err);
    }
}

/// Per-header-pair allocation overhead charged against byte caps: two
/// `String` allocations (header + value structs) plus container slack, on
/// top of the key/value byte lengths themselves.
const NATS_HEADER_PAIR_OVERHEAD: usize = 2 * std::mem::size_of::<String>() + 64;

fn msg_wire_size(msg: &NatsMessage) -> usize {
    msg.estimated_bytes()
}

impl NatsMessage {
    /// Estimated retained heap bytes for this message (payload, subject,
    /// reply subject, and headers including per-pair allocation overhead).
    /// Used by both subscription queue caps and JetStream `fetch()`
    /// aggregate caps so header-heavy batches stay accurately bounded.
    #[must_use]
    pub fn estimated_bytes(&self) -> usize {
        self.payload
            .len()
            .saturating_add(self.subject.len())
            .saturating_add(self.reply.as_ref().map_or(0, String::len))
            .saturating_add(self.headers.as_ref().map_or(0, |hs| {
                hs.iter()
                    .map(|(k, v)| {
                        NATS_HEADER_PAIR_OVERHEAD
                            .saturating_add(k.len())
                            .saturating_add(v.len())
                    })
                    .fold(0usize, usize::saturating_add)
            }))
    }
}

struct NatsShared {
    subs: StdMutex<HashMap<u64, SubEntry>>,
    inboxes: StdMutex<HashMap<String, oneshot::Sender<NatsMessage>>>,
    pending_pongs: StdMutex<VecDeque<oneshot::Sender<Result<(), MessagingError>>>>,
    inbox_prefix: Mutex<Option<String>>,
    next_sid: AtomicU64,
    next_req: AtomicU64,
    closed: AtomicBool,
    closing: AtomicBool,
    clean_closed: AtomicBool,
    max_payload: AtomicUsize,
    terminal_error: StdMutex<Option<MessagingError>>,
    last_error: StdMutex<Option<MessagingError>>,
    terminal_notify: Notify,
    request_timeout_ms: u64,
}

impl NatsShared {
    fn set_last_error(&self, err: &MessagingError) {
        if let Ok(mut g) = self.last_error.lock() {
            *g = Some(err.clone());
        }
    }

    fn fail_all(&self, err: &MessagingError) {
        self.closed.store(true, Ordering::Release);
        self.set_last_error(err);
        if let Ok(mut g) = self.terminal_error.lock()
            && g.is_none()
        {
            *g = Some(err.clone());
        }
        self.terminal_notify.notify_waiters();
        if let Ok(mut pongs) = self.pending_pongs.lock() {
            while let Some(tx) = pongs.pop_front() {
                let _ = tx.send(Err(err.clone()));
            }
        }
        if let Ok(mut inboxes) = self.inboxes.lock() {
            inboxes.clear();
        }
        if let Ok(mut subs) = self.subs.lock() {
            subs.clear();
        }
    }
}

/// Async NATS client supporting pub/sub, headers, request-reply, and JetStream.
#[derive(Clone)]
pub struct NatsClient {
    inner: Arc<NatsClientInner>,
}

struct NatsClientInner {
    shared: Arc<NatsShared>,
    writer_tx: mpsc::Sender<WriterCmd>,
    pong_notify: Arc<Notify>,
    tasks: Mutex<Option<(JoinHandle<()>, JoinHandle<()>)>>,
}

impl Drop for NatsClientInner {
    fn drop(&mut self) {
        self.shared
            .fail_all(&MessagingError::closed("NATS connection dropped"));
        self.pong_notify.notify_waiters();
        if let Ok(mut guard) = self.tasks.try_lock()
            && let Some((w, r)) = guard.take()
        {
            w.abort();
            r.abort();
        }
    }
}

impl NatsClient {
    /// Connects to NATS, negotiates optional TLS and `CONNECT`, and starts background I/O.
    pub async fn connect(config: NatsConfig) -> Result<Self, MessagingError> {
        config.validate()?;
        let deadline = Instant::now() + Duration::from_millis(config.connect_timeout_ms);
        let tcp = connect_tcp(&config.host, config.port, deadline).await?;
        let mut reader = BufReader::new(tcp);

        let info_line = tokio::time::timeout_at(deadline, read_nats_line(&mut reader))
            .await
            .map_err(|_| MessagingError::timeout("NATS INFO handshake timed out"))??;
        let info_json = info_line
            .strip_prefix("INFO ")
            .or_else(|| info_line.strip_prefix("INFO\t"))
            .ok_or_else(|| MessagingError::protocol("expected NATS INFO greeting"))?;
        let info_val: serde_json::Value = serde_json::from_str(info_json)
            .map_err(|_| MessagingError::protocol("invalid JSON in NATS INFO greeting"))?;
        let server_tls_required = info_val
            .get("tls_required")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let server_max_payload = info_val
            .get("max_payload")
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n > 0)
            .unwrap_or(MAX_FRAME_BYTES)
            .min(MAX_FRAME_BYTES);
        if server_tls_required && !config.tls {
            return Err(MessagingError::tls(
                "NATS server requires TLS; refusing plaintext connection",
            ));
        }

        // Preserve any buffered bytes after INFO before upgrading to TLS.
        let buffered = reader.buffer().to_vec();
        let tcp = reader.into_inner();
        let mut stream = if config.tls {
            upgrade_tls_with(tcp, &config.host, deadline, &config.tls_options).await?
        } else {
            TransportStream::Plain(tcp)
        };

        let packet = ConnectPacket {
            verbose: false,
            pedantic: false,
            tls_required: config.tls,
            name: config.name.as_deref(),
            user: config.user.as_deref(),
            pass: config.pass.as_deref().map(String::as_str),
            auth_token: config.token.as_deref().map(String::as_str),
            lang: "rust",
            version: "0.1.0",
            protocol: 1,
            headers: true,
            no_responders: true,
        };
        let cred_len = config.user.as_ref().map_or(0, String::len)
            + config.pass.as_ref().map_or(0, |v| v.len())
            + config.token.as_ref().map_or(0, |v| v.len())
            + config.name.as_ref().map_or(0, String::len);
        // Worst-case JSON escaping expands each byte by 6 (`\u00XX`); sizing
        // once means `to_writer` never realloc-copies credential bytes into
        // a freed (un-zeroized) buffer.
        let capacity = 512 + cred_len.saturating_mul(6);
        let mut connect_frame = Zeroizing::new(Vec::with_capacity(capacity));
        connect_frame.extend_from_slice(b"CONNECT ");
        serde_json::to_writer(&mut *connect_frame, &packet)
            .map_err(|_| MessagingError::config("failed to serialize NATS CONNECT"))?;
        connect_frame.extend_from_slice(b"\r\nPING\r\n");

        tokio::time::timeout_at(deadline, async {
            stream
                .write_all(&connect_frame)
                .await
                .map_err(|_| MessagingError::io("failed sending NATS CONNECT"))?;
            stream
                .flush()
                .await
                .map_err(|_| MessagingError::io("failed flushing NATS CONNECT"))?;
            Ok::<(), MessagingError>(())
        })
        .await
        .map_err(|_| MessagingError::timeout("NATS CONNECT write timed out"))??;

        let (read_half, mut write_half) = tokio::io::split(stream);
        // Feed any bytes already buffered after INFO back into the reader
        // (plain TCP only; on the TLS path they cannot be plaintext frames).
        // Dropping them could lose a pipelined PING/-ERR (NATS-15).
        let mut reader: BufReader<std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>> =
            if config.tls || buffered.is_empty() {
                BufReader::new(Box::pin(read_half))
            } else {
                use tokio::io::AsyncReadExt as _;
                BufReader::new(Box::pin(std::io::Cursor::new(buffered).chain(read_half)))
            };

        loop {
            let line = tokio::time::timeout_at(deadline, read_nats_line(&mut reader))
                .await
                .map_err(|_| MessagingError::timeout("NATS CONNECT ack timed out"))??;
            let trimmed = line.trim_end();
            if trimmed.eq_ignore_ascii_case("PONG") {
                break;
            } else if trimmed.eq_ignore_ascii_case("+OK")
                || trimmed.to_ascii_uppercase().starts_with("INFO ")
            {
                continue;
            } else if trimmed.eq_ignore_ascii_case("PING") {
                tokio::time::timeout_at(deadline, async {
                    write_half
                        .write_all(b"PONG\r\n")
                        .await
                        .map_err(|_| MessagingError::io("NATS PONG write failed"))?;
                    write_half
                        .flush()
                        .await
                        .map_err(|_| MessagingError::io("NATS PONG flush failed"))?;
                    Ok::<(), MessagingError>(())
                })
                .await
                .map_err(|_| MessagingError::timeout("NATS PONG write timed out"))??;
            } else if let Some(err_msg) = trimmed
                .strip_prefix("-ERR")
                .or_else(|| trimmed.strip_prefix("-err"))
            {
                return Err(sanitize_nats_err(err_msg));
            } else {
                return Err(MessagingError::protocol(
                    "unexpected NATS response during handshake",
                ));
            }
        }

        let shared = Arc::new(NatsShared {
            subs: StdMutex::new(HashMap::new()),
            inboxes: StdMutex::new(HashMap::new()),
            pending_pongs: StdMutex::new(VecDeque::new()),
            inbox_prefix: Mutex::new(None),
            next_sid: AtomicU64::new(1),
            next_req: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            clean_closed: AtomicBool::new(false),
            max_payload: AtomicUsize::new(server_max_payload),
            terminal_error: StdMutex::new(None),
            last_error: StdMutex::new(None),
            terminal_notify: Notify::new(),
            request_timeout_ms: config.request_timeout_ms,
        });
        let (writer_tx, mut writer_rx) = mpsc::channel::<WriterCmd>(512);
        let pong_notify = Arc::new(Notify::new());

        let shared_w = shared.clone();
        let notify_w = pong_notify.clone();
        let writer_task = tokio::spawn(async move {
            let mut batch: Vec<u8> = Vec::with_capacity(64 * 1024);
            loop {
                tokio::select! {
                    biased;
                    _ = notify_w.notified() => {
                        if write_half.write_all(b"PONG\r\n").await.is_err()
                            || write_half.flush().await.is_err()
                        {
                            shared_w.fail_all(&MessagingError::io("NATS socket write failed"));
                            break;
                        }
                    }
                    cmd = writer_rx.recv() => {
                        match cmd {
                            Some(WriterCmd::Frame(first)) => {
                                // Drain ready frames into one write (bounded
                                // batch) instead of one syscall per message.
                                batch.clear();
                                batch.extend_from_slice(&first);
                                let mut flush_acks: Vec<
                                    oneshot::Sender<Result<(), MessagingError>>,
                                > = Vec::new();
                                let mut close_after = false;
                                while batch.len() < 1024 * 1024 {
                                    match writer_rx.try_recv() {
                                        Ok(WriterCmd::Frame(bytes)) => {
                                            batch.extend_from_slice(&bytes);
                                        }
                                        Ok(WriterCmd::Flush(ack)) => {
                                            flush_acks.push(ack);
                                            break;
                                        }
                                        Ok(WriterCmd::Close) => {
                                            close_after = true;
                                            break;
                                        }
                                        Err(_) => break,
                                    }
                                }
                                if write_half.write_all(&batch).await.is_err()
                                    || write_half.flush().await.is_err()
                                {
                                    shared_w.fail_all(&MessagingError::io("NATS socket write failed"));
                                    break;
                                }
                                for ack in flush_acks {
                                    let rejected = if let Ok(mut pongs) =
                                        shared_w.pending_pongs.lock()
                                    {
                                        if pongs.len() >= 1024 {
                                            Some(ack)
                                        } else {
                                            pongs.push_back(ack);
                                            None
                                        }
                                    } else {
                                        Some(ack)
                                    };
                                    if let Some(ack) = rejected {
                                        let _ = ack.send(Err(MessagingError::limit(
                                            "too many pending NATS flushes",
                                        )));
                                        continue;
                                    }
                                    if write_half.write_all(b"PING\r\n").await.is_err()
                                        || write_half.flush().await.is_err()
                                    {
                                        shared_w.fail_all(&MessagingError::io("NATS PING write failed"));
                                        break;
                                    }
                                }
                                if close_after {
                                    let _ = write_half.shutdown().await;
                                    break;
                                }
                            }
                            Some(WriterCmd::Flush(ack)) => {
                                let reject_ack = if let Ok(mut pongs) = shared_w.pending_pongs.lock()
                                {
                                    if pongs.len() >= 1024 {
                                        Some(ack)
                                    } else {
                                        pongs.push_back(ack);
                                        None
                                    }
                                } else {
                                    Some(ack)
                                };
                                if let Some(ack) = reject_ack {
                                    let _ = ack.send(Err(MessagingError::limit(
                                        "too many pending NATS flushes",
                                    )));
                                    continue;
                                }
                                if write_half.write_all(b"PING\r\n").await.is_err()
                                    || write_half.flush().await.is_err()
                                {
                                    shared_w.fail_all(&MessagingError::io("NATS PING write failed"));
                                    break;
                                }
                            }
                            Some(WriterCmd::Close) | None => {
                                let _ = write_half.shutdown().await;
                                break;
                            }
                        }
                    }
                }
            }
        });

        let shared_r = shared.clone();
        let pong_r = pong_notify.clone();
        let reader_task = tokio::spawn(async move {
            let err = loop {
                let line = match read_nats_line(&mut reader).await {
                    Ok(l) => l,
                    Err(e) => break e,
                };
                if line.eq_ignore_ascii_case("PING") {
                    pong_r.notify_one();
                } else if line.eq_ignore_ascii_case("PONG") {
                    if let Ok(mut pongs) = shared_r.pending_pongs.lock()
                        && let Some(tx) = pongs.pop_front()
                    {
                        let _ = tx.send(Ok(()));
                    }
                } else if line.eq_ignore_ascii_case("+OK") || line.starts_with("INFO ") {
                    continue;
                } else if line
                    .as_bytes()
                    .get(..4)
                    .is_some_and(|b| b.eq_ignore_ascii_case(b"-ERR"))
                {
                    // Any asynchronous server rejection is fatal to the
                    // connection state and must not be silently discarded.
                    let e = sanitize_nats_err(line.get(4..).unwrap_or(""));
                    shared_r.set_last_error(&e);
                    break e;
                } else if let Some(rest) = line.strip_prefix("MSG ") {
                    let limit = shared_r.max_payload.load(Ordering::Acquire);
                    match read_msg_payload(&mut reader, rest, false, limit).await {
                        Ok((sid, msg)) => dispatch_message(&shared_r, sid, msg),
                        Err(e) => break e,
                    }
                } else if let Some(rest) = line.strip_prefix("HMSG ") {
                    let limit = shared_r.max_payload.load(Ordering::Acquire);
                    match read_msg_payload(&mut reader, rest, true, limit).await {
                        Ok((sid, msg)) => dispatch_message(&shared_r, sid, msg),
                        Err(e) => break e,
                    }
                } else {
                    break MessagingError::protocol("unknown NATS server frame");
                }
            };
            shared_r.fail_all(&err);
        });

        Ok(Self {
            inner: Arc::new(NatsClientInner {
                shared,
                writer_tx,
                pong_notify,
                tasks: Mutex::new(Some((writer_task, reader_task))),
            }),
        })
    }

    /// Publishes a message to `subject` with optional reply subject and headers.
    pub async fn publish(
        &self,
        subject: &str,
        payload: &[u8],
        reply: Option<&str>,
        headers: Option<&[(String, String)]>,
    ) -> Result<(), MessagingError> {
        if self.inner.shared.closed.load(Ordering::Acquire)
            || self.inner.shared.closing.load(Ordering::Acquire)
        {
            return Err(MessagingError::closed("NATS connection is closed"));
        }
        let limit = self.inner.shared.max_payload.load(Ordering::Acquire);
        let frame = encode_pub_frame(subject, reply, headers, payload, limit)?;
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.request_timeout_ms);
        tokio::time::timeout_at(deadline, self.inner.writer_tx.send(WriterCmd::Frame(frame)))
            .await
            .map_err(|_| MessagingError::timeout("NATS publish timed out"))?
            .map_err(|_| MessagingError::closed("NATS connection is closed"))
    }

    /// Flushes pending outgoing frames using a `PING`/`PONG` round-trip.
    pub async fn flush(&self) -> Result<(), MessagingError> {
        if self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("NATS connection is closed"));
        }
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.request_timeout_ms);
        let (tx, rx) = oneshot::channel();
        tokio::time::timeout_at(deadline, self.inner.writer_tx.send(WriterCmd::Flush(tx)))
            .await
            .map_err(|_| MessagingError::timeout("NATS flush timed out"))?
            .map_err(|_| MessagingError::closed("NATS connection is closed"))?;
        tokio::time::timeout_at(deadline, rx)
            .await
            .map_err(|_| MessagingError::timeout("NATS flush timed out"))?
            .map_err(|_| MessagingError::closed("NATS connection closed during flush"))?
    }

    /// Subscribes to `subject` (with optional queue group and auto-unsub max).
    pub fn subscribe(
        &self,
        subject: &str,
        opts: NatsSubscribeOptions,
    ) -> Result<NatsSubscription, MessagingError> {
        if self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("NATS connection is closed"));
        }
        validate_subject(subject)?;
        if let Some(ref q) = opts.queue {
            validate_token_str(q, 4096, "NATS queue group is invalid")?;
        }
        if let Some(max) = opts.max
            && max == 0
        {
            return Err(MessagingError::config(
                "NATS subscription max must be a positive integer",
            ));
        }

        let sid = self.inner.shared.next_sid.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(MAX_PENDING_PER_SUB);
        let sub_queued_bytes = Arc::new(AtomicUsize::new(0));
        let sub_reason = new_sub_reason();
        {
            let mut subs = self
                .inner
                .shared
                .subs
                .lock()
                .map_err(|_| MessagingError::closed("NATS state lock poisoned"))?;
            subs.insert(
                sid,
                SubEntry {
                    tx,
                    remaining: opts.max,
                    is_inbox: false,
                    queued_bytes: sub_queued_bytes.clone(),
                    reason: sub_reason.clone(),
                },
            );
        }

        let mut frame = match opts.queue {
            Some(ref q) => format!("SUB {subject} {q} {sid}\r\n").into_bytes(),
            None => format!("SUB {subject} {sid}\r\n").into_bytes(),
        };
        if let Some(max) = opts.max {
            frame.extend_from_slice(format!("UNSUB {sid} {max}\r\n").as_bytes());
        }
        match self.inner.writer_tx.try_send(WriterCmd::Frame(frame)) {
            Ok(()) => {}
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                if let Ok(mut subs) = self.inner.shared.subs.lock() {
                    subs.remove(&sid);
                }
                return Err(MessagingError::limit(
                    "NATS writer queue is busy; retry subscribe",
                ));
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                if let Ok(mut subs) = self.inner.shared.subs.lock() {
                    subs.remove(&sid);
                }
                return Err(MessagingError::closed("NATS connection is closed"));
            }
        }

        Ok(NatsSubscription {
            sid,
            rx: Mutex::new(rx),
            inner: Arc::downgrade(&self.inner),
            unsubscribed: AtomicBool::new(false),
            queued_bytes: sub_queued_bytes,
            reason: sub_reason,
        })
    }

    /// Sends a request to `subject` and waits for the first inbox reply.
    pub async fn request(
        &self,
        subject: &str,
        payload: &[u8],
        headers: Option<&[(String, String)]>,
        timeout_ms: Option<u64>,
    ) -> Result<NatsMessage, MessagingError> {
        if self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("NATS connection is closed"));
        }
        let timeout = timeout_ms.unwrap_or(self.inner.shared.request_timeout_ms);
        if timeout == 0 || timeout > MAX_TIMEOUT_MS {
            return Err(MessagingError::config(
                "request timeoutMs must be between 1 and 300000",
            ));
        }
        let deadline = Instant::now() + Duration::from_millis(timeout);
        let prefix = self.ensure_request_inbox(deadline).await?;
        let req_id = self.inner.shared.next_req.fetch_add(1, Ordering::Relaxed);
        let reply_subject = format!("{prefix}.{req_id}");

        let req_key = req_id.to_string();
        struct InboxGuard {
            shared: Arc<NatsShared>,
            key: String,
            active: bool,
        }
        impl Drop for InboxGuard {
            fn drop(&mut self) {
                if self.active
                    && let Ok(mut inboxes) = self.shared.inboxes.lock()
                {
                    inboxes.remove(&self.key);
                }
            }
        }
        let (tx, rx) = oneshot::channel();
        {
            let mut inboxes = self
                .inner
                .shared
                .inboxes
                .lock()
                .map_err(|_| MessagingError::closed("NATS state lock poisoned"))?;
            inboxes.insert(req_key.clone(), tx);
        }
        let mut inbox_guard = InboxGuard {
            shared: self.inner.shared.clone(),
            key: req_key,
            active: true,
        };

        tokio::time::timeout_at(
            deadline,
            self.publish(subject, payload, Some(&reply_subject), headers),
        )
        .await
        .map_err(|_| MessagingError::timeout("NATS request timed out"))??;

        let res = tokio::time::timeout_at(deadline, rx).await;
        inbox_guard.active = false;
        if let Ok(mut inboxes) = self.inner.shared.inboxes.lock() {
            inboxes.remove(&inbox_guard.key);
        }
        match res {
            Ok(Ok(msg)) => {
                if msg.status == Some(503) {
                    return Err(MessagingError::not_found(
                        "NATS request failed: no responders",
                    ));
                }
                Ok(msg)
            }
            Ok(Err(_)) => Err(MessagingError::closed(
                "NATS connection closed while awaiting reply",
            )),
            Err(_) => {
                if let Ok(mut inboxes) = self.inner.shared.inboxes.lock() {
                    inboxes.remove(&req_id.to_string());
                }
                Err(MessagingError::timeout("NATS request timed out"))
            }
        }
    }

    async fn ensure_request_inbox(&self, deadline: Instant) -> Result<String, MessagingError> {
        // The caller's deadline bounds mutex acquisition as well as the
        // SUB enqueue below; no phase gets a fresh timeout.
        let mut guard = tokio::time::timeout_at(deadline, self.inner.shared.inbox_prefix.lock())
            .await
            .map_err(|_| MessagingError::timeout("NATS request timed out"))?;
        if let Some(ref existing) = *guard {
            return Ok(existing.clone());
        }
        let prefix = format!("_INBOX.{}", random_hex_16()?);
        let wildcard = format!("{prefix}.*");
        let sid = self.inner.shared.next_sid.fetch_add(1, Ordering::Relaxed);
        let (dummy_tx, _dummy_rx) = mpsc::channel(1);
        {
            let mut subs = self
                .inner
                .shared
                .subs
                .lock()
                .map_err(|_| MessagingError::closed("NATS state lock poisoned"))?;
            subs.insert(
                sid,
                SubEntry {
                    tx: dummy_tx,
                    remaining: None,
                    is_inbox: true,
                    queued_bytes: Arc::new(AtomicUsize::new(0)),
                    reason: new_sub_reason(),
                },
            );
        }
        let frame = format!("SUB {wildcard} {sid}\r\n").into_bytes();
        // RAII cleanup: if this future is dropped/cancelled during the
        // enqueue await, the local inbox registration is removed. Disarmed
        // only after the SUB frame has been enqueued successfully.
        struct InboxSubGuard {
            shared: Arc<NatsShared>,
            sid: u64,
            armed: bool,
        }
        impl Drop for InboxSubGuard {
            fn drop(&mut self) {
                if self.armed
                    && let Ok(mut subs) = self.shared.subs.lock()
                {
                    subs.remove(&self.sid);
                }
            }
        }
        let mut inbox_guard = InboxSubGuard {
            shared: self.inner.shared.clone(),
            sid,
            armed: true,
        };
        match tokio::time::timeout_at(deadline, self.inner.writer_tx.send(WriterCmd::Frame(frame)))
            .await
        {
            // Elapsed deadline: a timeout, not a closed connection.
            Err(_) => {
                return Err(MessagingError::timeout("NATS request timed out"));
            }
            // Writer channel closed before enqueue.
            Ok(Err(_)) => {
                return Err(MessagingError::closed("NATS connection is closed"));
            }
            Ok(Ok(())) => {}
        }
        inbox_guard.armed = false;
        *guard = Some(prefix.clone());
        Ok(prefix)
    }

    /// Returns a JetStream (`$JS.API.*`) client sharing this connection.
    #[must_use]
    pub fn jetstream(&self) -> JetStreamClient {
        JetStreamClient {
            client: self.clone(),
        }
    }

    /// Closes the NATS connection after draining queued frames.
    ///
    /// New publishes are refused once closing begins; already-queued
    /// frames are flushed (bounded) before the writer is stopped, so a
    /// `publish(); close()` sequence does not silently lose accepted
    /// messages. Falls back to aborting the tasks after the drain budget.
    pub async fn close(&self) -> Result<(), MessagingError> {
        if self.inner.shared.closing.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let drain_err = match tokio::time::timeout(Duration::from_secs(5), self.flush()).await {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e),
            Err(_) => Some(MessagingError::timeout(
                "NATS close drain timed out; accepted publishes may not have flushed",
            )),
        };
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            self.inner.writer_tx.send(WriterCmd::Close),
        )
        .await;
        self.inner.pong_notify.notify_waiters();
        if let Some(ref e) = drain_err {
            // Preserve abnormal termination: wait_closed()/last_error()
            // surface the drain failure instead of a clean close.
            self.inner.shared.fail_all(e);
        } else {
            self.inner
                .shared
                .clean_closed
                .store(true, Ordering::Release);
            self.inner
                .shared
                .fail_all(&MessagingError::closed("NATS connection closed"));
        }
        if let Some((w, r)) = self.inner.tasks.lock().await.take() {
            let w_abort = w.abort_handle();
            let r_abort = r.abort_handle();
            if tokio::time::timeout(Duration::from_secs(2), w)
                .await
                .is_err()
            {
                w_abort.abort();
            }
            r_abort.abort();
            let _ = r.await;
        }
        match drain_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Returns whether the connection has terminated (cleanly or not).
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.inner.shared.closed.load(Ordering::Acquire)
    }

    /// Returns the most recent asynchronous server/terminal error, if any.
    #[must_use]
    pub fn last_error(&self) -> Option<MessagingError> {
        if self.inner.shared.clean_closed.load(Ordering::Acquire) {
            return None;
        }
        if let Ok(g) = self.inner.shared.last_error.lock()
            && let Some(ref e) = *g
        {
            return Some(e.clone());
        }
        if let Ok(g) = self.inner.shared.terminal_error.lock()
            && let Some(ref e) = *g
        {
            return Some(e.clone());
        }
        None
    }

    /// Waits for connection termination. Resolves on a clean `close()`,
    /// rejects with the terminal error on abnormal loss.
    pub async fn wait_closed(&self) -> Result<(), MessagingError> {
        loop {
            if self.inner.shared.clean_closed.load(Ordering::Acquire) {
                return Ok(());
            }
            if let Ok(g) = self.inner.shared.terminal_error.lock()
                && let Some(ref e) = *g
            {
                return if self.inner.shared.clean_closed.load(Ordering::Acquire) {
                    Ok(())
                } else {
                    Err(e.clone())
                };
            }
            let notified = self.inner.shared.terminal_notify.notified();
            tokio::pin!(notified);
            if notified.as_mut().enable() {
                continue;
            }
            let _ = tokio::time::timeout(Duration::from_secs(1), &mut notified).await;
        }
    }
}

async fn read_msg_payload<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    args_str: &str,
    has_headers: bool,
    server_max_payload: usize,
) -> Result<(u64, NatsMessage), MessagingError> {
    let parts: Vec<&str> = args_str.split_ascii_whitespace().collect();
    let (subject, sid, reply, hdr_len, total_len) = if has_headers {
        match parts.as_slice() {
            [subj, sid, hdr, total] => (
                (*subj).to_owned(),
                sid.parse::<u64>()
                    .map_err(|_| MessagingError::protocol("invalid NATS sid"))?,
                None,
                hdr.parse::<usize>()
                    .map_err(|_| MessagingError::protocol("invalid NATS header length"))?,
                total
                    .parse::<usize>()
                    .map_err(|_| MessagingError::protocol("invalid NATS total length"))?,
            ),
            [subj, sid, rep, hdr, total] => (
                (*subj).to_owned(),
                sid.parse::<u64>()
                    .map_err(|_| MessagingError::protocol("invalid NATS sid"))?,
                Some((*rep).to_owned()),
                hdr.parse::<usize>()
                    .map_err(|_| MessagingError::protocol("invalid NATS header length"))?,
                total
                    .parse::<usize>()
                    .map_err(|_| MessagingError::protocol("invalid NATS total length"))?,
            ),
            _ => return Err(MessagingError::protocol("malformed NATS HMSG header")),
        }
    } else {
        match parts.as_slice() {
            [subj, sid, len] => (
                (*subj).to_owned(),
                sid.parse::<u64>()
                    .map_err(|_| MessagingError::protocol("invalid NATS sid"))?,
                None,
                0usize,
                len.parse::<usize>()
                    .map_err(|_| MessagingError::protocol("invalid NATS payload length"))?,
            ),
            [subj, sid, rep, len] => (
                (*subj).to_owned(),
                sid.parse::<u64>()
                    .map_err(|_| MessagingError::protocol("invalid NATS sid"))?,
                Some((*rep).to_owned()),
                0usize,
                len.parse::<usize>()
                    .map_err(|_| MessagingError::protocol("invalid NATS payload length"))?,
            ),
            _ => return Err(MessagingError::protocol("malformed NATS MSG header")),
        }
    };

    if has_headers && hdr_len > MAX_HEADER_BYTES {
        return Err(MessagingError::limit(
            "NATS header block exceeds maximum size",
        ));
    }
    let bound = server_max_payload.clamp(1, MAX_FRAME_BYTES);
    if total_len > MAX_FRAME_BYTES || total_len > bound || hdr_len > total_len {
        return Err(MessagingError::limit(
            "NATS message exceeds server max_payload limit",
        ));
    }

    let mut data = Vec::new();
    data.try_reserve_exact(total_len)
        .map_err(|_| MessagingError::limit("NATS payload allocation failed"))?;
    data.resize(total_len, 0);
    reader
        .read_exact(&mut data)
        .await
        .map_err(|_| MessagingError::io("failed reading NATS message payload"))?;
    let mut crlf = [0u8; 2];
    reader
        .read_exact(&mut crlf)
        .await
        .map_err(|_| MessagingError::io("failed reading NATS message terminator"))?;
    if crlf != *b"\r\n" {
        return Err(MessagingError::protocol(
            "malformed NATS payload terminator",
        ));
    }

    let (status, headers, payload) = if has_headers {
        let (st, hdrs) = parse_hmsg_headers(&data[..hdr_len])?;
        let mut rest = data;
        let payload = rest.split_off(hdr_len);
        (st, Some(hdrs), payload)
    } else {
        (None, None, data)
    };

    Ok((
        sid,
        NatsMessage {
            subject,
            reply,
            payload,
            headers,
            status,
        },
    ))
}

fn dispatch_message(shared: &NatsShared, sid: u64, msg: NatsMessage) {
    let is_inbox = {
        let mut subs = match shared.subs.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let Some(entry) = subs.get_mut(&sid) else {
            return;
        };
        if entry.is_inbox {
            true
        } else {
            let size = msg_wire_size(&msg);
            let cur = entry.queued_bytes.load(Ordering::Acquire);
            if cur + size > MAX_SUB_QUEUE_BYTES {
                set_sub_reason(
                    &entry.reason.clone(),
                    MessagingError::limit("NATS subscription slow consumer: byte budget exceeded"),
                );
                subs.remove(&sid);
                return;
            }
            // Charge BEFORE send; roll back on failure.
            entry.queued_bytes.fetch_add(size, Ordering::AcqRel);
            match entry.tx.try_send(msg) {
                Ok(()) => {
                    if let Some(ref mut rem) = entry.remaining {
                        *rem = rem.saturating_sub(1);
                        if *rem == 0 {
                            subs.remove(&sid);
                        }
                    }
                }
                Err(_) => {
                    entry.queued_bytes.fetch_sub(size, Ordering::AcqRel);
                    // Count-based overflow: record the reason so next()
                    // surfaces VAEL_NATS_LIMIT instead of dropping silently.
                    // `remaining` is not decremented for a dropped message.
                    set_sub_reason(
                        &entry.reason.clone(),
                        MessagingError::limit("NATS subscription slow consumer: queue full"),
                    );
                    subs.remove(&sid);
                }
            }
            return;
        }
    };

    if is_inbox
        && let Some(req_id) = msg.subject.rsplit('.').next()
        && let Ok(mut inboxes) = shared.inboxes.lock()
        && let Some(tx) = inboxes.remove(req_id)
    {
        let _ = tx.send(msg);
    }
}

/// Active NATS subscription handle.
///
/// Holds only a [`std::sync::Weak`] reference to the client inner state:
/// dropping the last [`NatsClient`] always tears the connection down,
/// even while subscriptions are alive (NATS-08).
pub struct NatsSubscription {
    sid: u64,
    rx: Mutex<mpsc::Receiver<NatsMessage>>,
    inner: std::sync::Weak<NatsClientInner>,
    unsubscribed: AtomicBool,
    queued_bytes: Arc<AtomicUsize>,
    reason: Arc<StdMutex<Option<MessagingError>>>,
}

impl NatsSubscription {
    /// Awaits the next message.
    ///
    /// `Ok(None)` means a clean end (unsubscribe / `max` exhausted / clean
    /// connection close). Abnormal termination — connection loss, protocol
    /// failure, or slow-consumer overflow — returns `Err` carrying the
    /// terminal/limit reason instead of masquerading as end-of-stream.
    pub async fn next(&self) -> Result<Option<NatsMessage>, MessagingError> {
        let msg = {
            let mut rx = self.rx.lock().await;
            rx.recv().await
        };
        match msg {
            Some(m) => {
                let size = msg_wire_size(&m).min(self.queued_bytes.load(Ordering::Acquire));
                self.queued_bytes.fetch_sub(size, Ordering::AcqRel);
                Ok(Some(m))
            }
            None => {
                if self.unsubscribed.load(Ordering::Acquire) {
                    return Ok(None);
                }
                if let Ok(g) = self.reason.lock()
                    && let Some(ref e) = *g
                {
                    return Err(e.clone());
                }
                if let Some(inner) = self.inner.upgrade()
                    && !inner.shared.clean_closed.load(Ordering::Acquire)
                    && let Ok(g) = inner.shared.terminal_error.lock()
                    && let Some(ref e) = *g
                {
                    return Err(e.clone());
                }
                Ok(None)
            }
        }
    }

    /// Number of messages dropped for this subscription due to overflow.
    #[must_use]
    pub fn dropped_reason(&self) -> Option<MessagingError> {
        self.reason.lock().ok().and_then(|g| g.clone())
    }

    /// Unsubscribes this subscription (`UNSUB <sid>`) and closes its receiver.
    pub async fn unsubscribe(&self) -> Result<(), MessagingError> {
        if self.unsubscribed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let Some(inner) = self.inner.upgrade() else {
            return Ok(());
        };
        if let Ok(mut subs) = inner.shared.subs.lock() {
            subs.remove(&self.sid);
        }
        if !inner.shared.closed.load(Ordering::Acquire) {
            let frame = format!("UNSUB {}\r\n", self.sid).into_bytes();
            let deadline = Instant::now() + Duration::from_millis(inner.shared.request_timeout_ms);
            let _ =
                tokio::time::timeout_at(deadline, inner.writer_tx.send(WriterCmd::Frame(frame)))
                    .await;
        }
        Ok(())
    }
}

impl Drop for NatsSubscription {
    fn drop(&mut self) {
        if !self.unsubscribed.swap(true, Ordering::AcqRel)
            && let Some(inner) = self.inner.upgrade()
        {
            if let Ok(mut subs) = inner.shared.subs.lock() {
                subs.remove(&self.sid);
            }
            if !inner.shared.closed.load(Ordering::Acquire) {
                let frame = format!("UNSUB {}\r\n", self.sid).into_bytes();
                match inner.writer_tx.try_send(WriterCmd::Frame(frame.clone())) {
                    Ok(()) => {}
                    Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                        // Best-effort delivery of the UNSUB frame without
                        // losing it to a transiently full writer queue.
                        if let Ok(handle) = tokio::runtime::Handle::try_current() {
                            let tx = inner.writer_tx.clone();
                            handle.spawn(async move {
                                // Bounded cleanup: a stalled writer must
                                // never hang this fallback indefinitely.
                                let _ = tokio::time::timeout(
                                    Duration::from_millis(250),
                                    tx.send(WriterCmd::Frame(frame)),
                                )
                                .await;
                            });
                        }
                    }
                    Err(_) => {}
                }
            }
        }
    }
}

/// JetStream (`$JS.API.*`) client wrapper over [`NatsClient`].
#[derive(Clone)]
pub struct JetStreamClient {
    client: NatsClient,
}

#[derive(Deserialize)]
struct JsApiError {
    code: Option<u16>,
}

fn check_js_error(payload: &[u8]) -> Result<serde_json::Value, MessagingError> {
    let val: serde_json::Value = serde_json::from_slice(payload)
        .map_err(|_| MessagingError::protocol("invalid JSON in JetStream API response"))?;
    let err_code = val
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(serde_json::Value::as_u64)
        .map(|n| n.min(u64::from(u16::MAX)) as u16);
    let has_error = val.get("error").is_some_and(|e| !e.is_null());
    if has_error {
        let err = JsApiError { code: err_code };
        if err.code == Some(404) {
            return Err(MessagingError::not_found(
                "JetStream resource not found (404)",
            ));
        }
        return Err(MessagingError::server_sanitized(format!(
            "JetStream API rejected request (code={})",
            err.code.unwrap_or(500)
        )));
    }
    Ok(val)
}

impl JetStreamClient {
    /// Publishes a JetStream message and parses the returned [`JetStreamPubAck`].
    pub async fn publish(
        &self,
        subject: &str,
        payload: &[u8],
        msg_id: Option<&str>,
        timeout_ms: Option<u64>,
    ) -> Result<JetStreamPubAck, MessagingError> {
        let hdrs = msg_id.map(|id| vec![("Nats-Msg-Id".to_owned(), id.to_owned())]);
        let msg = self
            .client
            .request(subject, payload, hdrs.as_deref(), timeout_ms)
            .await?;
        let val = check_js_error(&msg.payload)?;
        serde_json::from_value(val)
            .map_err(|_| MessagingError::protocol("invalid JetStream PubAck response"))
    }

    /// Queries `$JS.API.STREAM.INFO.<stream>`.
    pub async fn stream_info(&self, stream: &str) -> Result<serde_json::Value, MessagingError> {
        validate_entity_name(stream)?;
        let subj = format!("$JS.API.STREAM.INFO.{stream}");
        let msg = self.client.request(&subj, b"", None, None).await?;
        check_js_error(&msg.payload)
    }

    /// Creates a stream via `$JS.API.STREAM.CREATE.<name>`.
    pub async fn create_stream(
        &self,
        config: serde_json::Value,
    ) -> Result<serde_json::Value, MessagingError> {
        let name = config
            .get("name")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| MessagingError::config("JetStream stream config requires name"))?;
        validate_entity_name(name)?;
        let subj = format!("$JS.API.STREAM.CREATE.{name}");
        let body = serde_json::to_vec(&config)
            .map_err(|_| MessagingError::config("invalid JetStream stream config JSON"))?;
        let msg = self.client.request(&subj, &body, None, None).await?;
        check_js_error(&msg.payload)
    }

    /// Deletes a stream via `$JS.API.STREAM.DELETE.<stream>`.
    pub async fn delete_stream(&self, stream: &str) -> Result<serde_json::Value, MessagingError> {
        validate_entity_name(stream)?;
        let subj = format!("$JS.API.STREAM.DELETE.{stream}");
        let msg = self.client.request(&subj, b"", None, None).await?;
        check_js_error(&msg.payload)
    }

    /// Creates a consumer via `$JS.API.CONSUMER.CREATE.<stream>[.<name>]`.
    pub async fn create_consumer(
        &self,
        stream: &str,
        config: serde_json::Value,
    ) -> Result<serde_json::Value, MessagingError> {
        validate_entity_name(stream)?;
        let name_opt = config
            .get("durable_name")
            .and_then(serde_json::Value::as_str)
            .or_else(|| config.get("name").and_then(serde_json::Value::as_str));
        let subj = match name_opt {
            Some(c) => {
                validate_entity_name(c)?;
                format!("$JS.API.CONSUMER.CREATE.{stream}.{c}")
            }
            None => format!("$JS.API.CONSUMER.CREATE.{stream}"),
        };
        let body = serde_json::to_vec(&config)
            .map_err(|_| MessagingError::config("invalid JetStream consumer config JSON"))?;
        let msg = self.client.request(&subj, &body, None, None).await?;
        check_js_error(&msg.payload)
    }

    /// Fetches up to `max_messages` from a pull consumer via `$JS.API.CONSUMER.MSG.NEXT`.
    ///
    /// Status frames are never returned as messages: `404` (consumer or
    /// stream missing) and `503` (no responders) are `VAEL_NATS_NOT_FOUND`,
    /// `408` is a clean empty/partial batch, other statuses are protocol
    /// errors, and a client-side stall with no messages is a timeout.
    pub async fn fetch(
        &self,
        stream: &str,
        consumer: &str,
        max_messages: usize,
        expires_ms: u64,
    ) -> Result<Vec<NatsMessage>, MessagingError> {
        validate_entity_name(stream)?;
        validate_entity_name(consumer)?;
        if max_messages == 0 || max_messages > 10_000 {
            return Err(MessagingError::config(
                "JetStream fetch maxMessages must be between 1 and 10000",
            ));
        }
        if expires_ms == 0 || expires_ms > MAX_TIMEOUT_MS {
            return Err(MessagingError::config(
                "JetStream fetch expiresMs must be between 1 and 300000",
            ));
        }
        let inbox = format!("_INBOX.jsfetch.{}", random_hex_16()?);
        let sub = self.client.subscribe(
            &inbox,
            NatsSubscribeOptions {
                queue: None,
                max: Some(max_messages as u64),
            },
        )?;
        let subj = format!("$JS.API.CONSUMER.MSG.NEXT.{stream}.{consumer}");
        let expires_ns = u128::from(expires_ms) * 1_000_000;
        let body = format!("{{\"batch\":{max_messages},\"expires\":{expires_ns}}}");
        let publish_res = self
            .client
            .publish(&subj, body.as_bytes(), Some(&inbox), None)
            .await;
        if let Err(e) = publish_res {
            let _ = sub.unsubscribe().await;
            return Err(e);
        }

        let deadline = Instant::now() + Duration::from_millis(expires_ms.saturating_add(500));
        let mut results = Vec::with_capacity(max_messages.min(128));
        let mut total_bytes: usize = 0;
        let mut outcome: Result<(), MessagingError> = Ok(());
        while results.len() < max_messages {
            match tokio::time::timeout_at(deadline, sub.next()).await {
                Ok(Ok(Some(msg))) => match msg.status {
                    Some(404) => {
                        outcome = Err(MessagingError::not_found(
                            "JetStream consumer or stream not found (404)",
                        ));
                        break;
                    }
                    Some(408) => break,
                    Some(503) => {
                        outcome = Err(MessagingError::not_found(
                            "JetStream request failed: no responders (503)",
                        ));
                        break;
                    }
                    Some(code) => {
                        outcome = Err(MessagingError::server_sanitized(format!(
                            "JetStream pull returned unexpected status ({code})"
                        )));
                        break;
                    }
                    None => {
                        let size = msg_wire_size(&msg);
                        if total_bytes + size > MAX_SUB_QUEUE_BYTES {
                            outcome = Err(MessagingError::limit(
                                "JetStream fetch aggregate bytes exceed limit",
                            ));
                            break;
                        }
                        total_bytes += size;
                        results.push(msg);
                    }
                },
                Ok(Ok(None)) => break,
                Ok(Err(e)) => {
                    outcome = Err(e);
                    break;
                }
                Err(_) => {
                    if results.is_empty() {
                        outcome = Err(MessagingError::timeout(
                            "JetStream fetch timed out with no messages",
                        ));
                    }
                    break;
                }
            }
        }
        let _ = sub.unsubscribe().await;
        outcome.map(|()| results)
    }

    /// Deletes a consumer via `$JS.API.CONSUMER.DELETE.<stream>.<consumer>`.
    pub async fn delete_consumer(
        &self,
        stream: &str,
        consumer: &str,
    ) -> Result<serde_json::Value, MessagingError> {
        validate_entity_name(stream)?;
        validate_entity_name(consumer)?;
        let subj = format!("$JS.API.CONSUMER.DELETE.{stream}.{consumer}");
        let msg = self.client.request(&subj, b"", None, None).await?;
        check_js_error(&msg.payload)
    }

    /// Fetches one message by sequence via `$JS.API.STREAM.MSG.GET.<stream>`.
    pub async fn get_msg(
        &self,
        stream: &str,
        seq: u64,
    ) -> Result<serde_json::Value, MessagingError> {
        validate_entity_name(stream)?;
        let subj = format!("$JS.API.STREAM.MSG.GET.{stream}");
        let body = format!("{{\"seq\":{seq}}}");
        let msg = self
            .client
            .request(&subj, body.as_bytes(), None, None)
            .await?;
        check_js_error(&msg.payload)
    }
}
