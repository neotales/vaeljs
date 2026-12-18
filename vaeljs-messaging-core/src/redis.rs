//! Pure-Rust async Redis client (RESP2 + RESP3) with bounded connection pooling.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use zeroize::Zeroizing;

use crate::error::MessagingError;
use crate::tls::{
    MAX_FRAME_BYTES, TlsClientOptions, TransportStream, connect_stream_with, validate_host,
};

/// Default Redis TCP port.
pub const DEFAULT_REDIS_PORT: u16 = 6379;
/// Default Redis TLS (`rediss`) TCP port.
pub const DEFAULT_REDIS_TLS_PORT: u16 = 6380;
/// Maximum commands in one pipeline (aligned across core and JS layers).
pub const MAX_PIPELINE_COMMANDS: usize = 10_000;
/// Maximum aggregate queued Pub/Sub bytes per subscription.
pub const MAX_SUB_QUEUE_BYTES: usize = 32 * 1024 * 1024;
/// Idle pooled connections older than this are pruned on checkout.
pub const MAX_IDLE_CONN_AGE: Duration = Duration::from_secs(60);
/// Maximum RESP nesting depth across arrays, maps, sets, pushes, and attributes.
pub const MAX_RESP_DEPTH: usize = 32;
/// Maximum number of elements permitted in a single RESP collection.
pub const MAX_COLLECTION_LEN: usize = 1_048_576;
/// Maximum connections allowed in a Redis pool.
pub const MAX_POOL_CONNECTIONS: usize = 128;
/// Default maximum connections in a Redis pool.
pub const DEFAULT_POOL_CONNECTIONS: usize = 16;
/// Maximum buffered Pub/Sub messages per subscription before closing as slow consumer.
pub const MAX_SUB_QUEUE: usize = 10_000;
/// Default connect timeout in milliseconds.
pub const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;
/// Default command timeout in milliseconds.
pub const DEFAULT_COMMAND_TIMEOUT_MS: u64 = 30_000;
/// Maximum allowed timeout in milliseconds (5 minutes).
pub const MAX_TIMEOUT_MS: u64 = 300_000;

/// Redis wire protocol version.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RedisProtocol {
    /// RESP2 (`AUTH` + `SELECT`).
    Resp2,
    /// RESP3 (`HELLO 3`).
    Resp3,
}

/// Configuration for connecting to a Redis server.
#[derive(Clone)]
pub struct RedisConfig {
    /// Target hostname or IP address.
    pub host: String,
    /// Target TCP port.
    pub port: u16,
    /// Optional ACL username.
    pub username: Option<String>,
    /// Optional password held in a zeroizing buffer.
    pub password: Option<Zeroizing<String>>,
    /// Logical database index (`0..=65535`).
    pub db: u16,
    /// Whether to require verified TLS (`rustls` + `webpki-roots`).
    pub tls: bool,
    /// Optional explicit protocol version (`None` negotiates RESP3 with RESP2 fallback).
    pub protocol: Option<RedisProtocol>,
    /// Maximum pooled connections (`1..=128`).
    pub max_connections: usize,
    /// Connect + handshake timeout in milliseconds.
    pub connect_timeout_ms: u64,
    /// Per-command / pipeline timeout in milliseconds.
    pub command_timeout_ms: u64,
    /// Caller-supplied TLS trust material (CA certs, mTLS cert/key, SNI override).
    pub tls_options: TlsClientOptions,
    /// Optional `CLIENT SETNAME` name sent during handshake.
    pub client_name: Option<String>,
}

impl Default for RedisConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_owned(),
            port: DEFAULT_REDIS_PORT,
            username: None,
            password: None,
            db: 0,
            tls: false,
            protocol: None,
            max_connections: DEFAULT_POOL_CONNECTIONS,
            connect_timeout_ms: DEFAULT_CONNECT_TIMEOUT_MS,
            command_timeout_ms: DEFAULT_COMMAND_TIMEOUT_MS,
            tls_options: TlsClientOptions::default(),
            client_name: None,
        }
    }
}

impl fmt::Debug for RedisConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedisConfig")
            .field("host", &"[REDACTED]")
            .field("port", &self.port)
            .field("username", &self.username.as_ref().map(|_| "[REDACTED]"))
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("db", &self.db)
            .field("tls", &self.tls)
            .field("protocol", &self.protocol)
            .field("max_connections", &self.max_connections)
            .field("connect_timeout_ms", &self.connect_timeout_ms)
            .field("command_timeout_ms", &self.command_timeout_ms)
            .field("tls_options", &"[REDACTED]")
            .field("client_name", &self.client_name)
            .finish()
    }
}

impl RedisConfig {
    fn validate(&self) -> Result<(), MessagingError> {
        validate_host(&self.host)?;
        if self.port == 0 {
            return Err(MessagingError::config("port must be between 1 and 65535"));
        }
        if self.max_connections == 0 || self.max_connections > MAX_POOL_CONNECTIONS {
            return Err(MessagingError::config(
                "maxConnections must be between 1 and 128",
            ));
        }
        if self.connect_timeout_ms == 0 || self.connect_timeout_ms > MAX_TIMEOUT_MS {
            return Err(MessagingError::config(
                "connectTimeoutMs must be between 1 and 300000",
            ));
        }
        if self.command_timeout_ms == 0 || self.command_timeout_ms > MAX_TIMEOUT_MS {
            return Err(MessagingError::config(
                "commandTimeoutMs must be between 1 and 300000",
            ));
        }
        if let Some(ref user) = self.username
            && user.as_bytes().contains(&0)
        {
            return Err(MessagingError::config("username must not contain NUL"));
        }
        if let Some(ref pass) = self.password
            && pass.as_bytes().contains(&0)
        {
            return Err(MessagingError::config("password must not contain NUL"));
        }
        self.tls_options.validate()?;
        if let Some(ref name) = self.client_name
            && (name.is_empty()
                || name.len() > 1024
                || name.bytes().any(|b| b == 0 || b.is_ascii_control()))
        {
            return Err(MessagingError::config("clientName is invalid"));
        }
        Ok(())
    }
}

/// Decoded RESP2 / RESP3 protocol value.
///
/// `Debug` redacts error payloads: broker error text may reflect
/// credentials or topology and must never leak via formatting.
#[derive(Clone, PartialEq)]
pub enum RespValue {
    /// RESP2/RESP3 Simple String (`+...`).
    SimpleString(String),
    /// RESP2/RESP3 Simple Error (`-...`).
    SimpleError(String),
    /// RESP2/RESP3 64-bit signed integer (`:...`).
    Integer(i64),
    /// RESP2/RESP3 Bulk String (`$...`).
    BulkString(Vec<u8>),
    /// RESP2/RESP3 Array (`*...`).
    Array(Vec<RespValue>),
    /// RESP2 null (`$-1` / `*-1`) or RESP3 Null (`_`).
    Null,
    /// RESP3 Boolean (`#t` / `#f`).
    Boolean(bool),
    /// RESP3 Double (`,...`).
    Double(f64),
    /// RESP3 BigNumber (`(...`).
    BigNumber(String),
    /// RESP3 Bulk Error (`!...`).
    BulkError(Vec<u8>),
    /// RESP3 Verbatim String (`=...`).
    VerbatimString {
        /// 3-byte format tag (e.g. `b"txt"` or `b"mkd"`).
        format: [u8; 3],
        /// Payload bytes after the `fmt:` separator.
        data: Vec<u8>,
    },
    /// RESP3 Map (`%...`).
    Map(Vec<(RespValue, RespValue)>),
    /// RESP3 Set (`~...`).
    Set(Vec<RespValue>),
    /// RESP3 Push (`>...`).
    Push(Vec<RespValue>),
}

impl std::fmt::Debug for RespValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SimpleError(_) => f.write_str("SimpleError([REDACTED])"),
            Self::BulkError(_) => f.write_str("BulkError([REDACTED])"),
            Self::SimpleString(s) => f.debug_tuple("SimpleString").field(s).finish(),
            Self::Integer(n) => f.debug_tuple("Integer").field(n).finish(),
            Self::BulkString(b) => f.debug_tuple("BulkString").field(b).finish(),
            Self::Array(v) => f.debug_tuple("Array").field(v).finish(),
            Self::Null => f.write_str("Null"),
            Self::Boolean(b) => f.debug_tuple("Boolean").field(b).finish(),
            Self::Double(d) => f.debug_tuple("Double").field(d).finish(),
            Self::BigNumber(s) => f.debug_tuple("BigNumber").field(s).finish(),
            Self::VerbatimString { format, data } => f
                .debug_struct("VerbatimString")
                .field("format", format)
                .field("data", data)
                .finish(),
            Self::Map(m) => f.debug_tuple("Map").field(m).finish(),
            Self::Set(s) => f.debug_tuple("Set").field(s).finish(),
            Self::Push(p) => f.debug_tuple("Push").field(p).finish(),
        }
    }
}

