//! Pure-Rust async AMQP 0-9-1 client over TCP or verified `rustls` TLS.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Mutex, Notify, Semaphore, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use zeroize::Zeroizing;

use crate::error::MessagingError;
use crate::tls::{MAX_FRAME_BYTES, TlsClientOptions, connect_stream_with, validate_host};

/// Default plaintext AMQP 0-9-1 port.
pub const DEFAULT_AMQP_PORT: u16 = 5672;
/// Default TLS AMQPS port.
pub const DEFAULT_AMQPS_PORT: u16 = 5671;
/// AMQP 0-9-1 protocol header bytes.
pub const AMQP_PROTOCOL_HEADER: [u8; 8] = *b"AMQP\x00\x00\x09\x01";
/// AMQP Method frame type.
pub const FRAME_METHOD: u8 = 1;
/// AMQP Content Header frame type.
pub const FRAME_HEADER: u8 = 2;
/// AMQP Content Body frame type.
pub const FRAME_BODY: u8 = 3;
/// AMQP Heartbeat frame type.
pub const FRAME_HEARTBEAT: u8 = 8;
/// AMQP frame-end sentinel byte.
pub const FRAME_END: u8 = 0xCE;
/// Minimum negotiated AMQP `frame_max`.
pub const MIN_FRAME_MAX: u32 = 4_096;
/// Default AMQP `frame_max` (128 KiB).
pub const DEFAULT_FRAME_MAX: u32 = 131_072;
/// Maximum AMQP `frame_max` (16 MiB).
pub const MAX_FRAME_MAX: u32 = MAX_FRAME_BYTES as u32;
/// Maximum nesting depth for AMQP field tables and field arrays.
pub const MAX_FIELD_TABLE_DEPTH: usize = 16;
/// Maximum channels per AMQP connection.
pub const MAX_CHANNELS_PER_CONN: u16 = 2_048;
/// Maximum buffered deliveries per consumer.
pub const MAX_DELIVERIES_QUEUE: usize = 10_000;
/// Maximum aggregate queued delivery bytes per consumer.
pub const MAX_DELIVERY_QUEUE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum field-table/array elements decoded or encoded in one value.
pub const MAX_FIELD_TABLE_ELEMENTS: usize = 4096;
/// Maximum retained `Basic.Return` messages per channel.
pub const MAX_RETURNED_MESSAGES: usize = 64;
/// Maximum aggregate retained `Basic.Return` bytes per channel.
pub const MAX_RETURNS_BYTES: usize = 16 * 1024 * 1024;
/// Maximum aggregate in-flight incomplete content-body bytes connection-wide.
pub const MAX_INFLIGHT_BODY_BYTES: usize = 32 * 1024 * 1024;
/// Maximum aggregate publish bytes buffered in the writer queue.
pub const MAX_WRITER_QUEUE_BYTES: usize = 32 * 1024 * 1024;
/// Default AMQP heartbeat interval in seconds.
pub const DEFAULT_HEARTBEAT_SECS: u16 = 60;
/// Default connect timeout in milliseconds.
pub const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 10_000;
/// Default RPC command timeout in milliseconds.
pub const DEFAULT_COMMAND_TIMEOUT_MS: u64 = 30_000;
/// Maximum timeout in milliseconds.
pub const MAX_TIMEOUT_MS: u64 = 300_000;

/// Configuration for connecting to an AMQP 0-9-1 broker.
#[derive(Clone)]
pub struct AmqpConfig {
    /// Target hostname or IP address.
    pub host: String,
    /// Target TCP port.
    pub port: u16,
    /// Virtual host (defaults to `"/"`).
    pub vhost: String,
    /// SASL PLAIN username.
    pub username: String,
    /// SASL PLAIN password held in a zeroizing buffer.
    pub password: Zeroizing<String>,
    /// Whether to require verified TLS (`rustls` + `webpki-roots`).
    pub tls: bool,
    /// Requested heartbeat interval in seconds (`0` disables heartbeats).
    pub heartbeat_secs: u16,
    /// Requested maximum frame size in bytes (`4096..=16777216`).
    pub frame_max: u32,
    /// Connect + handshake timeout in milliseconds.
    pub connect_timeout_ms: u64,
    /// Per-RPC timeout in milliseconds.
    pub command_timeout_ms: u64,
    /// Caller-supplied TLS trust material (CA certs, mTLS cert/key, SNI override).
    pub tls_options: TlsClientOptions,
}

impl Default for AmqpConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_owned(),
            port: DEFAULT_AMQP_PORT,
            vhost: "/".to_owned(),
            username: "guest".to_owned(),
            password: Zeroizing::new("guest".to_owned()),
            tls: false,
            heartbeat_secs: DEFAULT_HEARTBEAT_SECS,
            frame_max: DEFAULT_FRAME_MAX,
            connect_timeout_ms: DEFAULT_CONNECT_TIMEOUT_MS,
            command_timeout_ms: DEFAULT_COMMAND_TIMEOUT_MS,
            tls_options: TlsClientOptions::default(),
        }
    }
}

impl fmt::Debug for AmqpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AmqpConfig")
            .field("host", &"[REDACTED]")
            .field("port", &self.port)
            .field("vhost", &self.vhost)
            .field("username", &"[REDACTED]")
            .field("password", &"[REDACTED]")
            .field("tls", &self.tls)
            .field("heartbeat_secs", &self.heartbeat_secs)
            .field("frame_max", &self.frame_max)
            .field("connect_timeout_ms", &self.connect_timeout_ms)
            .field("command_timeout_ms", &self.command_timeout_ms)
            .field("tls_options", &"[REDACTED]")
            .finish()
    }
}

impl AmqpConfig {
    fn validate(&self) -> Result<(), MessagingError> {
        validate_host(&self.host)?;
        if self.port == 0 {
            return Err(MessagingError::config("port must be between 1 and 65535"));
        }
        if self.vhost.is_empty() || self.vhost.len() > 255 || self.vhost.as_bytes().contains(&0) {
            return Err(MessagingError::config("vhost is invalid"));
        }
        if self.username.len() > 255 || self.username.as_bytes().contains(&0) {
            return Err(MessagingError::config("username is invalid"));
        }
        if self.password.as_bytes().contains(&0) {
            return Err(MessagingError::config("password must not contain NUL"));
        }
        if self.frame_max < MIN_FRAME_MAX || self.frame_max > MAX_FRAME_MAX {
            return Err(MessagingError::config(
                "frameMax must be between 4096 and 16777216",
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
        self.tls_options.validate()?;
        Ok(())
    }
}

/// AMQP 0-9-1 field-table / field-array value (bounded to [`MAX_FIELD_TABLE_DEPTH`]).
#[derive(Clone, Debug, PartialEq)]
pub enum AmqpFieldValue {
    /// Boolean (`'t'`).
    Bool(bool),
    /// Signed 8-bit integer (`'b'`).
    I8(i8),
    /// Unsigned 8-bit integer (`'B'`).
    U8(u8),
    /// Signed 16-bit integer (`'U'`; `'s'` is a short string on decode).
    I16(i16),
    /// Unsigned 16-bit integer (`'u'`).
    U16(u16),
    /// Signed 32-bit integer (`'I'`).
    I32(i32),
    /// Unsigned 32-bit integer (`'i'`).
    U32(u32),
    /// Signed 64-bit integer (`'L'`).
    I64(i64),
    /// Unsigned 64-bit integer (`'l'`).
    U64(u64),
    /// 32-bit float (`'f'`).
    F32(f32),
    /// 64-bit float (`'d'`).
    F64(f64),
    /// Scaled decimal (`'D'`).
    Decimal {
        /// Decimal scale (`0..=255`).
        scale: u8,
        /// Unscaled signed integer.
        value: i32,
    },
    /// Long string / byte array (`'S'`).
    LongString(Vec<u8>),
    /// POSIX timestamp seconds (`'T'`).
    Timestamp(u64),
    /// Nested field table (`'F'`).
    Table(Vec<(String, AmqpFieldValue)>),
    /// Field array (`'A'`).
    Array(Vec<AmqpFieldValue>),
    /// Void/null (`'V'`).
    Void,
}

/// AMQP 0-9-1 `Basic` content properties.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BasicProperties {
    /// MIME content type.
    pub content_type: Option<String>,
    /// MIME content encoding.
    pub content_encoding: Option<String>,
    /// Application headers field table.
    pub headers: Option<Vec<(String, AmqpFieldValue)>>,
    /// Delivery mode (`1` non-persistent, `2` persistent).
    pub delivery_mode: Option<u8>,
    /// Message priority (`0..=255`).
    pub priority: Option<u8>,
    /// Correlation identifier.
    pub correlation_id: Option<String>,
    /// Reply-to destination.
    pub reply_to: Option<String>,
    /// Message expiration string (ms).
    pub expiration: Option<String>,
    /// Application message identifier.
    pub message_id: Option<String>,
    /// Message timestamp (seconds).
    pub timestamp: Option<u64>,
    /// Message type name (`type`).
    pub kind: Option<String>,
    /// Creating user identifier.
    pub user_id: Option<String>,
    /// Creating application identifier.
    pub app_id: Option<String>,
    /// Deprecated cluster identifier.
    pub cluster_id: Option<String>,
}

/// Options for `Exchange.Declare`.
#[derive(Clone, Debug, Default)]
pub struct ExchangeDeclareOptions {
    /// Do not create if missing; fail if absent.
    pub passive: bool,
    /// Survive broker restarts.
    pub durable: bool,
    /// Delete when all queues unbind.
    pub auto_delete: bool,
    /// Internal exchange (not directly publishable).
    pub internal: bool,
    /// Do not wait for `Exchange.DeclareOk`.
    pub nowait: bool,
    /// Optional extension arguments table.
    pub arguments: Vec<(String, AmqpFieldValue)>,
}

/// Options for `Queue.Declare`.
#[derive(Clone, Debug, Default)]
pub struct QueueDeclareOptions {
    /// Do not create if missing; fail if absent.
    pub passive: bool,
    /// Survive broker restarts.
    pub durable: bool,
    /// Restricted to this connection and deleted on close.
    pub exclusive: bool,
    /// Delete when last consumer cancels.
    pub auto_delete: bool,
    /// Do not wait for `Queue.DeclareOk`.
    pub nowait: bool,
    /// Optional extension arguments table.
    pub arguments: Vec<(String, AmqpFieldValue)>,
}

/// Result returned by `Queue.DeclareOk`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueueDeclareOk {
    /// Queue name (server-generated if empty was passed); `None` for `nowait`.
    pub queue: Option<String>,
    /// Number of messages ready in the queue; `None` for `nowait`.
    pub message_count: Option<u32>,
    /// Number of active consumers on the queue; `None` for `nowait`.
    pub consumer_count: Option<u32>,
}

/// Options for `Basic.Consume`.
#[derive(Clone, Debug, Default)]
pub struct ConsumeOptions {
    /// Explicit consumer tag (empty lets broker assign one).
    pub consumer_tag: String,
    /// Do not deliver messages published on the same connection.
    pub no_local: bool,
    /// Broker considers messages auto-acked upon delivery.
    pub no_ack: bool,
    /// Request exclusive consumer access.
    pub exclusive: bool,
    /// Optional extension arguments table.
    pub arguments: Vec<(String, AmqpFieldValue)>,
    /// Channel prefetch count applied before consuming (`0` = unlimited).
    pub prefetch_count: u16,
}

/// Delivered message from `Basic.Deliver` or `Basic.GetOk`.
#[derive(Clone, Debug, PartialEq)]
pub struct AmqpDelivery {
    /// Consumer tag (present for `Basic.Deliver`, `None` for `Basic.GetOk`).
    pub consumer_tag: Option<String>,
    /// Channel-scoped delivery tag for `ack` / `nack`.
    pub delivery_tag: u64,
    /// True if message was previously delivered.
    pub redelivered: bool,
    /// Source exchange name.
    pub exchange: String,
    /// Routing key used for delivery.
    pub routing_key: String,
    /// Remaining message count (present on `Basic.GetOk`).
    pub message_count: Option<u32>,
    /// Basic content properties.
    pub properties: BasicProperties,
    /// Message body bytes.
    pub content: Vec<u8>,
    /// True for a `Basic.Return` of an unroutable mandatory publish.
    pub returned: bool,
    /// Broker reply code for returned messages.
    pub reply_code: Option<u16>,
}

/// Raw AMQP 0-9-1 frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AmqpFrame {
    /// Frame type (`1` Method, `2` Header, `3` Body, `8` Heartbeat).
    pub frame_type: u8,
    /// Channel id (`0` for connection-level / heartbeat).
    pub channel: u16,
    /// Frame payload bytes.
    pub payload: Vec<u8>,
}

impl AmqpFrame {
    /// Serializes this frame into AMQP 0-9-1 wire bytes (`type | channel | size | payload | 0xCE`),
    /// enforcing `payload.len() + 8 <= MAX_FRAME_BYTES`.
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), MessagingError> {
        self.encode_with_frame_max(out, MAX_FRAME_BYTES)
    }

    /// Serializes this frame enforcing `payload.len() + 8 <= frame_max`
    /// (the 8 overhead bytes are the 7-byte frame header and `0xCE` end).
    pub fn encode_with_frame_max(
        &self,
        out: &mut Vec<u8>,
        frame_max: usize,
    ) -> Result<(), MessagingError> {
        if self.payload.len().saturating_add(8) > frame_max {
            return Err(MessagingError::limit(
                "AMQP frame exceeds maximum frame size",
            ));
        }
        out.reserve(8 + self.payload.len());
        out.push(self.frame_type);
        out.extend_from_slice(&self.channel.to_be_bytes());
        out.extend_from_slice(&(self.payload.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.payload);
        out.push(FRAME_END);
        Ok(())
    }

    /// Reads and validates one AMQP 0-9-1 frame (checking `size <= max_frame` and `0xCE` frame end).
    pub async fn read_from<R: AsyncRead + Unpin>(
        reader: &mut R,
        max_frame: usize,
    ) -> Result<Self, MessagingError> {
        let mut hdr = [0u8; 7];
        match reader.read_exact(&mut hdr).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Err(MessagingError::closed("AMQP connection closed by peer"));
            }
            Err(_) => return Err(MessagingError::io("AMQP frame header read failed")),
        }
        let frame_type = hdr[0];
        let channel = u16::from_be_bytes([hdr[1], hdr[2]]);
        let size = u32::from_be_bytes([hdr[3], hdr[4], hdr[5], hdr[6]]) as usize;
        let bound = max_frame.clamp(MIN_FRAME_MAX as usize, MAX_FRAME_BYTES);
        // frame_max covers the whole frame including 7-byte header + 0xCE end.
        if size.saturating_add(8) > bound {
            return Err(MessagingError::limit(
                "AMQP frame exceeds negotiated frame_max",
            ));
        }
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(size)
            .map_err(|_| MessagingError::limit("AMQP frame allocation failed"))?;
        if size > 0 {
            // Read into reserved spare capacity instead of zero-filling first.
            tokio::io::AsyncReadExt::take(&mut *reader, size as u64)
                .read_to_end(&mut payload)
                .await
                .map_err(|_| MessagingError::io("AMQP frame payload read failed"))?;
            if payload.len() != size {
                return Err(MessagingError::io("AMQP frame payload read failed"));
            }
        }
        let mut end = [0u8; 1];
        reader
            .read_exact(&mut end)
            .await
            .map_err(|_| MessagingError::io("AMQP frame-end read failed"))?;
        if end[0] != FRAME_END {
            return Err(MessagingError::protocol(
                "invalid AMQP frame-end sentinel (expected 0xCE)",
            ));
        }
        Ok(Self {
            frame_type,
            channel,
            payload,
        })
    }
}

