//! Pure-Rust async NATS wire protocol client and JetStream (`$JS.API.*`) client.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, Notify, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use zeroize::Zeroizing;

use crate::error::MessagingError;
use crate::tls::{MAX_FRAME_BYTES, TransportStream, connect_tcp, upgrade_tls, validate_host};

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
        for field in [
            self.user.as_deref(),
            self.pass.as_deref().map(String::as_str),
            self.token.as_deref().map(String::as_str),
            self.name.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if field.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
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
) -> Result<Vec<u8>, MessagingError> {
    validate_subject(subject)?;
    if let Some(r) = reply {
        validate_subject(r)?;
    }
    if payload.len() > MAX_FRAME_BYTES {
        return Err(MessagingError::limit(
            "NATS payload exceeds 16 MiB frame limit",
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
        if total > MAX_FRAME_BYTES {
            return Err(MessagingError::limit(
                "NATS message exceeds 16 MiB frame limit",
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
}

struct NatsShared {
    subs: StdMutex<HashMap<u64, SubEntry>>,
    inboxes: StdMutex<HashMap<String, oneshot::Sender<NatsMessage>>>,
    pending_pongs: StdMutex<VecDeque<oneshot::Sender<Result<(), MessagingError>>>>,
    inbox_prefix: Mutex<Option<String>>,
    next_sid: AtomicU64,
    next_req: AtomicU64,
    closed: AtomicBool,
    request_timeout_ms: u64,
}

impl NatsShared {
    fn fail_all(&self, err: &MessagingError) {
        self.closed.store(true, Ordering::Release);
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
        if server_tls_required && !config.tls {
            return Err(MessagingError::tls(
                "NATS server requires TLS; refusing plaintext connection",
            ));
        }

        // Preserve any buffered bytes after INFO before upgrading to TLS.
        let buffered = reader.buffer().to_vec();
        let tcp = reader.into_inner();
        let mut stream = if config.tls {
            upgrade_tls(tcp, &config.host, deadline).await?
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
        let connect_json = Zeroizing::new(
            serde_json::to_string(&packet)
                .map_err(|_| MessagingError::config("failed to serialize NATS CONNECT"))?,
        );
        let mut connect_frame = Zeroizing::new(Vec::with_capacity(connect_json.len() + 18));
        connect_frame.extend_from_slice(b"CONNECT ");
        connect_frame.extend_from_slice(connect_json.as_bytes());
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
        let mut reader = BufReader::new(read_half);
        // Note: if `buffered` was non-empty on plain TCP (pipelined data after INFO),
        // it would only happen on plain TCP; normal NATS servers wait for CONNECT.
        let _ = buffered;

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
                write_half
                    .write_all(b"PONG\r\n")
                    .await
                    .map_err(|_| MessagingError::io("NATS PONG write failed"))?;
                write_half
                    .flush()
                    .await
                    .map_err(|_| MessagingError::io("NATS PONG flush failed"))?;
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
            request_timeout_ms: config.request_timeout_ms,
        });
        let (writer_tx, mut writer_rx) = mpsc::channel::<WriterCmd>(512);
        let pong_notify = Arc::new(Notify::new());

        let shared_w = shared.clone();
        let notify_w = pong_notify.clone();
        let writer_task = tokio::spawn(async move {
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
                            Some(WriterCmd::Frame(bytes)) => {
                                if write_half.write_all(&bytes).await.is_err()
                                    || write_half.flush().await.is_err()
                                {
                                    shared_w.fail_all(&MessagingError::io("NATS socket write failed"));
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
                } else if let Some(err_msg) = line.strip_prefix("-ERR") {
                    let e = sanitize_nats_err(err_msg);
                    if matches!(
                        e.kind(),
                        crate::error::MessagingErrorKind::Auth
                            | crate::error::MessagingErrorKind::Closed
                    ) {
                        break e;
                    }
                } else if let Some(rest) = line.strip_prefix("MSG ") {
                    match read_msg_payload(&mut reader, rest, false).await {
                        Ok((sid, msg)) => dispatch_message(&shared_r, sid, msg),
                        Err(e) => break e,
                    }
                } else if let Some(rest) = line.strip_prefix("HMSG ") {
                    match read_msg_payload(&mut reader, rest, true).await {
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
        if self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("NATS connection is closed"));
        }
        let frame = encode_pub_frame(subject, reply, headers, payload)?;
        self.inner
            .writer_tx
            .send(WriterCmd::Frame(frame))
            .await
            .map_err(|_| MessagingError::closed("NATS connection is closed"))
    }

    /// Flushes pending outgoing frames using a `PING`/`PONG` round-trip.
    pub async fn flush(&self) -> Result<(), MessagingError> {
        if self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("NATS connection is closed"));
        }
        let (tx, rx) = oneshot::channel();
        self.inner
            .writer_tx
            .send(WriterCmd::Flush(tx))
            .await
            .map_err(|_| MessagingError::closed("NATS connection is closed"))?;
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.request_timeout_ms);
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
        if self
            .inner
            .writer_tx
            .try_send(WriterCmd::Frame(frame))
            .is_err()
        {
            if let Ok(mut subs) = self.inner.shared.subs.lock() {
                subs.remove(&sid);
            }
            return Err(MessagingError::closed("NATS connection is closed or busy"));
        }

        Ok(NatsSubscription {
            sid,
            rx: Mutex::new(rx),
            inner: self.inner.clone(),
            unsubscribed: AtomicBool::new(false),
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
        let prefix = self.ensure_inbox_prefix().await?;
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

        self.publish(subject, payload, Some(&reply_subject), headers)
            .await?;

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

    async fn ensure_inbox_prefix(&self) -> Result<String, MessagingError> {
        let mut guard = self.inner.shared.inbox_prefix.lock().await;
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
                },
            );
        }
        let frame = format!("SUB {wildcard} {sid}\r\n").into_bytes();
        if self
            .inner
            .writer_tx
            .send(WriterCmd::Frame(frame))
            .await
            .is_err()
        {
            if let Ok(mut subs) = self.inner.shared.subs.lock() {
                subs.remove(&sid);
            }
            return Err(MessagingError::closed("NATS connection is closed"));
        }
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

    /// Closes the NATS connection and stops background reader/writer tasks.
    pub async fn close(&self) {
        if self.inner.shared.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.inner.writer_tx.try_send(WriterCmd::Close);
        self.inner.pong_notify.notify_waiters();
        self.inner
            .shared
            .fail_all(&MessagingError::closed("NATS connection closed"));
        if let Some((w, r)) = self.inner.tasks.lock().await.take() {
            w.abort();
            r.abort();
            let _ = w.await;
            let _ = r.await;
        }
    }
}

async fn read_msg_payload<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    args_str: &str,
    has_headers: bool,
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

    if total_len > MAX_FRAME_BYTES || hdr_len > total_len {
        return Err(MessagingError::limit(
            "NATS message exceeds 16 MiB frame limit",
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
        (st, Some(hdrs), data[hdr_len..].to_vec())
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
            let _ = entry.tx.try_send(msg);
            if let Some(ref mut rem) = entry.remaining {
                *rem = rem.saturating_sub(1);
                if *rem == 0 {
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
pub struct NatsSubscription {
    sid: u64,
    rx: Mutex<mpsc::Receiver<NatsMessage>>,
    inner: Arc<NatsClientInner>,
    unsubscribed: AtomicBool,
}

impl NatsSubscription {
    /// Awaits the next message or returns `None` when unsubscribed or closed.
    pub async fn next(&self) -> Option<NatsMessage> {
        let mut rx = self.rx.lock().await;
        rx.recv().await
    }

    /// Unsubscribes this subscription (`UNSUB <sid>`) and closes its receiver.
    pub async fn unsubscribe(&self) -> Result<(), MessagingError> {
        if self.unsubscribed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        if let Ok(mut subs) = self.inner.shared.subs.lock() {
            subs.remove(&self.sid);
        }
        if !self.inner.shared.closed.load(Ordering::Acquire) {
            let frame = format!("UNSUB {}\r\n", self.sid).into_bytes();
            let _ = self.inner.writer_tx.send(WriterCmd::Frame(frame)).await;
        }
        Ok(())
    }
}

impl Drop for NatsSubscription {
    fn drop(&mut self) {
        if !self.unsubscribed.swap(true, Ordering::AcqRel) {
            if let Ok(mut subs) = self.inner.shared.subs.lock() {
                subs.remove(&self.sid);
            }
            if !self.inner.shared.closed.load(Ordering::Acquire) {
                let frame = format!("UNSUB {}\r\n", self.sid).into_bytes();
                let _ = self.inner.writer_tx.try_send(WriterCmd::Frame(frame));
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
struct JsErrorEnvelope {
    error: Option<JsApiError>,
}

#[derive(Deserialize)]
struct JsApiError {
    code: Option<u16>,
}

fn check_js_error(payload: &[u8]) -> Result<serde_json::Value, MessagingError> {
    let val: serde_json::Value = serde_json::from_slice(payload)
        .map_err(|_| MessagingError::protocol("invalid JSON in JetStream API response"))?;
    if let Ok(env) = serde_json::from_value::<JsErrorEnvelope>(val.clone())
        && let Some(err) = env.error
    {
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
        self.client
            .publish(&subj, body.as_bytes(), Some(&inbox), None)
            .await?;

        let deadline = Instant::now() + Duration::from_millis(expires_ms.saturating_add(500));
        let mut results = Vec::with_capacity(max_messages.min(128));
        while results.len() < max_messages {
            match tokio::time::timeout_at(deadline, sub.next()).await {
                Ok(Some(msg)) => {
                    if let Some(code) = msg.status
                        && (code == 404 || code == 408)
                    {
                        break;
                    }
                    results.push(msg);
                }
                Ok(None) | Err(_) => break,
            }
        }
        let _ = sub.unsubscribe().await;
        Ok(results)
    }
}