/// Extracts the allowlisted uppercase error prefix token, if any.
#[must_use]
pub fn redis_error_prefix(raw: &str) -> Option<&'static str> {
    const ALLOWED: &[&str] = &[
        "ERR",
        "WRONGTYPE",
        "OOM",
        "NOAUTH",
        "WRONGPASS",
        "AUTH",
        "EXECABORT",
        "LOADING",
        "BUSY",
        "MISCONF",
        "READONLY",
        "CLUSTERDOWN",
        "CROSSSLOT",
        "MOVED",
        "ASK",
        "NOSCRIPT",
        "NOTREADY",
        "INVAL",
        "NOTFOUND",
        "NOPERM",
        "OVERLOAD",
        "PROTOCOL",
        "IMPORT",
        "TARGET",
        "UNBLOCKED",
        "IDLE",
    ];
    let token = raw.split_ascii_whitespace().next().unwrap_or("");
    // Strip a leading "-"/non-alnum framing like "-ERR".
    let token = token.trim_start_matches('-');
    ALLOWED.iter().copied().find(|&a| a == token)
}

/// Returns a redacted, allowlisted message string for a broker error.
#[must_use]
pub fn redacted_redis_error_message(raw: &str) -> String {
    match redis_error_prefix(raw) {
        Some("NOAUTH") | Some("WRONGPASS") => "Redis authentication failed".to_string(),
        Some(prefix) => format!("Redis command rejected by server ({prefix})"),
        None => "Redis command rejected by server".to_string(),
    }
}

impl RespValue {
    /// Converts a `SimpleError` or `BulkError` into a redacted [`MessagingError`].
    #[must_use]
    pub fn into_redacted_error(&self) -> Option<MessagingError> {
        match self {
            Self::SimpleError(msg) => Some(sanitize_redis_error(msg)),
            Self::BulkError(bytes) => {
                let text = String::from_utf8_lossy(bytes);
                Some(sanitize_redis_error(&text))
            }
            _ => None,
        }
    }
}

/// Extracts only the uppercase Redis error prefix (e.g. `ERR`, `WRONGTYPE`) so
/// arbitrary payloads, keys, hosts, or credentials are never echoed.
#[must_use]
pub fn sanitize_redis_error(raw: &str) -> MessagingError {
    match redis_error_prefix(raw) {
        Some("NOAUTH") | Some("WRONGPASS") => MessagingError::auth("Redis authentication failed"),
        Some("MOVED") | Some("ASK") => {
            // Cluster redirection target (host:port) is deliberately not
            // echoed: errors never leak server topology.
            MessagingError::server_sanitized(
                "Redis Cluster redirection; cluster routing is not supported".to_string(),
            )
        }
        Some(prefix) => {
            MessagingError::server_sanitized(format!("Redis command rejected by server ({prefix})"))
        }
        None => MessagingError::server("Redis command rejected by server"),
    }
}

fn is_hello_unsupported(raw: &str) -> bool {
    let upper = raw.to_ascii_uppercase();
    upper.contains("UNKNOWN COMMAND") || upper.starts_with("NOPROTO")
}

fn append_len_prefix(out: &mut Vec<u8>, marker: u8, value: usize) {
    out.push(marker);
    let mut tmp = [0u8; 20];
    let mut n = value;
    let mut i = tmp.len();
    if n == 0 {
        i -= 1;
        tmp[i] = b'0';
    }
    while n > 0 {
        i -= 1;
        tmp[i] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    out.extend_from_slice(&tmp[i..]);
    out.extend_from_slice(b"\r\n");
}

/// Upper-bound encoded size of one command (used to pre-size zeroizing buffers
/// so credential bytes are never copied through a reallocating growth).
#[must_use]
pub fn encoded_command_capacity(args: &[Vec<u8>]) -> usize {
    args.iter().map(|a| a.len() + 24).sum::<usize>() + 24
}

/// Encodes one Redis command (array of bulk strings) into `out`, enforcing [`MAX_FRAME_BYTES`].
pub fn encode_command<B: AsRef<[u8]>>(args: &[B], out: &mut Vec<u8>) -> Result<(), MessagingError> {
    if args.is_empty() || args.len() > MAX_COLLECTION_LEN {
        return Err(MessagingError::config(
            "Redis command must contain at least one argument",
        ));
    }
    ensure_frame_capacity(out.len(), 24)?;
    append_len_prefix(out, b'*', args.len());
    for arg in args {
        let slice = arg.as_ref();
        if slice.len() > MAX_FRAME_BYTES {
            return Err(MessagingError::limit(
                "Redis command argument exceeds 16 MiB frame limit",
            ));
        }
        ensure_frame_capacity(out.len(), slice.len() + 24)?;
        append_len_prefix(out, b'$', slice.len());
        out.extend_from_slice(slice);
        out.extend_from_slice(b"\r\n");
    }
    Ok(())
}

fn ensure_frame_capacity(current: usize, add: usize) -> Result<(), MessagingError> {
    let total = current
        .checked_add(add)
        .ok_or_else(|| MessagingError::limit("Redis frame size overflow"))?;
    if total > MAX_FRAME_BYTES {
        return Err(MessagingError::limit(
            "Redis frame exceeds 16 MiB maximum size",
        ));
    }
    Ok(())
}

/// Reads a single CRLF-terminated line (without CRLF) bounded by [`MAX_FRAME_BYTES`].
async fn read_crlf_line<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
) -> Result<Vec<u8>, MessagingError> {
    let mut line = Vec::new();
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|_| MessagingError::io("Redis socket read failed"))?;
        if available.is_empty() {
            return Err(MessagingError::closed("Redis connection closed by peer"));
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            ensure_frame_capacity(line.len(), take)?;
            line.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        }
        let len = available.len();
        ensure_frame_capacity(line.len(), len)?;
        line.extend_from_slice(available);
        reader.consume(len);
    }
    if line.len() < 2 || line[line.len() - 2] != b'\r' {
        return Err(MessagingError::protocol(
            "malformed RESP line ending (expected CRLF)",
        ));
    }
    line.truncate(line.len() - 2);
    Ok(line)
}

fn parse_signed_len(bytes: &[u8]) -> Result<isize, MessagingError> {
    let s = std::str::from_utf8(bytes)
        .map_err(|_| MessagingError::protocol("invalid UTF-8 in RESP length"))?;
    s.parse::<isize>()
        .map_err(|_| MessagingError::protocol("invalid RESP integer length"))
}

async fn read_exact_bulk<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    len: usize,
) -> Result<Vec<u8>, MessagingError> {
    if len > MAX_FRAME_BYTES {
        return Err(MessagingError::limit(
            "RESP bulk payload exceeds 16 MiB limit",
        ));
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(len)
        .map_err(|_| MessagingError::limit("RESP bulk allocation failed"))?;
    buf.resize(len, 0);
    reader
        .read_exact(&mut buf)
        .await
        .map_err(|_| MessagingError::io("failed reading RESP bulk payload"))?;
    let mut crlf = [0u8; 2];
    reader
        .read_exact(&mut crlf)
        .await
        .map_err(|_| MessagingError::io("failed reading RESP bulk terminator"))?;
    if crlf != *b"\r\n" {
        return Err(MessagingError::protocol(
            "malformed RESP bulk string terminator",
        ));
    }
    Ok(buf)
}

const MAX_DECODE_BYTES: usize = 32 * 1024 * 1024;
/// Node budget sized to admit a maximal collection (REDIS-22): the byte
/// budget above still bounds total memory.
const MAX_DECODE_NODES: usize = MAX_COLLECTION_LEN + MAX_RESP_DEPTH + 1024;
const MAX_DECODE_ATTRS: usize = 32;

struct DecodeBudget {
    remaining_bytes: usize,
    remaining_nodes: usize,
    remaining_attrs: usize,
}

impl Default for DecodeBudget {
    fn default() -> Self {
        Self {
            remaining_bytes: MAX_DECODE_BYTES,
            remaining_nodes: MAX_DECODE_NODES,
            remaining_attrs: MAX_DECODE_ATTRS,
        }
    }
}

impl DecodeBudget {
    fn consume_node(&mut self) -> Result<(), MessagingError> {
        if self.remaining_nodes == 0 {
            return Err(MessagingError::limit(
                "RESP reply exceeds maximum decoded element budget",
            ));
        }
        self.remaining_nodes -= 1;
        Ok(())
    }

    fn consume_bytes(&mut self, n: usize) -> Result<(), MessagingError> {
        if n > self.remaining_bytes {
            return Err(MessagingError::limit(
                "RESP reply exceeds cumulative 32 MiB decode budget",
            ));
        }
        self.remaining_bytes -= n;
        Ok(())
    }

    fn consume_attr(&mut self) -> Result<(), MessagingError> {
        if self.remaining_attrs == 0 {
            return Err(MessagingError::limit(
                "RESP3 inline attributes exceed maximum of 32",
            ));
        }
        self.remaining_attrs -= 1;
        Ok(())
    }
}

/// Decodes a single RESP2/RESP3 value from `reader` with nesting bounded to
/// [`MAX_RESP_DEPTH`] and cumulative byte/node budgets.
pub fn decode_resp_value<'a, R: AsyncBufReadExt + Unpin + Send>(
    reader: &'a mut R,
) -> Pin<Box<dyn Future<Output = Result<RespValue, MessagingError>> + Send + 'a>> {
    Box::pin(async move {
        let mut budget = DecodeBudget::default();
        decode_resp_budgeted(reader, &mut budget).await
    })
}

