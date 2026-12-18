//! Validated, immutable OTLP model shared by both wire encoders.
//!
//! Samples, spans, logs, timestamps and attributes are checked before
//! encoding. IDs and timestamps use fixed-width Rust types so the JSON and
//! protobuf writers cannot disagree about width, signedness or precision.

use std::fmt;

/// OTLP signal selector. The declaration order is the stable table index.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum Signal {
    /// Traces (`ExportTraceServiceRequest`, `/v1/traces`).
    Traces,
    /// Logs (`ExportLogsServiceRequest`, `/v1/logs`).
    Logs,
    /// Metrics (`ExportMetricsServiceRequest`, `/v1/metrics`).
    Metrics,
}

impl Signal {
    /// All signals in fixed stats/report order `[logs, traces, metrics]`.
    pub(crate) const STATS_ORDER: [Signal; 3] = [Signal::Logs, Signal::Traces, Signal::Metrics];

    /// Returns the OTLP path suffix (`/v1/traces`, `/v1/logs`, `/v1/metrics`).
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Traces => "/v1/traces",
            Self::Logs => "/v1/logs",
            Self::Metrics => "/v1/metrics",
        }
    }

    /// Returns the JSON signal noun (`traces`, `logs`, `metrics`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Traces => "traces",
            Self::Logs => "logs",
            Self::Metrics => "metrics",
        }
    }

    /// Table index in `[Traces, Logs, Metrics]` declaration order.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::Traces => 0,
            Self::Logs => 1,
            Self::Metrics => 2,
        }
    }

    /// Parses an exact signal name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "traces" => Some(Self::Traces),
            "logs" => Some(Self::Logs),
            "metrics" => Some(Self::Metrics),
            _ => None,
        }
    }
}

/// Nonnegative Unix epoch time in nanoseconds.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct UnixNanos(pub u64);

impl UnixNanos {
    /// Converts exact nonnegative epoch milliseconds to nanoseconds with
    /// checked multiplication.
    #[must_use]
    pub fn from_epoch_millis(ms: u64) -> Option<Self> {
        ms.checked_mul(1_000_000).map(Self)
    }

    /// Returns the raw nanosecond value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A model timestamp with millisecond source precision represented in nanos.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Instant(pub UnixNanos);

/// A bounded nonnegative duration in milliseconds represented in nanos.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Duration(pub u64);

/// One normalized OTLP attribute value. [`Value::Empty`] is an unset
/// `AnyValue` (encoded as a zero-length message / `{}`).
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `AnyValue.stringValue`.
    String(String),
    /// `AnyValue.boolValue`.
    Bool(bool),
    /// `AnyValue.intValue` (signed 64-bit).
    Int(i64),
    /// `AnyValue.doubleValue` (finite IEEE-754 binary64).
    Double(f64),
    /// `AnyValue.arrayValue`.
    Array(Vec<Value>),
    /// `AnyValue.kvlistValue`.
    KvList(Vec<KeyValue>),
    /// `AnyValue.bytesValue`.
    Bytes(Vec<u8>),
    /// No selected arm.
    Empty,
}

/// One sorted unique attribute key/value pair.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyValue {
    /// Attribute key.
    pub key: String,
    /// Attribute value.
    pub value: Value,
}

/// Resource attributes attached to one request.
#[derive(Clone, Debug, PartialEq)]
pub struct Resource {
    /// Unique sorted attribute keys.
    pub attributes: Vec<KeyValue>,
    /// Dropped attribute count, when known.
    pub dropped_attributes_count: u32,
}

/// Instrumentation scope (no schema URL in v1 validation).
#[derive(Clone, Debug, PartialEq)]
pub struct Scope {
    /// Scope name (`logger`/`vael:log`, `vael:trace`, or meter name).
    pub name: String,
    /// Optional scope version.
    pub version: Option<String>,
    /// Scope attributes.
    pub attributes: Vec<KeyValue>,
    /// Dropped scope attribute count.
    pub dropped_attributes_count: u32,
}

/// Span kind enum (0 unknown, 1 internal, 2 server, 3 client, 4 producer,
/// 5 consumer).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SpanKind {
    /// Unspecified.
    Unspecified,
    /// Internal operation.
    Internal,
    /// Server handler.
    Server,
    /// Client call.
    Client,
    /// Producer.
    Producer,
    /// Consumer.
    Consumer,
}

impl SpanKind {
    /// Protobuf enum value.
    #[must_use]
    pub const fn number(self) -> u32 {
        match self {
            Self::Unspecified => 0,
            Self::Internal => 1,
            Self::Server => 2,
            Self::Client => 3,
            Self::Producer => 4,
            Self::Consumer => 5,
        }
    }

    /// Parses kind name case-insensitively; unknown names map to unspecified.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text.to_ascii_lowercase().as_str() {
            "internal" => Self::Internal,
            "server" => Self::Server,
            "client" => Self::Client,
            "producer" => Self::Producer,
            "consumer" => Self::Consumer,
            _ => Self::Unspecified,
        }
    }
}

/// Status code enum (0 unset, 1 ok, 2 error).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusCode {
    /// Unset (omitted on the wire).
    Unset,
    /// OK.
    Ok,
    /// Error.
    Error,
}

impl StatusCode {
    /// Protobuf enum value.
    #[must_use]
    pub const fn number(self) -> u32 {
        match self {
            Self::Unset => 0,
            Self::Ok => 1,
            Self::Error => 2,
        }
    }

    /// Parses status name case-insensitively; unknown maps to unset.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text.to_ascii_lowercase().as_str() {
            "ok" => Self::Ok,
            "error" => Self::Error,
            _ => Self::Unset,
        }
    }
}

/// Span status with safe message only for error status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// Status code.
    pub code: StatusCode,
    /// Message (only encoded for `Error`).
    pub message: Option<String>,
}

/// Timestamped span event.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Event time.
    pub time: UnixNanos,
    /// Event name.
    pub name: String,
    /// Event attributes.
    pub attributes: Vec<KeyValue>,
    /// Dropped event attribute count.
    pub dropped_attributes_count: u32,
}

/// Span link (omitted by current ingress).
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// Linked trace ID (nonzero).
    pub trace_id: [u8; 16],
    /// Linked span ID (nonzero).
    pub span_id: [u8; 8],
    /// Optional W3C trace state.
    pub trace_state: Option<String>,
    /// Link attributes.
    pub attributes: Vec<KeyValue>,
    /// Dropped link attribute count.
    pub dropped_attributes_count: u32,
    /// Link flags low byte.
    pub flags: u8,
}

/// Validated ended span.
#[derive(Clone, Debug, PartialEq)]
pub struct EndedSpan {
    /// Trace ID (nonzero).
    pub trace_id: [u8; 16],
    /// Span ID (nonzero).
    pub span_id: [u8; 8],
    /// Optional serialized W3C trace state.
    pub trace_state: Option<String>,
    /// Optional nonzero parent span ID.
    pub parent_span_id: Option<[u8; 8]>,
    /// Span name.
    pub name: String,
    /// Span kind.
    pub kind: SpanKind,
    /// Start time.
    pub start_time: UnixNanos,
    /// End time (must be >= start).
    pub end_time: UnixNanos,
    /// Span attributes.
    pub attributes: Vec<KeyValue>,
    /// Dropped attribute count.
    pub dropped_attributes_count: u32,
    /// Span events.
    pub events: Vec<Event>,
    /// Dropped event count.
    pub dropped_events_count: u32,
    /// Span links.
    pub links: Vec<Link>,
    /// Dropped link count.
    pub dropped_links_count: u32,
    /// Optional status.
    pub status: Option<Status>,
    /// Trace flags low byte.
    pub flags: u8,
    /// Instrumentation scope that produced the span (tracer identity).
    pub scope: Scope,
}

/// Severity numbers mapped from host levels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Severity {
    /// trace (severity 1).
    Trace,
    /// debug (severity 5).
    Debug,
    /// info (severity 9).
    Info,
    /// warn (severity 13).
    Warn,
    /// error (severity 17).
    Error,
}

