//! Pure-Rust async Redis client (RESP2 + RESP3) with bounded connection pooling.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};
use tokio::sync::{Mutex, Notify, Semaphore, mpsc};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use zeroize::Zeroizing;

use crate::error::MessagingError;
use crate::tls::{MAX_FRAME_BYTES, TransportStream, connect_stream, validate_host};

/// Default Redis TCP port.
pub const DEFAULT_REDIS_PORT: u16 = 6379;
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
        Ok(())
    }
}

/// Decoded RESP2 / RESP3 protocol value.
#[derive(Clone, Debug, PartialEq)]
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
    let prefix = raw
        .split_ascii_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-');
    if !prefix.is_empty()
        && prefix.len() <= 24
        && prefix
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        if prefix == "NOAUTH" || prefix == "WRONGPASS" {
            return MessagingError::auth("Redis authentication failed");
        }
        MessagingError::server_sanitized(format!("Redis command rejected by server ({prefix})"))
    } else {
        MessagingError::server("Redis command rejected by server")
    }
}

fn is_hello_unsupported(raw: &str) -> bool {
    let upper = raw.to_ascii_uppercase();
    upper.contains("UNKNOWN COMMAND") || upper.starts_with("NOPROTO")
}

/// Encodes one Redis command (array of bulk strings) into `out`, enforcing [`MAX_FRAME_BYTES`].
pub fn encode_command<B: AsRef<[u8]>>(args: &[B], out: &mut Vec<u8>) -> Result<(), MessagingError> {
    if args.is_empty() || args.len() > MAX_COLLECTION_LEN {
        return Err(MessagingError::config(
            "Redis command must contain at least one argument",
        ));
    }
    let header = format!("*{}\r\n", args.len());
    ensure_frame_capacity(out.len(), header.len())?;
    out.extend_from_slice(header.as_bytes());
    for arg in args {
        let slice = arg.as_ref();
        if slice.len() > MAX_FRAME_BYTES {
            return Err(MessagingError::limit(
                "Redis command argument exceeds 16 MiB frame limit",
            ));
        }
        let prefix = format!("${}\r\n", slice.len());
        ensure_frame_capacity(out.len(), prefix.len() + slice.len() + 2)?;
        out.extend_from_slice(prefix.as_bytes());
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
const MAX_DECODE_NODES: usize = 100_000;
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

/// Decodes a single RESP2/RESP3 value from `reader` with recursion bounded to [`MAX_RESP_DEPTH`].
pub fn decode_resp_value<'a, R: AsyncBufReadExt + Unpin + Send>(
    reader: &'a mut R,
) -> Pin<Box<dyn Future<Output = Result<RespValue, MessagingError>> + Send + 'a>> {
    Box::pin(async move {
        let mut budget = DecodeBudget::default();
        decode_resp_inner(reader, 0, &mut budget).await
    })
}