async fn decode_resp_budgeted<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    budget: &mut DecodeBudget,
) -> Result<RespValue, MessagingError> {
    enum Frame {
        Array {
            remaining: usize,
            items: Vec<RespValue>,
        },
        Set {
            remaining: usize,
            items: Vec<RespValue>,
        },
        Push {
            remaining: usize,
            items: Vec<RespValue>,
        },
        Map {
            remaining_pairs: usize,
            key: Option<RespValue>,
            entries: Vec<(RespValue, RespValue)>,
        },
        Discard {
            remaining: usize,
        },
    }

    let mut stack: Vec<Frame> = Vec::new();
    'read_node: loop {
        budget.consume_node()?;
        let line = read_crlf_line(reader).await?;
        budget.consume_bytes(line.len())?;
        if line.is_empty() {
            return Err(MessagingError::protocol("empty RESP frame header"));
        }
        let prefix = line[0];
        let rest = &line[1..];

        let mut value: RespValue = match prefix {
            b'+' => RespValue::SimpleString(
                String::from_utf8(rest.to_vec())
                    .map_err(|_| MessagingError::protocol("invalid UTF-8 in simple string"))?,
            ),
            b'-' => RespValue::SimpleError(
                String::from_utf8(rest.to_vec())
                    .map_err(|_| MessagingError::protocol("invalid UTF-8 in simple error"))?,
            ),
            b':' => {
                let s = std::str::from_utf8(rest)
                    .map_err(|_| MessagingError::protocol("invalid UTF-8 in integer"))?;
                RespValue::Integer(
                    s.parse::<i64>()
                        .map_err(|_| MessagingError::protocol("invalid RESP integer"))?,
                )
            }
            b'$' => {
                let len = parse_signed_len(rest)?;
                if len == -1 {
                    RespValue::Null
                } else if len < 0 {
                    return Err(MessagingError::protocol("negative RESP bulk length"));
                } else {
                    budget.consume_bytes(len as usize)?;
                    RespValue::BulkString(read_exact_bulk(reader, len as usize).await?)
                }
            }
            b'*' => {
                let count = parse_signed_len(rest)?;
                if count == -1 {
                    RespValue::Null
                } else if count < 0 {
                    return Err(MessagingError::protocol("negative RESP array count"));
                } else {
                    let count = count as usize;
                    if count > MAX_COLLECTION_LEN {
                        return Err(MessagingError::limit("RESP array exceeds element limit"));
                    }
                    if count == 0 {
                        RespValue::Array(Vec::new())
                    } else {
                        if stack.len() >= MAX_RESP_DEPTH {
                            return Err(MessagingError::limit(
                                "RESP nesting depth exceeds maximum of 32",
                            ));
                        }
                        stack.push(Frame::Array {
                            remaining: count,
                            items: Vec::with_capacity(count.min(1024)),
                        });
                        continue 'read_node;
                    }
                }
            }
            b'_' => {
                if !rest.is_empty() {
                    return Err(MessagingError::protocol("malformed RESP3 null frame"));
                }
                RespValue::Null
            }
            b'#' => match rest {
                b"t" => RespValue::Boolean(true),
                b"f" => RespValue::Boolean(false),
                _ => return Err(MessagingError::protocol("malformed RESP3 boolean")),
            },
            b',' => {
                let s = std::str::from_utf8(rest)
                    .map_err(|_| MessagingError::protocol("invalid UTF-8 in RESP3 double"))?;
                let v = match s {
                    "inf" => f64::INFINITY,
                    "-inf" => f64::NEG_INFINITY,
                    "nan" => f64::NAN,
                    _ => s
                        .parse::<f64>()
                        .map_err(|_| MessagingError::protocol("invalid RESP3 double"))?,
                };
                RespValue::Double(v)
            }
            b'(' => {
                let s = std::str::from_utf8(rest)
                    .map_err(|_| MessagingError::protocol("invalid UTF-8 in bignumber"))?;
                let digits = s.strip_prefix('-').unwrap_or(s);
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(MessagingError::protocol("invalid RESP3 big number"));
                }
                RespValue::BigNumber(s.to_owned())
            }
            b'!' => {
                let len = parse_signed_len(rest)?;
                if len < 0 {
                    return Err(MessagingError::protocol("negative RESP3 bulk error length"));
                }
                budget.consume_bytes(len as usize)?;
                RespValue::BulkError(read_exact_bulk(reader, len as usize).await?)
            }
            b'=' => {
                let len = parse_signed_len(rest)?;
                if len < 4 {
                    return Err(MessagingError::protocol(
                        "RESP3 verbatim string shorter than 4 bytes",
                    ));
                }
                budget.consume_bytes(len as usize)?;
                let buf = read_exact_bulk(reader, len as usize).await?;
                if buf[3] != b':' {
                    return Err(MessagingError::protocol(
                        "malformed RESP3 verbatim string separator",
                    ));
                }
                let format = [buf[0], buf[1], buf[2]];
                let data = buf[4..].to_vec();
                RespValue::VerbatimString { format, data }
            }
            b'%' => {
                let count = parse_signed_len(rest)?;
                if count < 0 {
                    return Err(MessagingError::protocol("negative RESP3 map count"));
                }
                let count = count as usize;
                if count > MAX_COLLECTION_LEN {
                    return Err(MessagingError::limit("RESP3 map exceeds element limit"));
                }
                if count == 0 {
                    RespValue::Map(Vec::new())
                } else {
                    if stack.len() >= MAX_RESP_DEPTH {
                        return Err(MessagingError::limit(
                            "RESP nesting depth exceeds maximum of 32",
                        ));
                    }
                    stack.push(Frame::Map {
                        remaining_pairs: count,
                        key: None,
                        entries: Vec::with_capacity(count.min(1024)),
                    });
                    continue 'read_node;
                }
            }
            b'~' => {
                let count = parse_signed_len(rest)?;
                if count < 0 {
                    return Err(MessagingError::protocol("negative RESP3 set count"));
                }
                let count = count as usize;
                if count > MAX_COLLECTION_LEN {
                    return Err(MessagingError::limit("RESP3 set exceeds element limit"));
                }
                if count == 0 {
                    RespValue::Set(Vec::new())
                } else {
                    if stack.len() >= MAX_RESP_DEPTH {
                        return Err(MessagingError::limit(
                            "RESP nesting depth exceeds maximum of 32",
                        ));
                    }
                    stack.push(Frame::Set {
                        remaining: count,
                        items: Vec::with_capacity(count.min(1024)),
                    });
                    continue 'read_node;
                }
            }
            b'>' => {
                let count = parse_signed_len(rest)?;
                if count < 0 {
                    return Err(MessagingError::protocol("negative RESP3 push count"));
                }
                let count = count as usize;
                if count > MAX_COLLECTION_LEN {
                    return Err(MessagingError::limit("RESP3 push exceeds element limit"));
                }
                if count == 0 {
                    RespValue::Push(Vec::new())
                } else {
                    if stack.len() >= MAX_RESP_DEPTH {
                        return Err(MessagingError::limit(
                            "RESP nesting depth exceeds maximum of 32",
                        ));
                    }
                    stack.push(Frame::Push {
                        remaining: count,
                        items: Vec::with_capacity(count.min(1024)),
                    });
                    continue 'read_node;
                }
            }
            b'|' => {
                budget.consume_attr()?;
                let count = parse_signed_len(rest)?;
                if count < 0 {
                    return Err(MessagingError::protocol("negative RESP3 attribute count"));
                }
                let count = count as usize;
                if count > MAX_COLLECTION_LEN {
                    return Err(MessagingError::limit(
                        "RESP3 attribute map exceeds element limit",
                    ));
                }
                if count > 0 {
                    if stack.len() >= MAX_RESP_DEPTH {
                        return Err(MessagingError::limit(
                            "RESP nesting depth exceeds maximum of 32",
                        ));
                    }
                    stack.push(Frame::Discard {
                        remaining: count * 2,
                    });
                }
                // Attributes precede the real value; read it next at same depth.
                continue 'read_node;
            }
            _ => return Err(MessagingError::protocol("unknown RESP type prefix")),
        };

        // Deliver `value` upward through the explicit stack.
        'deliver: loop {
            match stack.last_mut() {
                None => return Ok(value),
                Some(Frame::Array { remaining, items }) => {
                    items.push(value);
                    *remaining -= 1;
                    if *remaining > 0 {
                        break 'deliver;
                    }
                    let Some(Frame::Array { items, .. }) = stack.pop() else {
                        unreachable!()
                    };
                    value = RespValue::Array(items);
                }
                Some(Frame::Set { remaining, items }) => {
                    items.push(value);
                    *remaining -= 1;
                    if *remaining > 0 {
                        break 'deliver;
                    }
                    let Some(Frame::Set { items, .. }) = stack.pop() else {
                        unreachable!()
                    };
                    value = RespValue::Set(items);
                }
                Some(Frame::Push { remaining, items }) => {
                    items.push(value);
                    *remaining -= 1;
                    if *remaining > 0 {
                        break 'deliver;
                    }
                    let Some(Frame::Push { items, .. }) = stack.pop() else {
                        unreachable!()
                    };
                    value = RespValue::Push(items);
                }
                Some(Frame::Map {
                    remaining_pairs,
                    key,
                    entries,
                }) => {
                    if let Some(k) = key.take() {
                        let done = *remaining_pairs == 1;
                        entries.push((k, value));
                        if !done {
                            *remaining_pairs -= 1;
                            break 'deliver;
                        }
                        let Some(Frame::Map { entries, .. }) = stack.pop() else {
                            unreachable!()
                        };
                        value = RespValue::Map(entries);
                    } else {
                        *key = Some(value);
                        break 'deliver;
                    }
                }
                Some(Frame::Discard { remaining }) => {
                    *remaining -= 1;
                    if *remaining > 0 {
                        break 'deliver;
                    }
                    stack.pop();
                    // Discarded attribute value complete; read the real value.
                    break 'deliver;
                }
            }
        }
        // Either a collection still expects more elements, or a Discard frame
        // completed: read the next node.
        continue 'read_node;
    }
}