impl Severity {
    /// Returns the OTLP severity number (1/5/9/13/17).
    #[must_use]
    pub const fn number(self) -> u32 {
        match self {
            Self::Trace => 1,
            Self::Debug => 5,
            Self::Info => 9,
            Self::Warn => 13,
            Self::Error => 17,
        }
    }

    /// Returns the uppercase severity text.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }

    /// Parses a log level name, returning `None` for `silent` or unknown.
    #[must_use]
    pub fn parse_level(text: &str) -> Option<Self> {
        match text.to_ascii_lowercase().as_str() {
            "trace" => Some(Self::Trace),
            "debug" => Some(Self::Debug),
            "info" => Some(Self::Info),
            "warn" => Some(Self::Warn),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

/// Validated log record.
#[derive(Clone, Debug, PartialEq)]
pub struct Log {
    /// Event time.
    pub time: UnixNanos,
    /// Observation time at host ingestion.
    pub observed_time: UnixNanos,
    /// Severity number.
    pub severity_number: u32,
    /// Severity text.
    pub severity_text: String,
    /// Body value (string for host logs).
    pub body: Value,
    /// Log attributes.
    pub attributes: Vec<KeyValue>,
    /// Dropped attribute count.
    pub dropped_attributes_count: u32,
    /// Flags low byte.
    pub flags: u8,
    /// Optional correlated trace ID.
    pub trace_id: Option<[u8; 16]>,
    /// Optional correlated span ID.
    pub span_id: Option<[u8; 8]>,
}

/// Metric instrument kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum MetricType {
    /// Monotonic cumulative counter.
    Counter,
    /// Non-monotonic cumulative sum.
    UpDownCounter,
    /// Last-value gauge.
    Gauge,
    /// Observable last-value gauge.
    ObservableGauge,
    /// Cumulative histogram.
    Histogram,
}

impl MetricType {
    /// Parses an exact metric type name.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "counter" => Some(Self::Counter),
            "upDownCounter" => Some(Self::UpDownCounter),
            "gauge" => Some(Self::Gauge),
            "observableGauge" => Some(Self::ObservableGauge),
            "histogram" => Some(Self::Histogram),
            _ => None,
        }
    }

    /// Whether this kind is encoded as a `Sum`.
    #[must_use]
    pub const fn is_sum(self) -> bool {
        matches!(self, Self::Counter | Self::UpDownCounter)
    }
}

/// Metric descriptor identity within a scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetricDescriptor {
    /// Metric name.
    pub name: String,
    /// Metric description.
    pub description: String,
    /// Metric unit.
    pub unit: String,
    /// Instrument kind.
    pub kind: MetricType,
}

/// Numeric point value arm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NumberValue {
    /// `asDouble`.
    Double(f64),
    /// `asInt` exact signed 64-bit.
    Int(i64),
}

/// Number data point.
#[derive(Clone, Debug, PartialEq)]
pub struct NumberPoint {
    /// Optional cumulative start time (absent for gauges).
    pub start_time: Option<UnixNanos>,
    /// Point time.
    pub time: UnixNanos,
    /// Numeric value.
    pub value: NumberValue,
    /// Sorted unique attributes.
    pub attributes: Vec<KeyValue>,
    /// Point flags (zero in v1).
    pub flags: u32,
}

/// Histogram data point.
#[derive(Clone, Debug, PartialEq)]
pub struct HistogramPoint {
    /// Optional cumulative start time.
    pub start_time: Option<UnixNanos>,
    /// Point time.
    pub time: UnixNanos,
    /// Observation count.
    pub count: u64,
    /// Optional sum (omitted for negative observations).
    pub sum: Option<f64>,
    /// Non-cumulative per-bucket counts (`len == bounds + 1`).
    pub bucket_counts: Vec<u64>,
    /// Finite increasing explicit bounds.
    pub explicit_bounds: Vec<f64>,
    /// Sorted unique attributes.
    pub attributes: Vec<KeyValue>,
    /// Point flags (zero in v1).
    pub flags: u32,
    /// Optional minimum for count > 0.
    pub min: Option<f64>,
    /// Optional maximum for count > 0.
    pub max: Option<f64>,
}

/// Metric data oneof.
#[derive(Clone, Debug, PartialEq)]
pub enum MetricData {
    /// Gauge with number points.
    Gauge(Vec<NumberPoint>),
    /// Sum with cumulative temporality and monotonicity.
    Sum {
        /// Number points.
        points: Vec<NumberPoint>,
        /// Aggregation temporality (2 = cumulative).
        temporality: u32,
        /// Monotonic flag.
        monotonic: bool,
    },
    /// Histogram with cumulative temporality.
    Histogram {
        /// Histogram points.
        points: Vec<HistogramPoint>,
        /// Aggregation temporality (2 = cumulative).
        temporality: u32,
    },
}

/// One metric with descriptor and data.
#[derive(Clone, Debug, PartialEq)]
pub struct Metric {
    /// Descriptor.
    pub descriptor: MetricDescriptor,
    /// Data oneof.
    pub data: MetricData,
}

/// One scope's spans or logs.
#[derive(Clone, Debug, PartialEq)]
pub struct ScopeSpans {
    /// Instrumentation scope.
    pub scope: Scope,
    /// Spans in FIFO order.
    pub spans: Vec<EndedSpan>,
}

/// One scope's logs.
#[derive(Clone, Debug, PartialEq)]
pub struct ScopeLogs {
    /// Instrumentation scope.
    pub scope: Scope,
    /// Logs in FIFO order.
    pub logs: Vec<Log>,
}

/// One scope's metrics.
#[derive(Clone, Debug, PartialEq)]
pub struct ScopeMetrics {
    /// Instrumentation scope.
    pub scope: Scope,
    /// Metrics in first-seen descriptor order.
    pub metrics: Vec<Metric>,
}

/// One normalized request batch per resource.
#[derive(Clone, Debug, PartialEq)]
pub enum Batch {
    /// Trace request batch.
    Traces {
        /// Resource.
        resource: Resource,
        /// Scopes.
        scopes: Vec<ScopeSpans>,
    },
    /// Log request batch.
    Logs {
        /// Resource.
        resource: Resource,
        /// Scopes.
        scopes: Vec<ScopeLogs>,
    },
    /// Metric request batch.
    Metrics {
        /// Resource.
        resource: Resource,
        /// Scopes.
        scopes: Vec<ScopeMetrics>,
    },
}

impl Batch {
    /// Returns the signal of this batch.
    #[must_use]
    pub const fn signal(&self) -> Signal {
        match self {
            Self::Traces { .. } => Signal::Traces,
            Self::Logs { .. } => Signal::Logs,
            Self::Metrics { .. } => Signal::Metrics,
        }
    }

    /// Returns item count (spans, logs, or metric points) in this batch.
    #[must_use]
    pub fn item_count(&self) -> u64 {
        match self {
            Self::Traces { scopes, .. } => scopes.iter().map(|s| s.spans.len() as u64).sum(),
            Self::Logs { scopes, .. } => scopes.iter().map(|s| s.logs.len() as u64).sum(),
            Self::Metrics { scopes, .. } => scopes
                .iter()
                .flat_map(|s| s.metrics.iter())
                .map(|m| match &m.data {
                    MetricData::Gauge(p) => p.len() as u64,
                    MetricData::Sum { points, .. } => points.len() as u64,
                    MetricData::Histogram { points, .. } => points.len() as u64,
                })
                .sum(),
        }
    }
}

const SENSITIVE_KEYS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "private_key",
    "client_secret",
    "x-api-key",
    "credential",
    "connection_string",
    "access_token",
    "refresh_token",
    "auth_token",
    "session_token",
    "bearer",
    "sig",
    "signature",
    "x-amz-signature",
    "x-amz-security-token",
    "api-key",
];

