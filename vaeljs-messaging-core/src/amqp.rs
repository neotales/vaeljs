//! Pure-Rust async AMQP 0-9-1 client over TCP or verified `rustls` TLS.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Mutex, Notify, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use zeroize::Zeroizing;

use crate::error::MessagingError;
use crate::tls::{MAX_FRAME_BYTES, connect_stream, validate_host};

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
    /// Signed 16-bit integer (`'s'` / `'U'`).
    I16(i16),
    /// Unsigned 16-bit integer (`'u'`).
    U16(u16),
    /// Signed 32-bit integer (`'I'`).
    I32(i32),
    /// Unsigned 32-bit integer (`'i'`).
    U32(u32),
    /// Signed 64-bit integer (`'l'` / `'L'`).
    I64(i64),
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
    /// Message priority (`0..=9`).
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
    /// Queue name (server-generated if empty was passed).
    pub queue: String,
    /// Number of messages ready in the queue.
    pub message_count: u32,
    /// Number of active consumers on the queue.
    pub consumer_count: u32,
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
    /// Serializes this frame into AMQP 0-9-1 wire bytes (`type | channel | size | payload | 0xCE`).
    pub fn encode(&self, out: &mut Vec<u8>) -> Result<(), MessagingError> {
        if self.payload.len() > MAX_FRAME_BYTES {
            return Err(MessagingError::limit(
                "AMQP frame payload exceeds 16 MiB limit",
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
        if size > bound {
            return Err(MessagingError::limit(
                "AMQP frame exceeds negotiated frame_max",
            ));
        }
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(size)
            .map_err(|_| MessagingError::limit("AMQP frame allocation failed"))?;
        payload.resize(size, 0);
        if size > 0 {
            reader
                .read_exact(&mut payload)
                .await
                .map_err(|_| MessagingError::io("AMQP frame payload read failed"))?;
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

fn encode_table_inner(
    entries: &[(String, AmqpFieldValue)],
    out: &mut Vec<u8>,
    depth: usize,
) -> Result<(), MessagingError> {
    if depth >= MAX_FIELD_TABLE_DEPTH {
        return Err(MessagingError::limit(
            "AMQP field table nesting depth exceeds maximum of 16",
        ));
    }
    let mut body = Vec::new();
    for (k, v) in entries {
        write_shortstr(k, &mut body)?;
        encode_field_value_inner(v, &mut body, depth + 1)?;
    }
    if body.len() > MAX_FRAME_BYTES {
        return Err(MessagingError::limit(
            "AMQP field table exceeds 16 MiB limit",
        ));
    }
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(())
}

fn encode_field_value_inner(
    val: &AmqpFieldValue,
    out: &mut Vec<u8>,
    depth: usize,
) -> Result<(), MessagingError> {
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
            out.push(b's');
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
            encode_table_inner(entries, out, depth)?;
        }
        AmqpFieldValue::Array(items) => {
            if depth >= MAX_FIELD_TABLE_DEPTH {
                return Err(MessagingError::limit(
                    "AMQP field array nesting depth exceeds maximum of 16",
                ));
            }
            out.push(b'A');
            let mut body = Vec::new();
            for item in items {
                encode_field_value_inner(item, &mut body, depth + 1)?;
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
    let table = read_table_inner(&mut c, 0)?;
    Ok(table)
}

fn read_table_inner(
    c: &mut Cursor<'_>,
    depth: usize,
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
    let mut entries = Vec::new();
    while sub.remaining() > 0 {
        let key = sub.read_shortstr()?;
        let val = read_field_value_inner(&mut sub, depth + 1)?;
        entries.push((key, val));
    }
    Ok(entries)
}

fn read_field_value_inner(
    c: &mut Cursor<'_>,
    depth: usize,
) -> Result<AmqpFieldValue, MessagingError> {
    let tag = c.read_u8()?;
    match tag {
        b't' => Ok(AmqpFieldValue::Bool(c.read_u8()? != 0)),
        b'b' => Ok(AmqpFieldValue::I8(c.read_i8()?)),
        b'B' => Ok(AmqpFieldValue::U8(c.read_u8()?)),
        b'U' | b's' => Ok(AmqpFieldValue::I16(c.read_i16()?)),
        b'u' => Ok(AmqpFieldValue::U16(c.read_u16()?)),
        b'I' => Ok(AmqpFieldValue::I32(c.read_i32()?)),
        b'i' => Ok(AmqpFieldValue::U32(c.read_u32()?)),
        b'L' | b'l' => Ok(AmqpFieldValue::I64(c.read_i64()?)),
        b'f' => Ok(AmqpFieldValue::F32(c.read_f32()?)),
        b'd' => Ok(AmqpFieldValue::F64(c.read_f64()?)),
        b'D' => {
            let scale = c.read_u8()?;
            let value = c.read_i32()?;
            Ok(AmqpFieldValue::Decimal { scale, value })
        }
        b'S' => Ok(AmqpFieldValue::LongString(c.read_longstr()?)),
        b'T' => Ok(AmqpFieldValue::Timestamp(c.read_u64()?)),
        b'F' => Ok(AmqpFieldValue::Table(read_table_inner(c, depth)?)),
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
            let mut items = Vec::new();
            while sub.remaining() > 0 {
                items.push(read_field_value_inner(&mut sub, depth + 1)?);
            }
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
        props.headers = Some(read_table_inner(&mut c, 0)?);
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
    },
    AwaitingBody {
        is_get: bool,
        consumer_tag: Option<String>,
        delivery_tag: u64,
        redelivered: bool,
        exchange: String,
        routing_key: String,
        message_count: Option<u32>,
        properties: Box<BasicProperties>,
        expected_size: usize,
        body: Vec<u8>,
    },
}

struct ChannelState {
    pending_rpcs: VecDeque<oneshot::Sender<Result<RpcReply, MessagingError>>>,
    consumers: HashMap<String, mpsc::Sender<AmqpDelivery>>,
    pending_content: Option<PendingContent>,
    closed: bool,
}

impl ChannelState {
    fn new() -> Self {
        Self {
            pending_rpcs: VecDeque::new(),
            consumers: HashMap::new(),
            pending_content: None,
            closed: false,
        }
    }

    fn fail_all(&mut self, err: &MessagingError) {
        self.closed = true;
        while let Some(tx) = self.pending_rpcs.pop_front() {
            let _ = tx.send(Err(err.clone()));
        }
        self.consumers.clear();
        self.pending_content = None;
    }
}

struct AmqpShared {
    channels: Mutex<HashMap<u16, ChannelState>>,
    conn_close_ack: Mutex<Option<oneshot::Sender<()>>>,
    next_channel: Mutex<u16>,
    next_ctag: std::sync::atomic::AtomicU64,
    channel_max: u16,
    frame_max: u32,
    closed: AtomicBool,
    command_timeout_ms: u64,
}

impl AmqpShared {
    async fn fail_all(&self, err: &MessagingError) {
        self.closed.store(true, Ordering::Release);
        let mut channels = self.channels.lock().await;
        for ch in channels.values_mut() {
            ch.fail_all(err);
        }
        channels.clear();
        if let Some(ack) = self.conn_close_ack.lock().await.take() {
            let _ = ack.send(());
        }
    }
}

enum WriterReq {
    Frames(Vec<AmqpFrame>),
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
    tasks: Mutex<Option<(JoinHandle<()>, JoinHandle<()>)>>,
}

impl Drop for AmqpConnInner {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
        self.close_notify.notify_waiters();
        if let Ok(mut guard) = self.tasks.try_lock()
            && let Some((w, r)) = guard.take()
        {
            w.abort();
            r.abort();
        }
    }
}

impl AmqpConnection {
    /// Connects to an AMQP 0-9-1 broker, performs the full handshake, and starts I/O loops.
    pub async fn connect(config: AmqpConfig) -> Result<Self, MessagingError> {
        config.validate()?;
        let deadline = Instant::now() + Duration::from_millis(config.connect_timeout_ms);
        let stream = connect_stream(&config.host, config.port, config.tls, deadline).await?;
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
        let _server_props = read_table_inner(&mut c, 0)?;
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
            let _ = write_frame_direct(
                &mut writer,
                &AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 0,
                    payload: method_header(10, 51),
                },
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
            let _ = write_frame_direct(
                &mut writer,
                &AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 0,
                    payload: method_header(10, 51),
                },
            )
            .await;
            return Err(sanitize_amqp_close("connection", reply_code, c_id, m_id));
        }
        if (cid, mid) != (10, 41) {
            return Err(MessagingError::protocol("expected AMQP Connection.OpenOk"));
        }

        let shared = Arc::new(AmqpShared {
            channels: Mutex::new(HashMap::new()),
            conn_close_ack: Mutex::new(None),
            next_channel: Mutex::new(1),
            next_ctag: std::sync::atomic::AtomicU64::new(1),
            channel_max,
            frame_max,
            closed: AtomicBool::new(false),
            command_timeout_ms: config.command_timeout_ms,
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
            loop {
                let recv_fut = writer_rx.recv();
                let item = if let Some(interval) = hb_send_interval {
                    match tokio::time::timeout(interval, recv_fut).await {
                        Ok(item) => item,
                        Err(_) => {
                            let hb = AmqpFrame {
                                frame_type: FRAME_HEARTBEAT,
                                channel: 0,
                                payload: Vec::new(),
                            };
                            if write_frame_direct(&mut writer, &hb).await.is_err() {
                                shared_w
                                    .fail_all(&MessagingError::io("AMQP heartbeat write failed"))
                                    .await;
                                break;
                            }
                            continue;
                        }
                    }
                } else {
                    tokio::select! {
                        biased;
                        _ = notify_w.notified() => break,
                        item = recv_fut => item,
                    }
                };
                match item {
                    Some(WriterReq::Frames(frames)) => {
                        let mut batch = Vec::new();
                        let mut ok = true;
                        for frame in frames {
                            if frame.encode(&mut batch).is_err() {
                                ok = false;
                                break;
                            }
                        }
                        if !ok
                            || writer.write_all(&batch).await.is_err()
                            || writer.flush().await.is_err()
                        {
                            shared_w
                                .fail_all(&MessagingError::io("AMQP socket write failed"))
                                .await;
                            break;
                        }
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
            let err = loop {
                let read_fut = AmqpFrame::read_from(&mut reader, shared_r.frame_max as usize);
                let frame = match hb_read_timeout {
                    Some(t) => match tokio::time::timeout(t, read_fut).await {
                        Ok(Ok(f)) => f,
                        Ok(Err(e)) => break e,
                        Err(_) => break MessagingError::timeout("AMQP heartbeat timeout"),
                    },
                    None => match read_fut.await {
                        Ok(f) => f,
                        Err(e) => break e,
                    },
                };
                if let Err(e) = handle_incoming_frame(&shared_r, &writer_tx_r, frame).await {
                    break e;
                }
            };
            shared_r.fail_all(&err).await;
        });

        Ok(Self {
            inner: Arc::new(AmqpConnInner {
                shared,
                writer_tx,
                close_notify,
                tasks: Mutex::new(Some((writer_task, reader_task))),
            }),
        })
    }

    /// Opens a new multiplexed AMQP channel (`Channel.Open` -> `Channel.OpenOk`).
    pub async fn create_channel(&self) -> Result<AmqpChannel, MessagingError> {
        if self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("AMQP connection is closed"));
        }
        let ch_id = {
            let mut next = self.inner.shared.next_channel.lock().await;
            let mut channels = self.inner.shared.channels.lock().await;
            let mut found = None;
            for _ in 0..self.inner.shared.channel_max {
                let cand = *next;
                *next = if cand >= self.inner.shared.channel_max {
                    1
                } else {
                    cand + 1
                };
                if !channels.contains_key(&cand) {
                    found = Some(cand);
                    break;
                }
            }
            let id = found.ok_or_else(|| {
                MessagingError::limit("AMQP connection reached negotiated channel_max")
            })?;
            channels.insert(id, ChannelState::new());
            id
        };

        let ch = AmqpChannel {
            id: ch_id,
            inner: self.inner.clone(),
            rpc_lock: Arc::new(Mutex::new(())),
            closed: Arc::new(AtomicBool::new(false)),
        };

        let mut payload = method_header(20, 10);
        write_shortstr("", &mut payload)?;
        match ch
            .rpc_call(
                AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: ch_id,
                    payload,
                },
                |r| match r {
                    RpcReply::ChannelOpenOk => Ok(()),
                    _ => Err(MessagingError::protocol("expected Channel.OpenOk")),
                },
            )
            .await
        {
            Ok(()) => Ok(ch),
            Err(e) => {
                self.inner.shared.channels.lock().await.remove(&ch_id);
                Err(e)
            }
        }
    }

    /// Gracefully sends `Connection.Close`, waits for `Connection.CloseOk`, and tears down I/O.
    pub async fn close(&self) -> Result<(), MessagingError> {
        if self.inner.shared.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let (ack_tx, ack_rx) = oneshot::channel();
        *self.inner.shared.conn_close_ack.lock().await = Some(ack_tx);
        let mut p = method_header(10, 50);
        p.extend_from_slice(&200u16.to_be_bytes());
        write_shortstr("Normal shutdown", &mut p)?;
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());

        let _ = self
            .inner
            .writer_tx
            .send(WriterReq::Frames(vec![AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: 0,
                payload: p,
            }]))
            .await;
        let _ = tokio::time::timeout(Duration::from_secs(2), ack_rx).await;
        let _ = self.inner.writer_tx.send(WriterReq::Close).await;
        self.inner.close_notify.notify_waiters();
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
    shared: &AmqpShared,
    writer_tx: &mpsc::Sender<WriterReq>,
    frame: AmqpFrame,
) -> Result<(), MessagingError> {
    if frame.frame_type == FRAME_HEARTBEAT {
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
                let _ = writer_tx.try_send(WriterReq::Frames(vec![AmqpFrame {
                    frame_type: FRAME_METHOD,
                    channel: 0,
                    payload: method_header(10, 51),
                }]));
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

    let mut channels = shared.channels.lock().await;
    let Some(ch) = channels.get_mut(&frame.channel) else {
        return Ok(());
    };

    match frame.frame_type {
        FRAME_METHOD => {
            let (cid, mid, mut c) = parse_method_id(&frame.payload)?;
            match (cid, mid) {
                (20, 11) => complete_rpc(ch, Ok(RpcReply::ChannelOpenOk)),
                (20, 40) => {
                    let reply_code = c.read_u16()?;
                    let _ = c.read_shortstr()?;
                    let c_id = c.read_u16()?;
                    let m_id = c.read_u16()?;
                    let _ = writer_tx.try_send(WriterReq::Frames(vec![AmqpFrame {
                        frame_type: FRAME_METHOD,
                        channel: frame.channel,
                        payload: method_header(20, 41),
                    }]));
                    let err = sanitize_amqp_close("channel", reply_code, c_id, m_id);
                    ch.fail_all(&err);
                    channels.remove(&frame.channel);
                }
                (20, 41) => {
                    complete_rpc(ch, Ok(RpcReply::ChannelCloseOk));
                    ch.fail_all(&MessagingError::closed("AMQP channel closed"));
                    channels.remove(&frame.channel);
                }
                (40, 11) => complete_rpc(ch, Ok(RpcReply::ExchangeDeclareOk)),
                (40, 21) => complete_rpc(ch, Ok(RpcReply::ExchangeDeleteOk)),
                (50, 11) => {
                    let queue = c.read_shortstr()?;
                    let message_count = c.read_u32()?;
                    let consumer_count = c.read_u32()?;
                    complete_rpc(
                        ch,
                        Ok(RpcReply::QueueDeclareOk(QueueDeclareOk {
                            queue,
                            message_count,
                            consumer_count,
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
                (60, 50) => {
                    if ch.pending_content.is_some() {
                        return Err(MessagingError::protocol(
                            "unexpected Basic.Return while previous content incomplete",
                        ));
                    }
                    let _reply_code = c.read_u16()?;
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
            } = pending
            else {
                return Err(MessagingError::protocol("duplicate AMQP content header"));
            };
            let (body_size, properties) = decode_basic_header(&frame.payload)?;
            if body_size == 0 {
                dispatch_delivery(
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
                    },
                );
            } else {
                let expected = body_size as usize;
                let mut body = Vec::new();
                body.try_reserve_exact(expected.min(4096))
                    .map_err(|_| MessagingError::limit("AMQP body allocation failed"))?;
                ch.pending_content = Some(PendingContent::AwaitingBody {
                    is_get,
                    consumer_tag,
                    delivery_tag,
                    redelivered,
                    exchange,
                    routing_key,
                    message_count,
                    properties: Box::new(properties),
                    expected_size: expected,
                    body,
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
                properties,
                expected_size,
                mut body,
            } = pending
            else {
                return Err(MessagingError::protocol(
                    "AMQP content body arrived before content header",
                ));
            };
            if body.len() + frame.payload.len() > expected_size {
                return Err(MessagingError::protocol(
                    "AMQP content body exceeded header body_size",
                ));
            }
            body.extend_from_slice(&frame.payload);
            if body.len() == expected_size {
                dispatch_delivery(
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
                    },
                );
            } else {
                ch.pending_content = Some(PendingContent::AwaitingBody {
                    is_get,
                    consumer_tag,
                    delivery_tag,
                    redelivered,
                    exchange,
                    routing_key,
                    message_count,
                    properties,
                    expected_size,
                    body,
                });
            }
        }
        _ => return Err(MessagingError::protocol("unknown AMQP frame type")),
    }
    Ok(())
}

fn complete_rpc(ch: &mut ChannelState, reply: Result<RpcReply, MessagingError>) {
    if let Some(tx) = ch.pending_rpcs.pop_front() {
        let _ = tx.send(reply);
    }
}

fn dispatch_delivery(ch: &mut ChannelState, is_get: bool, delivery: AmqpDelivery) {
    if is_get {
        complete_rpc(ch, Ok(RpcReply::BasicGetResult(Some(Box::new(delivery)))));
    } else if let Some(ref tag) = delivery.consumer_tag
        && let Some(tx) = ch.consumers.get(tag)
    {
        let _ = tx.try_send(delivery);
    }
}

/// Active AMQP 0-9-1 channel handle.
#[derive(Clone)]
pub struct AmqpChannel {
    id: u16,
    inner: Arc<AmqpConnInner>,
    rpc_lock: Arc<Mutex<()>>,
    closed: Arc<AtomicBool>,
}

/// Active consumer stream receiving `Basic.Deliver` messages.
pub struct AmqpConsumer {
    rx: Mutex<mpsc::Receiver<AmqpDelivery>>,
}

impl AmqpConsumer {
    /// Awaits the next delivered message or returns `None` when cancelled/closed.
    pub async fn next(&self) -> Option<AmqpDelivery> {
        self.rx.lock().await.recv().await
    }
}

impl AmqpChannel {
    async fn rpc_call<T>(
        &self,
        frame: AmqpFrame,
        extract: impl FnOnce(RpcReply) -> Result<T, MessagingError>,
    ) -> Result<T, MessagingError> {
        struct RpcPoisonGuard {
            channel_id: u16,
            inner: Arc<AmqpConnInner>,
            closed: Arc<AtomicBool>,
            armed: bool,
        }
        impl Drop for RpcPoisonGuard {
            fn drop(&mut self) {
                if !self.armed {
                    return;
                }
                // Poison the channel synchronously so any subsequent RPC sees it closed immediately,
                // and clear pending_rpcs / notify broker asynchronously.
                self.closed.store(true, Ordering::Release);
                let inner = self.inner.clone();
                let ch_id = self.channel_id;
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        let mut channels = inner.shared.channels.lock().await;
                        if let Some(mut ch) = channels.remove(&ch_id) {
                            ch.closed = true;
                            while let Some(tx) = ch.pending_rpcs.pop_front() {
                                let _ = tx.send(Err(MessagingError::closed(
                                    "AMQP channel closed after incomplete RPC",
                                )));
                            }
                            ch.consumers.clear();
                        }
                        drop(channels);
                        let mut p = method_header(20, 40);
                        p.extend_from_slice(&200u16.to_be_bytes());
                        if write_shortstr("RPC cancelled", &mut p).is_ok() {
                            p.extend_from_slice(&0u16.to_be_bytes());
                            p.extend_from_slice(&0u16.to_be_bytes());
                            let close_frame = AmqpFrame {
                                frame_type: FRAME_METHOD,
                                channel: ch_id,
                                payload: p,
                            };
                            let _ = inner
                                .writer_tx
                                .send(WriterReq::Frames(vec![close_frame]))
                                .await;
                        }
                    });
                }
            }
        }

        let _guard = self.rpc_lock.lock().await;
        if self.closed.load(Ordering::Acquire) || self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("AMQP channel is closed"));
        }
        let (tx, rx) = oneshot::channel();
        {
            let mut channels = self.inner.shared.channels.lock().await;
            let ch = channels
                .get_mut(&self.id)
                .ok_or_else(|| MessagingError::closed("AMQP channel is closed"))?;
            if ch.closed {
                return Err(MessagingError::closed("AMQP channel is closed"));
            }
            ch.pending_rpcs.push_back(tx);
        }
        let mut poison = RpcPoisonGuard {
            channel_id: self.id,
            inner: self.inner.clone(),
            closed: self.closed.clone(),
            armed: true,
        };
        if self
            .inner
            .writer_tx
            .send(WriterReq::Frames(vec![frame]))
            .await
            .is_err()
        {
            return Err(MessagingError::closed("AMQP connection is closed"));
        }
        let deadline = Instant::now() + Duration::from_millis(self.inner.shared.command_timeout_ms);
        let reply = tokio::time::timeout_at(deadline, rx)
            .await
            .map_err(|_| MessagingError::timeout("AMQP RPC timed out"))?
            .map_err(|_| MessagingError::closed("AMQP channel closed during RPC"))??;
        poison.armed = false;
        extract(reply)
    }

    async fn send_frames(&self, frames: Vec<AmqpFrame>) -> Result<(), MessagingError> {
        if self.closed.load(Ordering::Acquire) || self.inner.shared.closed.load(Ordering::Acquire) {
            return Err(MessagingError::closed("AMQP channel is closed"));
        }
        self.inner
            .writer_tx
            .send(WriterReq::Frames(frames))
            .await
            .map_err(|_| MessagingError::closed("AMQP connection is closed"))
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
            return Ok(QueueDeclareOk {
                queue: name.to_owned(),
                message_count: 0,
                consumer_count: 0,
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
    ) -> Result<u32, MessagingError> {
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
            return Ok(0);
        }
        self.rpc_call(frame, |r| match r {
            RpcReply::QueueDeleteOk(n) => Ok(n),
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
        let mut method_p = method_header(60, 40);
        method_p.extend_from_slice(&0u16.to_be_bytes());
        write_shortstr(exchange, &mut method_p)?;
        write_shortstr(routing_key, &mut method_p)?;
        method_p.push(u8::from(mandatory) | (u8::from(immediate) << 1));

        let mut hdr_p = Vec::new();
        encode_basic_properties(&properties, content.len() as u64, &mut hdr_p)?;

        let mut frames = Vec::with_capacity(2 + content.len() / 65536 + 1);
        frames.push(AmqpFrame {
            frame_type: FRAME_METHOD,
            channel: self.id,
            payload: method_p,
        });
        frames.push(AmqpFrame {
            frame_type: FRAME_HEADER,
            channel: self.id,
            payload: hdr_p,
        });

        let max_body_chunk = (self.inner.shared.frame_max as usize)
            .saturating_sub(8)
            .max(1);
        for chunk in content.chunks(max_body_chunk) {
            frames.push(AmqpFrame {
                frame_type: FRAME_BODY,
                channel: self.id,
                payload: chunk.to_vec(),
            });
        }
        self.send_frames(frames).await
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

        let (msg_tx, msg_rx) = mpsc::channel(MAX_DELIVERIES_QUEUE);
        {
            let mut channels = self.inner.shared.channels.lock().await;
            let ch = channels
                .get_mut(&self.id)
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
            ch.consumers.insert(client_tag.clone(), msg_tx);
        }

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
                if let Some(ch) = channels.get_mut(&self.id) {
                    ch.consumers.remove(&client_tag);
                }
                return Err(err);
            }
        };

        if tag != client_tag {
            let mut channels = self.inner.shared.channels.lock().await;
            if let Some(ch) = channels.get_mut(&self.id) {
                if let Some(tx) = ch.consumers.remove(&client_tag) {
                    ch.consumers.insert(tag.clone(), tx);
                }
            } else {
                return Err(MessagingError::closed("AMQP channel closed"));
            }
        }

        Ok((
            tag,
            AmqpConsumer {
                rx: Mutex::new(msg_rx),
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
        if let Some(ch) = channels.get_mut(&self.id) {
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
    pub async fn close(&self) -> Result<(), MessagingError> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let mut p = method_header(20, 40);
        p.extend_from_slice(&200u16.to_be_bytes());
        write_shortstr("Normal shutdown", &mut p)?;
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());

        // Bypass self.closed check by dispatching directly via rpc_lock & writer_tx.
        let _guard = self.rpc_lock.lock().await;
        if self.inner.shared.closed.load(Ordering::Acquire) {
            return Ok(());
        }
        let (tx, rx) = oneshot::channel();
        {
            let mut channels = self.inner.shared.channels.lock().await;
            if let Some(ch) = channels.get_mut(&self.id) {
                ch.pending_rpcs.push_back(tx);
            } else {
                return Ok(());
            }
        }
        if self
            .inner
            .writer_tx
            .send(WriterReq::Frames(vec![AmqpFrame {
                frame_type: FRAME_METHOD,
                channel: self.id,
                payload: p,
            }]))
            .await
            .is_ok()
        {
            let _ = tokio::time::timeout(Duration::from_secs(2), rx).await;
        }
        let mut channels = self.inner.shared.channels.lock().await;
        if let Some(mut ch) = channels.remove(&self.id) {
            ch.fail_all(&MessagingError::closed("AMQP channel closed"));
        }
        Ok(())
    }
}