// ---------------------------------------------------------------------------
// Wire encoding/decoding primitives
// ---------------------------------------------------------------------------

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, len: usize) -> Result<&'a [u8], MessagingError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| MessagingError::protocol("AMQP frame cursor overflow"))?;
        if end > self.buf.len() {
            return Err(MessagingError::protocol("truncated AMQP frame payload"));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, MessagingError> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_i8(&mut self) -> Result<i8, MessagingError> {
        Ok(self.read_u8()? as i8)
    }

    fn read_u16(&mut self) -> Result<u16, MessagingError> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn read_i16(&mut self) -> Result<i16, MessagingError> {
        let b = self.read_bytes(2)?;
        Ok(i16::from_be_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, MessagingError> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_i32(&mut self) -> Result<i32, MessagingError> {
        let b = self.read_bytes(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, MessagingError> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_i64(&mut self) -> Result<i64, MessagingError> {
        let b = self.read_bytes(8)?;
        Ok(i64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_f32(&mut self) -> Result<f32, MessagingError> {
        let b = self.read_bytes(4)?;
        Ok(f32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f64(&mut self) -> Result<f64, MessagingError> {
        let b = self.read_bytes(8)?;
        Ok(f64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_shortstr(&mut self) -> Result<String, MessagingError> {
        let len = self.read_u8()? as usize;
        let bytes = self.read_bytes(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| MessagingError::protocol("invalid UTF-8 in AMQP shortstr"))
    }

    fn read_longstr(&mut self) -> Result<Vec<u8>, MessagingError> {
        let len = self.read_u32()? as usize;
        if len > MAX_FRAME_BYTES {
            return Err(MessagingError::limit("AMQP longstr exceeds 16 MiB limit"));
        }
        Ok(self.read_bytes(len)?.to_vec())
    }
}

fn write_shortstr(s: &str, out: &mut Vec<u8>) -> Result<(), MessagingError> {
    let bytes = s.as_bytes();
    if bytes.len() > 255 {
        return Err(MessagingError::limit(
            "AMQP shortstr exceeds 255 byte limit",
        ));
    }
    out.push(bytes.len() as u8);
    out.extend_from_slice(bytes);
    Ok(())
}

fn write_longstr(bytes: &[u8], out: &mut Vec<u8>) -> Result<(), MessagingError> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(MessagingError::limit("AMQP longstr exceeds 16 MiB limit"));
    }
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

/// Encodes an AMQP 0-9-1 field table with nesting bounded to [`MAX_FIELD_TABLE_DEPTH`].
pub fn encode_field_table(
    entries: &[(String, AmqpFieldValue)],
    out: &mut Vec<u8>,
) -> Result<(), MessagingError> {
    encode_table_inner(entries, out, 0)
}

/// Shared mutable encode budget: cumulative element AND byte counts across
/// the entire field-table recursion. Bytes are charged BEFORE the bytes
/// they describe are appended anywhere (including nested containers built
/// in scratch buffers), so no partial container can grow past the cap.
struct EncodeBudget {
    elements: usize,
    bytes: usize,
}

impl EncodeBudget {
    fn charge_bytes(&mut self, n: usize) -> Result<(), MessagingError> {
        self.bytes = self.bytes.checked_sub(n).ok_or_else(|| {
            MessagingError::limit("AMQP field table exceeds cumulative byte budget")
        })?;
        Ok(())
    }
}

fn encode_table_inner(
    entries: &[(String, AmqpFieldValue)],
    out: &mut Vec<u8>,
    depth: usize,
) -> Result<(), MessagingError> {
    let mut budget = EncodeBudget {
        elements: MAX_FIELD_TABLE_ELEMENTS,
        bytes: MAX_FRAME_BYTES,
    };
    encode_table_budgeted(entries, out, depth, &mut budget)
}

fn encode_table_budgeted(
    entries: &[(String, AmqpFieldValue)],
    out: &mut Vec<u8>,
    depth: usize,
    budget: &mut EncodeBudget,
) -> Result<(), MessagingError> {
    if entries.len() > MAX_FIELD_TABLE_ELEMENTS {
        return Err(MessagingError::limit(
            "AMQP field table exceeds maximum element budget",
        ));
    }
    if depth >= MAX_FIELD_TABLE_DEPTH {
        return Err(MessagingError::limit(
            "AMQP field table nesting depth exceeds maximum of 16",
        ));
    }
    // Charge the 4-byte total-length prefix before it is appended.
    budget.charge_bytes(4)?;
    let mut body = Vec::new();
    for (k, v) in entries {
        // Cumulative element + byte budgets enforced DURING encoding,
        // before unbounded buffers can grow.
        budget.elements = budget.elements.checked_sub(1).ok_or_else(|| {
            MessagingError::limit("AMQP field table exceeds cumulative element budget")
        })?;
        // Charge the key's wire bytes (length prefix + name) BEFORE writing.
        budget.charge_bytes(k.len().saturating_add(1))?;
        write_shortstr(k, &mut body)?;
        if body.len() > MAX_FRAME_BYTES {
            return Err(MessagingError::limit(
                "AMQP field table exceeds 16 MiB limit",
            ));
        }
        encode_field_value_inner(v, &mut body, depth + 1, budget)?;
        if body.len() > MAX_FRAME_BYTES {
            return Err(MessagingError::limit(
                "AMQP field table exceeds 16 MiB limit",
            ));
        }
    }
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(())
}

fn encode_field_value_inner(
    val: &AmqpFieldValue,
    out: &mut Vec<u8>,
    depth: usize,
    budget: &mut EncodeBudget,
) -> Result<(), MessagingError> {
    // Charge this value's own wire bytes BEFORE appending any of them.
    // Nested table/array payloads are charged by their own budgeted loops
    // before their bytes are appended, sharing this same budget.
    let own_charge = match val {
        AmqpFieldValue::Bool(_) => 2,
        AmqpFieldValue::I8(_) | AmqpFieldValue::U8(_) => 2,
        AmqpFieldValue::I16(_) | AmqpFieldValue::U16(_) => 3,
        AmqpFieldValue::I32(_) | AmqpFieldValue::U32(_) | AmqpFieldValue::F32(_) => 5,
        AmqpFieldValue::Decimal { .. } => 6,
        AmqpFieldValue::I64(_)
        | AmqpFieldValue::U64(_)
        | AmqpFieldValue::F64(_)
        | AmqpFieldValue::Timestamp(_) => 9,
        AmqpFieldValue::LongString(bytes) => 5usize.saturating_add(bytes.len()),
        // Table: charge only the 1-byte tag here — the recursive table
        // encoder charges the 4-byte length prefix itself (charging it
        // in both places would double-charge it).
        AmqpFieldValue::Table(_) => 1,
        AmqpFieldValue::Array(_) => 5,
        AmqpFieldValue::Void => 1,
    };
    budget.charge_bytes(own_charge)?;
    match val {
        AmqpFieldValue::Bool(b) => {
            out.push(b't');
            out.push(u8::from(*b));
        }
        AmqpFieldValue::I8(v) => {
            out.push(b'b');
            out.push(*v as u8);
        }
        AmqpFieldValue::U8(v) => {
            out.push(b'B');
            out.push(*v);
        }
        AmqpFieldValue::I16(v) => {
            out.push(b'U');
            out.extend_from_slice(&v.to_be_bytes());
        }
        AmqpFieldValue::U16(v) => {
            out.push(b'u');
            out.extend_from_slice(&v.to_be_bytes());
        }
        AmqpFieldValue::I32(v) => {
            out.push(b'I');
            out.extend_from_slice(&v.to_be_bytes());
        }
        AmqpFieldValue::U32(v) => {
            out.push(b'i');
            out.extend_from_slice(&v.to_be_bytes());
        }
        AmqpFieldValue::I64(v) => {
            out.push(b'L');
            out.extend_from_slice(&v.to_be_bytes());
        }
        AmqpFieldValue::U64(v) => {
            out.push(b'l');
            out.extend_from_slice(&v.to_be_bytes());
        }
        AmqpFieldValue::F32(v) => {
            out.push(b'f');
            out.extend_from_slice(&v.to_be_bytes());
        }
        AmqpFieldValue::F64(v) => {
            out.push(b'd');
            out.extend_from_slice(&v.to_be_bytes());
        }
        AmqpFieldValue::Decimal { scale, value } => {
            out.push(b'D');
            out.push(*scale);
            out.extend_from_slice(&value.to_be_bytes());
        }
        AmqpFieldValue::LongString(bytes) => {
            out.push(b'S');
            write_longstr(bytes, out)?;
        }
        AmqpFieldValue::Timestamp(ts) => {
            out.push(b'T');
            out.extend_from_slice(&ts.to_be_bytes());
        }
        AmqpFieldValue::Table(entries) => {
            out.push(b'F');
            encode_table_budgeted(entries, out, depth, budget)?;
        }
        AmqpFieldValue::Array(items) => {
            if items.len() > MAX_FIELD_TABLE_ELEMENTS {
                return Err(MessagingError::limit(
                    "AMQP field array exceeds maximum element budget",
                ));
            }
            if depth >= MAX_FIELD_TABLE_DEPTH {
                return Err(MessagingError::limit(
                    "AMQP field array nesting depth exceeds maximum of 16",
                ));
            }
            out.push(b'A');
            let mut body = Vec::new();
            for item in items {
                budget.elements = budget.elements.checked_sub(1).ok_or_else(|| {
                    MessagingError::limit("AMQP field table exceeds cumulative element budget")
                })?;
                encode_field_value_inner(item, &mut body, depth + 1, budget)?;
                if body.len() > MAX_FRAME_BYTES {
                    return Err(MessagingError::limit(
                        "AMQP field array exceeds 16 MiB limit",
                    ));
                }
            }
            if body.len() > MAX_FRAME_BYTES {
                return Err(MessagingError::limit(
                    "AMQP field array exceeds 16 MiB limit",
                ));
            }
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(&body);
        }
        AmqpFieldValue::Void => {
            out.push(b'V');
        }
    }
    Ok(())
}

/// Decodes an AMQP 0-9-1 field table from `bytes`, bounding depth to [`MAX_FIELD_TABLE_DEPTH`].
pub fn decode_field_table(bytes: &[u8]) -> Result<Vec<(String, AmqpFieldValue)>, MessagingError> {
    let mut c = Cursor::new(bytes);
    let mut budget = MAX_FIELD_TABLE_ELEMENTS;
    let table = read_table_inner(&mut c, 0, &mut budget)?;
    Ok(table)
}

fn read_table_inner(
    c: &mut Cursor<'_>,
    depth: usize,
    budget: &mut usize,
) -> Result<Vec<(String, AmqpFieldValue)>, MessagingError> {
    if depth >= MAX_FIELD_TABLE_DEPTH {
        return Err(MessagingError::limit(
            "AMQP field table nesting depth exceeds maximum of 16",
        ));
    }
    let len = c.read_u32()? as usize;
    if len > c.remaining() {
        return Err(MessagingError::protocol("AMQP field table exceeds frame"));
    }
    let slice = c.read_bytes(len)?;
    let mut sub = Cursor::new(slice);
    // Tiny safe pre-allocation bound: a wire-declared length must never
    // allocate large uncharged slack capacity up front.
    let cap = (len / 2).min(*budget).min(64);
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(cap)
        .map_err(|_| MessagingError::limit("AMQP field table allocation failed"))?;
    while sub.remaining() > 0 {
        if *budget == 0 {
            return Err(MessagingError::limit(
                "AMQP field table exceeds maximum element budget",
            ));
        }
        *budget -= 1;
        let key = sub.read_shortstr()?;
        let val = read_field_value_inner(&mut sub, depth + 1, budget)?;
        entries.push((key, val));
    }
    // Release any slack capacity so retained heap matches the charge.
    entries.shrink_to_fit();
    Ok(entries)
}

fn read_field_value_inner(
    c: &mut Cursor<'_>,
    depth: usize,
    budget: &mut usize,
) -> Result<AmqpFieldValue, MessagingError> {
    let tag = c.read_u8()?;
    match tag {
        b't' => Ok(AmqpFieldValue::Bool(c.read_u8()? != 0)),
        b'b' => Ok(AmqpFieldValue::I8(c.read_i8()?)),
        b'B' => Ok(AmqpFieldValue::U8(c.read_u8()?)),
        b'U' => Ok(AmqpFieldValue::I16(c.read_i16()?)),
        b's' => Ok(AmqpFieldValue::LongString(c.read_shortstr()?.into_bytes())),
        b'u' => Ok(AmqpFieldValue::U16(c.read_u16()?)),
        b'I' => Ok(AmqpFieldValue::I32(c.read_i32()?)),
        b'i' => Ok(AmqpFieldValue::U32(c.read_u32()?)),
        b'L' => Ok(AmqpFieldValue::I64(c.read_i64()?)),
        b'l' => Ok(AmqpFieldValue::U64(c.read_u64()?)),
        b'f' => Ok(AmqpFieldValue::F32(c.read_f32()?)),
        b'd' => Ok(AmqpFieldValue::F64(c.read_f64()?)),
        b'D' => {
            let scale = c.read_u8()?;
            let value = c.read_i32()?;
            Ok(AmqpFieldValue::Decimal { scale, value })
        }
        b'S' => Ok(AmqpFieldValue::LongString(c.read_longstr()?)),
        b'T' => Ok(AmqpFieldValue::Timestamp(c.read_u64()?)),
        b'F' => Ok(AmqpFieldValue::Table(read_table_inner(c, depth, budget)?)),
        b'A' => {
            if depth >= MAX_FIELD_TABLE_DEPTH {
                return Err(MessagingError::limit(
                    "AMQP field array nesting depth exceeds maximum of 16",
                ));
            }
            let len = c.read_u32()? as usize;
            if len > c.remaining() {
                return Err(MessagingError::protocol("AMQP field array exceeds frame"));
            }
            let slice = c.read_bytes(len)?;
            let mut sub = Cursor::new(slice);
            // Tiny safe pre-allocation bound (see table decode above).
            let cap = len.min(*budget).min(64);
            let mut items = Vec::new();
            items
                .try_reserve_exact(cap)
                .map_err(|_| MessagingError::limit("AMQP field array allocation failed"))?;
            while sub.remaining() > 0 {
                if *budget == 0 {
                    return Err(MessagingError::limit(
                        "AMQP field array exceeds maximum element budget",
                    ));
                }
                *budget -= 1;
                items.push(read_field_value_inner(&mut sub, depth + 1, budget)?);
            }
            items.shrink_to_fit();
            Ok(AmqpFieldValue::Array(items))
        }
        b'V' => Ok(AmqpFieldValue::Void),
        _ => Err(MessagingError::protocol(
            "unknown AMQP field value type tag",
        )),
    }
}

fn encode_basic_properties(
    props: &BasicProperties,
    body_size: u64,
    out: &mut Vec<u8>,
) -> Result<(), MessagingError> {
    out.extend_from_slice(&60u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&body_size.to_be_bytes());

    let mut flags: u16 = 0;
    if props.content_type.is_some() {
        flags |= 1 << 15;
    }
    if props.content_encoding.is_some() {
        flags |= 1 << 14;
    }
    if props.headers.is_some() {
        flags |= 1 << 13;
    }
    if props.delivery_mode.is_some() {
        flags |= 1 << 12;
    }
    if props.priority.is_some() {
        flags |= 1 << 11;
    }
    if props.correlation_id.is_some() {
        flags |= 1 << 10;
    }
    if props.reply_to.is_some() {
        flags |= 1 << 9;
    }
    if props.expiration.is_some() {
        flags |= 1 << 8;
    }
    if props.message_id.is_some() {
        flags |= 1 << 7;
    }
    if props.timestamp.is_some() {
        flags |= 1 << 6;
    }
    if props.kind.is_some() {
        flags |= 1 << 5;
    }
    if props.user_id.is_some() {
        flags |= 1 << 4;
    }
    if props.app_id.is_some() {
        flags |= 1 << 3;
    }
    if props.cluster_id.is_some() {
        flags |= 1 << 2;
    }
    out.extend_from_slice(&flags.to_be_bytes());

    if let Some(ref v) = props.content_type {
        write_shortstr(v, out)?;
    }
    if let Some(ref v) = props.content_encoding {
        write_shortstr(v, out)?;
    }
    if let Some(ref h) = props.headers {
        encode_field_table(h, out)?;
    }
    if let Some(v) = props.delivery_mode {
        out.push(v);
    }
    if let Some(v) = props.priority {
        out.push(v);
    }
    if let Some(ref v) = props.correlation_id {
        write_shortstr(v, out)?;
    }
    if let Some(ref v) = props.reply_to {
        write_shortstr(v, out)?;
    }
    if let Some(ref v) = props.expiration {
        write_shortstr(v, out)?;
    }
    if let Some(ref v) = props.message_id {
        write_shortstr(v, out)?;
    }
    if let Some(v) = props.timestamp {
        out.extend_from_slice(&v.to_be_bytes());
    }
    if let Some(ref v) = props.kind {
        write_shortstr(v, out)?;
    }
    if let Some(ref v) = props.user_id {
        write_shortstr(v, out)?;
    }
    if let Some(ref v) = props.app_id {
        write_shortstr(v, out)?;
    }
    if let Some(ref v) = props.cluster_id {
        write_shortstr(v, out)?;
    }
    Ok(())
}

fn decode_basic_header(payload: &[u8]) -> Result<(u64, BasicProperties), MessagingError> {
    let mut c = Cursor::new(payload);
    let class_id = c.read_u16()?;
    if class_id != 60 {
        return Err(MessagingError::protocol(
            "unexpected content header class id",
        ));
    }
    let _weight = c.read_u16()?;
    let body_size = c.read_u64()?;
    if body_size > MAX_FRAME_BYTES as u64 {
        return Err(MessagingError::limit(
            "AMQP content body exceeds 16 MiB limit",
        ));
    }
    let flags = c.read_u16()?;
    let mut props = BasicProperties::default();
    if flags & (1 << 15) != 0 {
        props.content_type = Some(c.read_shortstr()?);
    }
    if flags & (1 << 14) != 0 {
        props.content_encoding = Some(c.read_shortstr()?);
    }
    if flags & (1 << 13) != 0 {
        props.headers = Some({
            let mut b = MAX_FIELD_TABLE_ELEMENTS;
            read_table_inner(&mut c, 0, &mut b)?
        });
    }
    if flags & (1 << 12) != 0 {
        props.delivery_mode = Some(c.read_u8()?);
    }
    if flags & (1 << 11) != 0 {
        props.priority = Some(c.read_u8()?);
    }
    if flags & (1 << 10) != 0 {
        props.correlation_id = Some(c.read_shortstr()?);
    }
    if flags & (1 << 9) != 0 {
        props.reply_to = Some(c.read_shortstr()?);
    }
    if flags & (1 << 8) != 0 {
        props.expiration = Some(c.read_shortstr()?);
    }
    if flags & (1 << 7) != 0 {
        props.message_id = Some(c.read_shortstr()?);
    }
    if flags & (1 << 6) != 0 {
        props.timestamp = Some(c.read_u64()?);
    }
    if flags & (1 << 5) != 0 {
        props.kind = Some(c.read_shortstr()?);
    }
    if flags & (1 << 4) != 0 {
        props.user_id = Some(c.read_shortstr()?);
    }
    if flags & (1 << 3) != 0 {
        props.app_id = Some(c.read_shortstr()?);
    }
    if flags & (1 << 2) != 0 {
        props.cluster_id = Some(c.read_shortstr()?);
    }
    Ok((body_size, props))
}

fn method_header(class_id: u16, method_id: u16) -> Vec<u8> {
    let mut p = Vec::with_capacity(32);
    p.extend_from_slice(&class_id.to_be_bytes());
    p.extend_from_slice(&method_id.to_be_bytes());
    p
}

fn parse_method_id(payload: &[u8]) -> Result<(u16, u16, Cursor<'_>), MessagingError> {
    let mut c = Cursor::new(payload);
    let class_id = c.read_u16()?;
    let method_id = c.read_u16()?;
    Ok((class_id, method_id, c))
}

fn sanitize_amqp_close(
    scope: &str,
    reply_code: u16,
    class_id: u16,
    method_id: u16,
) -> MessagingError {
    if reply_code == 403 || reply_code == 320 {
        return MessagingError::auth("AMQP authentication or access refused");
    }
    if reply_code == 404 {
        return MessagingError::not_found("AMQP resource not found (404)");
    }
    MessagingError::server_sanitized(format!(
        "AMQP {scope} closed by broker (reply_code={reply_code}, class={class_id}, method={method_id})"
    ))
}

async fn write_frame_direct<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frame: &AmqpFrame,
) -> Result<(), MessagingError> {
    let mut bytes = Vec::new();
    frame.encode(&mut bytes)?;
    writer
        .write_all(&bytes)
        .await
        .map_err(|_| MessagingError::io("AMQP socket write failed"))?;
    writer
        .flush()
        .await
        .map_err(|_| MessagingError::io("AMQP socket flush failed"))
}

fn negotiate_u16(client: u16, server: u16) -> u16 {
    if client == 0 || server == 0 {
        0
    } else {
        client.min(server)
    }
}

fn negotiate_u32(client: u32, server: u32, min_val: u32) -> u32 {
    let raw = match (client, server) {
        (0, s) => s,
        (c, 0) => c,
        (c, s) => c.min(s),
    };
    raw.clamp(min_val, MAX_FRAME_MAX)
}

enum RpcReply {
    ChannelOpenOk,
    ChannelCloseOk,
    ExchangeDeclareOk,
    ExchangeDeleteOk,
    QueueDeclareOk(QueueDeclareOk),
    QueueDeleteOk(u32),
    QueueBindOk,
    BasicQosOk,
    BasicConsumeOk(String),
    BasicCancelOk(String),
    BasicGetResult(Option<Box<AmqpDelivery>>),
    ConfirmSelectOk,
}

/// RAII reservation against the connection-wide in-flight body counter.
/// Dropping the guard (assembly complete, channel fail/close/poison, or
/// protocol-error discard) refunds the reservation with saturating
/// arithmetic, so a concurrent connection-wide reset can never underflow.
struct InflightCharge {
    counter: Arc<std::sync::atomic::AtomicUsize>,
    amount: usize,
}

impl InflightCharge {
    /// Atomically claims `amount` bytes if the connection-wide in-flight
    /// cap allows it; returns the guard on success.
    fn try_claim(counter: &Arc<std::sync::atomic::AtomicUsize>, amount: usize) -> Option<Self> {
        let mut cur = counter.load(std::sync::atomic::Ordering::Acquire);
        loop {
            if cur.saturating_add(amount) > MAX_INFLIGHT_BODY_BYTES {
                return None;
            }
            match counter.compare_exchange_weak(
                cur,
                cur.saturating_add(amount),
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Self {
                        counter: counter.clone(),
                        amount,
                    });
                }
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Drop for InflightCharge {
    fn drop(&mut self) {
        if self.amount > 0 {
            let amount = self.amount;
            let mut cur = self.counter.load(std::sync::atomic::Ordering::Acquire);
            loop {
                let next = cur.saturating_sub(amount);
                match self.counter.compare_exchange_weak(
                    cur,
                    next,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                ) {
                    Ok(_) => break,
                    Err(actual) => cur = actual,
                }
            }
        }
    }
}

enum PendingContent {
    AwaitingHeader {
        is_get: bool,
        consumer_tag: Option<String>,
        delivery_tag: u64,
        redelivered: bool,
        exchange: String,
        routing_key: String,
        message_count: Option<u32>,
        reply_code: Option<u16>,
    },
    AwaitingBody {
        is_get: bool,
        consumer_tag: Option<String>,
        delivery_tag: u64,
        redelivered: bool,
        exchange: String,
        routing_key: String,
        message_count: Option<u32>,
        reply_code: Option<u16>,
        properties: Box<BasicProperties>,
        expected_size: usize,
        body: Vec<u8>,
        inflight: InflightCharge,
    },
}

type ConsumerReason = Arc<std::sync::Mutex<Option<MessagingError>>>;

fn new_consumer_reason() -> ConsumerReason {
    Arc::new(std::sync::Mutex::new(None))
}

fn set_consumer_reason(reason: &ConsumerReason, err: MessagingError) {
    if let Ok(mut g) = reason.lock()
        && g.is_none()
    {
        *g = Some(err);
    }
}

struct ConsumerSlot {
    /// Each queued item carries the EXACT byte charge computed for that
    /// delivery instance at enqueue time, so dequeue refunds precisely
    /// what was charged (zero phantom drift when drained).
    tx: mpsc::Sender<(AmqpDelivery, usize)>,
    queued_bytes: Arc<std::sync::atomic::AtomicUsize>,
    reason: ConsumerReason,
    no_ack: bool,
}

/// Saturating subtraction helper for atomic byte counters.
fn saturating_sub_atomic(counter: &std::sync::atomic::AtomicUsize, amount: usize) {
    if amount == 0 {
        return;
    }
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        let next = cur.saturating_sub(amount);
        match counter.compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(actual) => cur = actual,
        }
    }
}

/// Per-entry container overhead charged for field-table/array entries:
/// `(String, AmqpFieldValue)` tuple + Vec slot + enum discriminant slack.
const FIELD_ENTRY_OVERHEAD: usize = 64;

fn field_value_heap_bytes(v: &AmqpFieldValue) -> usize {
    match v {
        AmqpFieldValue::LongString(b) => b.capacity().saturating_add(FIELD_ENTRY_OVERHEAD),
        AmqpFieldValue::Table(entries) => {
            // Charge the Vec's actual capacity (not just its length) so
            // retained slack is never uncharged heap.
            let capacity_charge = entries
                .capacity()
                .saturating_mul(std::mem::size_of::<(String, AmqpFieldValue)>());
            capacity_charge.saturating_add(
                entries
                    .iter()
                    .map(|(k, val)| {
                        FIELD_ENTRY_OVERHEAD
                            .saturating_add(k.len())
                            .saturating_add(field_value_heap_bytes(val))
                    })
                    .fold(0usize, usize::saturating_add),
            )
        }
        AmqpFieldValue::Array(items) => {
            let capacity_charge = items
                .capacity()
                .saturating_mul(std::mem::size_of::<AmqpFieldValue>());
            capacity_charge.saturating_add(
                items
                    .iter()
                    .map(|item| FIELD_ENTRY_OVERHEAD.saturating_add(field_value_heap_bytes(item)))
                    .fold(0usize, usize::saturating_add),
            )
        }
        _ => 16,
    }
}

fn properties_heap_bytes(props: &BasicProperties) -> usize {
    let mut n: usize = 0;
    for s in [
        &props.content_type,
        &props.content_encoding,
        &props.correlation_id,
        &props.reply_to,
        &props.expiration,
        &props.message_id,
        &props.kind,
        &props.user_id,
        &props.app_id,
        &props.cluster_id,
    ] {
        n = n.saturating_add(s.as_ref().map_or(0, |v| {
            v.capacity().saturating_add(std::mem::size_of::<String>())
        }));
    }
    if let Some(h) = &props.headers {
        // Charge the headers Vec capacity as well as each entry.
        n = n.saturating_add(
            h.capacity()
                .saturating_mul(std::mem::size_of::<(String, AmqpFieldValue)>()),
        );
        n = n.saturating_add(
            h.iter()
                .map(|(k, v)| {
                    FIELD_ENTRY_OVERHEAD
                        .saturating_add(k.len())
                        .saturating_add(field_value_heap_bytes(v))
                })
                .fold(0usize, usize::saturating_add),
        );
    }
    n
}

/// Full heap estimate for a delivery: body + routing fields + properties/headers.
pub fn delivery_heap_bytes(d: &AmqpDelivery) -> usize {
    // Charge body CAPACITY (not just length) so retained slack is never
    // uncharged heap.
    d.content
        .capacity()
        .saturating_add(d.exchange.capacity())
        .saturating_add(d.routing_key.capacity())
        .saturating_add(d.consumer_tag.as_ref().map_or(0, String::capacity))
        .saturating_add(properties_heap_bytes(&d.properties))
}

struct ChannelState {
    /// Monotonically increasing generation assigned when this channel id
    /// was allocated. A stale `AmqpChannel` handle whose generation no
    /// longer matches must be treated as closed and must never touch
    /// (or drain) the recycled id's state.
    generation: u64,
    /// True once WE have initiated `Channel.Close` for this generation
    /// (normal close, poison, or overflow). Only then may a
    /// `Channel.CloseOk` retire the id.
    close_sent: bool,
    pending_rpcs: VecDeque<(u64, oneshot::Sender<Result<RpcReply, MessagingError>>)>,
    consumers: HashMap<String, ConsumerSlot>,
    pending_content: Option<PendingContent>,
    closed: bool,
    returns: VecDeque<AmqpDelivery>,
    returns_bytes: usize,
    returns_overflow: Option<MessagingError>,
    confirm_mode: bool,
    next_confirm_tag: u64,
    pending_confirms: HashMap<u64, oneshot::Sender<Result<(), MessagingError>>>,
}

impl ChannelState {
    fn new(generation: u64) -> Self {
        Self {
            generation,
            close_sent: false,
            pending_rpcs: VecDeque::new(),
            consumers: HashMap::new(),
            pending_content: None,
            closed: false,
            returns: VecDeque::new(),
            returns_bytes: 0,
            returns_overflow: None,
            confirm_mode: false,
            next_confirm_tag: 1,
            pending_confirms: HashMap::new(),
        }
    }

    fn fail_all(&mut self, err: &MessagingError) {
        self.closed = true;
        while let Some((_, tx)) = self.pending_rpcs.pop_front() {
            let _ = tx.send(Err(err.clone()));
        }
        for slot in self.consumers.values() {
            set_consumer_reason(&slot.reason, err.clone());
        }
        self.consumers.clear();
        self.pending_content = None;
        let confirms: Vec<_> = self.pending_confirms.drain().collect();
        for (_, tx) in confirms {
            let _ = tx.send(Err(err.clone()));
        }
    }
}

/// ALL live channel state behind ONE mutex: `active` entries,
/// `closing` ids (our `Channel.Close` was actually enqueued and
/// `Channel.CloseOk` is outstanding), `absorb` tombstones (broker-
/// initiated closes / failed opens where we never sent
/// `Channel.Close`, so a later `Channel.CloseOk` must NOT retire the
/// id), and broker-confirmed `retired` ids. Reader dispatch, poison,
/// overflow, allocation, and close all observe/mutate these together
/// atomically while holding this one lock, so there is no window in
/// which the reader samples `closing` and misses a concurrent poison.
struct ChannelTable {
    active: HashMap<u16, ChannelState>,
    closing: HashSet<u16>,
    absorb: HashSet<u16>,
    retired: VecDeque<u16>,
}

impl ChannelTable {
    fn new() -> Self {
        Self {
            active: HashMap::new(),
            closing: HashSet::new(),
            absorb: HashSet::new(),
            retired: VecDeque::new(),
        }
    }

    /// Records `id` as retired/reusable. Call ONLY under the table
    /// lock when a `Channel.CloseOk` actually arrived for an id whose
    /// close we sent (`closing` contained it, or its active entry had
    /// `close_sent == true`), or when `Channel.Open` was provably
    /// never sent (`open_sent == false`) so no broker frame can ever
    /// arrive for the id (R9).
    fn retire(&mut self, id: u16) {
        if id != 0 && !self.retired.contains(&id) {
            self.retired.push_back(id);
        }
    }

    fn is_in_use(&self, id: u16) -> bool {
        self.active.contains_key(&id) || self.closing.contains(&id) || self.absorb.contains(&id)
    }
}

/// Priority peer-`Connection.CloseOk` request deposited by the
/// reader for the writer task: the frame to write/flush plus the
/// acknowledgement sender the writer signals before exiting.
type CloseOkRequest = (AmqpFrame, oneshot::Sender<()>);

struct AmqpShared {
    channels: Mutex<ChannelTable>,
    conn_close_ack: Mutex<Option<oneshot::Sender<()>>>,
    /// Priority `Connection.CloseOk` sender for the writer task: the
    /// reader deposits `(frame, ack)` here and the writer polls this
    /// channel as a higher-priority biased arm BEFORE draining the
    /// normal writer queue, so a peer `Connection.Close` is answered
    /// even when `writer_rx` has a queued backlog.
    close_ok_tx: Mutex<Option<oneshot::Sender<CloseOkRequest>>>,
    next_channel: Mutex<u16>,
    /// Monotonically increasing channel generation source (never reused,
    /// so a recycled channel id always carries a fresh generation).
    next_generation: AtomicU64,
    /// Monotonically increasing RPC waiter id source, used to remove the
    /// exact waiter of a cancelled `rpc_call` from the FIFO.
    next_waiter_id: AtomicU64,
    next_ctag: std::sync::atomic::AtomicU64,
    channel_max: u16,
    frame_max: u32,
    closed: AtomicBool,
    command_timeout_ms: u64,
    inflight_body_bytes: Arc<std::sync::atomic::AtomicUsize>,
    /// Set by `fail_all` so BOTH the reader and writer tasks terminate
    /// and drop the underlying socket halves on any connection failure
    /// (including writer-queue saturation), instead of lingering.
    shutdown_tx: tokio::sync::watch::Sender<bool>,
    /// Handle to the runtime that created this connection, captured at
    /// connect time. `Drop` retry helpers spawn through this handle so
    /// cleanup still runs when a guard is dropped outside an ambient
    /// Tokio context.
    runtime_handle: tokio::runtime::Handle,
}

impl AmqpShared {
    async fn fail_all(&self, err: &MessagingError) {
        // Real transport teardown FIRST: signal both I/O tasks to stop
        // and drop the socket even if the channels lock is contended.
        let _ = self.shutdown_tx.send(true);
        self.inflight_body_bytes
            .store(0, std::sync::atomic::Ordering::Release);
        self.closed.store(true, Ordering::Release);
        let mut table = self.channels.lock().await;
        for ch in table.active.values_mut() {
            ch.fail_all(err);
        }
        table.active.clear();
        table.closing.clear();
        table.absorb.clear();
        table.retired.clear();
        drop(table);
        if let Some(ack) = self.conn_close_ack.lock().await.take() {
            let _ = ack.send(());
        }
    }
}

enum WriterReq {
    Frames(Vec<AmqpFrame>),
    /// Pre-encoded publish bytes plus the writer-queue byte permit: the
    /// permit moves INTO the request so the writer owns it until the frame
    /// is actually written (or the request is dropped), never released
    /// early by a timed-out caller while bytes are still buffered.
    Bytes(
        Vec<u8>,
        Option<oneshot::Sender<()>>,
        tokio::sync::OwnedSemaphorePermit,
    ),
    /// Peer-initiated `Connection.Close`: the writer writes/flushes
    /// `Connection.CloseOk`, acknowledges the reader, then exits.
    /// The reader awaits the ack (bounded) BEFORE `fail_all` signals
    /// shutdown, so the biased shutdown select can never discard the
    /// `CloseOk` frame.
    CloseOkAndExit(AmqpFrame, oneshot::Sender<()>),
    Close,
}

/// Async AMQP 0-9-1 connection handle supporting multiplexed channels and heartbeats.
#[derive(Clone)]
pub struct AmqpConnection {
    inner: Arc<AmqpConnInner>,
}

struct AmqpConnInner {
    shared: Arc<AmqpShared>,
    writer_tx: mpsc::Sender<WriterReq>,
    close_notify: Arc<Notify>,
    write_budget: Arc<Semaphore>,
    tasks: Mutex<Option<(JoinHandle<()>, JoinHandle<()>)>>,
}

impl Drop for AmqpConnInner {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
        let _ = self.shared.shutdown_tx.send(true);
        self.close_notify.notify_waiters();
        if let Ok(mut guard) = self.tasks.try_lock()
            && let Some((w, r)) = guard.take()
        {
            w.abort();
            r.abort();
        }
    }
}

/// Writes `buf`, aborting immediately when connection shutdown is
/// signalled. Returns `Ok(true)` when every byte was written,
/// `Ok(false)` when shutdown interrupted the write, and the I/O
/// error otherwise. A blocked socket write must never outlive
/// `fail_all`: the biased shutdown branch drops the socket half and
/// any queued buffers at once.
async fn write_all_or_shutdown<W>(
    writer: &mut W,
    buf: &[u8],
    shutdown_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<bool, std::io::Error>
where
    W: AsyncWrite + Unpin,
{
    tokio::select! {
        biased;
        _ = shutdown_rx.wait_for(|v| *v) => Ok(false),
        res = writer.write_all(buf) => res.map(|()| true),
    }
}

/// Flushes `writer`, aborting immediately on connection shutdown.
/// Same return convention as [`write_all_or_shutdown`].
async fn flush_or_shutdown<W>(
    writer: &mut W,
    shutdown_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<bool, std::io::Error>
where
    W: AsyncWrite + Unpin,
{
    tokio::select! {
        biased;
        _ = shutdown_rx.wait_for(|v| *v) => Ok(false),
        res = writer.flush() => res.map(|()| true),
    }
}

impl AmqpConnection {
    /// Connects to an AMQP 0-9-1 broker, performs the full handshake, and starts I/O loops.
    pub async fn connect(config: AmqpConfig) -> Result<Self, MessagingError> {
        config.validate()?;
        let runtime_handle = tokio::runtime::Handle::current();
        let deadline = Instant::now() + Duration::from_millis(config.connect_timeout_ms);
        let stream = connect_stream_with(
            &config.host,
            config.port,
            config.tls,
            deadline,
            &config.tls_options,
        )
        .await?;
        let (mut reader, mut writer) = tokio::io::split(stream);

        tokio::time::timeout_at(deadline, async {
            writer
                .write_all(&AMQP_PROTOCOL_HEADER)
                .await
                .map_err(|_| MessagingError::io("failed writing AMQP protocol header"))?;
            writer
                .flush()
                .await
                .map_err(|_| MessagingError::io("failed flushing AMQP protocol header"))?;
            Ok::<(), MessagingError>(())
        })
        .await
        .map_err(|_| MessagingError::timeout("AMQP protocol header timed out"))??;

        // 1. Expect Connection.Start (10, 10)
        let start_frame =
            tokio::time::timeout_at(deadline, AmqpFrame::read_from(&mut reader, MAX_FRAME_BYTES))
                .await
                .map_err(|_| MessagingError::timeout("AMQP Connection.Start timed out"))??;
        if start_frame.frame_type != FRAME_METHOD || start_frame.channel != 0 {
            return Err(MessagingError::protocol("expected AMQP Connection.Start"));
        }
        let (cid, mid, mut c) = parse_method_id(&start_frame.payload)?;
        if (cid, mid) != (10, 10) {
            return Err(MessagingError::protocol("expected AMQP Connection.Start"));
        }
        let _ver_major = c.read_u8()?;
        let _ver_minor = c.read_u8()?;
        let _server_props = {
            let mut b = MAX_FIELD_TABLE_ELEMENTS;
            read_table_inner(&mut c, 0, &mut b)?
        };
        let _mechanisms = c.read_longstr()?;
        let _locales = c.read_longstr()?;

        // 2. Send Connection.StartOk (10, 11) with zeroizing SASL PLAIN payload
        let mut sasl_resp = Zeroizing::new(Vec::with_capacity(
            2 + config.username.len() + config.password.len(),
        ));
        sasl_resp.push(0);
        sasl_resp.extend_from_slice(config.username.as_bytes());
        sasl_resp.push(0);
        sasl_resp.extend_from_slice(config.password.as_bytes());

        let mut start_ok_payload = Zeroizing::new(method_header(10, 11));
        let client_props = vec![
            (
                "product".to_owned(),
                AmqpFieldValue::LongString(b"vaeljs".to_vec()),
            ),
            (
                "version".to_owned(),
                AmqpFieldValue::LongString(b"0.1.0".to_vec()),
            ),
        ];
        encode_field_table(&client_props, &mut start_ok_payload)?;
        write_shortstr("PLAIN", &mut start_ok_payload)?;
        write_longstr(&sasl_resp, &mut start_ok_payload)?;
        write_shortstr("en_US", &mut start_ok_payload)?;

        // Whole-frame check before anything is sent.
        if start_ok_payload.len().saturating_add(8) > MAX_FRAME_BYTES {
            return Err(MessagingError::limit(
                "AMQP Connection.StartOk frame exceeds maximum frame size",
            ));
        }

        let mut start_ok_wire = Zeroizing::new(Vec::with_capacity(8 + start_ok_payload.len()));
        start_ok_wire.push(FRAME_METHOD);
        start_ok_wire.extend_from_slice(&0u16.to_be_bytes());
        start_ok_wire.extend_from_slice(&(start_ok_payload.len() as u32).to_be_bytes());
        start_ok_wire.extend_from_slice(&start_ok_payload);
        start_ok_wire.push(FRAME_END);

        tokio::time::timeout_at(deadline, async {
            writer
                .write_all(&start_ok_wire)
                .await
                .map_err(|_| MessagingError::io("failed writing AMQP Connection.StartOk"))?;
            writer
                .flush()
                .await
                .map_err(|_| MessagingError::io("failed flushing AMQP Connection.StartOk"))?;
            Ok::<(), MessagingError>(())
        })
        .await
        .map_err(|_| MessagingError::timeout("AMQP Connection.StartOk timed out"))??;

        // 3. Expect Connection.Tune (10, 30) or Connection.Close (10, 50)
        let tune_frame =
            tokio::time::timeout_at(deadline, AmqpFrame::read_from(&mut reader, MAX_FRAME_BYTES))
                .await
                .map_err(|_| MessagingError::timeout("AMQP Connection.Tune timed out"))??;
        if tune_frame.frame_type != FRAME_METHOD || tune_frame.channel != 0 {
            return Err(MessagingError::protocol("expected AMQP Connection.Tune"));
        }
        let (cid, mid, mut c) = parse_method_id(&tune_frame.payload)?;
        if (cid, mid) == (10, 50) {
            let reply_code = c.read_u16()?;
            let _ = c.read_shortstr()?;
            let _ = c.read_u16()?;
            let _ = c.read_u16()?;
            let _ = tokio::time::timeout_at(
                deadline,
                write_frame_direct(
                    &mut writer,
                    &AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: 0,
                        payload: method_header(10, 51),
                    },
                ),
            )
            .await;
            return Err(if reply_code == 403 || reply_code == 320 {
                MessagingError::auth("AMQP authentication failed")
            } else {
                MessagingError::auth("AMQP broker rejected authentication")
            });
        }
        if (cid, mid) != (10, 30) {
            return Err(MessagingError::protocol("expected AMQP Connection.Tune"));
        }
        let srv_channel_max = c.read_u16()?;
        let srv_frame_max = c.read_u32()?;
        let srv_heartbeat = c.read_u16()?;

        let channel_max = if srv_channel_max == 0 {
            MAX_CHANNELS_PER_CONN
        } else {
            srv_channel_max.min(MAX_CHANNELS_PER_CONN)
        };
        let frame_max = negotiate_u32(config.frame_max, srv_frame_max, MIN_FRAME_MAX);
        let heartbeat = negotiate_u16(config.heartbeat_secs, srv_heartbeat);

        // 4. Send Connection.TuneOk (10, 31) and Connection.Open (10, 40)
        let mut tune_ok_p = method_header(10, 31);
        tune_ok_p.extend_from_slice(&channel_max.to_be_bytes());
        tune_ok_p.extend_from_slice(&frame_max.to_be_bytes());
        tune_ok_p.extend_from_slice(&heartbeat.to_be_bytes());

        let mut open_p = method_header(10, 40);
        write_shortstr(&config.vhost, &mut open_p)?;
        write_shortstr("", &mut open_p)?;
        open_p.push(0); // insist = false

        tokio::time::timeout_at(deadline, async {
            write_frame_direct(
                &mut writer,
                &AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 0,
                    payload: tune_ok_p,
                },
            )
            .await?;
            write_frame_direct(
                &mut writer,
                &AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 0,
                    payload: open_p,
                },
            )
            .await
        })
        .await
        .map_err(|_| MessagingError::timeout("AMQP Connection.Open write timed out"))??;

        // 5. Expect Connection.OpenOk (10, 41)
        let open_ok_frame = tokio::time::timeout_at(
            deadline,
            AmqpFrame::read_from(&mut reader, frame_max as usize),
        )
        .await
        .map_err(|_| MessagingError::timeout("AMQP Connection.OpenOk timed out"))??;
        if open_ok_frame.frame_type != FRAME_METHOD || open_ok_frame.channel != 0 {
            return Err(MessagingError::protocol("expected AMQP Connection.OpenOk"));
        }
        let (cid, mid, mut c) = parse_method_id(&open_ok_frame.payload)?;
        if (cid, mid) == (10, 50) {
            let reply_code = c.read_u16()?;
            let _ = c.read_shortstr()?;
            let c_id = c.read_u16()?;
            let m_id = c.read_u16()?;
            let _ = tokio::time::timeout_at(
                deadline,
                write_frame_direct(
                    &mut writer,
                    &AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: 0,
                        payload: method_header(10, 51),
                    },
                ),
            )
            .await;
            return Err(sanitize_amqp_close("connection", reply_code, c_id, m_id));
        }
        if (cid, mid) != (10, 41) {
            return Err(MessagingError::protocol("expected AMQP Connection.OpenOk"));
        }

        let (close_ok_tx, close_ok_rx) = oneshot::channel::<CloseOkRequest>();
        let shared = Arc::new(AmqpShared {
            channels: Mutex::new(ChannelTable::new()),
            conn_close_ack: Mutex::new(None),
            close_ok_tx: Mutex::new(Some(close_ok_tx)),
            next_channel: Mutex::new(1),
            next_generation: AtomicU64::new(1),
            next_waiter_id: AtomicU64::new(1),
            shutdown_tx: tokio::sync::watch::channel(false).0,
            next_ctag: std::sync::atomic::AtomicU64::new(1),
            channel_max,
            frame_max,
            closed: AtomicBool::new(false),
            command_timeout_ms: config.command_timeout_ms,
            inflight_body_bytes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            runtime_handle,
        });
        let (writer_tx, mut writer_rx) = mpsc::channel::<WriterReq>(512);
        let close_notify = Arc::new(Notify::new());

        let shared_w = shared.clone();
        let notify_w = close_notify.clone();
        let hb_send_interval = if heartbeat > 0 {
            Some(Duration::from_millis(
                (u64::from(heartbeat) * 1000 / 2).max(50),
            ))
        } else {
            None
        };
        let writer_task = tokio::spawn(async move {
            let mut close_ok_rx = close_ok_rx;
            let mut shutdown_rx_w = shared_w.shutdown_tx.subscribe();
            loop {
                // Shutdown (fail_all / drop) must terminate this task in
                // BOTH heartbeat and non-heartbeat modes so the socket
                // half is really dropped on connection failure.
                let recv_or_shutdown = async {
                    tokio::select! {
                        biased;
                        _ = shutdown_rx_w.wait_for(|v| *v) => None,
                        _ = notify_w.notified() => None,
                        // Priority peer `Connection.CloseOk`: polled
                        // BEFORE the normal writer queue so it preempts
                        // any queued backlog frames. Completed as a
                        // `CloseOkAndExit` request (write + flush, ack
                        // the reader, exit immediately).
                        Ok((close_ok_frame, close_ok_ack)) = &mut close_ok_rx => {
                            Some(Some(WriterReq::CloseOkAndExit(close_ok_frame, close_ok_ack)))
                        }
                        item = writer_rx.recv() => Some(item),
                    }
                };
                let item = if let Some(interval) = hb_send_interval {
                    match tokio::time::timeout(interval, recv_or_shutdown).await {
                        Ok(Some(item)) => item,
                        Ok(None) => break,
                        Err(_) => {
                            let hb = AmqpFrame {
                                frame_type: FRAME_HEARTBEAT,
                                channel: 0,
                                payload: Vec::new(),
                            };
                            // Shutdown interrupts a blocked heartbeat
                            // write too (biased select).
                            let hb_write = tokio::select! {
                                biased;
                                _ = shutdown_rx_w.wait_for(|v| *v) => Ok(false),
                                res = write_frame_direct(&mut writer, &hb) => res.map(|()| true),
                            };
                            match hb_write {
                                Ok(true) => {}
                                Ok(false) => break,
                                Err(_) => {
                                    shared_w
                                        .fail_all(&MessagingError::io(
                                            "AMQP heartbeat write failed",
                                        ))
                                        .await;
                                    break;
                                }
                            }
                            continue;
                        }
                    }
                } else {
                    match recv_or_shutdown.await {
                        Some(item) => item,
                        None => break,
                    }
                };
                match item {
                    Some(WriterReq::Frames(frames)) => {
                        let mut batch = Vec::new();
                        let mut ok = true;
                        for frame in frames {
                            if frame
                                .encode_with_frame_max(&mut batch, shared_w.frame_max as usize)
                                .is_err()
                            {
                                ok = false;
                                break;
                            }
                        }
                        // A blocked write/flush aborts immediately on
                        // shutdown (biased select): `fail_all` drops the
                        // socket half and queued buffers instead of
                        // waiting for the peer to drain.
                        let mut shutdown_abort = false;
                        if ok {
                            match write_all_or_shutdown(&mut writer, &batch, &mut shutdown_rx_w)
                                .await
                            {
                                Ok(true) => {
                                    match flush_or_shutdown(&mut writer, &mut shutdown_rx_w).await {
                                        Ok(true) => {}
                                        Ok(false) => {
                                            shutdown_abort = true;
                                            ok = false;
                                        }
                                        Err(_) => ok = false,
                                    }
                                }
                                Ok(false) => {
                                    shutdown_abort = true;
                                    ok = false;
                                }
                                Err(_) => ok = false,
                            }
                        }
                        if shutdown_abort {
                            break;
                        }
                        if !ok {
                            shared_w
                                .fail_all(&MessagingError::io("AMQP socket write failed"))
                                .await;
                            break;
                        }
                    }
                    Some(WriterReq::Bytes(bytes, ack, _permit)) => {
                        // `_permit` lives until this arm ends (frame written
                        // or request dropped), bounding buffered bytes.
                        let mut shutdown_abort = false;
                        let mut ok = false;
                        match write_all_or_shutdown(&mut writer, &bytes, &mut shutdown_rx_w).await {
                            Ok(true) => {
                                match flush_or_shutdown(&mut writer, &mut shutdown_rx_w).await {
                                    Ok(true) => ok = true,
                                    Ok(false) => shutdown_abort = true,
                                    Err(_) => {}
                                }
                            }
                            Ok(false) => shutdown_abort = true,
                            Err(_) => {}
                        }
                        if shutdown_abort {
                            break;
                        }
                        if !ok {
                            shared_w
                                .fail_all(&MessagingError::io("AMQP socket write failed"))
                                .await;
                            break;
                        }
                        if let Some(ack) = ack {
                            let _ = ack.send(());
                        }
                    }
                    Some(WriterReq::CloseOkAndExit(frame, ack)) => {
                        // Peer `Connection.Close`: write + flush
                        // `Connection.CloseOk` cleanly (bounded),
                        // acknowledge the reader, THEN exit. The
                        // reader has not signalled shutdown yet (it
                        // awaits this ack first), so no biased
                        // shutdown can discard the frame; the bounded
                        // timeout keeps a stuck socket from hanging
                        // the reader.
                        let mut batch = Vec::new();
                        let encoded = frame
                            .encode_with_frame_max(&mut batch, shared_w.frame_max as usize)
                            .is_ok();
                        if encoded {
                            let _ = tokio::time::timeout(Duration::from_millis(250), async {
                                writer.write_all(&batch).await?;
                                writer.flush().await
                            })
                            .await;
                        }
                        let _ = ack.send(());
                        let _ = tokio::time::timeout(Duration::from_millis(250), writer.shutdown())
                            .await;
                        break;
                    }
                    Some(WriterReq::Close) | None => {
                        let _ = writer.shutdown().await;
                        break;
                    }
                }
            }
        });

        let shared_r = shared.clone();
        let writer_tx_r = writer_tx.clone();
        let hb_read_timeout = if heartbeat > 0 {
            Some(Duration::from_secs(u64::from(heartbeat).saturating_mul(2)))
        } else {
            None
        };
        let reader_task = tokio::spawn(async move {
            let mut shutdown_rx_r = shared_r.shutdown_tx.subscribe();
            let err = loop {
                // Shutdown wins over a blocked socket read so this task
                // (and its socket half) really terminates on fail_all.
                let read_or_shutdown = async {
                    tokio::select! {
                        biased;
                        _ = shutdown_rx_r.wait_for(|v| *v) => None,
                        frame = AmqpFrame::read_from(&mut reader, shared_r.frame_max as usize) => Some(frame),
                    }
                };
                let frame = match hb_read_timeout {
                    Some(t) => match tokio::time::timeout(t, read_or_shutdown).await {
                        Ok(Some(Ok(f))) => f,
                        Ok(Some(Err(e))) => break e,
                        Ok(None) => break MessagingError::closed("AMQP connection closed"),
                        Err(_) => break MessagingError::timeout("AMQP heartbeat timeout"),
                    },
                    None => match read_or_shutdown.await {
                        Some(Ok(f)) => f,
                        Some(Err(e)) => break e,
                        None => break MessagingError::closed("AMQP connection closed"),
                    },
                };
                if let Err(e) = handle_incoming_frame(&shared_r, &writer_tx_r, frame).await {
                    break e;
                }
            };
            shared_r.fail_all(&err).await;
            let _ =
                tokio::time::timeout(Duration::from_secs(1), writer_tx_r.send(WriterReq::Close))
                    .await;
        });

        Ok(Self {
            inner: Arc::new(AmqpConnInner {
                shared,
                writer_tx,
                close_notify,
                write_budget: Arc::new(Semaphore::new(MAX_WRITER_QUEUE_BYTES)),
                tasks: Mutex::new(Some((writer_task, reader_task))),
            }),
        })
    }

    /// Opens a new multiplexed AMQP channel (`Channel.Open` -> `Channel.OpenOk`).
    pub async fn create_channel(&self) -> Result<AmqpChannel, MessagingError> {
        if self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("AMQP connection is closed"));
        }
        let generation = self
            .inner
            .shared
            .next_generation
            .fetch_add(1, Ordering::Relaxed);
        let ch_id = {
            // Allocator: fresh monotonic ids first (never reusing an active
            // or unacknowledged closing id, so late frames can never alias
            // a fresh channel). Only once the monotonic space is exhausted
            // may broker-confirmed RETIRED ids (recorded solely on receipt
            // of `Channel.CloseOk`) be recycled, still skipping any id
            // that is active or closing. Fails closed when neither exists.
            let mut next = self.inner.shared.next_channel.lock().await;
            let mut table = self.inner.shared.channels.lock().await;
            let mut cand = *next;
            let mut chosen: Option<u16> = None;
            while cand != 0 && cand <= self.inner.shared.channel_max {
                if !table.is_in_use(cand) {
                    chosen = Some(cand);
                    *next = cand.checked_add(1).unwrap_or(0);
                    break;
                }
                cand = cand.checked_add(1).unwrap_or(0);
            }
            if chosen.is_none() {
                // Monotonic space exhausted: mark it so later allocations
                // go straight to the retired pool.
                *next = 0;
                while let Some(id) = table.retired.pop_front() {
                    if id == 0 || id > self.inner.shared.channel_max {
                        continue;
                    }
                    if table.is_in_use(id) {
                        continue;
                    }
                    chosen = Some(id);
                    break;
                }
            }
            match chosen {
                Some(id) => {
                    table.active.insert(id, ChannelState::new(generation));
                    id
                }
                None => {
                    return Err(MessagingError::limit(
                        "AMQP connection reached negotiated channel_max",
                    ));
                }
            }
        };

        let ch = AmqpChannel {
            id: ch_id,
            generation,
            inner: self.inner.clone(),
            rpc_lock: Arc::new(Mutex::new(())),
            publish_lock: Arc::new(Mutex::new(())),
            closed: Arc::new(AtomicBool::new(false)),
        };
        // RAII cleanup for the provisional registration: if this
        // future is cancelled/dropped before `rpc_call` completes,
        // the guard removes the provisional channel state
        // (generation-checked under the channel table lock) instead
        // of stranding it. Disarmed only on the `Ok` return below.
        // `open_sent` flips inside the table lock at the
        // `permit.send(Channel.Open)` (R8); the provisional guard
        // checks it FIRST so a contended poison retry is never
        // raced by provisional cleanup.
        let open_sent = Arc::new(AtomicBool::new(false));
        let mut provisional_guard = ProvisionalChannelGuard {
            shared: self.inner.shared.clone(),
            id: ch_id,
            generation,
            armed: true,
            open_sent: open_sent.clone(),
        };

        let mut payload = method_header(20, 10);
        write_shortstr("", &mut payload)?;
        match ch
            .rpc_call_inner(
                AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: ch_id,
                    payload,
                },
                |r| match r {
                    RpcReply::ChannelOpenOk => Ok(()),
                    _ => Err(MessagingError::protocol("expected Channel.OpenOk")),
                },
                Some(&open_sent),
            )
            .await
        {
            Ok(()) => {
                provisional_guard.armed = false;
                Ok(ch)
            }
            Err(e) => {
                // Generation-checked under the SAME table lock BEFORE
                // removing or marking anything: a recycled id's newer
                // generation is never touched. If `Channel.Open` was
                // provably never enqueued (`open_sent == false`, read
                // under the table lock so no concurrent send can flip
                // it), the id returns directly to the reusable
                // `retired` pool with NO `absorb` tombstone. Only when
                // the open WAS sent does the id go to `absorb` (late
                // frames swallowed) rather than `closing` (which would
                // let a spurious `CloseOk` retire it).
                {
                    let mut table = self.inner.shared.channels.lock().await;
                    if table
                        .active
                        .get(&ch_id)
                        .is_some_and(|st| st.generation == generation)
                    {
                        let sent = open_sent.load(Ordering::Acquire);
                        table.active.remove(&ch_id);
                        if sent {
                            table.absorb.insert(ch_id);
                        } else {
                            table.retire(ch_id);
                        }
                    }
                }
                provisional_guard.armed = false;
                Err(e)
            }
        }
    }

    /// Gracefully sends `Connection.Close`, waits for `Connection.CloseOk`, and tears down I/O.
    pub async fn close(&self) -> Result<(), MessagingError> {
        // Even if an internal failure already flipped `closed`, fall
        // through to the teardown below: the I/O tasks must be joined
        // (and the socket dropped), never left running behind an early
        // return.
        let already_closed = self.inner.shared.closed.swap(true, Ordering::AcqRel);
        if !already_closed {
            let (ack_tx, ack_rx) = oneshot::channel();
            *self.inner.shared.conn_close_ack.lock().await = Some(ack_tx);
            let mut p = method_header(10, 50);
            p.extend_from_slice(&200u16.to_be_bytes());
            write_shortstr("Normal shutdown", &mut p)?;
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());

            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                self.inner.writer_tx.send(WriterReq::Frames(vec![AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 0,
                    payload: p,
                }])),
            )
            .await;
            let _ = tokio::time::timeout(Duration::from_secs(2), ack_rx).await;
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                self.inner.writer_tx.send(WriterReq::Close),
            )
            .await;
            self.inner.close_notify.notify_waiters();
        }
        self.inner
            .shared
            .fail_all(&MessagingError::closed("AMQP connection closed"))
            .await;
        if let Some((w, r)) = self.inner.tasks.lock().await.take() {
            w.abort();
            r.abort();
            let _ = w.await;
            let _ = r.await;
        }
        Ok(())
    }
}