const ALLOWED_SENSITIVE_KEYS: &[&str] = &[
    "token_type",
    "token_endpoint_auth_method",
    "max_tokens",
    "prompt_tokens",
    "completion_tokens",
    "total_tokens",
];

const QUERY_SENSITIVE: &[&str] = &[
    "token",
    "api_key",
    "apikey",
    "api-key",
    "x-api-key",
    "sig",
    "signature",
    "secret",
    "password",
    "passwd",
    "auth",
    "access_token",
    "x-amz-security-token",
    "x-amz-signature",
    "credential",
    "key",
];

/// Returns `true` when an attribute/log key is classified as sensitive.
#[must_use]
pub(crate) fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if ALLOWED_SENSITIVE_KEYS.contains(&lower.as_str()) {
        return false;
    }
    SENSITIVE_KEYS.contains(&lower.as_str())
}

const MAX_SCRUB_OUTPUT: usize = 256 * 1024;
const REDACTED_MARKER: &str = "[REDACTED]";

fn push_bounded(out: &mut String, text: &str, max_out: usize) {
    let remaining = max_out.saturating_sub(out.len());
    if remaining == 0 {
        return;
    }
    if text.len() <= remaining {
        out.push_str(text);
        return;
    }
    let mut end = remaining;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    out.push_str(&text[..end]);
}

/// Redacts known secret substrings and scrubs URL userinfo/query values.
/// Secret replacement is a single bounded pass over the input: inserted
/// markers are never rescanned or expanded, and output is capped.
pub(crate) struct Scrubber {
    secrets: Vec<Zeroizing<String>>,
}

impl Scrubber {
    /// Builds a scrubber from normalized header values and bearer payloads.
    pub(crate) fn from_header_values<'a>(values: impl Iterator<Item = &'a str>) -> Self {
        let mut secrets = Vec::new();
        for value in values {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                continue;
            }
            secrets.push(Zeroizing::new(trimmed.to_owned()));
            if trimmed.len() > 7 && trimmed[..7].eq_ignore_ascii_case("bearer ") {
                let payload = trimmed[7..].trim();
                if !payload.is_empty() {
                    secrets.push(Zeroizing::new(payload.to_owned()));
                }
            }
        }
        secrets.sort_by(|a, b| {
            b.as_str()
                .len()
                .cmp(&a.as_str().len())
                .then_with(|| a.as_str().cmp(b.as_str()))
        });
        secrets.dedup_by(|a, b| a.as_str() == b.as_str());
        Self { secrets }
    }

    /// Applies single-pass secret replacement and URL scrubbing with a hard
    /// output ceiling. Each pattern caches its next match offset, so scrubbing
    /// is linear in input size × pattern count rather than rescanning the
    /// unconsumed suffix for every pattern after every match.
    pub(crate) fn scrub(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len().min(MAX_SCRUB_OUTPUT));
        let mut pos = 0usize;
        let mut next_matches: Vec<Option<usize>> = Vec::with_capacity(self.secrets.len());
        for secret in &self.secrets {
            let needle = secret.as_str();
            if needle.is_empty() {
                next_matches.push(None);
            } else {
                next_matches.push(text.find(needle));
            }
        }
        while pos < text.len() && out.len() < MAX_SCRUB_OUTPUT {
            let mut best_index: Option<usize> = None;
            let mut best_len: usize = 0;
            for (idx, secret) in self.secrets.iter().enumerate() {
                let needle = secret.as_str();
                if needle.is_empty() {
                    continue;
                }
                let found = match next_matches[idx] {
                    Some(index) if index >= pos => Some(index),
                    Some(_) => {
                        let next = text[pos..].find(needle).map(|rel| pos + rel);
                        next_matches[idx] = next;
                        next
                    }
                    // `None` is terminal: the pattern has no remaining
                    // occurrence in any later suffix of `text`.
                    None => continue,
                };
                if let Some(index) = found
                    && (best_index.is_none_or(|best| index < best)
                        || (best_index == Some(index) && needle.len() > best_len))
                {
                    best_index = Some(index);
                    best_len = needle.len();
                }
            }
            match best_index {
                Some(index) => {
                    push_bounded(&mut out, &text[pos..index], MAX_SCRUB_OUTPUT);
                    if out.len() >= MAX_SCRUB_OUTPUT {
                        break;
                    }
                    push_bounded(&mut out, REDACTED_MARKER, MAX_SCRUB_OUTPUT);
                    pos = index.saturating_add(best_len);
                }
                None => {
                    push_bounded(&mut out, &text[pos..], MAX_SCRUB_OUTPUT);
                    break;
                }
            }
        }
        let scrubbed = scrub_url_text(&out);
        if scrubbed.len() <= MAX_SCRUB_OUTPUT {
            scrubbed
        } else {
            let mut end = MAX_SCRUB_OUTPUT;
            while end > 0 && !scrubbed.is_char_boundary(end) {
                end -= 1;
            }
            scrubbed[..end].to_owned()
        }
    }
}

fn is_scheme_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.'
}

fn percent_decode_name(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_ascii_lowercase()
}

/// Linear-time URL scrubbing matching the telemetry redaction contract.
pub(crate) fn scrub_url_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut pass1 = String::with_capacity(text.len());
    let mut start = 0usize;
    while let Some(rel) = text[start..].find("://") {
        let idx = start + rel;
        let mut scheme_start = idx;
        let floor = start.max(idx.saturating_sub(33));
        while scheme_start > floor && is_scheme_char(bytes[scheme_start - 1]) {
            scheme_start -= 1;
        }
        let scheme_ok = scheme_start < idx
            && idx - scheme_start <= 32
            && bytes[scheme_start].is_ascii_alphabetic();
        if !scheme_ok {
            pass1.push_str(&text[start..idx + 3]);
            start = idx + 3;
            continue;
        }
        let auth_start = idx + 3;
        let mut auth_end = auth_start;
        let mut at: Option<usize> = None;
        while auth_end < bytes.len() {
            let c = bytes[auth_end];
            if c == b'/'
                || c == b'?'
                || c == b'#'
                || c <= b' '
                || matches!(c, b'"' | b'\'' | b'<' | b'>')
            {
                break;
            }
            if c == b'@' {
                at = Some(auth_end);
            }
            auth_end += 1;
        }
        if let Some(at) = at
            && at > auth_start
        {
            pass1.push_str(&text[start..auth_start]);
            pass1.push_str("[REDACTED]@");
            start = at + 1;
        } else {
            pass1.push_str(&text[start..auth_end]);
            start = auth_end;
        }
    }
    pass1.push_str(&text[start..]);

    let first = pass1;
    let fbytes = first.as_bytes();
    let mut parts = String::with_capacity(first.len());
    let mut chunk_start = 0usize;
    let mut i = 0usize;
    while i < fbytes.len() {
        let c = fbytes[i];
        if c == b'?' || c == b'&' {
            let mut j = i + 1;
            while j < fbytes.len() {
                let nc = fbytes[j];
                if nc == b'='
                    || nc == b'&'
                    || nc == b'#'
                    || matches!(nc, b'"' | b'\'' | b'<' | b'>')
                    || nc <= b' '
                {
                    break;
                }
                j += 1;
            }
            if j < fbytes.len() && fbytes[j] == b'=' {
                let name = &first[i + 1..j];
                if !name.is_empty() && QUERY_SENSITIVE.contains(&percent_decode_name(name).as_str())
                {
                    let mut v = j + 1;
                    while v < fbytes.len() {
                        let vc = fbytes[v];
                        if vc == b'&'
                            || vc == b'#'
                            || matches!(vc, b'"' | b'\'' | b'<' | b'>')
                            || vc <= b' '
                        {
                            break;
                        }
                        v += 1;
                    }
                    parts.push_str(&first[chunk_start..j + 1]);
                    parts.push_str("[REDACTED]");
                    chunk_start = v;
                    i = v;
                    continue;
                }
            }
            i = j;
            continue;
        }
        i += 1;
    }
    parts.push_str(&first[chunk_start..]);
    parts
}