struct RedisConn {
    reader: BufReader<ReadHalf<TransportStream>>,
    writer: WriteHalf<TransportStream>,
    write_buf: Zeroizing<Vec<u8>>,
    idle_since: Instant,
}

impl RedisConn {
    async fn send_and_recv(
        &mut self,
        args: &[&[u8]],
        deadline: Instant,
    ) -> Result<RespValue, MessagingError> {
        let mut written = false;
        self.send_and_recv_tracked(args, deadline, &mut written)
            .await
    }

    async fn send_and_recv_tracked(
        &mut self,
        args: &[&[u8]],
        deadline: Instant,
        written: &mut bool,
    ) -> Result<RespValue, MessagingError> {
        // Reuse the per-connection buffer (capacity kept across commands);
        // pre-size so credential-bearing AUTH frames never realloc-copy.
        self.write_buf.clear();
        let est: usize = args.iter().map(|a| a.len() + 24).sum();
        if self.write_buf.capacity() < est {
            let need = est - self.write_buf.capacity();
            self.write_buf.reserve_exact(need);
        }
        encode_command(args, &mut self.write_buf)?;
        let res = tokio::time::timeout_at(deadline, async {
            // Mark written BEFORE first write: a partial/ambiguous write or
            // flush failure must never replay a potentially executed command.
            *written = true;
            self.writer
                .write_all(&self.write_buf)
                .await
                .map_err(|_| MessagingError::io("Redis socket write failed"))?;
            self.writer
                .flush()
                .await
                .map_err(|_| MessagingError::io("Redis socket flush failed"))?;
            decode_resp_value(&mut self.reader).await
        })
        .await
        .map_err(|_| MessagingError::timeout("Redis command timed out"))?;
        // Wipe credential bytes from the reused buffer before pooling.
        for b in self.write_buf.iter_mut() {
            *b = 0;
        }
        self.write_buf.clear();
        res
    }

    #[allow(dead_code)]
    async fn send_pipeline(
        &mut self,
        commands: &[Vec<Vec<u8>>],
        deadline: Instant,
    ) -> Result<Vec<RespValue>, MessagingError> {
        self.send_pipeline_tracked(commands, deadline, &mut false)
            .await
    }

    async fn send_pipeline_tracked(
        &mut self,
        commands: &[Vec<Vec<u8>>],
        deadline: Instant,
        written: &mut bool,
    ) -> Result<Vec<RespValue>, MessagingError> {
        self.write_buf.clear();
        for cmd in commands {
            let est: usize = cmd.iter().map(|a| a.len() + 24).sum::<usize>() + 24;
            if self.write_buf.capacity() < self.write_buf.len() + est {
                let need = self.write_buf.len() + est - self.write_buf.capacity();
                self.write_buf.reserve_exact(need);
            }
            let slices: Vec<&[u8]> = cmd.iter().map(Vec::as_slice).collect();
            encode_command(&slices, &mut self.write_buf)?;
        }
        let res = tokio::time::timeout_at(deadline, async {
            *written = true;
            self.writer
                .write_all(&self.write_buf)
                .await
                .map_err(|_| MessagingError::io("Redis pipeline write failed"))?;
            self.writer
                .flush()
                .await
                .map_err(|_| MessagingError::io("Redis pipeline flush failed"))?;
            // One cumulative decode budget for the whole batch (REDIS-12).
            let mut budget = DecodeBudget::default();
            let mut replies = Vec::with_capacity(commands.len().min(1024));
            for _ in 0..commands.len() {
                let v = decode_resp_budgeted(&mut self.reader, &mut budget).await?;
                if matches!(v, RespValue::Push(_)) {
                    return Err(MessagingError::protocol(
                        "unexpected RESP3 push frame on command pipeline",
                    ));
                }
                replies.push(v);
            }
            Ok(replies)
        })
        .await
        .map_err(|_| MessagingError::timeout("Redis pipeline timed out"))?;
        for b in self.write_buf.iter_mut() {
            *b = 0;
        }
        self.write_buf.clear();
        res
    }

    /// Cheap liveness probe for pooled idle connections: with a zero timeout,
    /// a ready EOF (or unexpectedly buffered bytes from a desync) means dead.
    async fn looks_alive(&mut self) -> bool {
        if !self.reader.buffer().is_empty() {
            return false;
        }
        match tokio::time::timeout(Duration::ZERO, self.reader.fill_buf()).await {
            // Ready: empty means EOF (dead); non-empty means unexpected
            // buffered data on an idle socket (desync, also dead).
            Ok(Ok(_buf)) => false,
            Ok(Err(_)) => false,
            // Elapsed: no data ready and no EOF pending — alive.
            Err(_) => true,
        }
    }
}