async fn handle_incoming_frame(
    shared: &Arc<AmqpShared>,
    writer_tx: &mpsc::Sender<WriterReq>,
    frame: AmqpFrame,
) -> Result<(), MessagingError> {
    if frame.frame_type == FRAME_HEARTBEAT {
        if frame.channel != 0 || !frame.payload.is_empty() {
            return Err(MessagingError::protocol("malformed AMQP heartbeat frame"));
        }
        return Ok(());
    }
    if frame.channel == 0 {
        if frame.frame_type != FRAME_METHOD {
            return Err(MessagingError::protocol("non-method frame on channel 0"));
        }
        let (cid, mid, mut c) = parse_method_id(&frame.payload)?;
        match (cid, mid) {
            (10, 50) => {
                let reply_code = c.read_u16()?;
                let _ = c.read_shortstr()?;
                let c_id = c.read_u16()?;
                let m_id = c.read_u16()?;
                // Dedicated priority `CloseOk` channel: the writer
                // polls it BEFORE draining the normal writer queue,
                // writes/flushes `Connection.CloseOk`, acks, and exits
                // immediately. We await that ack (bounded 250ms) BEFORE
                // returning the error that makes the reader call
                // `fail_all` and signal shutdown — so the biased
                // shutdown select can never discard the `CloseOk`
                // frame, and a queued backlog in `writer_rx` can never
                // delay or discard it either.
                let (ack_tx, ack_rx) = oneshot::channel();
                let sent = {
                    let mut slot = shared.close_ok_tx.lock().await;
                    match slot.take() {
                        Some(close_ok_tx) => close_ok_tx.send((
                            AmqpFrame {
                                frame_type: FRAME_METHOD,
                                channel: 0,
                                payload: method_header(10, 51),
                            },
                            ack_tx,
                        )),
                        None => Err((
                            AmqpFrame {
                                frame_type: FRAME_METHOD,
                                channel: 0,
                                payload: method_header(10, 51),
                            },
                            ack_tx,
                        )),
                    }
                };
                if sent.is_ok() {
                    let _ = tokio::time::timeout(Duration::from_millis(250), ack_rx).await;
                }
                // Only now signal transport shutdown: `fail_all`
                // (from the reader loop) sends `shutdown_tx = true`
                // after this handler returns, by which time the
                // writer has already flushed `CloseOk` or timed out.
                return Err(sanitize_amqp_close("connection", reply_code, c_id, m_id));
            }
            (10, 51) => {
                if let Some(ack) = shared.conn_close_ack.lock().await.take() {
                    let _ = ack.send(());
                }
                return Err(MessagingError::closed("AMQP connection closed"));
            }
            _ => return Err(MessagingError::protocol("unexpected method on channel 0")),
        }
    }

    // ONE channel-table lock for the WHOLE dispatch decision:
    // `active`, `closing`, `absorb`, and `retired` are observed and
    // mutated atomically, so the reader can never sample `closing`
    // before taking the channel lock and miss a concurrent poison
    // (or vice versa). A poisoned channel stays registered in
    // `active` while its `Channel.Close` is outstanding, and the
    // broker may still send trailing in-flight frames (content
    // header/body, late deliveries) on it; those are absorbed
    // cleanly, never parsed as fresh content on the poisoned state.
    let mut table = shared.channels.lock().await;
    let method_id = if frame.frame_type == FRAME_METHOD {
        parse_method_id(&frame.payload).ok().map(|(a, b, _)| (a, b))
    } else {
        None
    };
    if method_id == Some((20, 41)) {
        // `Channel.CloseOk`: retire the id ONLY if a close was
        // actually sent for it — `table.closing.remove(..)` (our side
        // enqueued `Channel.Close` and recorded the id in `closing`
        // in the same atomic lock scope) or the active entry had
        // `close_sent == true`. If neither is true we never sent
        // `Channel.Close` for this id: a connection protocol error,
        // never a retirement (retiring would let a recycled id alias
        // live state). This also covers timed-out closes whose
        // active entry was already removed while `CloseOk` was in
        // flight: the id remains in `closing` until this arrives.
        let was_closing = table.closing.remove(&frame.channel);
        let active_close_sent = table
            .active
            .get(&frame.channel)
            .is_some_and(|st| st.close_sent);
        if was_closing || active_close_sent {
            // Clear any `absorb` tombstone BEFORE retiring (R8): a
            // poisoned channel carries BOTH `closing`/`close_sent`
            // AND an `absorb` tombstone, and `is_in_use` checks
            // `absorb`, so leaving it would permanently discard the
            // just-retired id from the allocator's recycled pool.
            table.absorb.remove(&frame.channel);
            table.retire(frame.channel);
            if let Some(mut st) = table.active.remove(&frame.channel) {
                complete_rpc(&mut st, Ok(RpcReply::ChannelCloseOk));
                st.fail_all(&MessagingError::closed("AMQP channel closed"));
            }
            // A timed-out close may have removed the active entry;
            // the `closing` removal above is the retirement record.
            return Ok(());
        }
        return Err(MessagingError::protocol(
            "unexpected Channel.CloseOk without an outstanding Channel.Close",
        ));
    }
    if table.closing.contains(&frame.channel) || table.absorb.contains(&frame.channel) {
        if method_id == Some((20, 40)) {
            // Broker `Channel.Close` overlapping a channel we are
            // already handling. If WE have an outstanding local
            // `Channel.Close` (`closing` contains the id, or the
            // active entry has `close_sent`), answer `CloseOk`, mark
            // an `absorb` tombstone, and KEEP the id in `closing`:
            // do NOT retire yet — retirement waits for the peer's
            // `Channel.CloseOk` answering OUR local `Channel.Close`,
            // so that later `CloseOk` can never arrive as unsolicited
            // and fail the connection. If queuing the `CloseOk`
            // times out/fails, tear the connection down via
            // `fail_all` instead of retiring anything.
            let had_local_close = table.closing.contains(&frame.channel)
                || table
                    .active
                    .get(&frame.channel)
                    .is_some_and(|st| st.close_sent);
            // Record state under the lock, then DROP the lock BEFORE
            // awaiting the writer (R8): producers may already hold
            // writer permits while waiting on this lock, so holding
            // it across `writer_tx.send(...).await` is a lock-order
            // inversion deadlock. With no outstanding local close,
            // fail/remove the active entry now; with one, keep the
            // entry + `closing` so the later peer `CloseOk` retires
            // the id (and clears this `absorb`, per the CloseOk
            // branch above).
            table.absorb.insert(frame.channel);
            if had_local_close {
                table.closing.insert(frame.channel);
            } else if let Some(mut st) = table.active.remove(&frame.channel) {
                st.fail_all(&MessagingError::closed("AMQP channel closed"));
            }
            drop(table);
            let send_res = tokio::time::timeout(
                Duration::from_secs(2),
                writer_tx.send(WriterReq::Frames(vec![AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: frame.channel,
                    payload: method_header(20, 41),
                }])),
            )
            .await;
            if !matches!(send_res, Ok(Ok(()))) {
                let err = MessagingError::io(
                    "AMQP writer unavailable while answering peer Channel.Close",
                );
                shared.fail_all(&err).await;
                return Err(err);
            }
            if !had_local_close {
                // `CloseOk` queued and we never sent `Channel.Close`:
                // retire now (re-acquiring the lock) unless the id
                // was somehow re-occupied in the unlocked window.
                let mut table = shared.channels.lock().await;
                if table.absorb.contains(&frame.channel)
                    && !table.active.contains_key(&frame.channel)
                {
                    table.absorb.remove(&frame.channel);
                    table.retire(frame.channel);
                }
            }
            // With an outstanding local close the id stays in
            // `closing` (plus `absorb`) for the peer's `CloseOk`.
        }
        // Every other late frame on a closing/absorbed channel
        // (including a duplicate broker close on an `absorb`
        // tombstone, where we never sent `Channel.Close`): swallow.
        return Ok(());
    }

    if method_id == Some((20, 40)) && frame.frame_type == FRAME_METHOD {
        // Broker-initiated `Channel.Close` on a live channel (R8):
        // record state under the lock, DROP the lock, and only then
        // await the writer for the `CloseOk` reply — never hold the
        // channel-table lock across `writer_tx.send(...).await`
        // (producers may hold writer permits while waiting on this
        // lock: lock-order inversion). With no outstanding local
        // close, fail/remove the entry now and retire the id after
        // a successful send; with one, keep the entry + `closing`
        // so the peer's `CloseOk` for OUR close retires it later.
        let Some(generation) = table.active.get(&frame.channel).map(|st| st.generation) else {
            return Err(MessagingError::protocol("AMQP frame for unknown channel"));
        };
        let had_local_close = table.closing.contains(&frame.channel)
            || table
                .active
                .get(&frame.channel)
                .is_some_and(|st| st.close_sent);
        let (_cid, _mid, mut c) = parse_method_id(&frame.payload)?;
        let reply_code = c.read_u16()?;
        let _ = c.read_shortstr()?;
        let c_id = c.read_u16()?;
        let m_id = c.read_u16()?;
        table.absorb.insert(frame.channel);
        if had_local_close {
            table.closing.insert(frame.channel);
        } else {
            let err = sanitize_amqp_close("channel", reply_code, c_id, m_id);
            if let Some(st) = table.active.get_mut(&frame.channel) {
                st.fail_all(&err);
            }
            table.active.remove(&frame.channel);
        }
        drop(table);
        let send_res = tokio::time::timeout(
            Duration::from_secs(2),
            writer_tx.send(WriterReq::Frames(vec![AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: frame.channel,
                payload: method_header(20, 41),
            }])),
        )
        .await;
        if !matches!(send_res, Ok(Ok(()))) {
            let err =
                MessagingError::io("AMQP writer unavailable while answering peer Channel.Close");
            shared.fail_all(&err).await;
            return Err(err);
        }
        if !had_local_close {
            let mut table = shared.channels.lock().await;
            let still_matching = table
                .active
                .get(&frame.channel)
                .is_none_or(|st| st.generation == generation);
            if still_matching
                && !table.active.contains_key(&frame.channel)
                && table.absorb.contains(&frame.channel)
            {
                table.absorb.remove(&frame.channel);
                table.retire(frame.channel);
            }
        }
        return Ok(());
    }

    let Some(ch) = table.active.get_mut(&frame.channel) else {
        return Err(MessagingError::protocol("AMQP frame for unknown channel"));
    };

    match frame.frame_type {
        FRAME_METHOD => {
            let (cid, mid, mut c) = parse_method_id(&frame.payload)?;
            match (cid, mid) {
                (20, 11) => complete_rpc(ch, Ok(RpcReply::ChannelOpenOk)),
                // `(20, 40)` Channel.Close is handled ABOVE (before
                // borrowing the entry) so the table lock is dropped
                // before awaiting the writer for `CloseOk` (R8).
                (40, 11) => complete_rpc(ch, Ok(RpcReply::ExchangeDeclareOk)),
                (40, 21) => complete_rpc(ch, Ok(RpcReply::ExchangeDeleteOk)),
                (50, 11) => {
                    let queue = c.read_shortstr()?;
                    let message_count = c.read_u32()?;
                    let consumer_count = c.read_u32()?;
                    complete_rpc(
                        ch,
                        Ok(RpcReply::QueueDeclareOk(QueueDeclareOk {
                            queue: Some(queue),
                            message_count: Some(message_count),
                            consumer_count: Some(consumer_count),
                        })),
                    );
                }
                (50, 21) => complete_rpc(ch, Ok(RpcReply::QueueBindOk)),
                (50, 41) => {
                    let message_count = c.read_u32()?;
                    complete_rpc(ch, Ok(RpcReply::QueueDeleteOk(message_count)));
                }
                (60, 11) => complete_rpc(ch, Ok(RpcReply::BasicQosOk)),
                (60, 21) => {
                    let tag = c.read_shortstr()?;
                    complete_rpc(ch, Ok(RpcReply::BasicConsumeOk(tag)));
                }
                (60, 31) => {
                    let tag = c.read_shortstr()?;
                    ch.consumers.remove(&tag);
                    complete_rpc(ch, Ok(RpcReply::BasicCancelOk(tag)));
                }
                (85, 11) => complete_rpc(ch, Ok(RpcReply::ConfirmSelectOk)),
                (60, 30) => {
                    // Broker-initiated Basic.Cancel: end the consumer and
                    // drop its sender so next() resolves with a Closed error.
                    let tag = c.read_shortstr()?;
                    if c.remaining() > 0 {
                        let _ = c.read_u8();
                    }
                    if let Some(slot) = ch.consumers.remove(&tag) {
                        set_consumer_reason(
                            &slot.reason,
                            MessagingError::closed("AMQP consumer cancelled by broker"),
                        );
                    }
                }
                (60, 80) | (60, 120) => {
                    let delivery_tag = c.read_u64()?;
                    let multiple = c.read_u8()? != 0;
                    let is_nack = mid == 120;
                    let result: Result<(), MessagingError> = if is_nack {
                        Err(MessagingError::server(
                            "AMQP broker negatively acknowledged publish (Basic.Nack)",
                        ))
                    } else {
                        Ok(())
                    };
                    if multiple {
                        let tags: Vec<u64> = ch
                            .pending_confirms
                            .keys()
                            .copied()
                            .filter(|t| *t <= delivery_tag)
                            .collect();
                        for t in tags {
                            if let Some(tx) = ch.pending_confirms.remove(&t) {
                                let _ = tx.send(result.clone());
                            }
                        }
                    } else if let Some(tx) = ch.pending_confirms.remove(&delivery_tag) {
                        let _ = tx.send(result);
                    }
                }
                (60, 50) => {
                    if ch.pending_content.is_some() {
                        return Err(MessagingError::protocol(
                            "unexpected Basic.Return while previous content incomplete",
                        ));
                    }
                    let reply_code = c.read_u16()?;
                    let _reply_text = c.read_shortstr()?;
                    let exchange = c.read_shortstr()?;
                    let routing_key = c.read_shortstr()?;
                    ch.pending_content = Some(PendingContent::AwaitingHeader {
                        is_get: false,
                        consumer_tag: None,
                        delivery_tag: 0,
                        redelivered: false,
                        exchange,
                        routing_key,
                        message_count: None,
                        reply_code: Some(reply_code),
                    });
                }
                (60, 60) => {
                    if ch.pending_content.is_some() {
                        return Err(MessagingError::protocol(
                            "unexpected Basic.Deliver while previous content incomplete",
                        ));
                    }
                    let consumer_tag = c.read_shortstr()?;
                    let delivery_tag = c.read_u64()?;
                    let redelivered = c.read_u8()? != 0;
                    let exchange = c.read_shortstr()?;
                    let routing_key = c.read_shortstr()?;
                    ch.pending_content = Some(PendingContent::AwaitingHeader {
                        is_get: false,
                        consumer_tag: Some(consumer_tag),
                        delivery_tag,
                        redelivered,
                        exchange,
                        routing_key,
                        message_count: None,
                        reply_code: None,
                    });
                }
                (60, 71) => {
                    if ch.pending_content.is_some() {
                        return Err(MessagingError::protocol(
                            "unexpected Basic.GetOk while previous content incomplete",
                        ));
                    }
                    let delivery_tag = c.read_u64()?;
                    let redelivered = c.read_u8()? != 0;
                    let exchange = c.read_shortstr()?;
                    let routing_key = c.read_shortstr()?;
                    let message_count = c.read_u32()?;
                    ch.pending_content = Some(PendingContent::AwaitingHeader {
                        is_get: true,
                        consumer_tag: None,
                        delivery_tag,
                        redelivered,
                        exchange,
                        routing_key,
                        message_count: Some(message_count),
                        reply_code: None,
                    });
                }
                (60, 72) => {
                    let _cluster_id = c.read_shortstr()?;
                    complete_rpc(ch, Ok(RpcReply::BasicGetResult(None)));
                }
                _ => {}
            }
        }
        FRAME_HEADER => {
            let pending = ch
                .pending_content
                .take()
                .ok_or_else(|| MessagingError::protocol("unexpected AMQP content header frame"))?;
            let PendingContent::AwaitingHeader {
                is_get,
                consumer_tag,
                delivery_tag,
                redelivered,
                exchange,
                routing_key,
                message_count,
                reply_code,
            } = pending
            else {
                return Err(MessagingError::protocol("duplicate AMQP content header"));
            };
            let (body_size, properties) = decode_basic_header(&frame.payload)?;
            // Charge declared body size AND parsed properties/headers heap
            // estimate, held by an RAII guard inside the pending assembly:
            // any drop path (complete, channel close/poison/fail, protocol
            // error) refunds the reservation exactly once.
            // Claim even for zero-body content when the header/property
            // heap estimate is non-zero, so header bytes are never
            // uncharged in-flight heap.
            // Exact-capacity body assembly: validate the declared length
            // against the in-flight cap BEFORE allocating, preallocate
            // the full declared size, and charge the body's ACTUAL
            // capacity (plus the properties estimate) so the in-flight
            // accounting always matches the retained Vec heap. Extending
            // to the declared length can never grow past the reservation.
            //
            // PRE-ALLOCATION budget check: the projected charge —
            // declared length PLUS routing exchange/key capacities PLUS
            // the properties heap estimate (plus consumer-tag capacity)
            // — is checked against the connection-wide in-flight budget
            // BEFORE `try_reserve_exact` allocates anything, so an
            // over-budget declared length never allocates a body-sized
            // buffer. After the allocation, the ACTUAL body capacity is
            // charged instead (re-checked atomically by `try_claim`:
            // if the allocator rounded capacity above the budget the
            // claim fails cleanly and nothing is charged).
            let declared_len = usize::try_from(body_size).unwrap_or(usize::MAX);
            // An incomplete NONEMPTY delivery boxes the properties
            // (`Box<BasicProperties>` in `AwaitingBody`): charge the
            // box allocation itself in BOTH the pre-allocation budget
            // check and the tracked in-flight charge below. The
            // `InflightCharge` guard stored in the pending assembly
            // refunds it symmetrically on completion/clear.
            let boxed_properties_charge = if body_size > 0 {
                std::mem::size_of::<BasicProperties>()
            } else {
                0
            };
            let projected_charge = declared_len
                .saturating_add(exchange.capacity())
                .saturating_add(routing_key.capacity())
                .saturating_add(properties_heap_bytes(&properties))
                .saturating_add(boxed_properties_charge)
                .saturating_add(
                    consumer_tag
                        .as_ref()
                        .map_or(0, std::string::String::capacity),
                );
            if declared_len > MAX_INFLIGHT_BODY_BYTES
                || shared
                    .inflight_body_bytes
                    .load(std::sync::atomic::Ordering::Acquire)
                    .saturating_add(projected_charge)
                    > MAX_INFLIGHT_BODY_BYTES
            {
                return Err(MessagingError::limit(
                    "AMQP in-flight content body bytes exceed limit",
                ));
            }
            let mut body_buf: Vec<u8> = Vec::new();
            if body_size > 0 {
                body_buf
                    .try_reserve_exact(declared_len)
                    .map_err(|_| MessagingError::limit("AMQP body allocation failed"))?;
            }
            let inflight_guard = {
                let expected_charge = body_buf
                    .capacity()
                    .saturating_add(exchange.capacity())
                    .saturating_add(routing_key.capacity())
                    .saturating_add(properties_heap_bytes(&properties))
                    .saturating_add(boxed_properties_charge)
                    .saturating_add(
                        consumer_tag
                            .as_ref()
                            .map_or(0, std::string::String::capacity),
                    );
                if expected_charge > 0 {
                    match InflightCharge::try_claim(&shared.inflight_body_bytes, expected_charge) {
                        Some(guard) => Some(guard),
                        None => {
                            return Err(MessagingError::limit(
                                "AMQP in-flight content body bytes exceed limit",
                            ));
                        }
                    }
                } else {
                    None
                }
            };
            if body_size == 0 {
                let close_enqueued = dispatch_delivery(
                    shared,
                    ch,
                    is_get,
                    AmqpDelivery {
                        consumer_tag,
                        delivery_tag,
                        redelivered,
                        exchange,
                        routing_key,
                        message_count,
                        properties,
                        content: Vec::new(),
                        returned: reply_code.is_some(),
                        reply_code,
                    },
                    writer_tx,
                    frame.channel,
                )
                .await;
                if let Some(close_enqueued) = close_enqueued {
                    // Overflow poisoned the channel (pending content
                    // cleared): ALWAYS leave an `absorb` tombstone so
                    // trailing frames are swallowed even when the
                    // close could not be enqueued yet. Only when the
                    // overflow close was actually enqueued by
                    // `dispatch_delivery` do we ALSO record the id in
                    // `closing` (same table lock scope).
                    table.absorb.insert(frame.channel);
                    if close_enqueued {
                        table.closing.insert(frame.channel);
                    }
                }
            } else {
                let expected = body_size as usize;
                let body = body_buf;
                ch.pending_content = Some(PendingContent::AwaitingBody {
                    is_get,
                    consumer_tag,
                    delivery_tag,
                    redelivered,
                    exchange,
                    routing_key,
                    message_count,
                    reply_code,
                    properties: Box::new(properties),
                    expected_size: expected,
                    body,
                    inflight: inflight_guard.expect("guard claimed for non-empty body"),
                });
            }
        }
        FRAME_BODY => {
            let pending = ch
                .pending_content
                .take()
                .ok_or_else(|| MessagingError::protocol("unexpected AMQP content body frame"))?;
            let PendingContent::AwaitingBody {
                is_get,
                consumer_tag,
                delivery_tag,
                redelivered,
                exchange,
                routing_key,
                message_count,
                reply_code,
                properties,
                expected_size,
                mut body,
                inflight,
            } = pending
            else {
                return Err(MessagingError::protocol(
                    "AMQP content body arrived before content header",
                ));
            };
            if body.len() + frame.payload.len() > expected_size {
                // `inflight` drops here, refunding the reservation.
                return Err(MessagingError::protocol(
                    "AMQP content body exceeded header body_size",
                ));
            }
            body.extend_from_slice(&frame.payload);
            if body.len() == expected_size {
                // Guard refunds on drop at the end of this arm, after the
                // completed delivery has been dispatched/charged to its
                // consumer queue.
                let close_enqueued = dispatch_delivery(
                    shared,
                    ch,
                    is_get,
                    AmqpDelivery {
                        consumer_tag,
                        delivery_tag,
                        redelivered,
                        exchange,
                        routing_key,
                        message_count,
                        properties: *properties,
                        content: body,
                        returned: reply_code.is_some(),
                        reply_code,
                    },
                    writer_tx,
                    frame.channel,
                )
                .await;
                if let Some(close_enqueued) = close_enqueued {
                    table.absorb.insert(frame.channel);
                    if close_enqueued {
                        table.closing.insert(frame.channel);
                    }
                }
            } else {
                ch.pending_content = Some(PendingContent::AwaitingBody {
                    is_get,
                    consumer_tag,
                    delivery_tag,
                    redelivered,
                    exchange,
                    routing_key,
                    message_count,
                    reply_code,
                    properties,
                    expected_size,
                    body,
                    inflight,
                });
            }
        }
        _ => return Err(MessagingError::protocol("unknown AMQP frame type")),
    }
    Ok(())
}