impl fmt::Display for Signal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ----------------------------------------------------------- normalization

use base64::Engine as _;
use zeroize::Zeroizing;

use super::error::{ErrorCode, OtelError};
use super::wire::response::{JsonValue, parse_json_value};

const MAX_ATTRIBUTES: usize = 64;
const MAX_ATTR_KEY_BYTES: usize = 256;
const MAX_ATTR_STRING_BYTES: usize = 16 * 1024;
const MAX_LOG_BODY_BYTES: usize = 64 * 1024;
const MAX_EVENTS: usize = 64;
const MAX_CONTAINER_ENTRIES: usize = 64;
const MAX_VALUE_DEPTH: usize = 5;
const MAX_VALUE_NODES: usize = 1024;
const MAX_RECORD_TEXT: usize = 256 * 1024;

fn enc_err(message: &'static str) -> OtelError {
    OtelError::new(ErrorCode::Encoding, message)
}

pub(crate) fn parse_ingress_json(text: &str) -> Result<JsonValue, OtelError> {
    if text.len() > MAX_RECORD_TEXT {
        return Err(enc_err("record exceeds ingress size limit"));
    }
    parse_json_value(text.as_bytes(), 16).map_err(|()| enc_err("malformed ingress JSON"))
}

struct ObjReader<'a> {
    pairs: &'a [(String, JsonValue)],
    used: Vec<bool>,
}

impl<'a> ObjReader<'a> {
    fn new(value: &'a JsonValue, message: &'static str) -> Result<Self, OtelError> {
        let pairs = value.as_object().ok_or_else(|| enc_err(message))?;
        Ok(Self {
            pairs,
            used: vec![false; pairs.len()],
        })
    }

    fn get(&mut self, key: &str) -> Result<Option<&'a JsonValue>, OtelError> {
        let mut found = None;
        let mut found_idx = None;
        for (idx, (k, v)) in self.pairs.iter().enumerate() {
            if k == key {
                if found.is_some() {
                    return Err(enc_err("duplicate structural key"));
                }
                found = Some(v);
                found_idx = Some(idx);
            }
        }
        if let Some(idx) = found_idx {
            self.used[idx] = true;
        }
        Ok(found)
    }

    fn finish(self) -> Result<(), OtelError> {
        if self.used.iter().any(|used| !used) {
            return Err(enc_err("unknown structural key"));
        }
        Ok(())
    }
}

fn expect_field_string(value: &JsonValue, message: &'static str) -> Result<String, OtelError> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| enc_err(message))
}

fn parse_u64_token(value: &JsonValue, message: &'static str) -> Result<u64, OtelError> {
    let raw = value.number_raw().ok_or_else(|| enc_err(message))?;
    if raw.starts_with('-') || raw.contains('.') || raw.contains('e') || raw.contains('E') {
        return Err(enc_err(message));
    }
    raw.parse::<u64>().map_err(|_| enc_err(message))
}

pub(crate) fn parse_timestamp_millis(value: &JsonValue) -> Result<UnixNanos, OtelError> {
    let ms = parse_u64_token(value, "invalid timestampMs")?;
    UnixNanos::from_epoch_millis(ms).ok_or_else(|| enc_err("timestamp out of range"))
}

fn parse_hex_id<const N: usize>(text: &str, message: &'static str) -> Result<[u8; N], OtelError> {
    let bytes = text.as_bytes();
    if bytes.len() != N * 2 {
        return Err(enc_err(message));
    }
    let mut out = [0u8; N];
    for (idx, pair) in bytes.as_chunks::<2>().0.iter().enumerate() {
        let hi = (pair[0] as char)
            .to_digit(16)
            .ok_or_else(|| enc_err(message))?;
        let lo = (pair[1] as char)
            .to_digit(16)
            .ok_or_else(|| enc_err(message))?;
        out[idx] = (hi * 16 + lo) as u8;
    }
    if out.iter().all(|b| *b == 0) {
        return Err(enc_err(message));
    }
    Ok(out)
}

fn parse_trace_id(value: &JsonValue) -> Result<[u8; 16], OtelError> {
    let text = value.as_str().ok_or_else(|| enc_err("invalid traceId"))?;
    parse_hex_id::<16>(text, "invalid traceId")
}

fn parse_span_id(value: &JsonValue) -> Result<[u8; 8], OtelError> {
    let text = value.as_str().ok_or_else(|| enc_err("invalid spanId"))?;
    parse_hex_id::<8>(text, "invalid spanId")
}

struct ValueCtx<'a> {
    scrubber: &'a Scrubber,
    nodes: usize,
}

impl ValueCtx<'_> {
    fn bump(&mut self) -> Result<(), OtelError> {
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > MAX_VALUE_NODES {
            return Err(enc_err("value node limit exceeded"));
        }
        Ok(())
    }
}

fn parse_value(
    ctx: &mut ValueCtx<'_>,
    value: &JsonValue,
    depth: usize,
) -> Result<Value, OtelError> {
    ctx.bump()?;
    if depth > MAX_VALUE_DEPTH {
        return Err(enc_err("value depth limit exceeded"));
    }
    match value {
        JsonValue::Null => Ok(Value::Empty),
        JsonValue::Bool(b) => Ok(Value::Bool(*b)),
        JsonValue::String(s) => {
            let scrubbed = ctx.scrubber.scrub(s);
            if scrubbed.len() > MAX_ATTR_STRING_BYTES {
                return Err(enc_err("attribute string too long"));
            }
            Ok(Value::String(scrubbed))
        }
        JsonValue::Number(raw) => {
            if raw.contains('.') || raw.contains('e') || raw.contains('E') {
                let parsed = raw
                    .parse::<f64>()
                    .map_err(|_| enc_err("invalid numeric value"))?;
                if !parsed.is_finite() {
                    return Err(enc_err("non-finite numeric value"));
                }
                Ok(Value::Double(parsed))
            } else {
                let parsed = raw
                    .parse::<i64>()
                    .map_err(|_| enc_err("integer value overflow"))?;
                if parsed.unsigned_abs() <= 9_007_199_254_740_991 {
                    Ok(Value::Int(parsed))
                } else {
                    let f = raw
                        .parse::<f64>()
                        .map_err(|_| enc_err("invalid numeric value"))?;
                    if !f.is_finite() {
                        return Err(enc_err("non-finite numeric value"));
                    }
                    Ok(Value::Double(f))
                }
            }
        }
        JsonValue::Array(items) => {
            if items.len() > MAX_CONTAINER_ENTRIES {
                return Err(enc_err("array entry limit exceeded"));
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(parse_value(ctx, item, depth + 1)?);
            }
            Ok(Value::Array(out))
        }
        JsonValue::Object(pairs) => {
            // Private tagged union for bigint/bytes/kvlist. JavaScript encodes
            // every nested user object as an explicit kvlist envelope whose
            // payload is an array of [key, value] pairs, so user keys can never
            // be mistaken for the private discriminator.
            if pairs.len() == 2
                && let Some(tag) = pairs
                    .iter()
                    .find(|(k, _)| k == "$vaelOtelType")
                    .and_then(|(_, v)| v.as_str())
                && let Some(payload) = pairs.iter().find(|(k, _)| k == "value").map(|(_, v)| v)
            {
                match tag {
                    "bigint" => {
                        let text = payload
                            .as_str()
                            .ok_or_else(|| enc_err("invalid bigint tag"))?;
                        if text.is_empty()
                            || !text
                                .strip_prefix('-')
                                .unwrap_or(text)
                                .bytes()
                                .all(|b| b.is_ascii_digit())
                        {
                            return Err(enc_err("invalid decimal bigint"));
                        }
                        return if let Ok(parsed) = text.parse::<i64>() {
                            Ok(Value::Int(parsed))
                        } else {
                            Ok(Value::String(text.to_owned()))
                        };
                    }
                    "bytes" => {
                        let text = payload
                            .as_str()
                            .ok_or_else(|| enc_err("invalid bytes tag"))?;
                        let decoded = base64::engine::general_purpose::STANDARD
                            .decode(text)
                            .map_err(|_| enc_err("invalid base64 bytes"))?;
                        return Ok(Value::Bytes(decoded));
                    }
                    "kvlist" => {
                        let entries = payload
                            .as_array()
                            .ok_or_else(|| enc_err("invalid kvlist tag"))?;
                        if entries.len() > MAX_CONTAINER_ENTRIES {
                            return Err(enc_err("object entry limit exceeded"));
                        }
                        let mut out: Vec<KeyValue> = Vec::with_capacity(entries.len());
                        for entry in entries {
                            ctx.bump()?;
                            let pair = entry
                                .as_array()
                                .ok_or_else(|| enc_err("invalid kvlist pair"))?;
                            if pair.len() != 2 {
                                return Err(enc_err("invalid kvlist pair"));
                            }
                            let key = pair[0]
                                .as_str()
                                .ok_or_else(|| enc_err("invalid nested attribute key"))?;
                            if key == "__truncated_attrs" {
                                continue;
                            }
                            if key.is_empty() || key.len() > MAX_ATTR_KEY_BYTES {
                                return Err(enc_err("invalid nested attribute key"));
                            }
                            if out.iter().any(|p: &KeyValue| p.key == key) {
                                return Err(enc_err("duplicate nested attribute key"));
                            }
                            let parsed = if is_sensitive_key(key) {
                                Value::String("[REDACTED]".to_owned())
                            } else {
                                parse_value(ctx, &pair[1], depth + 1)?
                            };
                            out.push(KeyValue {
                                key: key.to_owned(),
                                value: parsed,
                            });
                        }
                        out.sort_by(|a, b| a.key.as_bytes().cmp(b.key.as_bytes()));
                        return Ok(Value::KvList(out));
                    }
                    _ => {}
                }
            }
            if pairs.len() > MAX_CONTAINER_ENTRIES {
                return Err(enc_err("object entry limit exceeded"));
            }
            let mut out = Vec::with_capacity(pairs.len());
            for (key, item) in pairs {
                if key.is_empty() || key.len() > MAX_ATTR_KEY_BYTES {
                    return Err(enc_err("invalid nested attribute key"));
                }
                if out.iter().any(|p: &KeyValue| p.key == *key) {
                    return Err(enc_err("duplicate nested attribute key"));
                }
                let parsed = if is_sensitive_key(key) {
                    Value::String("[REDACTED]".to_owned())
                } else {
                    parse_value(ctx, item, depth + 1)?
                };
                out.push(KeyValue {
                    key: key.clone(),
                    value: parsed,
                });
            }
            out.sort_by(|a, b| a.key.as_bytes().cmp(b.key.as_bytes()));
            Ok(Value::KvList(out))
        }
    }
}