async fn open_and_handshake(
    config: &RedisConfig,
    deadline: Instant,
) -> Result<RedisConn, MessagingError> {
    let stream = connect_stream_with(
        &config.host,
        config.port,
        config.tls,
        deadline,
        &config.tls_options,
    )
    .await?;
    let (read_half, write_half) = tokio::io::split(stream);
    let mut conn = RedisConn {
        reader: BufReader::new(read_half),
        writer: write_half,
        write_buf: Zeroizing::new(Vec::new()),
        idle_since: Instant::now(),
    };

    let mut need_resp2_auth = false;
    match config.protocol {
        Some(RedisProtocol::Resp2) => {
            need_resp2_auth = true;
        }
        Some(RedisProtocol::Resp3) | None => {
            let reply = match (&config.username, &config.password) {
                (Some(user), Some(pass)) => {
                    conn.send_and_recv(
                        &[b"HELLO", b"3", b"AUTH", user.as_bytes(), pass.as_bytes()],
                        deadline,
                    )
                    .await?
                }
                (None, Some(pass)) => {
                    conn.send_and_recv(
                        &[b"HELLO", b"3", b"AUTH", b"default", pass.as_bytes()],
                        deadline,
                    )
                    .await?
                }
                _ => conn.send_and_recv(&[b"HELLO", b"3"], deadline).await?,
            };
            match reply {
                RespValue::SimpleError(msg) => {
                    if config.protocol.is_none() && is_hello_unsupported(&msg) {
                        need_resp2_auth = true;
                    } else if msg.to_ascii_uppercase().contains("WRONGPASS")
                        || msg.to_ascii_uppercase().contains("NOAUTH")
                        || msg.to_ascii_uppercase().contains("AUTH")
                    {
                        return Err(MessagingError::auth("Redis authentication failed"));
                    } else {
                        return Err(sanitize_redis_error(&msg));
                    }
                }
                RespValue::BulkError(bytes) => {
                    let msg = String::from_utf8_lossy(&bytes);
                    if config.protocol.is_none() && is_hello_unsupported(&msg) {
                        need_resp2_auth = true;
                    } else if msg.to_ascii_uppercase().contains("WRONGPASS")
                        || msg.to_ascii_uppercase().contains("NOAUTH")
                        || msg.to_ascii_uppercase().contains("AUTH")
                    {
                        return Err(MessagingError::auth("Redis authentication failed"));
                    } else {
                        return Err(sanitize_redis_error(&msg));
                    }
                }
                _ => {}
            }
        }
    }

    if need_resp2_auth && let Some(ref pass) = config.password {
        let auth_reply = match &config.username {
            Some(user) => {
                conn.send_and_recv(&[b"AUTH", user.as_bytes(), pass.as_bytes()], deadline)
                    .await?
            }
            None => {
                conn.send_and_recv(&[b"AUTH", pass.as_bytes()], deadline)
                    .await?
            }
        };
        if matches!(
            auth_reply,
            RespValue::SimpleError(_) | RespValue::BulkError(_)
        ) {
            return Err(MessagingError::auth("Redis authentication failed"));
        }
    }

    if config.db != 0 {
        let db_str = config.db.to_string();
        let select_reply = conn
            .send_and_recv(&[b"SELECT", db_str.as_bytes()], deadline)
            .await?;
        if let Some(err) = select_reply.into_redacted_error() {
            return Err(err);
        }
    }

    if let Some(ref name) = config.client_name {
        let reply = conn
            .send_and_recv(&[b"CLIENT", b"SETNAME", name.as_bytes()], deadline)
            .await?;
        if let Some(err) = reply.into_redacted_error() {
            return Err(err);
        }
    }

    Ok(conn)
}

/// Pooled async Redis client over TCP or verified `rustls` TLS.
#[derive(Clone)]
pub struct RedisClient {
    inner: Arc<RedisPoolInner>,
}

struct RedisPoolInner {
    config: RedisConfig,
    semaphore: Arc<Semaphore>,
    idle: Mutex<Vec<RedisConn>>,
    closed: AtomicBool,
}

fn is_auth_command(cmd: &[u8]) -> bool {
    let upper = cmd.to_ascii_uppercase();
    matches!(upper.as_slice(), b"AUTH" | b"HELLO")
}

fn stateful_rejected_error() -> MessagingError {
    MessagingError::config(
        "stateful Redis command requires a pinned connection; use transaction() or pipeline()",
    )
}

fn is_stateful_command(cmd: &[u8]) -> bool {
    let upper = cmd.to_ascii_uppercase();
    matches!(
        upper.as_slice(),
        b"MULTI"
            | b"EXEC"
            | b"DISCARD"
            | b"WATCH"
            | b"UNWATCH"
            | b"SELECT"
            | b"QUIT"
            | b"SUBSCRIBE"
            | b"PSUBSCRIBE"
            | b"SSUBSCRIBE"
            | b"UNSUBSCRIBE"
            | b"PUNSUBSCRIBE"
            | b"SUNSUBSCRIBE"
            | b"MONITOR"
            | b"AUTH"
            | b"HELLO"
            | b"CLIENT"
            | b"RESET"
            | b"READONLY"
            | b"READWRITE"
            | b"ASKING"
    )
}

impl RedisClient {
    /// Connects to Redis, validates handshake/authentication, and initializes the pool.
    pub async fn connect(config: RedisConfig) -> Result<Self, MessagingError> {
        config.validate()?;
        let deadline = Instant::now() + Duration::from_millis(config.connect_timeout_ms);
        let initial = open_and_handshake(&config, deadline).await?;
        let max_conns = config.max_connections;
        let inner = Arc::new(RedisPoolInner {
            config,
            semaphore: Arc::new(Semaphore::new(max_conns)),
            idle: Mutex::new(vec![initial]),
            closed: AtomicBool::new(false),
        });
        Ok(Self { inner })
    }