fn complete_rpc(ch: &mut ChannelState, reply: Result<RpcReply, MessagingError>) {
    // Skip waiters whose receiver was dropped (cancelled rpc_call
    // futures): their reply must never be consumed by a later RPC, and
    // a pre-send cancellation produces no reply at all, so the first
    // live waiter in FIFO order owns the next reply on the wire.
    while let Some((_, tx)) = ch.pending_rpcs.pop_front() {
        if tx.is_closed() {
            continue;
        }
        let _ = tx.send(reply);
        return;
    }
}

/// Dispatches one completed delivery. Returns `None` when no
/// overflow poison was applied; `Some(true)` when overflow poisoned
/// the channel AND its `Channel.Close` was actually enqueued (the
/// caller then records the id in `table.closing`); and `Some(false)`
/// when overflow poisoned the channel but the close was NOT enqueued
/// (writer backpressure — the caller must still insert an `absorb`
/// tombstone so trailing frames are swallowed while any retry runs).
async fn dispatch_delivery(
    shared: &Arc<AmqpShared>,
    ch: &mut ChannelState,
    is_get: bool,
    delivery: AmqpDelivery,
    writer_tx: &mpsc::Sender<WriterReq>,
    channel_id: u16,
) -> Option<bool> {
    if delivery.returned {
        // Basic.Return: bounded by count AND bytes; overflow is recorded
        // as a sticky terminal error surfaced by take_returns(). Once
        // overflowed, no further returns are accepted (buffering stops),
        // but already-retained messages are preserved for the caller.
        if ch.returns_overflow.is_some() {
            return None;
        }
        let size = delivery_heap_bytes(&delivery);
        if ch.returns.len() >= MAX_RETURNED_MESSAGES
            || ch.returns_bytes.saturating_add(size) > MAX_RETURNS_BYTES
        {
            if ch.returns_overflow.is_none() {
                ch.returns_overflow = Some(MessagingError::limit(
                    "AMQP Basic.Return buffer overflow; returned messages exceeded limit",
                ));
            }
            return None;
        }
        ch.returns_bytes = ch.returns_bytes.saturating_add(size);
        ch.returns.push_back(delivery);
        return None;
    }
    if is_get {
        complete_rpc(ch, Ok(RpcReply::BasicGetResult(Some(Box::new(delivery)))));
        return None;
    }
    let tag = delivery.consumer_tag.as_ref()?.clone();
    // Clone slot handles, then release the borrow so overflow can remove
    // the consumer from the registry immediately.
    let (slot_tx, slot_bytes, slot_reason, slot_no_ack) = match ch.consumers.get(&tag) {
        Some(slot) => (
            slot.tx.clone(),
            slot.queued_bytes.clone(),
            slot.reason.clone(),
            slot.no_ack,
        ),
        None => return None,
    };
    // Charge the EXACT delivery instance being queued (no clone):
    // the charged byte count travels with the item in the queue and
    // is refunded verbatim on dequeue, so `queued_bytes` returns to
    // exactly 0 when drained — no capacity-estimate drift.
    let size = delivery_heap_bytes(&delivery);
    let overflow_delivery_tag = delivery.delivery_tag;
    let cur = slot_bytes.load(Ordering::Acquire);
    let byte_overflow = cur.saturating_add(size) > MAX_DELIVERY_QUEUE_BYTES;
    let mut sent = false;
    let mut queued: Option<(AmqpDelivery, usize)> = Some((delivery, size));
    if !byte_overflow {
        // Charge BEFORE send; roll back on failure.
        slot_bytes.fetch_add(size, std::sync::atomic::Ordering::AcqRel);
        match slot_tx.try_send(queued.take().expect("queued delivery present")) {
            Ok(()) => sent = true,
            Err(tokio::sync::mpsc::error::TrySendError::Full(item)) => {
                queued = Some(item);
                saturating_sub_atomic(&slot_bytes, size);
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(item)) => {
                queued = Some(item);
                saturating_sub_atomic(&slot_bytes, size);
            }
        }
    }
    if sent {
        return None;
    }
    let (delivery, _charged) = queued.expect("unsent delivery retained for overflow handling");
    debug_assert_eq!(delivery.delivery_tag, overflow_delivery_tag);
    // Overflow: terminate this consumer now. Remove its sender from the
    // registry (dropping our clone) so buffered items drain and next()
    // surfaces the recorded limit error instead of hanging.
    let overflow_err = MessagingError::limit("AMQP consumer slow consumer: delivery queue full");
    set_consumer_reason(&slot_reason, overflow_err.clone());
    drop(slot_tx);
    // Transition the WHOLE channel to closing/failed now: fail local
    // state (clearing consumers/pending work) and queue Basic.Nack
    // (0x02, only when !no_ack) + Channel.Close so the broker stops
    // ALL in-flight deliveries cleanly and requeues any unacked
    // frames instead of silently dropping later deliveries.
    // `close_sent` and the caller's `table.closing` insertion happen
    // ONLY after the `Channel.Close` frame is actually enqueued
    // below (this function returns `Some(true)` then, and the reader
    // — still holding the one table lock — records the id in
    // `closing`), so a `CloseOk` can never retire an id for which
    // no `Channel.Close` was sent. The poison above cleared
    // `pending_content` and set `closed`; the caller inserts an
    // `absorb` tombstone for BOTH the enqueued and the
    // backpressured (`Some(false)`) outcomes, so trailing frames
    // are always absorbed cleanly.
    ch.fail_all(&overflow_err);
    let mut frames = Vec::new();
    if !slot_no_ack {
        let mut p = method_header(60, 120);
        p.extend_from_slice(&delivery.delivery_tag.to_be_bytes());
        // Basic.Nack flags octet: bit0 = multiple (0x01), bit1 = requeue
        // (0x02). Overflow requeues exactly this delivery: 0x02.
        p.push(0x02);
        frames.push(AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: channel_id,
            payload: p,
        });
    }
    let mut close_p = method_header(20, 40);
    close_p.extend_from_slice(&200u16.to_be_bytes());
    let mut has_close_frame = false;
    if write_shortstr("consumer overflow", &mut close_p).is_ok() {
        close_p.extend_from_slice(&0u16.to_be_bytes());
        close_p.extend_from_slice(&0u16.to_be_bytes());
        frames.push(AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: channel_id,
            payload: close_p,
        });
        has_close_frame = true;
    }
    if writer_tx.try_send(WriterReq::Frames(frames)).is_ok() {
        if has_close_frame {
            // `Channel.Close` actually enqueued while the reader
            // holds the channel-table lock: record `close_sent`
            // now; the caller inserts the id into `table.closing`
            // in the same lock scope before releasing it.
            ch.close_sent = true;
            return Some(true);
        }
        return Some(false);
    }
    // Writer queue full/closed: broker-side resources must never be
    // stranded — fail the whole connection cleanly (spawned via the
    // captured runtime handle, since the reader currently holds the
    // channels lock; it runs as soon as this frame handling
    // releases it).
    shared.closed.store(true, Ordering::Release);
    let shared_clone = shared.clone();
    let err = MessagingError::io("AMQP writer queue full while sending consumer overflow close");
    shared.runtime_handle.spawn(async move {
        shared_clone.fail_all(&err).await;
    });
    Some(false)
}