fn parse_attributes(
    ctx: &mut ValueCtx<'_>,
    value: &JsonValue,
) -> Result<(Vec<KeyValue>, u32), OtelError> {
    let pairs = value
        .as_object()
        .ok_or_else(|| enc_err("attributes must be an object"))?;
    let mut out: Vec<KeyValue> = Vec::new();
    let mut dropped: u32 = 0;
    for (key, item) in pairs {
        if key == "__truncated_attrs" {
            if item.as_bool() == Some(true) {
                dropped = dropped.saturating_add(1);
            }
            continue;
        }
        if key.is_empty() || key.len() > MAX_ATTR_KEY_BYTES {
            return Err(enc_err("invalid attribute key"));
        }
        if out.iter().any(|p| p.key == *key) {
            return Err(enc_err("duplicate attribute key"));
        }
        if out.len() >= MAX_ATTRIBUTES {
            return Err(enc_err("attribute count limit exceeded"));
        }
        let value = if is_sensitive_key(key) {
            Value::String("[REDACTED]".to_owned())
        } else {
            parse_value(ctx, item, 0)?
        };
        out.push(KeyValue {
            key: key.clone(),
            value,
        });
    }
    out.sort_by(|a, b| a.key.as_bytes().cmp(b.key.as_bytes()));
    Ok((out, dropped))
}

fn parse_trace_flags(value: &JsonValue) -> Result<u8, OtelError> {
    let v = parse_u64_token(value, "invalid traceFlags")?;
    if v > 255 {
        return Err(enc_err("invalid traceFlags"));
    }
    Ok(v as u8)
}

fn parse_trace_flags_low_byte(value: &JsonValue) -> Result<u8, OtelError> {
    let v = parse_u64_token(value, "invalid trace_flags")?;
    Ok((v & 0xff) as u8)
}

fn sanitize_tracestate(input: Option<&str>) -> Option<String> {
    let raw = input?;
    if raw.is_empty() || raw.len() > 512 {
        return None;
    }
    for b in raw.bytes() {
        if b == 0x7f || (b < 0x20 && b != b'\t') || b > 0x7e {
            return None;
        }
    }
    let mut members: Vec<String> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    for part in raw.split(',') {
        let pair = part.trim_matches(|c| c == ' ' || c == '\t');
        if pair.is_empty() {
            continue;
        }
        if members.len() >= 32 {
            return None;
        }
        let (key, value) = pair.split_once('=')?;
        if key.is_empty() || key.len() > 256 || value.is_empty() || value.len() > 256 {
            return None;
        }
        let key_ok = key.bytes().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || matches!(b, b'_' | b'-' | b'*' | b'/' | b'@')
        }) && (key.as_bytes()[0].is_ascii_lowercase());
        if !key_ok {
            return None;
        }
        let value_ok = value.bytes().all(|b| {
            (0x20..=0x2b).contains(&b) || (0x2d..=0x3c).contains(&b) || (0x3e..=0x7e).contains(&b)
        });
        if !value_ok || value.contains('=') {
            return None;
        }
        if keys.iter().any(|k| k == key) {
            return None;
        }
        keys.push(key.to_owned());
        members.push(format!("{key}={value}"));
    }
    if members.is_empty() {
        return None;
    }
    let joined = members.join(",");
    if joined.len() > 512 {
        return None;
    }
    Some(joined)
}

fn parse_status(value: &JsonValue, scrubber: &Scrubber) -> Result<Option<Status>, OtelError> {
    let mut obj = ObjReader::new(value, "invalid span status")?;
    let code_value = obj
        .get("code")?
        .ok_or_else(|| enc_err("missing status code"))?;
    let code_text = expect_field_string(code_value, "invalid status code")?;
    let message = obj
        .get("message")?
        .map(|m| {
            if matches!(m, JsonValue::Null) {
                Ok(None)
            } else {
                let raw = expect_field_string(m, "invalid status message")?;
                if raw.len() > MAX_ATTR_STRING_BYTES {
                    return Err(enc_err("status message too long"));
                }
                Ok(Some(scrubber.scrub(&raw)))
            }
        })
        .transpose()?
        .flatten();
    obj.finish()?;
    match StatusCode::parse(&code_text) {
        StatusCode::Unset => Ok(None),
        StatusCode::Ok => Ok(Some(Status {
            code: StatusCode::Ok,
            message: None,
        })),
        StatusCode::Error => Ok(Some(Status {
            code: StatusCode::Error,
            message,
        })),
    }
}