    /// Executes a single Redis command and returns the decoded RESP value.
    ///
    /// Stateful commands (`MULTI`, `EXEC`, `WATCH`, `SELECT`, `CLIENT`,
    /// `AUTH`, `HELLO`, subscriptions, …) are rejected because the pool
    /// cannot guarantee connection affinity; use [`Self::transaction`] or
    /// [`Self::pipeline`] on a single connection, and `connect()` options
    /// for credentials. Blocking commands (`BLPOP`, …) hold a pool permit
    /// until their block expires; prefer [`Self::blocking_command`] for
    /// long polls so they do not starve ordinary traffic.
    ///
    /// Server-side errors are converted to [`MessagingError`] while keeping
    /// the pooled connection reusable. A checkout-validated dead connection
    /// is replaced transparently, and a command that was provably not
    /// written is retried once on a fresh connection.
    pub async fn command(&self, args: &[Vec<u8>]) -> Result<RespValue, MessagingError> {
        if args.is_empty() {
            return Err(MessagingError::config(
                "Redis command must contain at least one argument",
            ));
        }
        if is_stateful_command(&args[0]) {
            return Err(stateful_rejected_error());
        }
        let deadline = Instant::now() + Duration::from_millis(self.inner.config.command_timeout_ms);
        let mut attempt = 0;
        loop {
            attempt += 1;
            let (mut conn, _permit) = self.acquire(deadline).await?;
            let slices: Vec<&[u8]> = args.iter().map(Vec::as_slice).collect();
            let mut written = false;
            let res = conn
                .send_and_recv_tracked(&slices, deadline, &mut written)
                .await;
            match res {
                Ok(RespValue::Push(_)) => {
                    drop(conn);
                    return Err(MessagingError::protocol(
                        "unexpected RESP3 push frame on pooled connection",
                    ));
                }
                Ok(val) => {
                    self.release(conn).await;
                    if let Some(err) = val.into_redacted_error() {
                        return Err(err);
                    }
                    return Ok(val);
                }
                Err(err) => {
                    drop(conn);
                    let retryable = !written
                        && matches!(
                            err.kind(),
                            crate::error::MessagingErrorKind::Io
                                | crate::error::MessagingErrorKind::Closed
                        );
                    if retryable && attempt == 1 {
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }

    /// Executes `args` on a dedicated (non-pooled) connection, so blocking
    /// commands cannot starve the pool. The connection is closed afterwards.
    pub async fn blocking_command(&self, args: &[Vec<u8>]) -> Result<RespValue, MessagingError> {
        if args.is_empty() {
            return Err(MessagingError::config(
                "Redis command must contain at least one argument",
            ));
        }
        if is_stateful_command(&args[0]) {
            return Err(stateful_rejected_error());
        }
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("Redis client is closed"));
        }
        let connect_deadline =
            Instant::now() + Duration::from_millis(self.inner.config.connect_timeout_ms);
        let _permit = self.acquire_dedicated(connect_deadline).await?;
        let mut conn = open_and_handshake(&self.inner.config, connect_deadline).await?;
        let deadline = Instant::now() + Duration::from_millis(self.inner.config.command_timeout_ms);
        let slices: Vec<&[u8]> = args.iter().map(Vec::as_slice).collect();
        let res = conn.send_and_recv(&slices, deadline).await;
        match res {
            Ok(RespValue::Push(_)) => Err(MessagingError::protocol(
                "unexpected RESP3 push frame on blocking connection",
            )),
            Ok(val) => {
                if let Some(err) = val.into_redacted_error() {
                    Err(err)
                } else {
                    Ok(val)
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Runs `commands` atomically inside `MULTI`…`EXEC` on one pinned
    /// connection and returns the `EXEC` reply (array, or `null` when a
    /// `WATCH` abort occurs). Nested transaction-control commands and
    /// `AUTH`/`HELLO` inside the batch are rejected.
    pub async fn transaction(
        &self,
        commands: &[Vec<Vec<u8>>],
    ) -> Result<RespValue, MessagingError> {
        if commands.is_empty() || commands.len() > MAX_PIPELINE_COMMANDS {
            return Err(MessagingError::limit(
                "Redis transaction exceeds command limit",
            ));
        }
        for c in commands {
            if c.is_empty() {
                return Err(MessagingError::config(
                    "Redis command must contain at least one argument",
                ));
            }
            if is_stateful_command(&c[0]) || is_auth_command(&c[0]) {
                return Err(MessagingError::config(
                    "transaction commands must not contain stateful commands (SELECT/AUTH/HELLO/CLIENT/MULTI/EXEC/DISCARD/WATCH/UNWATCH/SUBSCRIBE/PSUBSCRIBE/RESET, ...)",
                ));
            }
        }
        let deadline = Instant::now() + Duration::from_millis(self.inner.config.command_timeout_ms);
        let mut attempt = 0;
        loop {
            attempt += 1;
            let (mut conn, _permit) = self.acquire(deadline).await?;
            // Send MULTI first and await +OK before queueing anything, so a
            // rejected MULTI can never execute commands non-atomically.
            let mut written = false;
            let multi = conn
                .send_and_recv_tracked(&[b"MULTI"], deadline, &mut written)
                .await;
            let multi = match multi {
                Ok(v) => v,
                Err(err) => {
                    drop(conn);
                    // Retry only if nothing could have been written.
                    let retryable = !written
                        && matches!(
                            err.kind(),
                            crate::error::MessagingErrorKind::Io
                                | crate::error::MessagingErrorKind::Closed
                        );
                    if retryable && attempt == 1 {
                        continue;
                    }
                    return Err(err);
                }
            };
            if matches!(multi, RespValue::Push(_)) {
                drop(conn);
                return Err(MessagingError::protocol(
                    "unexpected RESP3 push frame on MULTI",
                ));
            }
            if let Some(err) = multi.into_redacted_error() {
                // MULTI errored: never re-pool — the socket may be in an
                // unknown transaction state. Only a clean +OK / EXEC
                // Array|Null may return the connection to the pool.
                drop(conn);
                return Err(err);
            }
            if !matches!(&multi, RespValue::SimpleString(s) if s == "OK") {
                drop(conn);
                return Err(MessagingError::protocol("unexpected MULTI reply"));
            }
            // Queue commands; any failure from here drops the connection
            // (never returned to pool mid-transaction) and never retries.
            let mut qwritten = false;
            let queued = conn
                .send_pipeline_tracked(commands, deadline, &mut qwritten)
                .await;
            if let Err(err) = queued {
                drop(conn);
                return Err(err);
            }
            let mut ewritten = false;
            let exec = conn
                .send_and_recv_tracked(&[b"EXEC"], deadline, &mut ewritten)
                .await;
            match exec {
                Ok(v) => {
                    // Only a clean EXEC (Array of results, or Null for a
                    // WATCH-aborted transaction) proves the connection left
                    // MULTI state. An EXEC error reply (EXECABORT / proxy
                    // error) or any other unexpected reply may leave the
                    // socket in a stuck transaction, so it is dropped
                    // instead of returning to the pool.
                    if matches!(v, RespValue::Array(_) | RespValue::Null) {
                        self.release(conn).await;
                        return Ok(v);
                    }
                    let err = v
                        .into_redacted_error()
                        .unwrap_or_else(|| MessagingError::protocol("unexpected EXEC reply"));
                    drop(conn);
                    return Err(err);
                }
                Err(err) => {
                    drop(conn);
                    return Err(err);
                }
            }
        }
    }

    /// Executes a batch of commands in a single pipeline round-trip.
    ///
    /// All commands run on one connection, so embedding
    /// `MULTI`…`EXEC` is the supported raw transaction escape hatch.
    /// `AUTH`/`HELLO` inside a pipeline are rejected (use `connect()`
    /// credentials). Replies share one cumulative decode budget.
    pub async fn pipeline(
        &self,
        commands: &[Vec<Vec<u8>>],
    ) -> Result<Vec<RespValue>, MessagingError> {
        if commands.is_empty() {
            return Ok(Vec::new());
        }
        if commands.len() > MAX_PIPELINE_COMMANDS {
            return Err(MessagingError::limit(
                "Redis pipeline exceeds maximum of 10000 commands",
            ));
        }
        for c in commands {
            if c.first().is_some_and(|cmd| is_auth_command(cmd)) {
                return Err(MessagingError::config(
                    "AUTH/HELLO must use connect() credentials, not pipeline()",
                ));
            }
        }
        let has_stateful = commands
            .iter()
            .any(|args| args.first().is_some_and(|cmd| is_stateful_command(cmd)));
        let deadline = Instant::now() + Duration::from_millis(self.inner.config.command_timeout_ms);
        let mut attempt = 0;
        loop {
            attempt += 1;
            let (mut conn, _permit) = self.acquire(deadline).await?;
            let mut written = false;
            let res = conn
                .send_pipeline_tracked(commands, deadline, &mut written)
                .await;
            match res {
                Ok(vals) => {
                    if has_stateful {
                        drop(conn);
                    } else {
                        self.release(conn).await;
                    }
                    return Ok(vals);
                }
                Err(err) => {
                    drop(conn);
                    let retryable = !written
                        && matches!(
                            err.kind(),
                            crate::error::MessagingErrorKind::Io
                                | crate::error::MessagingErrorKind::Closed
                        );
                    if retryable && attempt == 1 {
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }

    /// Opens a dedicated Pub/Sub connection, subscribes to `channels`, and waits for
    /// subscription acknowledgments before returning.
    ///
    /// The subscription socket is charged against the pool semaphore, so
    /// total sockets per client never exceed `max_connections`. Queued
    /// messages are bounded by both count ([`MAX_SUB_QUEUE`]) and bytes
    /// ([`MAX_SUB_QUEUE_BYTES`]); overflow terminates the subscription
    /// with a `VAEL_REDIS_LIMIT` error surfaced from `next()`.
    pub async fn subscribe(
        &self,
        channels: Vec<Vec<u8>>,
    ) -> Result<RedisSubscription, MessagingError> {
        self.subscribe_impl(channels, false).await
    }

    /// Pattern subscription (`PSUBSCRIBE`); messages arrive via `pmessage`
    /// frames and `PubSubMessage.channel` holds the concrete channel.
    pub async fn psubscribe(
        &self,
        patterns: Vec<Vec<u8>>,
    ) -> Result<RedisSubscription, MessagingError> {
        self.subscribe_impl(patterns, true).await
    }

    async fn subscribe_impl(
        &self,
        channels: Vec<Vec<u8>>,
        pattern: bool,
    ) -> Result<RedisSubscription, MessagingError> {
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("Redis client is closed"));
        }
        if channels.is_empty() || channels.len() > 1024 {
            return Err(MessagingError::config(
                "subscribe requires between 1 and 1024 channels",
            ));
        }
        for ch in &channels {
            if ch.is_empty() || ch.len() > 16 * 1024 {
                return Err(MessagingError::config(
                    "channel name must be between 1 and 16384 bytes",
                ));
            }
        }

        let deadline = Instant::now() + Duration::from_millis(self.inner.config.connect_timeout_ms);
        // Charge the dedicated socket against the pool budget, evicting idle.
        let permit = self.acquire_dedicated(deadline).await?;
        let mut conn = open_and_handshake(&self.inner.config, deadline).await?;

        let verb: &[u8] = if pattern { b"PSUBSCRIBE" } else { b"SUBSCRIBE" };
        let mut cmd = Vec::with_capacity(channels.len() + 1);
        cmd.push(verb);
        for ch in &channels {
            cmd.push(ch.as_slice());
        }
        let mut encoded = Vec::new();
        encode_command(&cmd, &mut encoded)?;
        tokio::time::timeout_at(deadline, async {
            conn.writer
                .write_all(&encoded)
                .await
                .map_err(|_| MessagingError::io("Redis subscribe write failed"))?;
            conn.writer
                .flush()
                .await
                .map_err(|_| MessagingError::io("Redis subscribe flush failed"))?;
            Ok::<(), MessagingError>(())
        })
        .await
        .map_err(|_| MessagingError::timeout("Redis subscribe timed out"))??;

        let (msg_tx, msg_rx) = mpsc::channel::<PubSubMessage>(MAX_SUB_QUEUE);
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let reason: Arc<std::sync::Mutex<Option<MessagingError>>> =
            Arc::new(std::sync::Mutex::new(None));
        let mut confirmed = 0usize;
        let expected = channels.len();
        while confirmed < expected {
            let frame = tokio::time::timeout_at(deadline, decode_resp_value(&mut conn.reader))
                .await
                .map_err(|_| MessagingError::timeout("Redis subscribe ack timed out"))??;
            if let Some(err) = frame.into_redacted_error() {
                return Err(err);
            }
            match parse_pubsub_frame(frame) {
                Some(PubSubFrame::SubscribeAck) => {
                    confirmed += 1;
                }
                Some(PubSubFrame::Message(msg)) => {
                    let size = msg.channel.len() + msg.message.len();
                    let cur = queued_bytes.load(Ordering::Acquire);
                    if cur + size > MAX_SUB_QUEUE_BYTES {
                        return Err(MessagingError::limit(
                            "Redis subscription slow consumer: byte budget exceeded",
                        ));
                    }
                    // Charge BEFORE send; roll back on failure.
                    queued_bytes.fetch_add(size, Ordering::AcqRel);
                    if let Err(e) = msg_tx.try_send(msg) {
                        queued_bytes.fetch_sub(size, Ordering::AcqRel);
                        let _ = e;
                        return Err(MessagingError::limit(
                            "Redis subscription slow consumer: queue full during subscribe",
                        ));
                    }
                }
                _ => {}
            }
        }

        let (cmd_tx, mut cmd_rx) = mpsc::channel::<SubWriteCmd>(64);
        let closed = Arc::new(AtomicBool::new(false));
        // Persistent close signal (watch state, not Notify): a busy writer
        // cannot miss it because the `true` state stays observable.
        let (close_watch_tx, close_watch_rx) = watch::channel(false);
        let closed_task = closed.clone();
        let watch_task = close_watch_tx.clone();
        let queued_task = queued_bytes.clone();
        let reason_task = reason.clone();
        // Shared subscription pool permit: released only when BOTH the
        // reader and writer tasks (each holding a clone) have exited and
        // dropped their TCP halves.
        let permit = Arc::new(permit);
        let reader_abort: Arc<std::sync::Mutex<Option<tokio::task::AbortHandle>>> =
            Arc::new(std::sync::Mutex::new(None));
        let writer_abort: Arc<std::sync::Mutex<Option<tokio::task::AbortHandle>>> =
            Arc::new(std::sync::Mutex::new(None));
        // The reader also listens on the close watch so a silent peer can
        // never strand it (and its pool permit) in a pending decode.
        let mut reader_close_rx = close_watch_tx.subscribe();
        let unsub_verb: &[u8] = if pattern {
            b"PUNSUBSCRIBE"
        } else {
            b"UNSUBSCRIBE"
        };
        let unsub_verb_owned: Vec<u8> = unsub_verb.to_vec();

        let RedisConn {
            mut reader,
            mut writer,
            ..
        } = conn;

        // Writer task exclusively owns the write half: UNSUBSCRIBE frames are
        // written here without ever cancelling the reader's decode future.
        // It shares the pool permit (Arc) with the reader, so the permit is
        // released only after both halves are dropped. On a write/flush
        // failure it aborts the reader so the socket drops immediately.
        let writer_closed = closed.clone();
        let writer_permit = permit.clone();
        let writer_reader_abort = reader_abort.clone();
        let writer_reason = reason.clone();
        let mut close_watch_rx = close_watch_rx;
        let writer_task = tokio::spawn(async move {
            let _permit_guard = writer_permit;
            loop {
                if *close_watch_rx.borrow() {
                    break;
                }
                let cmd = tokio::select! {
                    biased;
                    _ = close_watch_rx.changed() => break,
                    c = cmd_rx.recv() => c,
                };
                match cmd {
                    Some(SubWriteCmd::Unsubscribe(unsub_channels, ack)) => {
                        let verb_slice: &[u8] = unsub_verb_owned.as_slice();
                        let mut args = Vec::with_capacity(unsub_channels.len() + 1);
                        args.push(verb_slice);
                        for ch in &unsub_channels {
                            args.push(ch.as_slice());
                        }
                        let mut buf = Vec::new();
                        let res = match encode_command(&args, &mut buf) {
                            Ok(()) => {
                                let io_res = tokio::time::timeout(Duration::from_secs(2), async {
                                    writer.write_all(&buf).await?;
                                    writer.flush().await
                                })
                                .await;
                                match io_res {
                                    Ok(Ok(())) => Ok(()),
                                    _ => Err(MessagingError::io("Redis unsubscribe write failed")),
                                }
                            }
                            Err(e) => Err(e),
                        };
                        let write_failed = res.is_err();
                        if let Err(ref res_err) = res
                            && let Ok(mut g) = writer_reason.lock()
                            && g.is_none()
                        {
                            *g = Some(res_err.clone());
                        }
                        let _ = ack.send(res);
                        if write_failed {
                            // The frame may be partially written: terminate
                            // this writer AND abort the reader so both TCP
                            // halves drop and the shared permit releases.
                            if let Ok(slot) = writer_reader_abort.lock()
                                && let Some(handle) = slot.as_ref()
                            {
                                handle.abort();
                            }
                            break;
                        }
                    }
                    Some(SubWriteCmd::Close) | None => break,
                }
            }
            writer_closed.store(true, Ordering::Release);
            let _ = tokio::time::timeout(Duration::from_secs(2), writer.shutdown()).await;
        });
        if let Ok(mut slot) = writer_abort.lock() {
            *slot = Some(writer_task.abort_handle());
        }

        // Reader task exclusively owns the BufReader. It never selects
        // against writes (so an unsubscribe can never cancel its decode
        // mid-frame), but it DOES select on the close watch: on close the
        // socket is being dropped anyway, and this guarantees a silent
        // peer cannot strand the reader (and its pool permit) forever.
        // It shares the pool permit (Arc) with the writer; the permit is
        // released only when both tasks have exited.
        let reader_permit = permit.clone();
        let task = tokio::spawn(async move {
            let _permit_guard = reader_permit;
            let set_reason = |r: &Arc<std::sync::Mutex<Option<MessagingError>>>,
                              e: MessagingError| {
                if let Ok(mut g) = r.lock()
                    && g.is_none()
                {
                    *g = Some(e);
                }
            };
            loop {
                if *reader_close_rx.borrow() {
                    break;
                }
                let decoded = tokio::select! {
                    biased;
                    _ = reader_close_rx.changed() => break,
                    frame = decode_resp_value(&mut reader) => frame,
                };
                match decoded {
                    Ok(frame) => match parse_pubsub_frame(frame) {
                        Some(PubSubFrame::Message(msg)) => {
                            let size = msg.channel.len() + msg.message.len();
                            let cur = queued_task.load(Ordering::Acquire);
                            if cur + size > MAX_SUB_QUEUE_BYTES {
                                set_reason(
                                    &reason_task,
                                    MessagingError::limit(
                                        "Redis subscription slow consumer: byte budget exceeded",
                                    ),
                                );
                                break;
                            }
                            // Charge BEFORE send; roll back on failure.
                            queued_task.fetch_add(size, Ordering::AcqRel);
                            if msg_tx.try_send(msg).is_err() {
                                queued_task.fetch_sub(size, Ordering::AcqRel);
                                set_reason(
                                    &reason_task,
                                    MessagingError::limit(
                                        "Redis subscription slow consumer: queue full",
                                    ),
                                );
                                break;
                            }
                        }
                        Some(PubSubFrame::UnsubscribeAck { remaining: 0 }) => {
                            break;
                        }
                        _ => {}
                    },
                    Err(e) => {
                        set_reason(&reason_task, e);
                        break;
                    }
                }
            }
            closed_task.store(true, Ordering::Release);
            // Persistent watch signal for the writer (cannot be missed).
            let _ = watch_task.send(true);
            drop(reader);
            drop(_permit_guard);
        });
        if let Ok(mut slot) = reader_abort.lock() {
            *slot = Some(task.abort_handle());
        }

        Ok(RedisSubscription {
            rx: Mutex::new(msg_rx),
            cmd_tx,
            closed,
            close_watch: close_watch_tx,
            task: Mutex::new(Some(task)),
            writer_task: Mutex::new(Some(writer_task)),
            reader_abort,
            writer_abort,
            queued_bytes,
            reason,
            _pool_permit: None,
        })
    }

    /// Closes the pool and drops all idle connections.
    pub async fn close(&self) {
        if self.inner.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.inner.semaphore.close();
        let mut idle = self.inner.idle.lock().await;
        idle.clear();
    }

    /// Acquires a pool permit for a dedicated socket, evicting idle pooled
    /// sockets so idle + active never exceeds `max_connections`.
    async fn acquire_dedicated(
        &self,
        deadline: Instant,
    ) -> Result<tokio::sync::OwnedSemaphorePermit, MessagingError> {
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("Redis client is closed"));
        }
        let permit =
            tokio::time::timeout_at(deadline, self.inner.semaphore.clone().acquire_owned())
                .await
                .map_err(|_| MessagingError::timeout("Redis pool acquire timed out"))?
                .map_err(|_| MessagingError::closed("Redis client is closed"))?;
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("Redis client is closed"));
        }
        loop {
            let evicted = {
                let mut idle = self.inner.idle.lock().await;
                if idle.len() > self.inner.semaphore.available_permits() {
                    idle.pop()
                } else {
                    None
                }
            };
            match evicted {
                Some(conn) => drop(conn),
                None => break,
            }
        }
        Ok(permit)
    }

    async fn acquire(
        &self,
        deadline: Instant,
    ) -> Result<(RedisConn, tokio::sync::SemaphorePermit<'_>), MessagingError> {
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("Redis client is closed"));
        }
        let permit = tokio::time::timeout_at(deadline, self.inner.semaphore.acquire())
            .await
            .map_err(|_| MessagingError::timeout("Redis pool acquire timed out"))?
            .map_err(|_| MessagingError::closed("Redis client is closed"))?;
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("Redis client is closed"));
        }
        loop {
            let existing = {
                let mut idle = self.inner.idle.lock().await;
                idle.pop()
            };
            match existing {
                None => {
                    let conn = open_and_handshake(&self.inner.config, deadline).await?;
                    return Ok((conn, permit));
                }
                Some(mut conn) => {
                    if conn.idle_since.elapsed() > MAX_IDLE_CONN_AGE {
                        drop(conn);
                        continue;
                    }
                    if !conn.looks_alive().await {
                        drop(conn);
                        continue;
                    }
                    conn.idle_since = Instant::now();
                    return Ok((conn, permit));
                }
            }
        }
    }