/// Active AMQP 0-9-1 channel handle.
#[derive(Clone)]
pub struct AmqpChannel {
    id: u16,
    generation: u64,
    inner: Arc<AmqpConnInner>,
    rpc_lock: Arc<Mutex<()>>,
    publish_lock: Arc<Mutex<()>>,
    closed: Arc<AtomicBool>,
}

/// Active consumer stream receiving `Basic.Deliver` messages.
pub struct AmqpConsumer {
    rx: Mutex<mpsc::Receiver<(AmqpDelivery, usize)>>,
    queued_bytes: Arc<std::sync::atomic::AtomicUsize>,
    reason: ConsumerReason,
}

impl AmqpConsumer {
    /// Awaits the next delivered message.
    ///
    /// `Ok(None)` is a clean end (client cancel / channel close).
    /// Broker-initiated cancel, channel failure, and slow-consumer
    /// overflow surface as `Err` with the recorded reason.
    pub async fn next(&self) -> Result<Option<AmqpDelivery>, MessagingError> {
        let msg = self.rx.lock().await.recv().await;
        match msg {
            Some((d, charged)) => {
                // Refund the exact stored charge for this instance.
                saturating_sub_atomic(&self.queued_bytes, charged);
                Ok(Some(d))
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

    /// Queued delivery bytes currently buffered for this consumer.
    #[must_use]
    pub fn queued_bytes(&self) -> usize {
        self.queued_bytes.load(Ordering::Acquire)
    }

    /// The shared queued-bytes counter identifying this consumer
    /// registration (the channel slot holds a clone of the same `Arc`).
    pub(crate) fn queued_bytes_arc(&self) -> Arc<std::sync::atomic::AtomicUsize> {
        self.queued_bytes.clone()
    }
}

/// RAII cleanup for a PROVISIONAL channel registration in
/// `create_channel`: inserted into the table before `Channel.Open`
/// is awaited, so dropping the future mid-RPC would otherwise strand
/// the entry. On drop (unless disarmed on success) the entry is
/// removed generation-checked under the table lock (sync `try_lock`
/// fast path, captured-runtime-handle spawn when contended) — but
/// ONLY when the matching-generation entry is not closed: a closed
/// entry means `Channel.Open` WAS sent and the RPC guard poisoned
/// it, so the entry (and its `absorb` tombstone) must be preserved
/// for the async poison retry to send `Channel.Close` cleanly.
///
/// `open_sent` is set synchronously inside the table lock at the
/// exact `permit.send(Channel.Open)` in `rpc_call` (R8). Once true,
/// this guard MUST do nothing — checked FIRST in `drop` — because
/// `RpcCancelGuard`/`ConfirmPoisonGuard` already owns cleanup via
/// poison, even when its `poison_sync` hit lock contention and
/// spawned an async retry that has not yet marked the entry
/// `closed`. Without this, under contention the guard's spawned
/// cleanup could remove the entry before the poison retry runs.
struct ProvisionalChannelGuard {
    shared: Arc<AmqpShared>,
    id: u16,
    generation: u64,
    armed: bool,
    open_sent: Arc<AtomicBool>,
}

impl Drop for ProvisionalChannelGuard {
    fn drop(&mut self) {
        if self.open_sent.load(Ordering::Acquire) {
            return;
        }
        if !self.armed {
            return;
        }
        match self.shared.channels.try_lock() {
            Ok(mut table) => {
                if table
                    .active
                    .get(&self.id)
                    .is_some_and(|ch| ch.generation == self.generation && !ch.closed)
                {
                    table.active.remove(&self.id);
                    // `Channel.Open` was provably never sent
                    // (`open_sent == false`, checked first above), so
                    // the id returns directly to the reusable retired
                    // pool — NO `absorb` tombstone (R9).
                    table.retire(self.id);
                }
            }
            Err(_) => {
                let shared = self.shared.clone();
                let id = self.id;
                let generation = self.generation;
                let open_sent = self.open_sent.clone();
                let handle = shared.runtime_handle.clone();
                handle.spawn(async move {
                    if open_sent.load(Ordering::Acquire) {
                        return;
                    }
                    let mut table = shared.channels.lock().await;
                    if table
                        .active
                        .get(&id)
                        .is_some_and(|ch| ch.generation == generation && !ch.closed)
                    {
                        table.active.remove(&id);
                        table.retire(id);
                    }
                });
            }
        }
    }
}

/// RAII cleanup for a PROVISIONAL consumer registration in
/// `consume`: inserted into the channel state before
/// `Basic.Consume` is awaited. On drop (unless disarmed on
/// success) the slot is removed only if it is still THIS
/// registration (generation-checked channel state plus slot
/// identity via the shared queued-bytes `Arc`), so a replacement
/// consumer reusing the tag is never clobbered.
struct ProvisionalConsumerGuard {
    shared: Arc<AmqpShared>,
    channel_id: u16,
    generation: u64,
    tag: String,
    queued_bytes: Arc<std::sync::atomic::AtomicUsize>,
    armed: bool,
}

impl Drop for ProvisionalConsumerGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        match self.shared.channels.try_lock() {
            Ok(mut table) => {
                if let Some(ch) = table
                    .active
                    .get_mut(&self.channel_id)
                    .filter(|ch| ch.generation == self.generation)
                    && ch
                        .consumers
                        .get(&self.tag)
                        .is_some_and(|slot| Arc::ptr_eq(&slot.queued_bytes, &self.queued_bytes))
                {
                    ch.consumers.remove(&self.tag);
                }
            }
            Err(_) => {
                let shared = self.shared.clone();
                let channel_id = self.channel_id;
                let generation = self.generation;
                let tag = self.tag.clone();
                let queued_bytes = self.queued_bytes.clone();
                let handle = shared.runtime_handle.clone();
                handle.spawn(async move {
                    let mut table = shared.channels.lock().await;
                    if let Some(ch) = table
                        .active
                        .get_mut(&channel_id)
                        .filter(|ch| ch.generation == generation)
                        && ch
                            .consumers
                            .get(&tag)
                            .is_some_and(|slot| Arc::ptr_eq(&slot.queued_bytes, &queued_bytes))
                    {
                        ch.consumers.remove(&tag);
                    }
                });
            }
        }
    }
}

/// RAII cancellation guard for RPC and confirm-mode operations.
///
/// Two-phase semantics, driven by `sent`:
/// - Dropped BEFORE the outbound frame was synchronously enqueued
///   (`sent == false`): nothing reached the broker, so the guard only
///   removes its own registered waiter (matched by `waiter_id`, or its
///   pending-confirm entry matched by `confirm_tag`) — no poison, no
///   orphaned FIFO entry.
/// - Dropped AFTER the frame was enqueued (`sent == true`): the broker
///   will still answer on the wire. For RPC/confirm-select semantics
///   (`poison_on_sent_drop`) the guard poisons the channel sync-first
///   with an async retry, so the synchronous reply can never be
///   consumed by a later RPC and confirm sequence numbers never
///   desynchronize. For publisher confirms the frames WERE enqueued
///   in exact tag order, so a late ack for the removed tag is inert
///   and the guard merely cleans up its confirm entry.
struct ConfirmPoisonGuard {
    channel: AmqpChannel,
    armed: bool,
    sent: bool,
    waiter_id: Option<u64>,
    confirm_tag: Option<u64>,
    poison_on_sent_drop: bool,
}

impl Drop for ConfirmPoisonGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if self.sent && self.poison_on_sent_drop {
            let (applied, sent) = self.channel.poison_sync();
            if !applied || !sent {
                // Spawn through the CAPTURED runtime handle (never
                // `Handle::try_current`): dropping outside an ambient
                // Tokio context still schedules the async poison,
                // which re-checks the generation under the lock.
                let channel = self.channel.clone();
                let channel2 = channel.clone();
                channel2
                    .inner
                    .shared
                    .runtime_handle
                    .clone()
                    .spawn(async move {
                        channel.poison().await;
                    });
            }
            return;
        }
        if let Some(waiter_id) = self.waiter_id {
            self.channel.remove_rpc_waiter(waiter_id);
        }
        if let Some(tag) = self.confirm_tag {
            self.channel.remove_confirm_waiter(tag);
        }
    }
}