fn parse_events(ctx: &mut ValueCtx<'_>, value: &JsonValue) -> Result<(Vec<Event>, u32), OtelError> {
    let items = value
        .as_array()
        .ok_or_else(|| enc_err("events must be an array"))?;
    if items.len() > MAX_EVENTS {
        return Err(enc_err("event count limit exceeded"));
    }
    let mut events = Vec::with_capacity(items.len());
    let mut dropped = 0u32;
    for item in items {
        let mut obj = ObjReader::new(item, "invalid span event")?;
        let name_value = obj
            .get("name")?
            .ok_or_else(|| enc_err("missing event name"))?;
        let name = expect_field_string(name_value, "invalid event name")?;
        let time_value = obj
            .get("timestampMs")?
            .ok_or_else(|| enc_err("missing event timestampMs"))?;
        let time = parse_timestamp_millis(time_value)?;
        let (attributes, attr_dropped) = match obj.get("attributes")? {
            Some(attrs) => parse_attributes(ctx, attrs)?,
            None => (Vec::new(), 0),
        };
        obj.finish()?;
        if name.len() > MAX_ATTR_STRING_BYTES {
            return Err(enc_err("event name too long"));
        }
        dropped = dropped.saturating_add(attr_dropped);
        events.push(Event {
            time,
            name: ctx.scrubber.scrub(&name),
            attributes,
            dropped_attributes_count: attr_dropped,
        });
    }
    Ok((events, dropped))
}

/// Normalizes one ended-span ingress record into the immutable span model.
/// Parses the optional tracer `scope` object (`{name, version?}`);
/// absent scope defaults to the `vael:trace` tracer.
fn parse_span_scope(value: Option<&JsonValue>, scrubber: &Scrubber) -> Result<Scope, OtelError> {
    let default_scope = || Scope {
        name: "vael:trace".to_owned(),
        version: None,
        attributes: Vec::new(),
        dropped_attributes_count: 0,
    };
    let Some(value) = value else {
        return Ok(default_scope());
    };
    if matches!(value, JsonValue::Null) {
        return Ok(default_scope());
    }
    let mut obj = ObjReader::new(value, "invalid span scope")?;
    // Scope name/version are capped at 256 bytes, matching the
    // JavaScript scope cleaning (`cleanScopePart` / `otel.js`).
    const MAX_SCOPE_BYTES: usize = 256;
    let name = match obj.get("name")? {
        Some(name_value) => {
            let raw = expect_field_string(name_value, "invalid scope name")?;
            if raw.is_empty() || raw.len() > MAX_SCOPE_BYTES {
                return Err(enc_err("invalid scope name"));
            }
            scrubber.scrub(&raw)
        }
        None => "vael:trace".to_owned(),
    };
    let version = match obj.get("version")? {
        Some(JsonValue::Null) | None => None,
        Some(version_value) => {
            let raw = expect_field_string(version_value, "invalid scope version")?;
            if raw.is_empty() || raw.len() > MAX_SCOPE_BYTES {
                return Err(enc_err("invalid scope version"));
            }
            Some(scrubber.scrub(&raw))
        }
    };
    obj.finish()?;
    Ok(Scope {
        name,
        version,
        attributes: Vec::new(),
        dropped_attributes_count: 0,
    })
}

pub(crate) fn normalize_span_record(
    text: &str,
    scrubber: &Scrubber,
) -> Result<EndedSpan, OtelError> {
    let root = parse_ingress_json(text)?;
    let mut obj = ObjReader::new(&root, "span record must be an object")?;
    let name_value = obj
        .get("name")?
        .ok_or_else(|| enc_err("missing span name"))?;
    let name_raw = expect_field_string(name_value, "invalid span name")?;
    if name_raw.is_empty() || name_raw.len() > MAX_ATTR_STRING_BYTES {
        return Err(enc_err("invalid span name"));
    }
    let kind = obj
        .get("kind")?
        .and_then(|v| v.as_str())
        .map(SpanKind::parse)
        .unwrap_or(SpanKind::Unspecified);
    let trace_id = parse_trace_id(
        obj.get("traceId")?
            .ok_or_else(|| enc_err("missing traceId"))?,
    )?;
    let span_id = parse_span_id(
        obj.get("spanId")?
            .ok_or_else(|| enc_err("missing spanId"))?,
    )?;
    let parent_span_id = match obj.get("parentSpanId")? {
        Some(JsonValue::Null) | None => None,
        Some(value) => {
            let text = value
                .as_str()
                .ok_or_else(|| enc_err("invalid parentSpanId"))?;
            Some(parse_hex_id::<8>(text, "invalid parentSpanId")?)
        }
    };
    let trace_flags = parse_trace_flags(
        obj.get("traceFlags")?
            .ok_or_else(|| enc_err("missing traceFlags"))?,
    )?;
    let trace_state = match obj.get("tracestate")? {
        Some(JsonValue::Null) | None => None,
        Some(value) => sanitize_tracestate(Some(
            value
                .as_str()
                .ok_or_else(|| enc_err("invalid tracestate"))?,
        )),
    };
    let status = match obj.get("status")? {
        Some(JsonValue::Null) | None => None,
        Some(value) => parse_status(value, scrubber)?,
    };
    let mut ctx = ValueCtx { scrubber, nodes: 0 };
    let (attributes, dropped_attributes) = match obj.get("attributes")? {
        Some(value) => parse_attributes(&mut ctx, value)?,
        None => (Vec::new(), 0),
    };
    let (events, events_dropped_attrs) = match obj.get("events")? {
        Some(value) => parse_events(&mut ctx, value)?,
        None => (Vec::new(), 0),
    };
    let start_ms = obj
        .get("startMs")?
        .ok_or_else(|| enc_err("missing startMs"))?;
    let start_time = parse_timestamp_millis(start_ms)?;
    let end_ms = obj.get("endMs")?.ok_or_else(|| enc_err("missing endMs"))?;
    let end_time = parse_timestamp_millis(end_ms)?;
    if end_time < start_time {
        return Err(enc_err("inverted span interval"));
    }
    if let Some(duration) = obj.get("durationMs")? {
        let _ = parse_u64_token(duration, "invalid durationMs")?;
    }
    let scope = parse_span_scope(obj.get("scope")?, scrubber)?;
    obj.finish()?;
    let _ = events_dropped_attrs;
    Ok(EndedSpan {
        trace_id,
        span_id,
        trace_state,
        parent_span_id,
        name: scrubber.scrub(&name_raw),
        kind,
        start_time,
        end_time,
        attributes,
        dropped_attributes_count: dropped_attributes,
        events,
        dropped_events_count: 0,
        links: Vec::new(),
        dropped_links_count: 0,
        status,
        flags: trace_flags,
        scope,
    })
}