fn decode_resp_inner<'a, R: AsyncBufReadExt + Unpin + Send>(
    reader: &'a mut R,
    depth: usize,
    budget: &'a mut DecodeBudget,
) -> Pin<Box<dyn Future<Output = Result<RespValue, MessagingError>> + Send + 'a>> {
    Box::pin(async move {
        if depth > MAX_RESP_DEPTH {
            return Err(MessagingError::limit(
                "RESP nesting depth exceeds maximum of 32",
            ));
        }
        loop {
            budget.consume_node()?;
            let line = read_crlf_line(reader).await?;
            budget.consume_bytes(line.len())?;
            if line.is_empty() {
                return Err(MessagingError::protocol("empty RESP frame header"));
            }
            let prefix = line[0];
            let rest = &line[1..];
            match prefix {
                b'+' => {
                    let s = String::from_utf8(rest.to_vec())
                        .map_err(|_| MessagingError::protocol("invalid UTF-8 in simple string"))?;
                    return Ok(RespValue::SimpleString(s));
                }
                b'-' => {
                    let s = String::from_utf8(rest.to_vec())
                        .map_err(|_| MessagingError::protocol("invalid UTF-8 in simple error"))?;
                    return Ok(RespValue::SimpleError(s));
                }
                b':' => {
                    let s = std::str::from_utf8(rest)
                        .map_err(|_| MessagingError::protocol("invalid UTF-8 in integer"))?;
                    let n = s
                        .parse::<i64>()
                        .map_err(|_| MessagingError::protocol("invalid RESP integer"))?;
                    return Ok(RespValue::Integer(n));
                }
                b'$' => {
                    let len = parse_signed_len(rest)?;
                    if len == -1 {
                        return Ok(RespValue::Null);
                    }
                    if len < 0 {
                        return Err(MessagingError::protocol("negative RESP bulk length"));
                    }
                    budget.consume_bytes(len as usize)?;
                    let buf = read_exact_bulk(reader, len as usize).await?;
                    return Ok(RespValue::BulkString(buf));
                }
                b'*' => {
                    let count = parse_signed_len(rest)?;
                    if count == -1 {
                        return Ok(RespValue::Null);
                    }
                    if count < 0 {
                        return Err(MessagingError::protocol("negative RESP array count"));
                    }
                    let count = count as usize;
                    if count > MAX_COLLECTION_LEN {
                        return Err(MessagingError::limit("RESP array exceeds element limit"));
                    }
                    let mut items = Vec::with_capacity(count.min(1024));
                    for _ in 0..count {
                        items.push(decode_resp_inner(reader, depth + 1, budget).await?);
                    }
                    return Ok(RespValue::Array(items));
                }
                b'_' => {
                    if !rest.is_empty() {
                        return Err(MessagingError::protocol("malformed RESP3 null frame"));
                    }
                    return Ok(RespValue::Null);
                }
                b'#' => match rest {
                    b"t" => return Ok(RespValue::Boolean(true)),
                    b"f" => return Ok(RespValue::Boolean(false)),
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
                    return Ok(RespValue::Double(v));
                }
                b'(' => {
                    let s = std::str::from_utf8(rest)
                        .map_err(|_| MessagingError::protocol("invalid UTF-8 in bignumber"))?;
                    let digits = s.strip_prefix('-').unwrap_or(s);
                    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(MessagingError::protocol("invalid RESP3 big number"));
                    }
                    return Ok(RespValue::BigNumber(s.to_owned()));
                }
                b'!' => {
                    let len = parse_signed_len(rest)?;
                    if len < 0 {
                        return Err(MessagingError::protocol("negative RESP3 bulk error length"));
                    }
                    budget.consume_bytes(len as usize)?;
                    let buf = read_exact_bulk(reader, len as usize).await?;
                    return Ok(RespValue::BulkError(buf));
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
                    return Ok(RespValue::VerbatimString { format, data });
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
                    let mut entries = Vec::with_capacity(count.min(1024));
                    for _ in 0..count {
                        let k = decode_resp_inner(reader, depth + 1, budget).await?;
                        let v = decode_resp_inner(reader, depth + 1, budget).await?;
                        entries.push((k, v));
                    }
                    return Ok(RespValue::Map(entries));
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
                    let mut items = Vec::with_capacity(count.min(1024));
                    for _ in 0..count {
                        items.push(decode_resp_inner(reader, depth + 1, budget).await?);
                    }
                    return Ok(RespValue::Set(items));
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
                    let mut items = Vec::with_capacity(count.min(1024));
                    for _ in 0..count {
                        items.push(decode_resp_inner(reader, depth + 1, budget).await?);
                    }
                    return Ok(RespValue::Push(items));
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
                    for _ in 0..count {
                        let _ = decode_resp_inner(reader, depth + 1, budget).await?;
                        let _ = decode_resp_inner(reader, depth + 1, budget).await?;
                    }
                }
                _ => return Err(MessagingError::protocol("unknown RESP type prefix")),
            }
        }
    })
}

struct RedisConn {
    reader: BufReader<ReadHalf<TransportStream>>,
    writer: WriteHalf<TransportStream>,
}

impl RedisConn {
    async fn send_and_recv(
        &mut self,
        args: &[&[u8]],
        deadline: Instant,
    ) -> Result<RespValue, MessagingError> {
        let mut buf = Zeroizing::new(Vec::new());
        encode_command(args, &mut buf)?;
        tokio::time::timeout_at(deadline, async {
            self.writer
                .write_all(&buf)
                .await
                .map_err(|_| MessagingError::io("Redis socket write failed"))?;
            self.writer
                .flush()
                .await
                .map_err(|_| MessagingError::io("Redis socket flush failed"))?;
            decode_resp_value(&mut self.reader).await
        })
        .await
        .map_err(|_| MessagingError::timeout("Redis command timed out"))?
    }