    async fn release(&self, mut conn: RedisConn) {
        if self.inner.closed.load(Ordering::Acquire) {
            drop(conn);
            return;
        }
        conn.idle_since = Instant::now();
        let mut idle = self.inner.idle.lock().await;
        if !self.inner.closed.load(Ordering::Acquire)
            && idle.len() < self.inner.config.max_connections
        {
            idle.push(conn);
        }
    }
}

/// Message received on a Redis Pub/Sub subscription.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PubSubMessage {
    /// Channel name bytes.
    pub channel: Vec<u8>,
    /// Payload bytes.
    pub message: Vec<u8>,
}

enum SubWriteCmd {
    Unsubscribe(
        Vec<Vec<u8>>,
        tokio::sync::oneshot::Sender<Result<(), MessagingError>>,
    ),
    Close,
}

enum PubSubFrame {
    SubscribeAck,
    UnsubscribeAck { remaining: i64 },
    Message(PubSubMessage),
}

fn parse_pubsub_frame(frame: RespValue) -> Option<PubSubFrame> {
    let items = match frame {
        RespValue::Array(items) | RespValue::Push(items) => items,
        _ => return None,
    };
    let kind_bytes = match items.first() {
        Some(RespValue::BulkString(b)) => b.as_slice(),
        Some(RespValue::SimpleString(s)) => s.as_bytes(),
        _ => return None,
    };
    match kind_bytes {
        b"subscribe" | b"psubscribe" => Some(PubSubFrame::SubscribeAck),
        b"unsubscribe" | b"punsubscribe" => {
            let remaining = match items.get(2) {
                Some(RespValue::Integer(n)) => *n,
                _ => 0,
            };
            Some(PubSubFrame::UnsubscribeAck { remaining })
        }
        b"message" => {
            let ch = extract_bytes(items.get(1)?)?;
            let msg = extract_bytes(items.get(2)?)?;
            Some(PubSubFrame::Message(PubSubMessage {
                channel: ch,
                message: msg,
            }))
        }
        b"pmessage" => {
            let ch = extract_bytes(items.get(2)?)?;
            let msg = extract_bytes(items.get(3)?)?;
            Some(PubSubFrame::Message(PubSubMessage {
                channel: ch,
                message: msg,
            }))
        }
        _ => None,
    }
}