impl AmqpChannel {
    /// Poisons this channel after an incomplete RPC: marks it closed,
    /// fails pending RPCs/confirms/consumers, and queues `Channel.Close`.
    /// The poisoned entry stays in the channel map (blocking id reuse)
    /// until the broker's `Channel.Close`/`CloseOk` removes it, which
    /// closes the race where a fresh channel could take the id and then
    /// receive the delayed `Channel.Close`.
    fn channel_close_frame(&self) -> Option<AmqpFrame> {
        let mut p = method_header(20, 40);
        p.extend_from_slice(&200u16.to_be_bytes());
        write_shortstr("RPC cancelled", &mut p).ok()?;
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());
        Some(AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: p,
        })
    }

    /// Fails all pending work on `ch` (shared by sync/async poison paths).
    /// Generation-checked mutable access to THIS handle's channel state:
    /// a stale handle (recycled id, older generation) gets `None` and
    /// must treat itself as closed.
    fn state_mut<'m>(&self, table: &'m mut ChannelTable) -> Option<&'m mut ChannelState> {
        let generation = self.generation;
        table
            .active
            .get_mut(&self.id)
            .filter(|ch| ch.generation == generation)
    }

    /// Generation-checked removal of this handle's channel state.
    fn remove_own_state(&self, table: &mut ChannelTable) -> Option<ChannelState> {
        let generation = self.generation;
        match table.active.get(&self.id) {
            Some(ch) if ch.generation == generation => table.active.remove(&self.id),
            _ => None,
        }
    }

    /// Removes one RPC waiter by id (sync try_lock fast path, spawned
    /// async cleanup when the channel map is contended). `complete_rpc`
    /// additionally skips closed receivers, so a not-yet-removed orphan
    /// can never consume a later RPC's reply.
    fn remove_rpc_waiter(&self, waiter_id: u64) {
        match self.inner.shared.channels.try_lock() {
            Ok(mut channels) => {
                if let Some(ch) = self.state_mut(&mut channels) {
                    ch.pending_rpcs.retain(|(id, _)| *id != waiter_id);
                }
            }
            Err(_) => {
                let channel = self.clone();
                let channel2 = channel.clone();
                channel2
                    .inner
                    .shared
                    .runtime_handle
                    .clone()
                    .spawn(async move {
                        let mut channels = channel.inner.shared.channels.lock().await;
                        if let Some(ch) = channel.state_mut(&mut channels) {
                            ch.pending_rpcs.retain(|(id, _)| *id != waiter_id);
                        }
                    });
            }
        }
    }

    /// Removes one pending-confirm waiter by tag (sync fast path with
    /// spawned async fallback; generation-checked throughout).
    fn remove_confirm_waiter(&self, tag: u64) {
        match self.inner.shared.channels.try_lock() {
            Ok(mut channels) => {
                if let Some(ch) = self.state_mut(&mut channels) {
                    ch.pending_confirms.remove(&tag);
                }
            }
            Err(_) => {
                let channel = self.clone();
                let channel2 = channel.clone();
                channel2
                    .inner
                    .shared
                    .runtime_handle
                    .clone()
                    .spawn(async move {
                        let mut channels = channel.inner.shared.channels.lock().await;
                        if let Some(ch) = channel.state_mut(&mut channels) {
                            ch.pending_confirms.remove(&tag);
                        }
                    });
            }
        }
    }

    fn apply_poison_to(ch: &mut ChannelState) {
        ch.closed = true;
        while let Some((_, tx)) = ch.pending_rpcs.pop_front() {
            let _ = tx.send(Err(MessagingError::closed(
                "AMQP channel closed after incomplete RPC",
            )));
        }
        for slot in ch.consumers.values() {
            set_consumer_reason(
                &slot.reason,
                MessagingError::closed("AMQP channel closed after incomplete RPC"),
            );
        }
        ch.consumers.clear();
        ch.pending_content = None;
        let confirms: Vec<_> = ch.pending_confirms.drain().collect();
        for (_, tx) in confirms {
            let _ = tx.send(Err(MessagingError::closed(
                "AMQP channel closed after incomplete RPC",
            )));
        }
    }

    /// Synchronous poison core usable from a `Drop` guard: marks the
    /// channel closed, fails pending work if the channel table is
    /// immediately lockable, and best-effort queues `Channel.Close`.
    /// Returns `(state_applied, close_sent_or_unneeded)`.
    ///
    /// Generation isolation is atomic under the ONE table lock:
    /// - If `try_lock` FAILS (contended), this returns `(false,
    ///   false)` and NEVER marks `self.id` as closing — the async
    ///   fallback (`poison`) acquires the lock, verifies
    ///   `generation == self.generation`, and only then marks
    ///   closing/sends `Channel.Close`.
    /// - If the lock is taken but our generation is absent/stale,
    ///   nothing is touched and the id is never closing-marked (a
    ///   recycled id's newer generation must stay clean).
    /// - If our generation matches, `close_sent` + the `closing`
    ///   insertion happen in the same lock scope as the synchronous
    ///   `try_send` of `Channel.Close`; if that send fails, both
    ///   are rolled back before the lock is released, so `closing`
    ///   only ever contains ids whose `Channel.Close` was actually
    ///   enqueued.
    /// - If `close_sent` is ALREADY true (a local `Channel.Close` is
    ///   outstanding), never enqueue a second one: apply the poison
    ///   locally, insert an `absorb` tombstone, and report done.
    /// - Whenever the poison is applied, an `absorb` tombstone is
    ///   ALWAYS inserted — even when `try_send` fails on writer
    ///   backpressure — so trailing frames arriving before the async
    ///   retry acquires a writer slot are absorbed, not fatal.
    fn poison_sync(&self) -> (bool, bool) {
        self.closed.store(true, Ordering::Release);
        let mut table = match self.inner.shared.channels.try_lock() {
            Ok(table) => table,
            Err(_) => return (false, false),
        };
        // Verify OUR generation first (before borrowing the entry),
        // so the `closing` insertion below is a disjoint field
        // access rather than a borrow fight with `state_mut`.
        if !table
            .active
            .get(&self.id)
            .is_some_and(|ch| ch.generation == self.generation)
        {
            // Absent, or a stale handle for a recycled id: nothing
            // of OURS to poison; never touch (or closing-mark) the
            // new generation. Considered fully applied so callers
            // do not spawn a pointless async retry.
            return (true, true);
        }
        // Already-closed check: a local `Channel.Close` is already
        // outstanding for this generation. Applying poison here must
        // NOT enqueue a duplicate `Channel.Close` (the peer/broker
        // close handshake for the first one is still in flight).
        if table.active.get(&self.id).is_some_and(|ch| ch.close_sent) {
            if let Some(ch) = self.state_mut(&mut table) {
                Self::apply_poison_to(ch);
            }
            table.absorb.insert(self.id);
            return (true, true);
        }
        let mut inserted_closing = false;
        let sent = match self.channel_close_frame() {
            Some(frame) => {
                // Record closing in the SAME lock scope as the
                // synchronous enqueue (rolled back below if it
                // fails); the reader cannot process a `CloseOk`
                // until this lock is released, by which time the
                // send attempt has completed.
                table.closing.insert(self.id);
                inserted_closing = true;
                matches!(
                    self.inner
                        .writer_tx
                        .try_send(WriterReq::Frames(vec![frame])),
                    Ok(())
                )
            }
            None => true,
        };
        if sent {
            if inserted_closing {
                // already recorded above
            } else {
                table.closing.insert(self.id);
            }
            if let Some(ch) = self.state_mut(&mut table) {
                Self::apply_poison_to(ch);
                ch.close_sent = true;
            }
            table.absorb.insert(self.id);
        } else if inserted_closing {
            // `Channel.Close` was NOT enqueued: roll the closing
            // mark back (async poison will retry generation-checked)
            // but still apply the local poison to our generation and
            // ALWAYS leave an `absorb` tombstone, so trailing content
            // frames arriving during writer backpressure are absorbed
            // instead of failing the connection. `closing` stays
            // strictly for ids whose close was actually enqueued.
            table.closing.remove(&self.id);
            if let Some(ch) = self.state_mut(&mut table) {
                Self::apply_poison_to(ch);
            }
            table.absorb.insert(self.id);
        }
        (true, sent)
    }

    async fn poison(&self) {
        let (applied, sent) = self.poison_sync();
        if applied && sent {
            return;
        }
        // Async fallback (lock was contended in `poison_sync`, or its
        // best-effort `try_send` failed): reserve the writer permit
        // BEFORE locking the table, then under the lock verify
        // `generation == self.generation` and ONLY then apply the
        // poison, mark closing, and synchronously `permit.send(..)`
        // the `Channel.Close` while still holding the lock. A stale
        // handle whose generation no longer matches touches nothing.
        let Some(frame) = self.channel_close_frame() else {
            return;
        };
        let permit = match tokio::time::timeout(
            Duration::from_secs(2),
            self.inner.writer_tx.reserve(),
        )
        .await
        {
            Ok(Ok(permit)) => permit,
            _ => {
                // Writer closed or saturated even after the async
                // retry: the broker-side channel cannot be cleaned
                // up in-band, so fail the whole connection (real
                // transport teardown via the shared shutdown
                // signal in `fail_all`) — but only if this handle
                // still owns the channel generation; a stale
                // handle must not fail a connection for a channel
                // it no longer owns. The lock check below cannot
                // run without a permit, so verify ownership first
                // with a short lock acquisition.
                let mut table = self.inner.shared.channels.lock().await;
                if self.state_mut(&mut table).is_some() {
                    drop(table);
                    self.inner
                        .shared
                        .fail_all(&MessagingError::io(
                            "AMQP writer unavailable while poisoning channel",
                        ))
                        .await;
                }
                return;
            }
        };
        let mut table = self.inner.shared.channels.lock().await;
        // Generation verify BEFORE borrowing the entry (via
        // `state_mut`'s whole-table borrow), then record closing,
        // apply poison, and synchronously send — all under this one
        // lock scope.
        if !table
            .active
            .get(&self.id)
            .is_some_and(|ch| ch.generation == self.generation)
        {
            return;
        }
        // Already-closed check (mirrors `poison_sync`): a local
        // `Channel.Close` is already outstanding, so do NOT enqueue
        // a second one. Apply the poison locally (closed + pending
        // content cleared), leave an `absorb` tombstone, keep any
        // existing `closing` record, and drop the reserved permit
        // unsent.
        if table.active.get(&self.id).is_some_and(|ch| ch.close_sent) {
            if let Some(ch) = self.state_mut(&mut table) {
                Self::apply_poison_to(ch);
            }
            table.absorb.insert(self.id);
            return;
        }
        table.closing.insert(self.id);
        if let Some(ch) = self.state_mut(&mut table) {
            Self::apply_poison_to(ch);
            ch.close_sent = true;
        }
        table.absorb.insert(self.id);
        permit.send(WriterReq::Frames(vec![frame]));
    }

    /// Validates one outbound frame against the negotiated `frame_max`
    /// on the caller side, BEFORE anything is enqueued to the writer
    /// queue (an oversized method must fail locally with `Limit`, never
    /// kill unrelated channels via a writer-side failure).
    fn validate_outbound_frame(frame: &AmqpFrame, frame_max: usize) -> Result<(), MessagingError> {
        if frame.payload.len().saturating_add(8) > frame_max {
            return Err(MessagingError::limit(
                "AMQP outbound frame exceeds negotiated frame_max",
            ));
        }
        Ok(())
    }

    async fn rpc_call<T>(
        &self,
        frame: AmqpFrame,
        extract: impl FnOnce(RpcReply) -> Result<T, MessagingError>,
    ) -> Result<T, MessagingError> {
        self.rpc_call_inner(frame, extract, None).await
    }

    /// `rpc_call` plus an optional `open_sent` flag for
    /// `create_channel`'s `Channel.Open` (R8): set synchronously
    /// INSIDE the channel-table lock when the frame is enqueued, so
    /// `ProvisionalChannelGuard` can tell "never sent" apart from
    /// "sent but poison retry not yet run" under lock contention.
    async fn rpc_call_inner<T>(
        &self,
        frame: AmqpFrame,
        extract: impl FnOnce(RpcReply) -> Result<T, MessagingError>,
        open_sent: Option<&Arc<AtomicBool>>,
    ) -> Result<T, MessagingError> {
        Self::validate_outbound_frame(&frame, self.inner.shared.frame_max as usize)?;
        let _guard = self.rpc_lock.lock().await;
        if self.closed.load(Ordering::Acquire) || self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("AMQP channel is closed"));
        }
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.command_timeout_ms);
        // Pre-reserve the writer permit BEFORE registering the waiter:
        // dropping this future while awaiting the reserve sends nothing
        // and registers nothing. The synchronous `permit.send` below
        // then leaves no await window between waiter registration and
        // enqueueing, and the drop guard knows exactly which phase a
        // cancellation landed in (`sent`).
        let permit = match tokio::time::timeout_at(deadline, self.inner.writer_tx.reserve()).await {
            Ok(Ok(permit)) => permit,
            Ok(Err(_)) => {
                return Err(MessagingError::closed("AMQP connection is closed"));
            }
            Err(_) => {
                return Err(MessagingError::timeout("AMQP RPC timed out"));
            }
        };
        let waiter_id = self
            .inner
            .shared
            .next_waiter_id
            .fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        let mut cancel_guard = ConfirmPoisonGuard {
            channel: self.clone(),
            armed: true,
            sent: false,
            waiter_id: Some(waiter_id),
            confirm_tag: None,
            poison_on_sent_drop: true,
        };
        {
            // Generation verify, waiter registration, AND the
            // synchronous `permit.send(..)` all happen INSIDE this
            // one lock scope: the lock is never released between
            // checking/marking the channel and enqueueing, so no
            // concurrent close/poison can interleave a state change
            // (e.g. set `closed`) after the check but before the
            // frame lands in the writer queue.
            let mut channels = self.inner.shared.channels.lock().await;
            match self.state_mut(&mut channels) {
                Some(ch) if !ch.closed => {
                    ch.pending_rpcs.push_back((waiter_id, tx));
                    permit.send(WriterReq::Frames(vec![frame]));
                    // R8: flip `open_sent` synchronously INSIDE this
                    // lock scope, at the enqueue itself.
                    if let Some(flag) = open_sent {
                        flag.store(true, Ordering::Release);
                    }
                    cancel_guard.sent = true;
                }
                _ => {
                    cancel_guard.armed = false;
                    return Err(MessagingError::closed("AMQP channel is closed"));
                }
            }
        }
        let reply = match tokio::time::timeout_at(deadline, rx).await {
            Ok(Ok(Ok(r))) => r,
            Ok(Ok(Err(e))) => {
                cancel_guard.armed = false;
                return Err(e);
            }
            Ok(Err(_)) => {
                cancel_guard.armed = false;
                return Err(MessagingError::closed("AMQP channel closed during RPC"));
            }
            Err(_) => {
                // Keep the cancellation guard ARMED until
                // `poison().await` finishes: disarming first would
                // let a concurrent cancellation skip the poison and
                // leave the timed-out reply to poison a later RPC.
                self.poison().await;
                cancel_guard.armed = false;
                return Err(MessagingError::timeout("AMQP RPC timed out"));
            }
        };
        cancel_guard.armed = false;
        extract(reply)
    }

    async fn send_frames(&self, frames: Vec<AmqpFrame>) -> Result<(), MessagingError> {
        for frame in &frames {
            Self::validate_outbound_frame(frame, self.inner.shared.frame_max as usize)?;
        }
        if self.closed.load(Ordering::Acquire) || self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("AMQP channel is closed"));
        }
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.command_timeout_ms);
        // Reserve the writer permit BEFORE locking the channel
        // table, then — atomically under that lock — verify
        // `generation == self.generation` (a stale handle must never
        // emit frames that would land on a recycled channel id) and
        // `permit.send(..)` synchronously while still holding the
        // lock. There is no await window between the generation
        // check and the enqueue.
        let permit = self.reserve_writer_permit(deadline).await?;
        {
            let mut channels = self.inner.shared.channels.lock().await;
            match self.state_mut(&mut channels) {
                Some(ch) if !ch.closed => {}
                _ => return Err(MessagingError::closed("AMQP channel is closed")),
            }
            permit.send(WriterReq::Frames(frames));
        }
        Ok(())
    }

    /// Acquires the writer byte-budget permit for `bytes_len` under
    /// `deadline`. Confirm-mode publish assigns its sequence tag only
    /// AFTER this succeeds, so a permit failure can never burn a tag.
    async fn acquire_write_permit(
        &self,
        bytes_len: usize,
        deadline: Instant,
    ) -> Result<tokio::sync::OwnedSemaphorePermit, MessagingError> {
        if self.closed.load(Ordering::Acquire) || self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("AMQP channel is closed"));
        }
        if bytes_len > MAX_WRITER_QUEUE_BYTES {
            return Err(MessagingError::limit(
                "AMQP publish exceeds writer queue byte budget",
            ));
        }
        let permits = u32::try_from(bytes_len).unwrap_or(u32::MAX).max(1);
        let budget = self.inner.write_budget.clone();
        tokio::time::timeout_at(deadline, budget.acquire_many_owned(permits))
            .await
            .map_err(|_| MessagingError::timeout("AMQP writer queue acquire timed out"))?
            .map_err(|_| MessagingError::closed("AMQP connection is closed"))
    }

    /// Pre-reserves one writer-queue slot under `deadline`. The caller
    /// enqueues with the synchronous `permit.send(...)` while holding
    /// the channels lock, so tag assignment and enqueueing are atomic
    /// with respect to cancellation (no await window between them).
    async fn reserve_writer_permit(
        &self,
        deadline: Instant,
    ) -> Result<tokio::sync::mpsc::Permit<'_, WriterReq>, MessagingError> {
        if self.closed.load(Ordering::Acquire) || self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("AMQP channel is closed"));
        }
        tokio::time::timeout_at(deadline, self.inner.writer_tx.reserve())
            .await
            .map_err(|_| MessagingError::timeout("AMQP writer queue acquire timed out"))?
            .map_err(|_| MessagingError::closed("AMQP connection is closed"))
    }

    /// Waits (bounded by `deadline`) for the writer task to acknowledge
    /// that synchronously-enqueued publish bytes reached the socket.
    /// Cancellation or timeout AFTER enqueue is harmless for confirm
    /// numbering: the frames are in the writer FIFO in exact tag order
    /// (the publish lock serializes enqueueing), and a late
    /// `Basic.Ack`/`Basic.Nack` for a removed waiter is ignored by the
    /// reader without disturbing later tags.
    async fn await_writer_ack(
        &self,
        ack_rx: oneshot::Receiver<()>,
        deadline: Instant,
    ) -> Result<(), MessagingError> {
        tokio::time::timeout_at(deadline, ack_rx)
            .await
            .map_err(|_| MessagingError::timeout("AMQP publish write timed out"))?
            .map_err(|_| MessagingError::closed("AMQP connection closed during publish"))?;
        if self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::io("AMQP socket write failed"));
        }
        Ok(())
    }

    fn append_frame(
        out: &mut Vec<u8>,
        frame_type: u8,
        channel: u16,
        payload: &[u8],
        frame_max: usize,
    ) -> Result<(), MessagingError> {
        // The negotiated frame_max covers every outbound frame kind
        // (method, content-header, and content-body), header+end included.
        if payload.len().saturating_add(8) > frame_max {
            return Err(MessagingError::limit(
                "AMQP outbound frame exceeds negotiated frame_max",
            ));
        }
        out.push(frame_type);
        out.extend_from_slice(&channel.to_be_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(payload);
        out.push(FRAME_END);
        Ok(())
    }

    fn build_publish_bytes(
        &self,
        exchange: &str,
        routing_key: &str,
        content: &[u8],
        mandatory: bool,
        immediate: bool,
        properties: &BasicProperties,
    ) -> Result<Vec<u8>, MessagingError> {
        let mut method_p = method_header(60, 40);
        method_p.extend_from_slice(&0u16.to_be_bytes());
        write_shortstr(exchange, &mut method_p)?;
        write_shortstr(routing_key, &mut method_p)?;
        method_p.push(u8::from(mandatory) | (u8::from(immediate) << 1));
        let mut hdr_p = Vec::new();
        encode_basic_properties(properties, content.len() as u64, &mut hdr_p)?;
        let frame_max = self.inner.shared.frame_max as usize;
        if frame_max <= 8 {
            return Err(MessagingError::limit(
                "AMQP negotiated frame_max is too small",
            ));
        }
        let max_body_chunk = frame_max.saturating_sub(8).max(1);
        let n_chunks = content.len().div_ceil(max_body_chunk.max(1));
        let mut out = Vec::with_capacity(
            method_p.len() + hdr_p.len() + content.len() + 8 * (2 + n_chunks) + 16,
        );
        Self::append_frame(&mut out, FRAME_METHOD, self.id, &method_p, frame_max)?;
        Self::append_frame(&mut out, FRAME_HEADER, self.id, &hdr_p, frame_max)?;
        for chunk in content.chunks(max_body_chunk) {
            Self::append_frame(&mut out, FRAME_BODY, self.id, chunk, frame_max)?;
        }
        Ok(out)
    }

    /// Declares an exchange (`Exchange.Declare`).
    pub async fn declare_exchange(
        &self,
        name: &str,
        kind: &str,
        opts: ExchangeDeclareOptions,
    ) -> Result<(), MessagingError> {
        let mut p = method_header(40, 10);
        p.extend_from_slice(&0u16.to_be_bytes());
        write_shortstr(name, &mut p)?;
        write_shortstr(kind, &mut p)?;
        let bits = u8::from(opts.passive)
            | (u8::from(opts.durable) << 1)
            | (u8::from(opts.auto_delete) << 2)
            | (u8::from(opts.internal) << 3)
            | (u8::from(opts.nowait) << 4);
        p.push(bits);
        encode_field_table(&opts.arguments, &mut p)?;

        let frame = AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: p,
        };
        if opts.nowait {
            return self.send_frames(vec![frame]).await;
        }
        self.rpc_call(frame, |r| match r {
            RpcReply::ExchangeDeclareOk => Ok(()),
            _ => Err(MessagingError::protocol("expected Exchange.DeclareOk")),
        })
        .await
    }

    /// Deletes an exchange (`Exchange.Delete`).
    pub async fn delete_exchange(
        &self,
        name: &str,
        if_unused: bool,
        nowait: bool,
    ) -> Result<(), MessagingError> {
        let mut p = method_header(40, 20);
        p.extend_from_slice(&0u16.to_be_bytes());
        write_shortstr(name, &mut p)?;
        let bits = u8::from(if_unused) | (u8::from(nowait) << 1);
        p.push(bits);
        let frame = AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: p,
        };
        if nowait {
            return self.send_frames(vec![frame]).await;
        }
        self.rpc_call(frame, |r| match r {
            RpcReply::ExchangeDeleteOk => Ok(()),
            _ => Err(MessagingError::protocol("expected Exchange.DeleteOk")),
        })
        .await
    }

    /// Declares a queue (`Queue.Declare`).
    pub async fn declare_queue(
        &self,
        name: &str,
        opts: QueueDeclareOptions,
    ) -> Result<QueueDeclareOk, MessagingError> {
        let mut p = method_header(50, 10);
        p.extend_from_slice(&0u16.to_be_bytes());
        write_shortstr(name, &mut p)?;
        let bits = u8::from(opts.passive)
            | (u8::from(opts.durable) << 1)
            | (u8::from(opts.exclusive) << 2)
            | (u8::from(opts.auto_delete) << 3)
            | (u8::from(opts.nowait) << 4);
        p.push(bits);
        encode_field_table(&opts.arguments, &mut p)?;
        let frame = AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: p,
        };
        if opts.nowait {
            self.send_frames(vec![frame]).await?;
            // The broker sends no reply for nowait: report unknown fields
            // as None instead of fabricating values.
            return Ok(QueueDeclareOk {
                queue: None,
                message_count: None,
                consumer_count: None,
            });
        }
        self.rpc_call(frame, |r| match r {
            RpcReply::QueueDeclareOk(ok) => Ok(ok),
            _ => Err(MessagingError::protocol("expected Queue.DeclareOk")),
        })
        .await
    }

    /// Deletes a queue (`Queue.Delete`) and returns the deleted message count.
    pub async fn delete_queue(
        &self,
        name: &str,
        if_unused: bool,
        if_empty: bool,
        nowait: bool,
    ) -> Result<Option<u32>, MessagingError> {
        let mut p = method_header(50, 40);
        p.extend_from_slice(&0u16.to_be_bytes());
        write_shortstr(name, &mut p)?;
        let bits = u8::from(if_unused) | (u8::from(if_empty) << 1) | (u8::from(nowait) << 2);
        p.push(bits);
        let frame = AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: p,
        };
        if nowait {
            self.send_frames(vec![frame]).await?;
            return Ok(None);
        }
        self.rpc_call(frame, |r| match r {
            RpcReply::QueueDeleteOk(n) => Ok(Some(n)),
            _ => Err(MessagingError::protocol("expected Queue.DeleteOk")),
        })
        .await
    }

    /// Binds a queue to an exchange with a routing key (`Queue.Bind`).
    pub async fn bind_queue(
        &self,
        queue: &str,
        exchange: &str,
        routing_key: &str,
        arguments: &[(String, AmqpFieldValue)],
    ) -> Result<(), MessagingError> {
        let mut p = method_header(50, 20);
        p.extend_from_slice(&0u16.to_be_bytes());
        write_shortstr(queue, &mut p)?;
        write_shortstr(exchange, &mut p)?;
        write_shortstr(routing_key, &mut p)?;
        p.push(0); // nowait = false
        encode_field_table(arguments, &mut p)?;
        self.rpc_call(
            AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: self.id,
                payload: p,
            },
            |r| match r {
                RpcReply::QueueBindOk => Ok(()),
                _ => Err(MessagingError::protocol("expected Queue.BindOk")),
            },
        )
        .await
    }

    /// Publishes a message (`Basic.Publish` + Content Header + Content Body frames).
    ///
    /// Resolves once the frames are written to the socket (bounded by the
    /// writer byte budget), not when the broker accepts or routes the
    /// message. Use [`Self::publish_confirmed`] after
    /// [`Self::confirm_select`] for broker acknowledgment, and
    /// [`Self::take_returns`] to collect `Basic.Return` messages for
    /// `mandatory` publishes.
    pub async fn publish(
        &self,
        exchange: &str,
        routing_key: &str,
        content: &[u8],
        mandatory: bool,
        immediate: bool,
        properties: BasicProperties,
    ) -> Result<(), MessagingError> {
        if content.len() > MAX_FRAME_BYTES {
            return Err(MessagingError::limit(
                "AMQP publish content exceeds 16 MiB limit",
            ));
        }
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.command_timeout_ms);
        // Serialize encoding, confirm-tag assignment, and enqueueing so
        // wire order always matches broker confirm sequence order.
        let _guard = self.publish_lock.lock().await;
        let bytes = self.build_publish_bytes(
            exchange,
            routing_key,
            content,
            mandatory,
            immediate,
            &properties,
        )?;
        // Byte-budget permit AND writer slot FIRST (both bounded by the
        // shared deadline): cancellation/timeout here burns no tag and
        // enqueues nothing.
        let byte_permit = self.acquire_write_permit(bytes.len(), deadline).await?;
        let writer_permit = self.reserve_writer_permit(deadline).await?;
        let (ack_tx, ack_rx) = oneshot::channel();
        // Synchronous lock scope — ZERO awaits: generation/open check,
        // confirm-tag allocation (every publish consumes a broker
        // sequence number in confirm mode), and the synchronous
        // `permit.send` enqueue all happen atomically. There is no
        // cancellation window between tag assignment and enqueueing;
        // dropping the future afterwards (at the ack await) is safe
        // because the frames are already in the writer FIFO in tag
        // order and a late Ack/Nack for a plain publish is ignored.
        {
            let mut channels = self.inner.shared.channels.lock().await;
            match self.state_mut(&mut channels) {
                Some(ch) if !ch.closed => {
                    if ch.confirm_mode {
                        ch.next_confirm_tag = ch.next_confirm_tag.saturating_add(1).max(1);
                    }
                }
                _ => return Err(MessagingError::closed("AMQP channel is closed")),
            }
            writer_permit.send(WriterReq::Bytes(bytes, Some(ack_tx), byte_permit));
        }
        self.await_writer_ack(ack_rx, deadline).await
    }

    /// Enables publisher confirms (`Confirm.Select`) on this channel.
    pub async fn confirm_select(&self) -> Result<(), MessagingError> {
        // Serialize with publish()/publish_confirmed() so no publish can
        // slip its frame in ahead of confirm-mode activation (which would
        // desynchronize broker sequence numbers).
        let _guard = self.publish_lock.lock().await;
        let mut payload = method_header(85, 10);
        payload.push(0); // nowait = false (required field)
        let frame = AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload,
        };
        Self::validate_outbound_frame(&frame, self.inner.shared.frame_max as usize)?;
        let _rpc_guard = self.rpc_lock.lock().await;
        if self.closed.load(Ordering::Acquire) || self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("AMQP channel is closed"));
        }
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.command_timeout_ms);
        // Reserve the writer permit BEFORE registering the waiter, and
        // arm the cancellation guard BEFORE both registration and the
        // synchronous send: dropping before `sent` only removes the
        // waiter; dropping after `sent` poisons (the broker DID enter
        // confirm mode, so client state must not silently diverge).
        let permit = match tokio::time::timeout_at(deadline, self.inner.writer_tx.reserve()).await {
            Ok(Ok(permit)) => permit,
            Ok(Err(_)) => {
                return Err(MessagingError::closed("AMQP connection is closed"));
            }
            Err(_) => {
                return Err(MessagingError::timeout("AMQP RPC timed out"));
            }
        };
        let waiter_id = self
            .inner
            .shared
            .next_waiter_id
            .fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        let mut poison_guard = ConfirmPoisonGuard {
            channel: self.clone(),
            armed: true,
            sent: false,
            waiter_id: Some(waiter_id),
            confirm_tag: None,
            poison_on_sent_drop: true,
        };
        {
            // As in `rpc_call`: waiter registration and the
            // synchronous `permit.send(..)` happen INSIDE the lock
            // scope, never after releasing it.
            let mut channels = self.inner.shared.channels.lock().await;
            match self.state_mut(&mut channels) {
                Some(ch) if !ch.closed => {
                    ch.pending_rpcs.push_back((waiter_id, tx));
                    permit.send(WriterReq::Frames(vec![frame]));
                    poison_guard.sent = true;
                }
                _ => {
                    poison_guard.armed = false;
                    return Err(MessagingError::closed("AMQP channel is closed"));
                }
            }
        }
        let reply = match tokio::time::timeout_at(deadline, rx).await {
            Ok(Ok(Ok(r))) => r,
            Ok(Ok(Err(e))) => {
                poison_guard.armed = false;
                return Err(e);
            }
            Ok(Err(_)) => {
                poison_guard.armed = false;
                return Err(MessagingError::closed("AMQP channel closed during RPC"));
            }
            Err(_) => {
                // Keep the guard ARMED until `poison().await`
                // finishes (never disarm before poisoning completes).
                self.poison().await;
                poison_guard.armed = false;
                return Err(MessagingError::timeout("AMQP RPC timed out"));
            }
        };
        match reply {
            RpcReply::ConfirmSelectOk => {}
            _ => {
                // Unexpected reply: the broker may already have
                // enabled confirm mode, so poison the channel
                // BEFORE disarming the guard and returning the
                // protocol error.
                self.poison().await;
                poison_guard.armed = false;
                return Err(MessagingError::protocol("expected Confirm.SelectOk"));
            }
        }
        // Guard STAYS ARMED through acquiring the channels lock and
        // committing `confirm_mode = true`: cancellation in this window
        // still poisons, since the broker is already in confirm mode.
        // It is disarmed only AFTER the commit below.
        {
            let mut channels = self.inner.shared.channels.lock().await;
            match self.state_mut(&mut channels) {
                Some(ch) => {
                    ch.confirm_mode = true;
                }
                None => {
                    poison_guard.armed = false;
                    return Err(MessagingError::closed("AMQP channel is closed"));
                }
            }
        }
        poison_guard.armed = false;
        Ok(())
    }

    /// Publishes and waits for the broker's `Basic.Ack` in confirm mode.
    /// `Basic.Nack` and timeouts are errors. Requires [`Self::confirm_select`].
    pub async fn publish_confirmed(
        &self,
        exchange: &str,
        routing_key: &str,
        content: &[u8],
        mandatory: bool,
        immediate: bool,
        properties: BasicProperties,
    ) -> Result<(), MessagingError> {
        if content.len() > MAX_FRAME_BYTES {
            return Err(MessagingError::limit(
                "AMQP publish content exceeds 16 MiB limit",
            ));
        }
        // ONE single deadline shared by permit acquisition, enqueue,
        // write ack, AND the broker confirm wait below.
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.command_timeout_ms);
        // Serialize encoding, tag assignment, and enqueueing under the
        // per-channel publish lock. Encoding happens BEFORE the tag is
        // assigned, so a failed encode never consumes a sequence number.
        let _guard = self.publish_lock.lock().await;
        let bytes = self.build_publish_bytes(
            exchange,
            routing_key,
            content,
            mandatory,
            immediate,
            &properties,
        )?;
        // Byte-budget permit AND writer slot FIRST (see publish()):
        // cancellation/timeout here burns no tag and enqueues nothing.
        let byte_permit = self.acquire_write_permit(bytes.len(), deadline).await?;
        let writer_permit = self.reserve_writer_permit(deadline).await?;
        let (tx, rx) = oneshot::channel();
        let (ack_tx, ack_rx) = oneshot::channel();
        // Cleanup-only guard: before the synchronous enqueue it removes
        // nothing (no tag yet); afterwards it removes exactly this
        // tag's pending-confirm entry on drop. It never poisons,
        // because the frames are enqueued synchronously in exact tag
        // order below — a late Ack/Nack for the removed tag is ignored
        // by the reader and cannot desynchronize later tags.
        let mut cancel_guard = ConfirmPoisonGuard {
            channel: self.clone(),
            armed: true,
            sent: false,
            waiter_id: None,
            confirm_tag: None,
            poison_on_sent_drop: false,
        };
        // Synchronous lock scope — ZERO awaits: generation/open and
        // confirm-mode checks, tag allocation, confirm-waiter insert,
        // and synchronous enqueue are atomic.
        let tag = {
            let mut channels = self.inner.shared.channels.lock().await;
            let tag = match self.state_mut(&mut channels) {
                Some(ch) if !ch.closed => {
                    if !ch.confirm_mode {
                        cancel_guard.armed = false;
                        return Err(MessagingError::config(
                            "AMQP publisher confirms are not enabled; call confirmSelect() first",
                        ));
                    }
                    let tag = ch.next_confirm_tag;
                    ch.next_confirm_tag = ch.next_confirm_tag.saturating_add(1).max(1);
                    ch.pending_confirms.insert(tag, tx);
                    tag
                }
                _ => {
                    cancel_guard.armed = false;
                    return Err(MessagingError::closed("AMQP channel is closed"));
                }
            };
            cancel_guard.confirm_tag = Some(tag);
            writer_permit.send(WriterReq::Bytes(bytes, Some(ack_tx), byte_permit));
            cancel_guard.sent = true;
            tag
        };
        // Frames are enqueued: wait for the socket write ack under the
        // same single deadline. Dropping here triggers the guard's
        // confirm-entry cleanup only (no poison, no tag rollback).
        if let Err(e) = self.await_writer_ack(ack_rx, deadline).await {
            cancel_guard.armed = false;
            self.remove_confirm_waiter(tag);
            return Err(e);
        }
        // Same single deadline as the writer phases above.
        let confirm_result = tokio::time::timeout_at(deadline, rx).await;
        cancel_guard.armed = false;
        match confirm_result {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err(MessagingError::closed(
                "AMQP connection closed during publisher confirm",
            )),
            Err(_) => {
                // Clean timeout: remove only this tag's waiter. The tag
                // stays monotonically advanced (frames WERE sent in
                // order), and the reader harmlessly ignores the late
                // Ack/Nack for the removed tag, so later confirmed
                // publishes keep exact broker sequence alignment.
                self.remove_confirm_waiter(tag);
                Err(MessagingError::timeout("AMQP publisher confirm timed out"))
            }
        }
    }

    /// Drains retained `Basic.Return` messages (mandatory unroutable publishes).
    ///
    /// If the return buffer overflowed its count/byte caps, retained
    /// messages are delivered first (`Ok(retained)`); once drained, every
    /// subsequent call returns the sticky overflow `Err`. Overflow is
    /// terminal: no further returns are buffered afterwards.
    pub async fn take_returns(&self) -> Result<Vec<AmqpDelivery>, MessagingError> {
        let mut channels = self.inner.shared.channels.lock().await;
        let ch = self
            .state_mut(&mut channels)
            .ok_or_else(|| MessagingError::closed("AMQP channel is closed"))?;
        let drained: Vec<AmqpDelivery> = ch.returns.drain(..).collect();
        ch.returns_bytes = 0;
        if !drained.is_empty() {
            return Ok(drained);
        }
        if let Some(err) = &ch.returns_overflow {
            return Err(err.clone());
        }
        Ok(drained)
    }

    /// Removes a consumer registration synchronously (no broker frame).
    /// Returns `true` when an entry was present.
    pub async fn unregister_consumer(&self, consumer_tag: &str) -> bool {
        let mut channels = self.inner.shared.channels.lock().await;
        match self.state_mut(&mut channels) {
            Some(ch) => ch.consumers.remove(consumer_tag).is_some(),
            None => false,
        }
    }

    /// Like [`Self::cancel_nowait`], but only unregisters and cancels
    /// when the channel slot registered under `consumer_tag` is THIS
    /// consumer's own slot (identity via the shared queued-bytes Arc).
    /// A stale cleanup for a replaced consumer therefore can never
    /// cancel its replacement sharing the same tag. Returns whether a
    /// broker cancel was sent.
    pub async fn cancel_nowait_if_current(
        &self,
        consumer_tag: &str,
        consumer: &AmqpConsumer,
    ) -> Result<bool, MessagingError> {
        let mut p = method_header(60, 30);
        write_shortstr(consumer_tag, &mut p)?;
        p.push(1);
        let frame = AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: p,
        };
        // Serialize with `consume`: reserve the writer permit BEFORE
        // acquiring the channels lock, then — atomically under that
        // lock — remove the slot only if it is still this consumer's
        // own registration AND synchronously enqueue `Basic.Cancel`
        // via `permit.send` while still holding the lock. A stale
        // cancel frame can therefore never be enqueued after a
        // replacement `Basic.Consume` for the same tag.
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.command_timeout_ms);
        let permit = match tokio::time::timeout_at(deadline, self.inner.writer_tx.reserve()).await {
            Ok(Ok(permit)) => permit,
            _ => return Ok(false),
        };
        let removed = {
            let mut channels = self.inner.shared.channels.lock().await;
            let present = match self.state_mut(&mut channels) {
                Some(ch) => {
                    let is_ours = ch.consumers.get(consumer_tag).is_some_and(|slot| {
                        Arc::ptr_eq(&slot.queued_bytes, &consumer.queued_bytes_arc())
                    });
                    is_ours && ch.consumers.remove(consumer_tag).is_some()
                }
                None => false,
            };
            if present {
                permit.send(WriterReq::Frames(vec![frame]));
            }
            present
        };
        Ok(removed)
    }

    /// Unregisters a consumer and sends `Basic.Cancel` with `nowait`,
    /// stopping broker deliveries without an RPC round-trip. No frame is
    /// sent when the entry was already removed (e.g. by `cancel()`).
    pub async fn cancel_nowait(&self, consumer_tag: &str) -> Result<(), MessagingError> {
        let mut p = method_header(60, 30);
        write_shortstr(consumer_tag, &mut p)?;
        p.push(1);
        let frame = AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: p,
        };
        // Same atomicity as `cancel_nowait_if_current`: pre-reserved
        // permit, unregister + synchronous cancel enqueue under the
        // channels lock, so no replacement consume can interleave.
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.command_timeout_ms);
        let permit = match tokio::time::timeout_at(deadline, self.inner.writer_tx.reserve()).await {
            Ok(Ok(permit)) => permit,
            _ => return Ok(()),
        };
        let mut channels = self.inner.shared.channels.lock().await;
        let present = match self.state_mut(&mut channels) {
            Some(ch) => ch.consumers.remove(consumer_tag).is_some(),
            None => false,
        };
        if present {
            permit.send(WriterReq::Frames(vec![frame]));
        }
        Ok(())
    }

    /// Polls one message synchronously from `queue` (`Basic.Get` -> `GetOk` | `GetEmpty`).
    pub async fn get(
        &self,
        queue: &str,
        no_ack: bool,
    ) -> Result<Option<AmqpDelivery>, MessagingError> {
        let mut p = method_header(60, 70);
        p.extend_from_slice(&0u16.to_be_bytes());
        write_shortstr(queue, &mut p)?;
        p.push(u8::from(no_ack));
        self.rpc_call(
            AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: self.id,
                payload: p,
            },
            |r| match r {
                RpcReply::BasicGetResult(d) => Ok(d.map(|b| *b)),
                _ => Err(MessagingError::protocol("expected Basic.GetOk or GetEmpty")),
            },
        )
        .await
    }

    /// Starts consuming from `queue` (`Basic.Consume`) and returns `(consumer_tag, AmqpConsumer)`.
    pub async fn consume(
        &self,
        queue: &str,
        opts: ConsumeOptions,
    ) -> Result<(String, AmqpConsumer), MessagingError> {
        let client_tag = if opts.consumer_tag.is_empty() {
            let n = self
                .inner
                .shared
                .next_ctag
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            format!("vael-ctag-{n}")
        } else {
            opts.consumer_tag.clone()
        };

        let mut p = method_header(60, 20);
        p.extend_from_slice(&0u16.to_be_bytes());
        write_shortstr(queue, &mut p)?;
        write_shortstr(&client_tag, &mut p)?;
        let bits = u8::from(opts.no_local)
            | (u8::from(opts.no_ack) << 1)
            | (u8::from(opts.exclusive) << 2);
        p.push(bits);
        encode_field_table(&opts.arguments, &mut p)?;

        if opts.prefetch_count > 0 {
            self.qos(opts.prefetch_count, false).await?;
        }
        let (msg_tx, msg_rx) = mpsc::channel(MAX_DELIVERIES_QUEUE);
        let slot_queued_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let slot_reason = new_consumer_reason();
        {
            let mut channels = self.inner.shared.channels.lock().await;
            let ch = self
                .state_mut(&mut channels)
                .ok_or_else(|| MessagingError::closed("AMQP channel closed"))?;
            if ch.closed {
                return Err(MessagingError::closed("AMQP channel closed"));
            }
            if ch.consumers.len() >= 256 {
                return Err(MessagingError::limit(
                    "AMQP channel exceeded maximum of 256 consumers",
                ));
            }
            if ch.consumers.contains_key(&client_tag) {
                return Err(MessagingError::protocol(
                    "AMQP consumer tag already active on channel",
                ));
            }
            ch.consumers.insert(
                client_tag.clone(),
                ConsumerSlot {
                    tx: msg_tx,
                    queued_bytes: slot_queued_bytes.clone(),
                    reason: slot_reason.clone(),
                    no_ack: opts.no_ack,
                },
            );
        }
        // RAII cleanup for the provisional consumer registration:
        // dropping this future before `rpc_call` completes removes
        // the slot (generation- and identity-checked); disarmed
        // only on the successful return below.
        let mut consumer_guard = ProvisionalConsumerGuard {
            shared: self.inner.shared.clone(),
            channel_id: self.id,
            generation: self.generation,
            tag: client_tag.clone(),
            queued_bytes: slot_queued_bytes.clone(),
            armed: true,
        };

        let tag_res = self
            .rpc_call(
                AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: self.id,
                    payload: p,
                },
                |r| match r {
                    RpcReply::BasicConsumeOk(tag) => Ok(tag),
                    _ => Err(MessagingError::protocol("expected Basic.ConsumeOk")),
                },
            )
            .await;

        let tag = match tag_res {
            Ok(tag) => tag,
            Err(err) => {
                let mut channels = self.inner.shared.channels.lock().await;
                if let Some(ch) = self.state_mut(&mut channels)
                    && ch
                        .consumers
                        .get(&client_tag)
                        .is_some_and(|slot| Arc::ptr_eq(&slot.queued_bytes, &slot_queued_bytes))
                {
                    ch.consumers.remove(&client_tag);
                }
                consumer_guard.armed = false;
                return Err(err);
            }
        };

        if tag != client_tag {
            let mut channels = self.inner.shared.channels.lock().await;
            match self.state_mut(&mut channels) {
                Some(ch) => {
                    let ours = ch
                        .consumers
                        .get(&client_tag)
                        .is_some_and(|slot| Arc::ptr_eq(&slot.queued_bytes, &slot_queued_bytes));
                    if ours && let Some(tx) = ch.consumers.remove(&client_tag) {
                        ch.consumers.insert(tag.clone(), tx);
                    }
                }
                None => return Err(MessagingError::closed("AMQP channel closed")),
            }
        }

        consumer_guard.armed = false;
        Ok((
            tag,
            AmqpConsumer {
                rx: Mutex::new(msg_rx),
                queued_bytes: slot_queued_bytes,
                reason: slot_reason,
            },
        ))
    }

    /// Cancels an active consumer (`Basic.Cancel`).
    pub async fn cancel(&self, consumer_tag: &str) -> Result<(), MessagingError> {
        let mut p = method_header(60, 30);
        write_shortstr(consumer_tag, &mut p)?;
        p.push(0); // nowait = false
        let tag = self
            .rpc_call(
                AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: self.id,
                    payload: p,
                },
                |r| match r {
                    RpcReply::BasicCancelOk(t) => Ok(t),
                    _ => Err(MessagingError::protocol("expected Basic.CancelOk")),
                },
            )
            .await?;
        let mut channels = self.inner.shared.channels.lock().await;
        if let Some(ch) = self.state_mut(&mut channels) {
            ch.consumers.remove(&tag);
        }
        Ok(())
    }

    /// Acknowledges one or multiple delivered messages (`Basic.Ack`).
    pub async fn ack(&self, delivery_tag: u64, multiple: bool) -> Result<(), MessagingError> {
        let mut p = method_header(60, 80);
        p.extend_from_slice(&delivery_tag.to_be_bytes());
        p.push(u8::from(multiple));
        self.send_frames(vec![AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: p,
        }])
        .await
    }

    /// Negatively acknowledges one or multiple delivered messages (`Basic.Nack`).
    pub async fn nack(
        &self,
        delivery_tag: u64,
        multiple: bool,
        requeue: bool,
    ) -> Result<(), MessagingError> {
        let mut p = method_header(60, 120);
        p.extend_from_slice(&delivery_tag.to_be_bytes());
        p.push(u8::from(multiple) | (u8::from(requeue) << 1));
        self.send_frames(vec![AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: p,
        }])
        .await
    }

    /// Configures prefetch count (`Basic.Qos`).
    pub async fn qos(&self, prefetch_count: u16, global: bool) -> Result<(), MessagingError> {
        let mut p = method_header(60, 10);
        p.extend_from_slice(&0u32.to_be_bytes()); // prefetch_size
        p.extend_from_slice(&prefetch_count.to_be_bytes());
        p.push(u8::from(global));
        self.rpc_call(
            AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: self.id,
                payload: p,
            },
            |r| match r {
                RpcReply::BasicQosOk => Ok(()),
                _ => Err(MessagingError::protocol("expected Basic.QosOk")),
            },
        )
        .await
    }

    /// Closes this channel (`Channel.Close` -> `Channel.CloseOk`).
    ///
    /// Lock acquisition for the close RPC races a 2s budget: if another
    /// RPC on this channel is hung, close proceeds by failing the channel
    /// state directly instead of stalling for the full command timeout.
    pub async fn close(&self) -> Result<(), MessagingError> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let mut p = method_header(20, 40);
        p.extend_from_slice(&200u16.to_be_bytes());
        write_shortstr("Normal shutdown", &mut p)?;
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());

        let lock_res = tokio::time::timeout(Duration::from_secs(2), self.rpc_lock.lock()).await;
        let frame = AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: p,
        };
        let Ok(_guard) = lock_res else {
            // Hung RPC holds the lock: fail the channel state directly and
            // queue Channel.Close without waiting for the RPC. Reserve
            // the writer permit FIRST, then under the one table lock
            // verify our generation, remove/fail our state, and
            // synchronously `permit.send(..)` while still holding the
            // lock; only then record `close_sent` + `closing`. If the
            // reserve fails no `Channel.Close` was enqueued, we must
            // NOT silently absorb and report success (R9): the broker
            // channel would stay open and later auto-ack deliveries
            // would vanish into a local black hole. Fail the whole
            // connection instead so the transport drops and the broker
            // closes the channel cleanly.
            let hung_permit =
                tokio::time::timeout(Duration::from_secs(2), self.inner.writer_tx.reserve()).await;
            let mut table = self.inner.shared.channels.lock().await;
            if let Some(mut ch) = self.remove_own_state(&mut table) {
                // Poison may already have enqueued `Channel.Close`
                // (`close_sent == true`): never enqueue a second one
                // (R8). The entry is already removed; keep/ensure
                // the `closing` record so the outstanding `CloseOk`
                // retires the id, and report success.
                if ch.close_sent {
                    ch.closed = true;
                    self.closed.store(true, Ordering::Release);
                    table.closing.insert(self.id);
                    return Ok(());
                }
                match hung_permit {
                    Ok(Ok(permit)) => {
                        ch.fail_all(&MessagingError::closed("AMQP channel closed"));
                        permit.send(WriterReq::Frames(vec![frame]));
                        ch.closed = true;
                        ch.close_sent = true;
                        table.closing.insert(self.id);
                    }
                    _ => {
                        if self.inner.shared.closed.load(Ordering::Acquire) {
                            ch.fail_all(&MessagingError::closed("AMQP channel closed"));
                            return Ok(());
                        }
                        let err = MessagingError::timeout(
                            "AMQP channel close timed out waiting for writer",
                        );
                        ch.fail_all(&err);
                        // Drop the table lock BEFORE `fail_all` (it
                        // re-acquires the same lock); no `absorb`.
                        drop(table);
                        self.inner.shared.fail_all(&err).await;
                        return Err(err);
                    }
                }
            }
            return Ok(());
        };
        if self.inner.shared.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        // Normal close: reserve the writer permit FIRST, THEN under
        // the one table lock verify `generation == self.generation`,
        // set `close_sent`, insert `self.id` into `table.closing`,
        // register the CloseOk waiter, and send `Channel.Close`
        // synchronously via `permit.send(..)` — all atomically in
        // the same lock scope, so the reader can never process a
        // `CloseOk` for a close that has not been sent yet.
        let permit = match tokio::time::timeout(
            Duration::from_secs(2),
            self.inner.writer_tx.reserve(),
        )
        .await
        {
            Ok(Ok(permit)) => permit,
            _ => {
                // No writer slot: no `Channel.Close` will be sent.
                // If poison already sent it (`close_sent`), keep the
                // `closing` record and succeed. Otherwise do NOT
                // silently absorb and report success (R9): fail the
                // whole connection so the broker closes the channel
                // cleanly, and return the timeout error — unless the
                // connection is already closed, which is success.
                let mut table = self.inner.shared.channels.lock().await;
                if let Some(mut ch) = self.remove_own_state(&mut table) {
                    if ch.close_sent {
                        ch.closed = true;
                        table.closing.insert(self.id);
                        return Ok(());
                    }
                    if self.inner.shared.closed.load(Ordering::Acquire) {
                        ch.fail_all(&MessagingError::closed("AMQP channel closed"));
                        return Ok(());
                    }
                    let err =
                        MessagingError::timeout("AMQP channel close timed out waiting for writer");
                    ch.fail_all(&err);
                    // Drop the table lock BEFORE `fail_all` (it
                    // re-acquires the same lock); no `absorb`.
                    drop(table);
                    self.inner.shared.fail_all(&err).await;
                    return Err(err);
                }
                return Ok(());
            }
        };
        let waiter_id = self
            .inner
            .shared
            .next_waiter_id
            .fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut table = self.inner.shared.channels.lock().await;
            // Verify OUR generation first, then (disjoint fields,
            // sequential) record `closing`, mark `close_sent`,
            // register the waiter, and synchronously send.
            if !table
                .active
                .get(&self.id)
                .is_some_and(|ch| ch.generation == self.generation)
            {
                return Ok(());
            }
            // Poison may already have enqueued `Channel.Close`
            // (`close_sent == true`): never enqueue a second one
            // (R8) — mark closed and succeed without sending (the
            // reserved permit drops unsent).
            if table.active.get(&self.id).is_some_and(|ch| ch.close_sent) {
                if let Some(ch) = self.state_mut(&mut table) {
                    ch.closed = true;
                }
                self.closed.store(true, Ordering::Release);
                return Ok(());
            }
            table.closing.insert(self.id);
            if let Some(ch) = self.state_mut(&mut table) {
                // Mark `closed` (not just `close_sent`) under the
                // lock at the moment `Channel.Close` is sent, so no
                // concurrent `send_frames` can pass the locked
                // `!ch.closed` check and enqueue a frame after the
                // `Channel.Close` on the wire.
                ch.closed = true;
                ch.close_sent = true;
                ch.pending_rpcs.push_back((waiter_id, tx));
            }
            permit.send(WriterReq::Frames(vec![frame]));
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), rx).await;
        let mut table = self.inner.shared.channels.lock().await;
        if self.state_mut(&mut table).is_some() {
            // CloseOk has not been processed yet: remove our state
            // now; the id stays in `table.closing` (inserted above
            // when `Channel.Close` was actually enqueued) until the
            // broker's late `Channel.CloseOk` arrives (or the
            // connection fails), so its arrival retires the id
            // instead of becoming an unknown-channel error.
            if let Some(mut ch) = self.remove_own_state(&mut table) {
                ch.fail_all(&MessagingError::closed("AMQP channel closed"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::MessagingErrorKind;

    fn test_shared() -> Arc<AmqpShared> {
        Arc::new(AmqpShared {
            channels: Mutex::new(ChannelTable::new()),
            conn_close_ack: Mutex::new(None),
            close_ok_tx: Mutex::new(None),
            next_channel: Mutex::new(1),
            next_generation: AtomicU64::new(1),
            next_waiter_id: AtomicU64::new(1),
            shutdown_tx: tokio::sync::watch::channel(false).0,
            next_ctag: AtomicU64::new(1),
            channel_max: 16,
            frame_max: DEFAULT_FRAME_MAX,
            closed: AtomicBool::new(false),
            command_timeout_ms: DEFAULT_COMMAND_TIMEOUT_MS,
            inflight_body_bytes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            runtime_handle: tokio::runtime::Handle::current(),
        })
    }

    fn test_channel(shared: &Arc<AmqpShared>, generation: u64) -> AmqpChannel {
        let (writer_tx, _writer_rx) = mpsc::channel::<WriterReq>(512);
        // Leak the receiver half so the writer never sees a closed queue.
        std::mem::forget(_writer_rx);
        AmqpChannel {
            id: 1,
            generation,
            inner: Arc::new(AmqpConnInner {
                shared: shared.clone(),
                writer_tx,
                close_notify: Arc::new(Notify::new()),
                write_budget: Arc::new(Semaphore::new(1 << 20)),
                tasks: Mutex::new(None),
            }),
            rpc_lock: Arc::new(Mutex::new(())),
            publish_lock: Arc::new(Mutex::new(())),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    fn test_channel_with_writer(
        shared: &Arc<AmqpShared>,
        generation: u64,
        writer_tx: mpsc::Sender<WriterReq>,
    ) -> AmqpChannel {
        AmqpChannel {
            id: 1,
            generation,
            inner: Arc::new(AmqpConnInner {
                shared: shared.clone(),
                writer_tx,
                close_notify: Arc::new(Notify::new()),
                write_budget: Arc::new(Semaphore::new(1 << 20)),
                tasks: Mutex::new(None),
            }),
            rpc_lock: Arc::new(Mutex::new(())),
            publish_lock: Arc::new(Mutex::new(())),
            closed: Arc::new(AtomicBool::new(false)),
        }
    }

    fn sample_delivery(content: Vec<u8>) -> AmqpDelivery {
        AmqpDelivery {
            consumer_tag: Some("ctag-1".to_owned()),
            delivery_tag: 7,
            redelivered: false,
            exchange: "ev".to_owned(),
            routing_key: "rk".to_owned(),
            message_count: None,
            properties: BasicProperties::default(),
            content,
            returned: true,
            reply_code: Some(312),
        }
    }

    #[tokio::test]
    async fn stale_generation_handle_cannot_touch_recycled_channel() {
        let shared = test_shared();
        let fresh = test_channel(&shared, 7);
        {
            let mut channels = shared.channels.lock().await;
            let mut st = ChannelState::new(7);
            st.returns.push_back(sample_delivery(b"keep-me".to_vec()));
            st.returns_bytes = 1;
            channels.active.insert(1, st);
        }
        let stale = test_channel(&shared, 6);
        // Stale handle: treated as closed, and must NOT drain the fresh
        // generation's returns.
        let err = stale.take_returns().await.unwrap_err();
        assert_eq!(err.kind(), MessagingErrorKind::Closed);
        assert!(!stale.unregister_consumer("ctag-1").await);
        // Fresh handle still owns the retained return.
        let drained = fresh.take_returns().await.unwrap();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].content, b"keep-me");
        // Stale waiter removal is a no-op for the fresh generation.
        let (tx, _rx) = oneshot::channel();
        {
            let mut channels = shared.channels.lock().await;
            channels
                .active
                .get_mut(&1)
                .unwrap()
                .pending_rpcs
                .push_back((42, tx));
        }
        stale.remove_rpc_waiter(42);
        {
            let channels = shared.channels.lock().await;
            assert_eq!(channels.active.get(&1).unwrap().pending_rpcs.len(), 1);
        }
        fresh.remove_rpc_waiter(42);
        {
            let channels = shared.channels.lock().await;
            assert!(channels.active.get(&1).unwrap().pending_rpcs.is_empty());
        }
        // Stale poison must not closing-mark the recycled id.
        let _ = stale.poison_sync();
        assert!(
            !shared.channels.lock().await.closing.contains(&1),
            "stale poison must not affect the recycled channel generation"
        );
        // Stale async poison likewise: it must not mark closing, fail
        // the fresh generation, or send frames for it.
        stale.poison().await;
        assert!(
            !shared.channels.lock().await.closing.contains(&1),
            "stale async poison must not closing-mark the recycled id"
        );
        // Contended `poison_sync` (lock held) must return (false,
        // false) and NEVER closing-mark `self.id`; the async fallback
        // then re-checks the generation under the lock.
        {
            let shared2 = test_shared();
            let fresh2 = test_channel(&shared2, 7);
            {
                let mut channels = shared2.channels.lock().await;
                let mut st = ChannelState::new(7);
                st.returns.push_back(sample_delivery(b"keep2".to_vec()));
                channels.active.insert(1, st);
            }
            let held = shared2.channels.lock().await;
            let (applied, sent) = fresh2.poison_sync();
            assert!(
                !applied && !sent,
                "contended poison_sync must defer to the async fallback"
            );
            drop(held);
            assert!(
                !shared2.channels.lock().await.closing.contains(&1),
                "contended poison_sync must not closing-mark before the async generation check"
            );
            // Async fallback now runs generation-checked: our own
            // generation matches, so it poisons + closing-marks.
            fresh2.poison().await;
            let table = shared2.channels.lock().await;
            assert!(
                table.closing.contains(&1),
                "async poison for the owning generation must closing-mark after a successful send"
            );
            assert!(
                table.active.get(&1).unwrap().close_sent,
                "async poison must record close_sent for its own generation"
            );
        }
        // Stale `send_frames` must fail closed (generation check under
        // the table lock after reserving the writer permit).
        let send_err = stale
            .send_frames(vec![AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: 1,
                payload: method_header(60, 80),
            }])
            .await
            .unwrap_err();
        assert_eq!(send_err.kind(), MessagingErrorKind::Closed);
        let fresh_send = fresh
            .send_frames(vec![AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: 1,
                payload: method_header(60, 80),
            }])
            .await;
        assert!(
            fresh_send.is_ok(),
            "owning generation may send: {fresh_send:?}"
        );
    }

    #[tokio::test]
    async fn drained_consumer_queue_refunds_exact_charged_bytes() {
        // Body Vec with capacity far beyond its length: the stored
        // charge (computed on the exact queued instance) must refund
        // to exactly zero, with no phantom drift from re-estimation.
        let mut content = Vec::with_capacity(4096);
        content.extend_from_slice(b"hello");
        let delivery = sample_delivery(content);
        let charged = delivery_heap_bytes(&delivery);
        assert!(charged > 5, "charge must reflect capacity, not length");
        let queued_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(charged));
        let (tx, rx) = mpsc::channel::<(AmqpDelivery, usize)>(4);
        tx.send((delivery, charged)).await.unwrap();
        let consumer = AmqpConsumer {
            rx: Mutex::new(rx),
            queued_bytes: queued_bytes.clone(),
            reason: new_consumer_reason(),
        };
        let got = consumer.next().await.unwrap().unwrap();
        assert_eq!(got.content, b"hello");
        assert_eq!(consumer.queued_bytes(), 0, "drained queue must refund to 0");
    }

    #[tokio::test]
    async fn inflight_budget_precheck_includes_routing_strings_before_allocating() {
        // The projected in-flight charge (declared body length PLUS
        // routing exchange/key capacities PLUS properties heap) must
        // be rejected BEFORE the body buffer is allocated/charged:
        // with 150 bytes of budget remaining, a 100-byte declared
        // body whose routing strings add 60 bytes (projected 160)
        // must fail with Limit and charge nothing.
        let shared = test_shared();
        {
            let mut table = shared.channels.lock().await;
            table.active.insert(1, ChannelState::new(7));
        }
        // Consumer slot so a (wrongly) accepted header would dispatch.
        {
            let (tx, _rx) = mpsc::channel(MAX_DELIVERIES_QUEUE);
            std::mem::forget(_rx);
            let mut table = shared.channels.lock().await;
            table.active.get_mut(&1).unwrap().consumers.insert(
                "ctag".to_owned(),
                ConsumerSlot {
                    tx,
                    queued_bytes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                    reason: new_consumer_reason(),
                    no_ack: true,
                },
            );
        }
        let (writer_tx, _writer_rx) = mpsc::channel::<WriterReq>(512);
        std::mem::forget(_writer_rx);
        let mut deliver = method_header(60, 60);
        write_shortstr("ctag", &mut deliver).unwrap();
        deliver.extend_from_slice(&7u64.to_be_bytes());
        deliver.push(0);
        write_shortstr(&"e".repeat(30), &mut deliver).unwrap();
        write_shortstr(&"r".repeat(30), &mut deliver).unwrap();
        handle_incoming_frame(
            &shared,
            &writer_tx,
            AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: 1,
                payload: deliver,
            },
        )
        .await
        .unwrap();
        shared.inflight_body_bytes.store(
            MAX_INFLIGHT_BODY_BYTES - 150,
            std::sync::atomic::Ordering::Release,
        );
        let mut header = Vec::new();
        header.extend_from_slice(&60u16.to_be_bytes()); // class
        header.extend_from_slice(&0u16.to_be_bytes()); // weight
        header.extend_from_slice(&100u64.to_be_bytes()); // body_size
        header.extend_from_slice(&0u16.to_be_bytes()); // property flags
        let err = handle_incoming_frame(
            &shared,
            &writer_tx,
            AmqpFrame {
                frame_type: FRAME_HEADER,
                channel: 1,
                payload: header,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind(), MessagingErrorKind::Limit);
        assert_eq!(
            shared
                .inflight_body_bytes
                .load(std::sync::atomic::Ordering::Acquire),
            MAX_INFLIGHT_BODY_BYTES - 150,
            "over-budget projected charge must be rejected before claiming/allocating"
        );
    }

    #[tokio::test]
    async fn poison_sync_absorb_tombstone_on_writer_backpressure_then_no_duplicate_close() {
        let shared = test_shared();
        {
            let mut table = shared.channels.lock().await;
            table.active.insert(1, ChannelState::new(7));
        }
        // Writer queue of capacity 1, pre-filled: the synchronous
        // poison `try_send` must fail on backpressure.
        let (writer_tx, mut writer_rx) = mpsc::channel::<WriterReq>(1);
        writer_tx
            .try_send(WriterReq::Frames(vec![AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: 1,
                payload: method_header(60, 80),
            }]))
            .unwrap();
        let ch = test_channel_with_writer(&shared, 7, writer_tx);
        let (applied, sent) = ch.poison_sync();
        assert!(
            applied && !sent,
            "backpressured poison_sync applies locally without sending"
        );
        // Free the slot, then the async retry sends exactly one close.
        let _ = writer_rx.try_recv().unwrap();
        ch.poison().await;
        {
            let table = shared.channels.lock().await;
            assert!(
                table.absorb.contains(&1),
                "poison must leave an absorb tombstone even under backpressure"
            );
            assert!(
                table.closing.contains(&1),
                "closing is recorded once the retry actually enqueues Channel.Close"
            );
            let st = table.active.get(&1).unwrap();
            assert!(st.closed && st.close_sent);
        }
        // A second poison must NOT enqueue a duplicate Channel.Close:
        // `close_sent` is already true.
        ch.poison().await;
        let mut queued = 0usize;
        while writer_rx.try_recv().is_ok() {
            queued += 1;
        }
        assert_eq!(queued, 1, "exactly one Channel.Close must be enqueued");
    }

    #[tokio::test]
    async fn poison_with_outstanding_close_sends_no_second_channel_close() {
        let shared = test_shared();
        {
            let mut table = shared.channels.lock().await;
            let mut st = ChannelState::new(7);
            st.close_sent = true;
            table.active.insert(1, st);
            table.closing.insert(1);
        }
        let (writer_tx, mut writer_rx) = mpsc::channel::<WriterReq>(8);
        let ch = test_channel_with_writer(&shared, 7, writer_tx);
        let (applied, sent) = ch.poison_sync();
        assert!(
            applied && sent,
            "already-closed poison reports done without sending"
        );
        assert!(
            writer_rx.try_recv().is_err(),
            "no duplicate Channel.Close may be enqueued when close_sent was already true"
        );
        let table = shared.channels.lock().await;
        assert!(table.absorb.contains(&1));
        assert!(
            table.closing.contains(&1),
            "existing closing record is kept"
        );
        assert!(table.active.get(&1).unwrap().closed);
    }

    #[tokio::test]
    async fn provisional_guard_preserves_poisoned_entry_for_close_retry() {
        let shared = test_shared();
        {
            let mut table = shared.channels.lock().await;
            let mut poisoned = ChannelState::new(7);
            poisoned.closed = true;
            table.active.insert(1, poisoned);
            table.absorb.insert(1);
            table.active.insert(2, ChannelState::new(8));
        }
        // Closed (poisoned) entry: the guard must leave it (and the
        // absorb tombstone) for the async poison retry.
        drop(ProvisionalChannelGuard {
            shared: shared.clone(),
            id: 1,
            generation: 7,
            armed: true,
            open_sent: Arc::new(AtomicBool::new(false)),
        });
        {
            let table = shared.channels.lock().await;
            assert!(
                table.active.contains_key(&1),
                "poisoned provisional entry must be preserved for the close retry"
            );
            assert!(table.absorb.contains(&1));
        }
        // Never-opened entry: the guard removes it as before.
        drop(ProvisionalChannelGuard {
            shared: shared.clone(),
            id: 2,
            generation: 8,
            armed: true,
            open_sent: Arc::new(AtomicBool::new(false)),
        });
        let table = shared.channels.lock().await;
        assert!(!table.active.contains_key(&2));
    }

    #[tokio::test]
    async fn close_ok_clears_absorb_and_retires_poisoned_id_for_reuse() {
        // R8.1: both retirement paths (`closing` membership and a
        // live entry with `close_sent`) must clear a poisoned
        // channel's `absorb` tombstone before retiring, or
        // `is_in_use` would permanently discard the recycled id.
        for via_closing in [true, false] {
            let shared = test_shared();
            {
                let mut table = shared.channels.lock().await;
                let mut st = ChannelState::new(7);
                st.closed = true;
                st.close_sent = true;
                table.active.insert(1, st);
                if via_closing {
                    table.closing.insert(1);
                }
                table.absorb.insert(1);
            }
            let (writer_tx, _writer_rx) = mpsc::channel::<WriterReq>(8);
            std::mem::forget(_writer_rx);
            handle_incoming_frame(
                &shared,
                &writer_tx,
                AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 1,
                    payload: method_header(20, 41),
                },
            )
            .await
            .unwrap();
            let reused = {
                let mut table = shared.channels.lock().await;
                assert!(
                    !table.absorb.contains(&1),
                    "CloseOk retirement must clear the absorb tombstone (via_closing={via_closing})"
                );
                assert!(table.retired.contains(&1));
                assert!(!table.active.contains_key(&1));
                assert!(!table.closing.contains(&1));
                assert!(!table.is_in_use(1));
                // Mirror `create_channel`'s retired-pool allocation:
                // pop the retired pool skipping in-use ids.
                let mut chosen = None;
                while let Some(id) = table.retired.pop_front() {
                    if !table.is_in_use(id) {
                        chosen = Some(id);
                        break;
                    }
                }
                chosen
            };
            assert_eq!(
                reused,
                Some(1),
                "retired poisoned id must be cleanly reusable (via_closing={via_closing})"
            );
        }
    }

    #[tokio::test]
    async fn channel_close_after_poison_never_enqueues_second_channel_close() {
        // R8.2: `AmqpChannel::close()` racing a poisoned channel
        // (`close_sent == true`) must not enqueue a second
        // `Channel.Close` — in BOTH the normal and hung-close paths.
        fn count_channel_closes(rx: &mut mpsc::Receiver<WriterReq>) -> usize {
            let mut n = 0;
            while let Ok(req) = rx.try_recv() {
                if let WriterReq::Frames(frames) = req {
                    for f in frames {
                        if f.payload.len() >= 4
                            && u16::from_be_bytes([f.payload[0], f.payload[1]]) == 20
                            && u16::from_be_bytes([f.payload[2], f.payload[3]]) == 40
                        {
                            n += 1;
                        }
                    }
                }
            }
            n
        }
        // Normal path (rpc_lock free).
        {
            let shared = test_shared();
            {
                let mut table = shared.channels.lock().await;
                let mut st = ChannelState::new(7);
                st.close_sent = true;
                table.active.insert(1, st);
                table.closing.insert(1);
                table.absorb.insert(1);
            }
            let (writer_tx, mut writer_rx) = mpsc::channel::<WriterReq>(8);
            let ch = test_channel_with_writer(&shared, 7, writer_tx);
            ch.close().await.unwrap();
            assert_eq!(
                count_channel_closes(&mut writer_rx),
                0,
                "normal close() must not enqueue a second Channel.Close"
            );
            assert!(ch.closed.load(Ordering::Acquire));
            let table = shared.channels.lock().await;
            assert!(table.active.get(&1).is_some_and(|st| st.closed));
            assert!(table.closing.contains(&1));
        }
        // Hung-close path (rpc_lock held past the 2s budget).
        {
            let shared = test_shared();
            {
                let mut table = shared.channels.lock().await;
                let mut st = ChannelState::new(7);
                st.close_sent = true;
                table.active.insert(1, st);
                table.closing.insert(1);
                table.absorb.insert(1);
            }
            let (writer_tx, mut writer_rx) = mpsc::channel::<WriterReq>(8);
            let ch = test_channel_with_writer(&shared, 7, writer_tx);
            let holder = ch.clone();
            let _held = holder.rpc_lock.lock().await;
            ch.close().await.unwrap();
            assert_eq!(
                count_channel_closes(&mut writer_rx),
                0,
                "hung close() must not enqueue a second Channel.Close"
            );
            assert!(ch.closed.load(Ordering::Acquire));
            let table = shared.channels.lock().await;
            assert!(table.closing.contains(&1));
        }
    }

    #[tokio::test]
    async fn peer_channel_close_retires_after_close_ok_sent() {
        // R8.3 (live branch): peer `Channel.Close` with no local
        // close outstanding fails/removes the entry, queues
        // `CloseOk` (lock dropped first), then retires the id.
        fn peer_close_payload() -> Vec<u8> {
            let mut p = method_header(20, 40);
            p.extend_from_slice(&200u16.to_be_bytes());
            write_shortstr("bye", &mut p).unwrap();
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p
        }
        fn queued_method(rx: &mut mpsc::Receiver<WriterReq>) -> Option<(u16, u16, u16)> {
            if let Ok(WriterReq::Frames(frames)) = rx.try_recv() {
                let f = frames.into_iter().next()?;
                if f.payload.len() >= 4 {
                    return Some((
                        f.channel,
                        u16::from_be_bytes([f.payload[0], f.payload[1]]),
                        u16::from_be_bytes([f.payload[2], f.payload[3]]),
                    ));
                }
            }
            None
        }
        {
            let shared = test_shared();
            {
                let mut table = shared.channels.lock().await;
                table.active.insert(1, ChannelState::new(7));
            }
            let (writer_tx, mut writer_rx) = mpsc::channel::<WriterReq>(8);
            handle_incoming_frame(
                &shared,
                &writer_tx,
                AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 1,
                    payload: peer_close_payload(),
                },
            )
            .await
            .unwrap();
            assert_eq!(
                queued_method(&mut writer_rx),
                Some((1, 20, 41)),
                "peer Channel.Close must be answered with Channel.CloseOk"
            );
            let table = shared.channels.lock().await;
            assert!(!table.active.contains_key(&1));
            assert!(
                !table.absorb.contains(&1),
                "no-local-close peer close retires the absorb tombstone after sending"
            );
            assert!(table.retired.contains(&1));
            assert!(!table.closing.contains(&1));
        }
        // Overlapping local close (absorb/closing branch): entry
        // and `closing` are kept until the peer's `CloseOk` for
        // OUR close arrives, which then retires + clears absorb.
        {
            let shared = test_shared();
            {
                let mut table = shared.channels.lock().await;
                let mut st = ChannelState::new(7);
                st.close_sent = true;
                table.active.insert(1, st);
                table.closing.insert(1);
                table.absorb.insert(1);
            }
            let (writer_tx, mut writer_rx) = mpsc::channel::<WriterReq>(8);
            handle_incoming_frame(
                &shared,
                &writer_tx,
                AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 1,
                    payload: peer_close_payload(),
                },
            )
            .await
            .unwrap();
            assert_eq!(queued_method(&mut writer_rx), Some((1, 20, 41)));
            {
                let table = shared.channels.lock().await;
                assert!(table.active.contains_key(&1), "local-close entry kept");
                assert!(table.closing.contains(&1));
                assert!(!table.retired.contains(&1));
            }
            handle_incoming_frame(
                &shared,
                &writer_tx,
                AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 1,
                    payload: method_header(20, 41),
                },
            )
            .await
            .unwrap();
            let table = shared.channels.lock().await;
            assert!(!table.active.contains_key(&1));
            assert!(!table.absorb.contains(&1));
            assert!(table.retired.contains(&1));
        }
    }

    #[tokio::test]
    async fn provisional_guard_open_sent_preserves_entry_under_lock_contention() {
        // R8.4: with `open_sent == true` and `ch.closed == false`
        // (poison_sync hit contention and its async retry has not
        // run yet), the provisional guard must do NOTHING — even
        // when the table lock is contended at drop time, where the
        // old code spawned a cleanup that could later remove the
        // entry out from under the poison retry.
        let shared = test_shared();
        {
            let mut table = shared.channels.lock().await;
            table.active.insert(1, ChannelState::new(7));
            table.active.insert(2, ChannelState::new(8));
        }
        let held = shared.channels.lock().await;
        drop(ProvisionalChannelGuard {
            shared: shared.clone(),
            id: 1,
            generation: 7,
            armed: true,
            open_sent: Arc::new(AtomicBool::new(true)),
        });
        drop(held);
        tokio::time::sleep(Duration::from_millis(50)).await;
        {
            let table = shared.channels.lock().await;
            assert!(
                table.active.contains_key(&1),
                "open_sent provisional entry must be preserved for the poison retry"
            );
        }
        // Control: same contention with `open_sent == false` DOES
        // spawn the async cleanup and removes the entry, proving
        // the contention simulation above is live.
        let held = shared.channels.lock().await;
        drop(ProvisionalChannelGuard {
            shared: shared.clone(),
            id: 2,
            generation: 8,
            armed: true,
            open_sent: Arc::new(AtomicBool::new(false)),
        });
        drop(held);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let table = shared.channels.lock().await;
        assert!(
            !table.active.contains_key(&2),
            "never-sent provisional entry is removed by the spawned cleanup"
        );
    }

    #[tokio::test]
    async fn provisional_guard_unsent_id_retires_and_allocator_reuses_it() {
        // R9: a provisional entry cancelled before `Channel.Open`
        // was enqueued (`open_sent == false`) is provably unsent, so
        // its id must return to `retired` (no `absorb` tombstone) and
        // be reusable by the allocator — in BOTH the sync try_lock
        // path and the contended spawned-cleanup path.
        let shared = test_shared();
        {
            let mut table = shared.channels.lock().await;
            table.active.insert(1, ChannelState::new(7));
            table.active.insert(2, ChannelState::new(8));
        }
        // Sync path.
        drop(ProvisionalChannelGuard {
            shared: shared.clone(),
            id: 1,
            generation: 7,
            armed: true,
            open_sent: Arc::new(AtomicBool::new(false)),
        });
        // Contended (spawned) path.
        let held = shared.channels.lock().await;
        drop(ProvisionalChannelGuard {
            shared: shared.clone(),
            id: 2,
            generation: 8,
            armed: true,
            open_sent: Arc::new(AtomicBool::new(false)),
        });
        drop(held);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let reused = {
            let mut table = shared.channels.lock().await;
            for id in [1u16, 2] {
                assert!(
                    !table.active.contains_key(&id),
                    "unsent provisional id {id} must be removed from active"
                );
                assert!(
                    !table.absorb.contains(&id),
                    "unsent provisional id {id} must NOT get an absorb tombstone"
                );
                assert!(
                    table.retired.contains(&id),
                    "unsent provisional id {id} must be returned to retired"
                );
                assert!(!table.is_in_use(id), "retired id {id} must not be in use");
            }
            // Mirror `create_channel`'s retired-pool allocation once
            // the monotonic space is exhausted (`next == 0`): pop
            // front, skipping ids that are 0, out of range, or in use.
            let mut chosen = Vec::new();
            while let Some(id) = table.retired.pop_front() {
                if id == 0 || id > shared.channel_max || table.is_in_use(id) {
                    continue;
                }
                chosen.push(id);
            }
            chosen
        };
        assert_eq!(
            reused,
            vec![1, 2],
            "allocator must reuse both provably-unsent ids from retired"
        );
    }

    #[tokio::test]
    async fn channel_close_writer_timeout_fails_connection_instead_of_absorb_ok() {
        // R9 (normal path): writer reservation times out with
        // `close_sent == false` — close() must fail the connection
        // and return Err, not leave an `absorb` tombstone with Ok.
        {
            let shared = test_shared();
            {
                let mut table = shared.channels.lock().await;
                table.active.insert(1, ChannelState::new(7));
            }
            // Capacity-1 writer queue, pre-filled and never drained:
            // `reserve()` can only time out (2s budget in close()).
            let (writer_tx, _writer_rx) = mpsc::channel::<WriterReq>(1);
            writer_tx
                .try_send(WriterReq::Frames(vec![AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 1,
                    payload: method_header(60, 80),
                }]))
                .unwrap();
            let ch = test_channel_with_writer(&shared, 7, writer_tx);
            let err = ch
                .close()
                .await
                .expect_err("writer timeout during close must Err, not Ok absorb");
            assert_eq!(err.kind(), MessagingErrorKind::Timeout);
            assert_eq!(
                err.message(),
                "AMQP channel close timed out waiting for writer"
            );
            assert!(
                shared.closed.load(Ordering::Acquire),
                "writer-timeout close must fail the whole connection"
            );
            let table = shared.channels.lock().await;
            assert!(!table.active.contains_key(&1));
            assert!(
                !table.absorb.contains(&1),
                "no silent absorb tombstone on writer-timeout close"
            );
            assert!(!table.closing.contains(&1));
        }
        // R9 (hung path): rpc_lock held past its 2s budget, then the
        // writer reservation also times out — same fail-the-connection
        // outcome, not absorb + Ok.
        {
            let shared = test_shared();
            {
                let mut table = shared.channels.lock().await;
                table.active.insert(1, ChannelState::new(7));
            }
            let (writer_tx, _writer_rx) = mpsc::channel::<WriterReq>(1);
            writer_tx
                .try_send(WriterReq::Frames(vec![AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 1,
                    payload: method_header(60, 80),
                }]))
                .unwrap();
            let ch = test_channel_with_writer(&shared, 7, writer_tx);
            let holder = ch.clone();
            let _held = holder.rpc_lock.lock().await;
            let err = ch
                .close()
                .await
                .expect_err("hung writer-timeout close must Err, not Ok absorb");
            assert_eq!(err.kind(), MessagingErrorKind::Timeout);
            assert_eq!(
                err.message(),
                "AMQP channel close timed out waiting for writer"
            );
            assert!(
                shared.closed.load(Ordering::Acquire),
                "hung writer-timeout close must fail the whole connection"
            );
            let table = shared.channels.lock().await;
            assert!(!table.active.contains_key(&1));
            assert!(
                !table.absorb.contains(&1),
                "no silent absorb tombstone on hung writer-timeout close"
            );
            assert!(!table.closing.contains(&1));
        }
    }

    #[tokio::test]
    async fn inflight_precheck_charges_boxed_basic_properties() {
        // Declared 60 + routing 60 = 120 fits the remaining 150-byte
        // budget, but an incomplete nonempty delivery also boxes the
        // properties: `size_of::<BasicProperties>()` must be charged
        // in the pre-allocation check and reject with Limit.
        let shared = test_shared();
        {
            let mut table = shared.channels.lock().await;
            table.active.insert(1, ChannelState::new(7));
        }
        let (writer_tx, _writer_rx) = mpsc::channel::<WriterReq>(512);
        std::mem::forget(_writer_rx);
        let mut deliver = method_header(60, 60);
        write_shortstr("ctag", &mut deliver).unwrap();
        deliver.extend_from_slice(&7u64.to_be_bytes());
        deliver.push(0);
        write_shortstr(&"e".repeat(30), &mut deliver).unwrap();
        write_shortstr(&"r".repeat(30), &mut deliver).unwrap();
        handle_incoming_frame(
            &shared,
            &writer_tx,
            AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: 1,
                payload: deliver,
            },
        )
        .await
        .unwrap();
        shared.inflight_body_bytes.store(
            MAX_INFLIGHT_BODY_BYTES - 150,
            std::sync::atomic::Ordering::Release,
        );
        let mut header = Vec::new();
        header.extend_from_slice(&60u16.to_be_bytes());
        header.extend_from_slice(&0u16.to_be_bytes());
        header.extend_from_slice(&60u64.to_be_bytes()); // body_size (nonempty: boxes properties)
        header.extend_from_slice(&0u16.to_be_bytes()); // property flags
        let err = handle_incoming_frame(
            &shared,
            &writer_tx,
            AmqpFrame {
                frame_type: FRAME_HEADER,
                channel: 1,
                payload: header,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind(), MessagingErrorKind::Limit);
        assert_eq!(
            shared
                .inflight_body_bytes
                .load(std::sync::atomic::Ordering::Acquire),
            MAX_INFLIGHT_BODY_BYTES - 150,
            "boxed-properties charge must be rejected before claiming"
        );
    }
}