    async fn send_pipeline(
        &mut self,
        commands: &[Vec<Vec<u8>>],
        deadline: Instant,
    ) -> Result<Vec<RespValue>, MessagingError> {
        let mut buf = Zeroizing::new(Vec::new());
        for cmd in commands {
            let slices: Vec<&[u8]> = cmd.iter().map(Vec::as_slice).collect();
            encode_command(&slices, &mut buf)?;
        }
        tokio::time::timeout_at(deadline, async {
            self.writer
                .write_all(&buf)
                .await
                .map_err(|_| MessagingError::io("Redis pipeline write failed"))?;
            self.writer
                .flush()
                .await
                .map_err(|_| MessagingError::io("Redis pipeline flush failed"))?;
            let mut replies = Vec::with_capacity(commands.len().min(1024));
            for _ in 0..commands.len() {
                let v = decode_resp_value(&mut self.reader).await?;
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
        .map_err(|_| MessagingError::timeout("Redis pipeline timed out"))?
    }
}

async fn open_and_handshake(
    config: &RedisConfig,
    deadline: Instant,
) -> Result<RedisConn, MessagingError> {
    let stream = connect_stream(&config.host, config.port, config.tls, deadline).await?;
    let (read_half, write_half) = tokio::io::split(stream);
    let mut conn = RedisConn {
        reader: BufReader::new(read_half),
        writer: write_half,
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
                    } else {
                        return Err(MessagingError::auth("Redis authentication failed"));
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

    Ok(conn)
}

/// Pooled async Redis client over TCP or verified `rustls` TLS.
#[derive(Clone)]
pub struct RedisClient {
    inner: Arc<RedisPoolInner>,
}

struct RedisPoolInner {
    config: RedisConfig,
    semaphore: Semaphore,
    idle: Mutex<Vec<RedisConn>>,
    closed: AtomicBool,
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
            semaphore: Semaphore::new(max_conns),
            idle: Mutex::new(vec![initial]),
            closed: AtomicBool::new(false),
        });
        Ok(Self { inner })
    }

    /// Executes a single Redis command and returns the decoded RESP value.
    ///
    /// Server-side `SimpleError`/`BulkError` replies are converted to [`MessagingError`]
    /// while keeping the underlying pooled connection reusable. Transport, protocol,
    /// or timeout failures discard the connection cleanly.
    pub async fn command(&self, args: &[Vec<u8>]) -> Result<RespValue, MessagingError> {
        if args.is_empty() {
            return Err(MessagingError::config(
                "Redis command must contain at least one argument",
            ));
        }
        let deadline = Instant::now() + Duration::from_millis(self.inner.config.command_timeout_ms);
        let (mut conn, _permit) = self.acquire(deadline).await?;
        let slices: Vec<&[u8]> = args.iter().map(Vec::as_slice).collect();
        let stateful = is_stateful_command(&args[0]);
        let res = conn.send_and_recv(&slices, deadline).await;
        match res {
            Ok(RespValue::Push(_)) => {
                drop(conn);
                Err(MessagingError::protocol(
                    "unexpected RESP3 push frame on pooled connection",
                ))
            }
            Ok(val) => {
                if !stateful {
                    self.release(conn).await;
                } else {
                    drop(conn);
                }
                if let Some(err) = val.into_redacted_error() {
                    return Err(err);
                }
                Ok(val)
            }
            Err(err) => {
                // Dirty/errored/timed-out connection is dropped and not returned to the pool.
                drop(conn);
                Err(err)
            }
        }
    }

    /// Executes a batch of commands in a single pipeline round-trip.
    pub async fn pipeline(
        &self,
        commands: &[Vec<Vec<u8>>],
    ) -> Result<Vec<RespValue>, MessagingError> {
        if commands.is_empty() {
            return Ok(Vec::new());
        }
        if commands.len() > MAX_COLLECTION_LEN {
            return Err(MessagingError::limit(
                "Redis pipeline exceeds command limit",
            ));
        }
        let has_stateful = commands
            .iter()
            .any(|args| args.first().is_some_and(|cmd| is_stateful_command(cmd)));
        let deadline = Instant::now() + Duration::from_millis(self.inner.config.command_timeout_ms);
        let (mut conn, _permit) = self.acquire(deadline).await?;
        let res = conn.send_pipeline(commands, deadline).await;
        match res {
            Ok(vals) => {
                if has_stateful {
                    drop(conn);
                } else {
                    self.release(conn).await;
                }
                Ok(vals)
            }
            Err(err) => {
                drop(conn);
                Err(err)
            }
        }
    }

    /// Opens a dedicated Pub/Sub connection, subscribes to `channels`, and waits for
    /// subscription acknowledgments before returning.
    pub async fn subscribe(
        &self,
        channels: Vec<Vec<u8>>,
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
        let mut conn = open_and_handshake(&self.inner.config, deadline).await?;

        let mut cmd = Vec::with_capacity(channels.len() + 1);
        cmd.push(b"SUBSCRIBE".as_slice());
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
                    let _ = msg_tx.try_send(msg);
                }
                _ => {}
            }
        }

        let (cmd_tx, mut cmd_rx) = mpsc::channel::<SubWriteCmd>(64);
        let closed = Arc::new(AtomicBool::new(false));
        let close_notify = Arc::new(Notify::new());
        let closed_task = closed.clone();
        let notify_task = close_notify.clone();

        let RedisConn {
            mut reader,
            mut writer,
        } = conn;

        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    _ = notify_task.notified() => {
                        break;
                    }
                    cmd = cmd_rx.recv() => {
                        match cmd {
                            Some(SubWriteCmd::Unsubscribe(unsub_channels, ack)) => {
                                let mut args = Vec::with_capacity(unsub_channels.len() + 1);
                                args.push(b"UNSUBSCRIBE".as_slice());
                                for ch in &unsub_channels {
                                    args.push(ch.as_slice());
                                }
                                let mut buf = Vec::new();
                                let res = match encode_command(&args, &mut buf) {
                                    Ok(()) => {
                                        let io_res = tokio::time::timeout(
                                            Duration::from_secs(2),
                                            async {
                                                writer.write_all(&buf).await?;
                                                writer.flush().await
                                            },
                                        )
                                        .await;
                                        match io_res {
                                            Ok(Ok(())) => Ok(()),
                                            _ => Err(MessagingError::io(
                                                "Redis unsubscribe write failed",
                                            )),
                                        }
                                    }
                                    Err(e) => Err(e),
                                };
                                let _ = ack.send(res);
                            }
                            Some(SubWriteCmd::Close) | None => break,
                        }
                    }
                    frame_res = decode_resp_value(&mut reader) => {
                        match frame_res {
                            Ok(frame) => {
                                match parse_pubsub_frame(frame) {
                                    Some(PubSubFrame::Message(msg)) => {
                                        if msg_tx.try_send(msg).is_err() {
                                            break;
                                        }
                                    }
                                    Some(PubSubFrame::UnsubscribeAck { remaining: 0 }) => {
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                            Err(_) => break,
                        }
                    }
                }
            }
            closed_task.store(true, Ordering::Release);
            let _ = tokio::time::timeout(Duration::from_secs(2), writer.shutdown()).await;
        });

        Ok(RedisSubscription {
            rx: Mutex::new(msg_rx),
            cmd_tx,
            closed,
            close_notify,
            task: Mutex::new(Some(task)),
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
        let existing = {
            let mut idle = self.inner.idle.lock().await;
            idle.pop()
        };
        let conn = match existing {
            Some(c) => c,
            None => open_and_handshake(&self.inner.config, deadline).await?,
        };
        Ok((conn, permit))
    }

    async fn release(&self, conn: RedisConn) {
        if self.inner.closed.load(Ordering::Acquire) {
            drop(conn);
            return;
        }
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
        b"subscribe" => Some(PubSubFrame::SubscribeAck),
        b"unsubscribe" => {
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
    close_notify: Arc<Notify>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl RedisSubscription {
    /// Awaits the next published message, or returns `None` when closed/unsubscribed.
    pub async fn next(&self) -> Option<PubSubMessage> {
        let mut rx = self.rx.lock().await;
        rx.recv().await
    }

    /// Sends `UNSUBSCRIBE` for the given channels (or all channels if empty).
    pub async fn unsubscribe(&self, channels: Vec<Vec<u8>>) -> Result<(), MessagingError> {
        if self.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        let unsub_all = channels.is_empty();
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        if self
            .cmd_tx
            .send(SubWriteCmd::Unsubscribe(channels, ack_tx))
            .await
            .is_err()
        {
            return Ok(());
        }
        let _ = ack_rx.await;
        if unsub_all {
            self.close().await;
        }
        Ok(())
    }

    /// Closes the dedicated subscription connection and stops its background task.
    pub async fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.cmd_tx.try_send(SubWriteCmd::Close);
        self.close_notify.notify_waiters();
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
        self.close_notify.notify_waiters();
        if let Ok(mut guard) = self.task.try_lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}