fn extract_bytes(val: &RespValue) -> Option<Vec<u8>> {
    match val {
        RespValue::BulkString(b) => Some(b.clone()),
        RespValue::SimpleString(s) => Some(s.as_bytes().to_vec()),
        RespValue::VerbatimString { data, .. } => Some(data.clone()),
        _ => None,
    }
}

/// Dedicated Redis Pub/Sub subscription handle.
pub struct RedisSubscription {
    rx: Mutex<mpsc::Receiver<PubSubMessage>>,
    cmd_tx: mpsc::Sender<SubWriteCmd>,
    closed: Arc<AtomicBool>,
    close_watch: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
    writer_task: Mutex<Option<JoinHandle<()>>>,
    reader_abort: Arc<std::sync::Mutex<Option<tokio::task::AbortHandle>>>,
    writer_abort: Arc<std::sync::Mutex<Option<tokio::task::AbortHandle>>>,
    queued_bytes: Arc<AtomicUsize>,
    reason: Arc<std::sync::Mutex<Option<MessagingError>>>,
    _pool_permit: Option<OwnedSemaphorePermit>,
}

impl RedisSubscription {
    /// Awaits the next published message.
    ///
    /// Returns `Ok(None)` on a clean end (explicit unsubscribe/close).
    /// Abnormal termination (slow-consumer overflow, protocol/IO failure)
    /// returns the recorded termination error instead of silently ending.
    pub async fn next(&self) -> Result<Option<PubSubMessage>, MessagingError> {
        let msg = {
            let mut rx = self.rx.lock().await;
            rx.recv().await
        };
        match msg {
            Some(m) => {
                let size = m.channel.len() + m.message.len();
                self.queued_bytes.fetch_sub(
                    size.min(self.queued_bytes.load(Ordering::Acquire)),
                    Ordering::AcqRel,
                );
                Ok(Some(m))
            }
            None => {
                if let Ok(g) = self.reason.lock()
                    && let Some(ref e) = *g
                {
                    return Err(e.clone());
                }
                Ok(None)
            }
        }
    }

    /// Sends `UNSUBSCRIBE` for the given channels (or all channels if empty).
    /// Write/transport failures are propagated, never swallowed.
    pub async fn unsubscribe(&self, channels: Vec<Vec<u8>>) -> Result<(), MessagingError> {
        if self.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        let unsub_all = channels.is_empty();
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        self.cmd_tx
            .send(SubWriteCmd::Unsubscribe(channels, ack_tx))
            .await
            .map_err(|_| MessagingError::closed("Redis subscription is closed"))?;
        ack_rx.await.map_err(|_| {
            MessagingError::closed("Redis subscription task ended during unsubscribe")
        })??;
        if unsub_all {
            self.close().await;
        }
        Ok(())
    }

    /// Closes the dedicated subscription connection and stops its background task.
    pub async fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.cmd_tx.try_send(SubWriteCmd::Close);
        let _ = self.close_watch.send(true);
        // Abort the reader IMMEDIATELY, before any await: a silent peer
        // must never strand the reader task (its TCP half + shared pool
        // permit) in a pending decode — not even if this close() future
        // is cancelled/dropped mid-await below.
        if let Ok(slot) = self.reader_abort.lock()
            && let Some(handle) = slot.as_ref()
        {
            handle.abort();
        }
        if let Some(handle) = self.writer_task.lock().await.take() {
            let abort_handle = handle.abort_handle();
            if tokio::time::timeout(Duration::from_secs(2), handle)
                .await
                .is_err()
            {
                abort_handle.abort();
            }
        }
        if let Some(handle) = self.task.lock().await.take() {
            let abort_handle = handle.abort_handle();
            if tokio::time::timeout(Duration::from_secs(2), handle)
                .await
                .is_err()
            {
                abort_handle.abort();
            }
        }
    }
}

impl Drop for RedisSubscription {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.close_watch.send(true);
        // Abort via the stored handles first: this works even when a
        // concurrently-cancelled close() holds the task mutexes, so the
        // reader/writer tasks (and the shared pool permit) can never be
        // stranded on a silent peer.
        if let Ok(slot) = self.reader_abort.lock()
            && let Some(handle) = slot.as_ref()
        {
            handle.abort();
        }
        if let Ok(slot) = self.writer_abort.lock()
            && let Some(handle) = slot.as_ref()
        {
            handle.abort();
        }
        if let Ok(mut guard) = self.writer_task.try_lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
        if let Ok(mut guard) = self.task.try_lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}