/// Normalizes one log ingress record. `silent` returns `Ok(None)` and never
/// exports.
pub(crate) fn normalize_log_record(
    text: &str,
    scrubber: &Scrubber,
    observed_time: UnixNanos,
) -> Result<Option<(String, Log)>, OtelError> {
    let root = parse_ingress_json(text)?;
    let mut obj = ObjReader::new(&root, "log record must be an object")?;
    let timestamp_ms = obj
        .get("timestampMs")?
        .ok_or_else(|| enc_err("missing timestampMs"))?;
    let time = parse_timestamp_millis(timestamp_ms)?;
    let level = expect_field_string(
        obj.get("level")?
            .ok_or_else(|| enc_err("missing log level"))?,
        "invalid log level",
    )?;
    let Some(severity) = Severity::parse_level(&level) else {
        if level.eq_ignore_ascii_case("silent") {
            // Consume all other structural keys so malformed records still fail.
            let _ = obj.get("target")?;
            let _ = obj.get("logger")?;
            let _ = obj.get("message")?;
            let _ = obj.get("fields")?;
            let _ = obj.get("trace_id")?;
            let _ = obj.get("span_id")?;
            let _ = obj.get("trace_flags")?;
            obj.finish()?;
            return Ok(None);
        }
        return Err(enc_err("invalid log level"));
    };
    let target = match obj.get("target")? {
        Some(value) => expect_field_string(value, "invalid log target")?,
        None => String::new(),
    };
    let logger = match obj.get("logger")? {
        Some(value) => expect_field_string(value, "invalid log logger")?,
        None => String::new(),
    };
    let message = match obj.get("message")? {
        Some(value) => expect_field_string(value, "invalid log message")?,
        None => String::new(),
    };
    if target.len() > MAX_ATTR_STRING_BYTES || logger.len() > MAX_ATTR_STRING_BYTES {
        return Err(enc_err("log target or logger too long"));
    }
    if message.len() > MAX_LOG_BODY_BYTES {
        return Err(enc_err("log body too long"));
    }
    let mut ctx = ValueCtx { scrubber, nodes: 0 };
    let (mut attributes, mut dropped_attributes) = match obj.get("fields")? {
        Some(value) => parse_attributes(&mut ctx, value)?,
        None => (Vec::new(), 0),
    };
    let scope_name = if logger.trim().is_empty() {
        "vael:log".to_owned()
    } else {
        logger.clone()
    };
    if !target.is_empty() && target != scope_name {
        let target_value = Value::String(scrubber.scrub(&target));
        if let Some(existing) = attributes.iter_mut().find(|p| p.key == "vael.target") {
            existing.value = target_value;
        } else {
            if attributes.len() >= MAX_ATTRIBUTES {
                dropped_attributes = dropped_attributes.saturating_add(1);
                attributes.pop();
            }
            attributes.push(KeyValue {
                key: "vael.target".to_owned(),
                value: target_value,
            });
        }
        attributes.sort_by(|a, b| a.key.as_bytes().cmp(b.key.as_bytes()));
    }
    let trace_id_value = obj.get("trace_id")?;
    let span_id_value = obj.get("span_id")?;
    let (trace_id, span_id) = match (trace_id_value, span_id_value) {
        (None, None) | (None, Some(JsonValue::Null)) | (Some(JsonValue::Null), None) => {
            (None, None)
        }
        (Some(t), Some(s)) if !matches!(t, JsonValue::Null) && !matches!(s, JsonValue::Null) => {
            let trace_text = t.as_str().ok_or_else(|| enc_err("invalid log trace_id"))?;
            let span_text = s.as_str().ok_or_else(|| enc_err("invalid log span_id"))?;
            (
                Some(parse_hex_id::<16>(trace_text, "invalid log trace_id")?),
                Some(parse_hex_id::<8>(span_text, "invalid log span_id")?),
            )
        }
        _ => return Err(enc_err("log trace_id and span_id must be paired")),
    };
    let trace_flags = match obj.get("trace_flags")? {
        Some(JsonValue::Null) | None => 0,
        Some(value) => parse_trace_flags_low_byte(value)?,
    };
    let flags = if trace_id.is_some() { trace_flags } else { 0 };
    obj.finish()?;
    let scrubbed_message = scrubber.scrub(&message);
    if scrubbed_message.len() > MAX_LOG_BODY_BYTES {
        return Err(enc_err("log body too long"));
    }
    Ok(Some((
        scope_name,
        Log {
            time,
            observed_time,
            severity_number: severity.number(),
            severity_text: severity.text().to_owned(),
            body: Value::String(scrubbed_message),
            attributes,
            dropped_attributes_count: dropped_attributes,
            flags,
            trace_id,
            span_id,
        },
    )))
}

/// Returns the current wall clock as checked Unix epoch nanoseconds for the
/// log observation timestamp.
pub(crate) fn system_time_nanos() -> Result<UnixNanos, OtelError> {
    let duration = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| enc_err("system clock before epoch"))?;
    let nanos =
        u64::try_from(duration.as_nanos()).map_err(|_| enc_err("system clock out of range"))?;
    Ok(UnixNanos(nanos))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scrubber() -> Scrubber {
        Scrubber::from_header_values(
            ["Bearer synthetic-secret".to_string()]
                .iter()
                .map(String::as_str),
        )
    }

    #[test]
    fn span_validation_rejects_zero_ids_inverted_times_and_overflow() {
        let good = r#"{"name":"s","kind":"client","traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"1112131415161718","traceFlags":1,"status":{"code":"unset"},"attributes":{},"events":[],"startMs":1000,"endMs":2000}"#;
        let span = normalize_span_record(good, &scrubber()).unwrap();
        assert_eq!(span.kind, SpanKind::Client);
        assert_eq!(span.status, None);
        assert_eq!(span.start_time, UnixNanos(1_000_000_000));
        assert_eq!(span.end_time, UnixNanos(2_000_000_000));

        for bad in [
            r#"{"name":"s","traceId":"00000000000000000000000000000000","spanId":"1112131415161718","traceFlags":1,"startMs":1000,"endMs":2000}"#,
            r#"{"name":"s","traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"0000000000000000","traceFlags":1,"startMs":1000,"endMs":2000}"#,
            r#"{"name":"s","traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"1112131415161718","traceFlags":1,"startMs":2000,"endMs":1000}"#,
            r#"{"name":"s","traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"1112131415161718","traceFlags":1,"startMs":99999999999999999999,"endMs":2000}"#,
            r#"{"name":"s","traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"1112131415161718","traceFlags":1,"startMs":1000,"endMs":2000,"extra":1}"#,
        ] {
            assert!(normalize_span_record(bad, &scrubber()).is_err(), "{bad}");
        }
    }

    #[test]
    fn span_scrubs_secrets_urls_sensitive_keys_and_omits_invalid_tracestate() {
        let record = r#"{
            "name":"op secret synthetic-secret https://u:p@h/p?token=q",
            "traceId":"0102030405060708090a0b0c0d0e0f10",
            "spanId":"1112131415161718",
            "traceFlags":255,
            "tracestate":"bad=value=value",
            "status":{"code":"error","message":"synthetic-secret"},
            "attributes":{
                "password":"raw-secret",
                "note":"Bearer synthetic-secret https://u:p@h/p?token=q",
                "deep":{"a":{"b":{"c":{"d":{"e":1}}}}}
            },
            "events":[{"name":"ev","timestampMs":1000,"attributes":{"api_key":"x"}}],
            "startMs":1000,
            "endMs":1000
        }"#;
        let span = normalize_span_record(record, &scrubber()).unwrap();
        assert!(span.trace_state.is_none());
        assert_eq!(span.flags, 255);
        assert_eq!(
            span.status.as_ref().unwrap().message.as_deref(),
            Some("[REDACTED]")
        );
        let password = span
            .attributes
            .iter()
            .find(|a| a.key == "password")
            .unwrap();
        assert_eq!(password.value, Value::String("[REDACTED]".to_owned()));
        let note = span.attributes.iter().find(|a| a.key == "note").unwrap();
        assert_eq!(
            note.value,
            Value::String("[REDACTED] https://[REDACTED]@h/p?token=[REDACTED]".to_owned())
        );
        let event = &span.events[0];
        let api_key = event
            .attributes
            .iter()
            .find(|a| a.key == "api_key")
            .unwrap();
        assert_eq!(api_key.value, Value::String("[REDACTED]".to_owned()));
        assert!(!format!("{span:?}").contains("synthetic-secret"));
    }

    #[test]
    fn span_scope_defaults_and_custom_tracer_identity() {
        let scoped = r#"{
            "name":"ops1",
            "traceId":"0102030405060708090a0b0c0d0e0f10",
            "spanId":"1112131415161718",
            "traceFlags":1,
            "scope":{"name":"checkout.tracer","version":"2.4.1"},
            "startMs":1000,
            "endMs":1000
        }"#;
        let span = normalize_span_record(scoped, &scrubber()).unwrap();
        assert_eq!(span.scope.name, "checkout.tracer");
        assert_eq!(span.scope.version.as_deref(), Some("2.4.1"));

        let unscoped = r#"{
            "name":"plain",
            "traceId":"0102030405060708090a0b0c0d0e0f10",
            "spanId":"1112131415161718",
            "traceFlags":1,
            "startMs":1000,
            "endMs":1000
        }"#;
        let span = normalize_span_record(unscoped, &scrubber()).unwrap();
        assert_eq!(span.scope.name, "vael:trace");
        assert_eq!(span.scope.version, None);
    }

    #[test]
    fn private_bigint_and_bytes_tags_and_depth_limit() {
        let record = r#"{
            "name":"tags",
            "traceId":"0102030405060708090a0b0c0d0e0f10",
            "spanId":"1112131415161718",
            "traceFlags":1,
            "attributes":{
                "big":{"$vaelOtelType":"bigint","value":"9007199254740993"},
                "bytes":{"$vaelOtelType":"bytes","value":"AAEC/w=="},
                "deep":{"a":{"b":{"c":[{"d":1}]}}}
            },
            "events":[],
            "startMs":1,
            "endMs":1
        }"#;
        let span = normalize_span_record(record, &scrubber()).unwrap();
        let big = span.attributes.iter().find(|a| a.key == "big").unwrap();
        assert_eq!(big.value, Value::Int(9_007_199_254_740_993));
        let huge = r#"{
            "name":"huge",
            "traceId":"0102030405060708090a0b0c0d0e0f10",
            "spanId":"1112131415161718",
            "traceFlags":1,
            "attributes":{"huge":{"$vaelOtelType":"bigint","value":"18446744073709551616"}},
            "events":[],
            "startMs":1,
            "endMs":1
        }"#;
        let huge_span = normalize_span_record(huge, &scrubber()).unwrap();
        let huge_attr = huge_span
            .attributes
            .iter()
            .find(|a| a.key == "huge")
            .unwrap();
        assert_eq!(
            huge_attr.value,
            Value::String("18446744073709551616".to_owned())
        );
        let bytes = span.attributes.iter().find(|a| a.key == "bytes").unwrap();
        assert_eq!(bytes.value, Value::Bytes(vec![0, 1, 2, 255]));

        let too_deep = r#"{
            "name":"deep",
            "traceId":"0102030405060708090a0b0c0d0e0f10",
            "spanId":"1112131415161718",
            "traceFlags":1,
            "attributes":{"a":{"b":{"c":{"d":{"e":{"f":{"g":1}}}}}}},
            "events":[],
            "startMs":1,
            "endMs":1
        }"#;
        assert!(normalize_span_record(too_deep, &scrubber()).is_err());
    }

    #[test]
    fn log_severity_silent_target_redaction_and_correlation_pair() {
        let observed = UnixNanos(1_700_000_000_999_000_000);
        let good = r#"{
            "timestampMs":1700000000123,
            "level":"warn",
            "target":"other.module",
            "logger":"checkout.cart",
            "message":"failed synthetic-secret https://u:p@h/p?token=q",
            "fields":{"vael.target":"collision","password":"raw","note":"x"},
            "trace_id":"0102030405060708090a0b0c0d0e0f10",
            "span_id":"1112131415161718",
            "trace_flags":257
        }"#;
        let (scope, log) = normalize_log_record(good, &scrubber(), observed)
            .unwrap()
            .unwrap();
        assert_eq!(scope, "checkout.cart");
        assert_eq!(log.severity_number, 13);
        assert_eq!(log.severity_text, "WARN");
        assert_eq!(log.flags, 1);
        assert_eq!(log.observed_time, observed);
        assert_eq!(
            log.body,
            Value::String("failed [REDACTED] https://[REDACTED]@h/p?token=[REDACTED]".to_owned())
        );
        let target = log
            .attributes
            .iter()
            .find(|a| a.key == "vael.target")
            .unwrap();
        assert_eq!(target.value, Value::String("other.module".to_owned()));
        let password = log.attributes.iter().find(|a| a.key == "password").unwrap();
        assert_eq!(password.value, Value::String("[REDACTED]".to_owned()));

        let silent = r#"{"timestampMs":1,"level":"silent","message":"","fields":{}}"#;
        assert!(
            normalize_log_record(silent, &scrubber(), observed)
                .unwrap()
                .is_none()
        );

        let unpaired = r#"{"timestampMs":1,"level":"info","message":"x","fields":{},"trace_id":"0102030405060708090a0b0c0d0e0f10"}"#;
        assert!(normalize_log_record(unpaired, &scrubber(), observed).is_err());

        let bad_flags = r#"{"timestampMs":1,"level":"info","message":"x","fields":{},"trace_id":"0102030405060708090a0b0c0d0e0f10","span_id":"1112131415161718","trace_flags":"bad"}"#;
        assert!(normalize_log_record(bad_flags, &scrubber(), observed).is_err());
        let wide_flags = r#"{"timestampMs":1,"level":"info","message":"x","fields":{},"trace_id":"0102030405060708090a0b0c0d0e0f10","span_id":"1112131415161718","trace_flags":257}"#;
        let (_, log) = normalize_log_record(wide_flags, &scrubber(), observed)
            .unwrap()
            .unwrap();
        assert_eq!(log.flags, 1);
    }

    #[test]
    fn kvlist_envelope_cannot_impersonate_private_type_tags() {
        let record = r#"{
            "name":"collision",
            "traceId":"0102030405060708090a0b0c0d0e0f10",
            "spanId":"1112131415161718",
            "traceFlags":1,
            "attributes":{
                "colliding":{"$vaelOtelType":"kvlist","value":[["$vaelOtelType","bigint"],["value","123"]]},
                "bytesLike":{"$vaelOtelType":"kvlist","value":[["$vaelOtelType","bytes"],["value","AAEC/w=="]]},
                "unknownTag":{"$vaelOtelType":"kvlist","value":[["$vaelOtelType","weird"],["value","x"]]},
                "minInt":-9223372036854775808
            },
            "events":[],
            "startMs":1,
            "endMs":1
        }"#;
        let span = normalize_span_record(record, &scrubber()).unwrap();
        let colliding = span
            .attributes
            .iter()
            .find(|a| a.key == "colliding")
            .unwrap();
        match &colliding.value {
            Value::KvList(pairs) => {
                assert_eq!(pairs.len(), 2);
                assert_eq!(pairs[0].key, "$vaelOtelType");
                assert_eq!(pairs[0].value, Value::String("bigint".to_owned()));
                assert_eq!(pairs[1].key, "value");
                assert_eq!(pairs[1].value, Value::String("123".to_owned()));
            }
            other => panic!("colliding attribute changed type: {other:?}"),
        }
        let bytes_like = span
            .attributes
            .iter()
            .find(|a| a.key == "bytesLike")
            .unwrap();
        assert!(matches!(bytes_like.value, Value::KvList(_)));
        let unknown = span
            .attributes
            .iter()
            .find(|a| a.key == "unknownTag")
            .unwrap();
        assert!(matches!(unknown.value, Value::KvList(_)));
        let min_int = span.attributes.iter().find(|a| a.key == "minInt").unwrap();
        assert!(matches!(min_int.value, Value::Double(v) if v.is_finite()));
    }

    #[test]
    fn scrubber_is_single_pass_bounded_and_does_not_rescan_markers() {
        let scrubber = Scrubber::from_header_values(std::iter::once("["));
        assert_eq!(scrubber.scrub("["), "[REDACTED]");
        let big = "ab".repeat(200_000);
        let scrubber = Scrubber::from_header_values(std::iter::once("ab"));
        let out = scrubber.scrub(&big);
        assert!(out.len() <= 256 * 1024);
        assert!(!out.is_empty());
    }

    #[test]
    fn scrubber_handles_overlapping_patterns_and_repeated_matches() {
        let scrubber = Scrubber::from_header_values(["token=SECRET_ONE", "SECRET_TWO"].into_iter());
        let text = "pre token=SECRET_ONE mid SECRET_TWO post token=SECRET_ONE end";
        let out = scrubber.scrub(text);
        assert_eq!(out, "pre [REDACTED] mid [REDACTED] post [REDACTED] end");
        assert!(!out.contains("SECRET_"));
        let repeated = "aa ".repeat(20_000);
        let scrubber = Scrubber::from_header_values(["aa", "a", "zz"].into_iter());
        let out = scrubber.scrub(&repeated);
        assert!(out.len() <= 256 * 1024);
        assert!(!out.contains("aa"));
    }
}
