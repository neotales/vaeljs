//! Strict OTLP option/environment resolution and endpoint policy.
//!
//! Configuration is read once per exporter creation through an allowlisted
//! lookup. Invalid syntax fails with `VAEL_OTEL_CONFIG`; security policy
//! rejections fail with `VAEL_OTEL_POLICY`. Resolved endpoints and headers
//! are never exposed in `Debug`, diagnostics, or the `Prepared` snapshot.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

use url::Url;
use zeroize::Zeroizing;

use super::error::{OtelError, config_error, policy_error};
use super::model::{KeyValue, Scrubber, Signal, Value, is_sensitive_key, scrub_url_text};
use super::wire::response::{JsonValue, parse_json_value};

const CONFIG_INGRESS_LIMIT: usize = 64 * 1024;
const ENDPOINT_LIMIT: usize = 2048;
const MAX_HEADERS: usize = 32;
const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_HEADER_NAME: usize = 128;
const MAX_HEADER_VALUE: usize = 4096;
const MAX_RESOURCE_KEYS: usize = 64;
const MAX_RESOURCE_KEY: usize = 256;
const MAX_RESOURCE_VALUE: usize = 4096;
const MAX_RESOURCE_TOTAL: usize = 16 * 1024;
const MAX_SERVICE_NAME: usize = 256;

/// OTLP wire protocol selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Protocol {
    /// `http/protobuf` (default).
    Protobuf,
    /// `http/json` deviations from proto3 JSON.
    Json,
}

impl Protocol {
    /// Returns the normalized config value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Protobuf => "http/protobuf",
            Self::Json => "http/json",
        }
    }

    /// Returns the request `Content-Type` / `Accept` media type.
    #[must_use]
    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Protobuf => "application/x-protobuf",
            Self::Json => "application/json",
        }
    }

    fn parse(text: &str) -> Result<Self, OtelError> {
        match text {
            "http/protobuf" => Ok(Self::Protobuf),
            "http/json" => Ok(Self::Json),
            _ => Err(config_error("unsupported OTLP protocol")),
        }
    }
}

/// OTLP request compression selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Compression {
    /// gzip member (`Content-Encoding: gzip`, default).
    Gzip,
    /// No compression (omit `Content-Encoding`).
    None,
}

impl Compression {
    /// Returns the normalized config value.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Gzip => "gzip",
            Self::None => "none",
        }
    }

    fn parse(text: &str) -> Result<Self, OtelError> {
        match text {
            "gzip" => Ok(Self::Gzip),
            "none" => Ok(Self::None),
            _ => Err(config_error("unsupported OTLP compression")),
        }
    }
}

/// Trace sampler selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sampler {
    /// Inherit parent sampled bit, otherwise always sample (default).
    ParentBasedAlwaysOn,
    /// Inherit parent sampled bit, otherwise never sample.
    ParentBasedAlwaysOff,
    /// Inherit parent sampled bit, otherwise deterministic ratio.
    ParentBasedTraceIdRatio,
    /// Always sample roots.
    AlwaysOn,
    /// Never sample roots.
    AlwaysOff,
    /// Deterministic ratio on every span.
    TraceIdRatio,
}

impl Sampler {
    /// Returns the normalized config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ParentBasedAlwaysOn => "parentbased_always_on",
            Self::ParentBasedAlwaysOff => "parentbased_always_off",
            Self::ParentBasedTraceIdRatio => "parentbased_traceidratio",
            Self::AlwaysOn => "always_on",
            Self::AlwaysOff => "always_off",
            Self::TraceIdRatio => "traceidratio",
        }
    }

    /// Whether this sampler uses the ratio argument.
    #[must_use]
    pub const fn is_ratio(self) -> bool {
        matches!(self, Self::ParentBasedTraceIdRatio | Self::TraceIdRatio)
    }

    fn parse(text: &str) -> Result<Self, OtelError> {
        match text {
            "parentbased_always_on" => Ok(Self::ParentBasedAlwaysOn),
            "parentbased_always_off" => Ok(Self::ParentBasedAlwaysOff),
            "parentbased_traceidratio" => Ok(Self::ParentBasedTraceIdRatio),
            "always_on" => Ok(Self::AlwaysOn),
            "always_off" => Ok(Self::AlwaysOff),
            "traceidratio" => Ok(Self::TraceIdRatio),
            _ => Err(config_error("unsupported OTLP trace sampler")),
        }
    }
}

/// Host log level applied by the OTLP log provider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LogLevel {
    /// Trace.
    Trace,
    /// Debug.
    Debug,
    /// Info (default).
    Info,
    /// Warn.
    Warn,
    /// Error.
    Error,
    /// Silent (never exports).
    Silent,
}

impl LogLevel {
    /// Returns the lowercase config name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Silent => "silent",
        }
    }

    fn parse_explicit(text: &str) -> Result<Self, OtelError> {
        match text {
            "trace" => Ok(Self::Trace),
            "debug" => Ok(Self::Debug),
            "info" => Ok(Self::Info),
            "warn" => Ok(Self::Warn),
            "error" => Ok(Self::Error),
            "silent" => Ok(Self::Silent),
            _ => Err(config_error("invalid OTLP log level")),
        }
    }

    fn parse_env(text: &str) -> Result<Self, OtelError> {
        Self::parse_explicit(&text.to_ascii_lowercase())
    }
}

/// Validated queue and batching limits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Combined queued item limit (1..=8192, default 2048).
    pub max_queue_size: usize,
    /// Maximum items per request (1..=min(1024, queue), default min(512, queue)).
    pub max_batch_size: usize,
    /// Batch scheduling delay in milliseconds (1..=600000, default 5000).
    pub schedule_delay_ms: u32,
    /// Metric collection interval milliseconds (100..=3600000, default 60000).
    pub metric_interval_ms: u32,
    /// Metric collection timeout milliseconds (1..=600000, default 30000).
    pub metric_timeout_ms: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_queue_size: 2048,
            max_batch_size: 512,
            schedule_delay_ms: 5000,
            metric_interval_ms: 60_000,
            metric_timeout_ms: 30_000,
        }
    }
}

#[derive(Clone)]
enum ResourceValue {
    String(String),
    Bool(bool),
    Int(i64),
    Double(f64),
}

/// Strictly parsed programmatic options. No `Debug` implementation is
/// provided because header values and raw endpoints may be sensitive.
#[derive(Clone, Default)]
pub struct Options {
    disabled: Option<bool>,
    endpoint: Option<Zeroizing<String>>,
    endpoints: [Option<Zeroizing<String>>; 3],
    protocol: Option<Protocol>,
    compression: Option<Compression>,
    timeout_ms: Option<u32>,
    headers: Option<Vec<(Zeroizing<String>, Zeroizing<String>)>>,
    allow_loopback: Option<bool>,
    allow_insecure_loopback: Option<bool>,
    service_name: Option<String>,
    resource_attributes: Option<Vec<(String, ResourceValue)>>,
    sampler: Option<Sampler>,
    sampler_arg: Option<f64>,
    log_level: Option<LogLevel>,
    max_queue_size: Option<u32>,
    max_batch_size: Option<u32>,
    schedule_delay_ms: Option<u32>,
    metric_interval_ms: Option<u32>,
    metric_timeout_ms: Option<u32>,
}

impl Options {
    /// Parses a bounded strict JSON object into validated options.
    ///
    /// Unknown keys, duplicate keys, `null`, wrong types, non-integral
    /// millisecond/count values and explicit empty scalars fail with
    /// `VAEL_OTEL_CONFIG`.
    ///
    /// # Errors
    ///
    /// Returns `VAEL_OTEL_CONFIG` for any syntax or validation failure.
    pub fn parse_json(input: &str) -> Result<Self, OtelError> {
        if input.len() > CONFIG_INGRESS_LIMIT {
            return Err(config_error("options exceed ingress limit"));
        }
        let root = parse_json_value(input.as_bytes(), 16)
            .map_err(|()| config_error("options must be strict JSON"))?;
        let pairs = root
            .as_object()
            .ok_or_else(|| config_error("options must be a JSON object"))?;
        let mut options = Self::default();
        let mut seen = Vec::<&str>::new();
        for (key, value) in pairs {
            if seen.contains(&key.as_str()) {
                return Err(config_error("duplicate option key"));
            }
            seen.push(key.as_str());
            match key.as_str() {
                "disabled" => options.disabled = Some(expect_bool(value)?),
                "endpoint" => {
                    options.endpoint = Some(Zeroizing::new(expect_nonempty_string(
                        value,
                        ENDPOINT_LIMIT,
                    )?))
                }
                "endpoints" => {
                    let obj = value
                        .as_object()
                        .ok_or_else(|| config_error("endpoints must be an object"))?;
                    let mut keys = Vec::<&str>::new();
                    for (k, v) in obj {
                        if keys.contains(&k.as_str()) {
                            return Err(config_error("duplicate endpoint key"));
                        }
                        keys.push(k.as_str());
                        let Some(signal) = Signal::parse(k) else {
                            return Err(config_error("unknown endpoint signal"));
                        };
                        options.endpoints[signal.index()] =
                            Some(Zeroizing::new(expect_nonempty_string(v, ENDPOINT_LIMIT)?));
                    }
                }
                "protocol" => {
                    options.protocol = Some(Protocol::parse(&expect_nonempty_string(value, 64)?)?)
                }
                "compression" => {
                    options.compression =
                        Some(Compression::parse(&expect_nonempty_string(value, 64)?)?)
                }
                "timeoutMs" => options.timeout_ms = Some(expect_u32(value)?),
                "headers" => {
                    let obj = value
                        .as_object()
                        .ok_or_else(|| config_error("headers must be an object"))?;
                    let mut headers = Vec::new();
                    let mut seen_headers = Vec::<String>::new();
                    for (k, v) in obj {
                        if seen_headers.iter().any(|x| x == k) {
                            return Err(config_error("duplicate header key"));
                        }
                        seen_headers.push(k.clone());
                        let s = expect_string(v)?;
                        if k.is_empty() || s.is_empty() {
                            return Err(config_error("invalid empty header scalar"));
                        }
                        headers.push((Zeroizing::new(k.clone()), Zeroizing::new(s)));
                    }
                    options.headers = Some(headers);
                }
                "allowLoopback" => options.allow_loopback = Some(expect_bool(value)?),
                "allowInsecureLoopback" => {
                    options.allow_insecure_loopback = Some(expect_bool(value)?)
                }
                "serviceName" => {
                    let s = expect_nonempty_string(value, MAX_SERVICE_NAME)?;
                    if s.trim().is_empty() {
                        return Err(config_error("serviceName must not be blank"));
                    }
                    options.service_name = Some(s);
                }
                "resourceAttributes" => {
                    let obj = value
                        .as_object()
                        .ok_or_else(|| config_error("resourceAttributes must be an object"))?;
                    let mut attrs = Vec::new();
                    let mut keys = Vec::<String>::new();
                    for (k, v) in obj {
                        if keys.iter().any(|x| x == k) {
                            return Err(config_error("duplicate resource attribute key"));
                        }
                        keys.push(k.clone());
                        if k.is_empty() || k.len() > MAX_RESOURCE_KEY || k.ends_with('.') {
                            return Err(config_error("invalid resource attribute key"));
                        }
                        let rv = parse_resource_value(v)?;
                        attrs.push((k.clone(), rv));
                    }
                    options.resource_attributes = Some(attrs);
                }
                "sampler" => {
                    options.sampler = Some(Sampler::parse(&expect_nonempty_string(value, 64)?)?)
                }
                "samplerArg" => {
                    let raw = value
                        .number_raw()
                        .ok_or_else(|| config_error("samplerArg must be a number"))?;
                    let parsed = raw
                        .parse::<f64>()
                        .map_err(|_| config_error("invalid samplerArg"))?;
                    if !parsed.is_finite() {
                        return Err(config_error("samplerArg must be finite"));
                    }
                    options.sampler_arg = Some(parsed);
                }
                "logLevel" => {
                    options.log_level = Some(LogLevel::parse_explicit(&expect_nonempty_string(
                        value, 32,
                    )?)?)
                }
                "maxQueueSize" => options.max_queue_size = Some(expect_u32(value)?),
                "maxBatchSize" => options.max_batch_size = Some(expect_u32(value)?),
                "scheduleDelayMs" => options.schedule_delay_ms = Some(expect_u32(value)?),
                "metricIntervalMs" => options.metric_interval_ms = Some(expect_u32(value)?),
                "metricTimeoutMs" => options.metric_timeout_ms = Some(expect_u32(value)?),
                _ => return Err(config_error("unknown OTLP option")),
            }
        }
        Ok(options)
    }
}

fn expect_bool(value: &JsonValue) -> Result<bool, OtelError> {
    value
        .as_bool()
        .ok_or_else(|| config_error("expected boolean option"))
}

fn expect_string(value: &JsonValue) -> Result<String, OtelError> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| config_error("expected string option"))
}

fn expect_nonempty_string(value: &JsonValue, max_len: usize) -> Result<String, OtelError> {
    let s = expect_string(value)?;
    if s.is_empty() || s.len() > max_len {
        return Err(config_error("invalid string option length"));
    }
    Ok(s)
}

fn expect_u32(value: &JsonValue) -> Result<u32, OtelError> {
    let raw = value
        .number_raw()
        .ok_or_else(|| config_error("expected integer option"))?;
    if raw.starts_with('-') || raw.contains('.') || raw.contains('e') || raw.contains('E') {
        return Err(config_error("expected nonnegative integer option"));
    }
    let parsed = raw
        .parse::<u64>()
        .map_err(|_| config_error("integer option overflow"))?;
    u32::try_from(parsed).map_err(|_| config_error("integer option overflow"))
}

fn parse_resource_value(value: &JsonValue) -> Result<ResourceValue, OtelError> {
    match value {
        JsonValue::String(s) => Ok(ResourceValue::String(s.clone())),
        JsonValue::Bool(b) => Ok(ResourceValue::Bool(*b)),
        JsonValue::Number(raw) => {
            if raw.contains('.') || raw.contains('e') || raw.contains('E') {
                let parsed = raw
                    .parse::<f64>()
                    .map_err(|_| config_error("invalid resource number"))?;
                if !parsed.is_finite() {
                    return Err(config_error("resource number must be finite"));
                }
                Ok(ResourceValue::Double(parsed))
            } else {
                let parsed = raw
                    .parse::<i64>()
                    .map_err(|_| config_error("resource integer overflow"))?;
                if parsed.unsigned_abs() > 9_007_199_254_740_991 {
                    let f = raw
                        .parse::<f64>()
                        .map_err(|_| config_error("invalid resource number"))?;
                    if !f.is_finite() {
                        return Err(config_error("resource number must be finite"));
                    }
                    Ok(ResourceValue::Double(f))
                } else {
                    Ok(ResourceValue::Int(parsed))
                }
            }
        }
        _ => Err(config_error("invalid resource attribute value")),
    }
}

/// Allowlisted OTLP environment variable names.
const ENV_KEYS: &[&str] = &[
    "OTEL_SDK_DISABLED",
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
    "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
    "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
    "OTEL_EXPORTER_OTLP_PROTOCOL",
    "OTEL_EXPORTER_OTLP_COMPRESSION",
    "OTEL_EXPORTER_OTLP_TIMEOUT",
    "OTEL_EXPORTER_OTLP_HEADERS",
    "OTEL_SERVICE_NAME",
    "OTEL_RESOURCE_ATTRIBUTES",
    "OTEL_TRACES_SAMPLER",
    "OTEL_TRACES_SAMPLER_ARG",
    "VAEL_OTEL_LOG_LEVEL",
    "OTEL_BSP_MAX_QUEUE_SIZE",
    "OTEL_BSP_MAX_EXPORT_BATCH_SIZE",
    "OTEL_BSP_SCHEDULE_DELAY",
    "OTEL_METRIC_EXPORT_INTERVAL",
    "OTEL_METRIC_EXPORT_TIMEOUT",
];

struct EnvReader<'a, F: FnMut(&str) -> Option<String>> {
    lookup: F,
    cache: Vec<(String, Option<Zeroizing<String>>)>,
    _marker: std::marker::PhantomData<&'a ()>,
}

impl<F: FnMut(&str) -> Option<String>> EnvReader<'_, F> {
    fn new(lookup: F) -> Self {
        Self {
            lookup,
            cache: Vec::new(),
            _marker: std::marker::PhantomData,
        }
    }

    fn get(&mut self, key: &str) -> Option<Zeroizing<String>> {
        if !ENV_KEYS.contains(&key) {
            return None;
        }
        if let Some((_, value)) = self.cache.iter().find(|(k, _)| k == key) {
            return value.clone();
        }
        let value = (self.lookup)(key).and_then(|raw| {
            let raw = Zeroizing::new(raw);
            let trimmed = raw.trim_matches(|c: char| c.is_ascii_whitespace());
            if trimmed.is_empty() {
                None
            } else {
                Some(Zeroizing::new(trimmed.to_owned()))
            }
        });
        self.cache.push((key.to_owned(), value.clone()));
        value
    }
}

/// Header pair with zeroizing allocations and no `Debug`.
#[derive(Clone)]
pub(crate) struct HeaderPair {
    pub(crate) name: Zeroizing<String>,
    pub(crate) value: Zeroizing<String>,
}

/// Resolved endpoint with inseparable normal form and policy classification.
#[derive(Clone)]
pub(crate) struct Endpoint {
    pub(crate) url: Url,
    pub(crate) origin: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) scheme_http: bool,
    pub(crate) loopback: bool,
    pub(crate) literal_ips: Option<Vec<IpAddr>>,
}

/// Per-signal resolved endpoint, headers, protocol, compression and timeout.
#[derive(Clone)]
pub(crate) struct SignalConfig {
    pub(crate) endpoint: Endpoint,
    pub(crate) headers: Arc<Vec<HeaderPair>>,
    pub(crate) protocol: Protocol,
    pub(crate) compression: Compression,
    pub(crate) timeout_ms: u32,
}

/// Fully resolved native configuration (never returned to JS).
#[derive(Clone)]
pub(crate) struct ResolvedConfig {
    pub(crate) signals: [SignalConfig; 3],
    pub(crate) resource: Vec<KeyValue>,
    pub(crate) sampler: Sampler,
    pub(crate) sampler_threshold: Option<u64>,
    pub(crate) log_level: LogLevel,
    pub(crate) limits: Limits,
}

/// Safe controls returned for a disabled preparation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DisabledControls {
    pub(crate) log_level: LogLevel,
    pub(crate) limits: Limits,
    pub(crate) sampler: Sampler,
    pub(crate) sampler_threshold: Option<u64>,
}

pub(crate) enum ResolveOutcome {
    Disabled(DisabledControls),
    Enabled(Box<ResolvedConfig>),
}

/// Resolves options plus allowlisted environment into either a disabled
/// inert handle or a fully validated configuration.
pub(crate) fn resolve<F: FnMut(&str) -> Option<String>>(
    options: Options,
    lookup: F,
) -> Result<ResolveOutcome, OtelError> {
    let mut env = EnvReader::new(lookup);

    let allow_loopback = options.allow_loopback.unwrap_or(false);
    let allow_insecure_loopback = options.allow_insecure_loopback.unwrap_or(false);
    if allow_insecure_loopback && !allow_loopback {
        return Err(config_error("allowInsecureLoopback requires allowLoopback"));
    }

    let disabled = match options.disabled {
        Some(value) => value,
        None => match env.get("OTEL_SDK_DISABLED") {
            Some(raw) if raw.eq_ignore_ascii_case("true") => true,
            Some(raw) if raw.eq_ignore_ascii_case("false") => false,
            Some(_) => return Err(config_error("OTEL_SDK_DISABLED must be true or false")),
            None => false,
        },
    };
    if disabled {
        return Ok(ResolveOutcome::Disabled(DisabledControls {
            log_level: options.log_level.unwrap_or(LogLevel::Info),
            limits: Limits::default(),
            sampler: Sampler::ParentBasedAlwaysOn,
            sampler_threshold: None,
        }));
    }

    // Resolve endpoint URLs first: credential routing depends on whether any
    // effective endpoint is programmatic.
    enum RawEndpoint {
        Exact(Zeroizing<String>),
        Base(Zeroizing<String>),
    }
    let explicit_base = options.endpoint.as_ref().map(|s| s.as_str().to_owned());
    let mut env_base_loaded = false;
    let mut env_base: Option<Zeroizing<String>> = None;
    let mut raw_endpoints: [Option<RawEndpoint>; 3] = [None, None, None];
    let mut any_programmatic = false;
    for signal in [Signal::Traces, Signal::Logs, Signal::Metrics] {
        if let Some(raw) = &options.endpoints[signal.index()] {
            raw_endpoints[signal.index()] = Some(RawEndpoint::Exact(raw.clone()));
            any_programmatic = true;
            continue;
        }
        if let Some(base) = &explicit_base {
            raw_endpoints[signal.index()] = Some(RawEndpoint::Base(Zeroizing::new(base.clone())));
            any_programmatic = true;
            continue;
        }
        let env_key = match signal {
            Signal::Traces => "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
            Signal::Logs => "OTEL_EXPORTER_OTLP_LOGS_ENDPOINT",
            Signal::Metrics => "OTEL_EXPORTER_OTLP_METRICS_ENDPOINT",
        };
        if let Some(raw) = env.get(env_key) {
            raw_endpoints[signal.index()] = Some(RawEndpoint::Exact(raw));
            continue;
        }
        if !env_base_loaded {
            env_base = env.get("OTEL_EXPORTER_OTLP_ENDPOINT");
            env_base_loaded = true;
        }
        if let Some(base) = &env_base {
            raw_endpoints[signal.index()] = Some(RawEndpoint::Base(base.clone()));
        }
    }
    let mut endpoints: [Option<Endpoint>; 3] = [None, None, None];
    for signal in [Signal::Traces, Signal::Logs, Signal::Metrics] {
        let Some(raw) = raw_endpoints[signal.index()].take() else {
            return Err(config_error("missing OTLP endpoint"));
        };
        let endpoint = match raw {
            RawEndpoint::Exact(raw) => {
                validate_signal_url(&raw, allow_loopback, allow_insecure_loopback)?
            }
            RawEndpoint::Base(base) => validate_base_url(
                &base,
                allow_loopback,
                allow_insecure_loopback,
            )?
            .join_signal(signal, allow_loopback, allow_insecure_loopback)?,
        };
        endpoints[signal.index()] = Some(endpoint);
    }

    let protocol = match options.protocol {
        Some(p) => p,
        None => match env.get("OTEL_EXPORTER_OTLP_PROTOCOL") {
            Some(raw) => Protocol::parse(&raw)?,
            None => Protocol::Protobuf,
        },
    };
    let compression = match options.compression {
        Some(c) => c,
        None => match env.get("OTEL_EXPORTER_OTLP_COMPRESSION") {
            Some(raw) => Compression::parse(&raw)?,
            None => Compression::Gzip,
        },
    };
    let timeout_ms = match options.timeout_ms {
        Some(v) => validate_range(v, 1, 600_000, "invalid timeoutMs")?,
        None => match env.get("OTEL_EXPORTER_OTLP_TIMEOUT") {
            Some(raw) => validate_range(
                parse_env_u32(&raw, "invalid OTEL_EXPORTER_OTLP_TIMEOUT")?,
                1,
                600_000,
                "invalid OTEL_EXPORTER_OTLP_TIMEOUT",
            )?,
            None => 10_000,
        },
    };

    // Headers: a programmatic endpoint never inherits environment headers.
    let raw_headers: Vec<(Zeroizing<String>, Zeroizing<String>)> = match &options.headers {
        Some(headers) => headers.clone(),
        None if any_programmatic => Vec::new(),
        None => match env.get("OTEL_EXPORTER_OTLP_HEADERS") {
            Some(raw) => parse_pair_list(
                &raw,
                true,
                true,
                MAX_HEADERS,
                MAX_HEADER_BYTES,
                MAX_HEADER_NAME,
                MAX_HEADER_VALUE,
            )?
            .into_iter()
            .map(|(k, v)| (Zeroizing::new(k), Zeroizing::new(v)))
            .collect(),
            None => Vec::new(),
        },
    };
    let headers = validate_headers(raw_headers)?;
    let header_pairs = Arc::new(headers.clone());
    if !headers.is_empty() {
        for signal in [Signal::Traces, Signal::Logs, Signal::Metrics] {
            let endpoint = endpoints[signal.index()]
                .as_ref()
                .ok_or_else(|| config_error("missing OTLP endpoint"))?;
            if endpoint.scheme_http {
                return Err(policy_error(
                    "custom headers are not allowed on cleartext endpoints",
                ));
            }
        }
        let origin = endpoints[0]
            .as_ref()
            .map(|e| e.origin.clone())
            .unwrap_or_default();
        if endpoints.iter().flatten().any(|e| e.origin != origin) {
            return Err(config_error("custom headers cannot span multiple origins"));
        }
    }

    let scrubber = Scrubber::from_header_values(headers.iter().map(|header| header.value.as_str()));
    let resource = resolve_resource(&options, &mut env, &scrubber)?;

    let sampler = match options.sampler {
        Some(s) => s,
        None => match env.get("OTEL_TRACES_SAMPLER") {
            Some(raw) => Sampler::parse(&raw)?,
            None => Sampler::ParentBasedAlwaysOn,
        },
    };
    let sampler_threshold = if sampler.is_ratio() {
        if let Some(arg) = options.sampler_arg {
            validate_ratio(arg, "samplerArg out of range")?;
            Some(ratio_threshold(arg))
        } else {
            let arg = match env.get("OTEL_TRACES_SAMPLER_ARG") {
                Some(raw) => parse_env_ratio(&raw)?,
                None => 1.0,
            };
            Some(ratio_threshold(arg))
        }
    } else {
        if options.sampler_arg.is_some() {
            return Err(config_error("samplerArg is only valid for ratio samplers"));
        }
        None
    };

    let log_level = match options.log_level {
        Some(level) => level,
        None => match env.get("VAEL_OTEL_LOG_LEVEL") {
            Some(raw) => LogLevel::parse_env(&raw)?,
            None => LogLevel::Info,
        },
    };

    let max_queue_size = match options.max_queue_size {
        Some(v) => validate_range(v as usize, 1, 8192, "invalid maxQueueSize")?,
        None => match env.get("OTEL_BSP_MAX_QUEUE_SIZE") {
            Some(raw) => validate_range(
                parse_env_u32(&raw, "invalid OTEL_BSP_MAX_QUEUE_SIZE")? as usize,
                1,
                8192,
                "invalid OTEL_BSP_MAX_QUEUE_SIZE",
            )?,
            None => 2048,
        },
    };
    let max_batch_cap = max_queue_size.min(1024);
    let max_batch_size = match options.max_batch_size {
        Some(v) => validate_range(v as usize, 1, max_batch_cap, "invalid maxBatchSize")?,
        None => match env.get("OTEL_BSP_MAX_EXPORT_BATCH_SIZE") {
            Some(raw) => validate_range(
                parse_env_u32(&raw, "invalid OTEL_BSP_MAX_EXPORT_BATCH_SIZE")? as usize,
                1,
                max_batch_cap,
                "invalid OTEL_BSP_MAX_EXPORT_BATCH_SIZE",
            )?,
            None => max_queue_size.min(512),
        },
    };
    let schedule_delay_ms = match options.schedule_delay_ms {
        Some(v) => validate_range(v, 1, 600_000, "invalid scheduleDelayMs")?,
        None => match env.get("OTEL_BSP_SCHEDULE_DELAY") {
            Some(raw) => validate_range(
                parse_env_u32(&raw, "invalid OTEL_BSP_SCHEDULE_DELAY")?,
                1,
                600_000,
                "invalid OTEL_BSP_SCHEDULE_DELAY",
            )?,
            None => 5000,
        },
    };
    let metric_interval_ms = match options.metric_interval_ms {
        Some(v) => validate_range(v, 100, 3_600_000, "invalid metricIntervalMs")?,
        None => match env.get("OTEL_METRIC_EXPORT_INTERVAL") {
            Some(raw) => validate_range(
                parse_env_u32(&raw, "invalid OTEL_METRIC_EXPORT_INTERVAL")?,
                100,
                3_600_000,
                "invalid OTEL_METRIC_EXPORT_INTERVAL",
            )?,
            None => 60_000,
        },
    };
    let metric_timeout_ms = match options.metric_timeout_ms {
        Some(v) => validate_range(v, 1, 600_000, "invalid metricTimeoutMs")?,
        None => match env.get("OTEL_METRIC_EXPORT_TIMEOUT") {
            Some(raw) => validate_range(
                parse_env_u32(&raw, "invalid OTEL_METRIC_EXPORT_TIMEOUT")?,
                1,
                600_000,
                "invalid OTEL_METRIC_EXPORT_TIMEOUT",
            )?,
            None => 30_000,
        },
    };
    let limits = Limits {
        max_queue_size,
        max_batch_size,
        schedule_delay_ms,
        metric_interval_ms,
        metric_timeout_ms,
    };

    let mut signal_configs: Vec<SignalConfig> = Vec::with_capacity(3);
    for signal in [Signal::Traces, Signal::Logs, Signal::Metrics] {
        let endpoint = endpoints[signal.index()]
            .clone()
            .ok_or_else(|| config_error("missing OTLP endpoint"))?;
        signal_configs.push(SignalConfig {
            endpoint,
            headers: Arc::clone(&header_pairs),
            protocol,
            compression,
            timeout_ms,
        });
    }
    let signals = [
        signal_configs.remove(0),
        signal_configs.remove(0),
        signal_configs.remove(0),
    ];

    Ok(ResolveOutcome::Enabled(Box::new(ResolvedConfig {
        signals,
        resource,
        sampler,
        sampler_threshold,
        log_level,
        limits,
    })))
}

struct BaseEndpoint {
    raw_trimmed: String,
}

impl BaseEndpoint {
    fn join_signal(
        self,
        signal: Signal,
        allow_loopback: bool,
        allow_insecure_loopback: bool,
    ) -> Result<Endpoint, OtelError> {
        let joined = format!("{}{}", self.raw_trimmed, signal.path());
        validate_signal_url(&joined, allow_loopback, allow_insecure_loopback)
    }
}

fn validate_base_url(
    raw: &str,
    allow_loopback: bool,
    allow_insecure_loopback: bool,
) -> Result<BaseEndpoint, OtelError> {
    // Validate the base shape first (including path traversal/authority), then
    // derive signal URLs by string concatenation after trimming trailing `/`.
    let probe = validate_url_syntax(raw)?;
    let trimmed = probe.raw.trim_end_matches('/').to_owned();
    // Re-run policy on a representative signal path so base policy failures
    // are attributed before endpoint selection.
    let _ = validate_signal_url(
        &format!("{}{}", trimmed, Signal::Traces.path()),
        allow_loopback,
        allow_insecure_loopback,
    )?;
    Ok(BaseEndpoint {
        raw_trimmed: trimmed,
    })
}

fn validate_signal_url(
    raw: &str,
    allow_loopback: bool,
    allow_insecure_loopback: bool,
) -> Result<Endpoint, OtelError> {
    let parsed = validate_url_syntax(raw)?;
    let scheme_http = parsed.scheme == "http";
    let host_is_loopback = parsed.loopback;
    if host_is_loopback {
        if !allow_loopback {
            return Err(policy_error("loopback OTLP endpoint is not allowed"));
        }
        if parsed.explicit_port.is_none() {
            return Err(policy_error(
                "loopback OTLP endpoint requires an explicit port",
            ));
        }
        if scheme_http && !allow_insecure_loopback {
            return Err(policy_error(
                "plaintext OTLP endpoint requires allowInsecureLoopback",
            ));
        }
    } else {
        if scheme_http {
            return Err(policy_error(
                "plaintext OTLP endpoint is only allowed on loopback",
            ));
        }
        match &parsed.ip {
            Some(ip) => {
                if !is_otlp_public_ip(*ip) {
                    return Err(policy_error("OTLP endpoint host is not public"));
                }
            }
            None => {
                if !is_public_domain(&parsed.host) {
                    return Err(policy_error("OTLP endpoint host is not public"));
                }
            }
        }
    }
    let url = parsed.url;
    let effective_port = url
        .port_or_known_default()
        .ok_or_else(|| config_error("OTLP endpoint has no port"))?;
    let origin_host = match &parsed.ip {
        Some(IpAddr::V6(v6)) => format!("[{}]", v6),
        Some(IpAddr::V4(v4)) => v4.to_string(),
        None => parsed.host.clone(),
    };
    let origin = format!("{}://{}:{}", parsed.scheme, origin_host, effective_port);
    let literal_ips = if host_is_loopback {
        Some(match &parsed.ip {
            Some(ip) => vec![*ip],
            None => vec![
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                IpAddr::V6(Ipv6Addr::LOCALHOST),
            ],
        })
    } else {
        parsed.ip.map(|ip| vec![ip])
    };
    Ok(Endpoint {
        url,
        origin,
        host: parsed.host,
        port: effective_port,
        scheme_http,
        loopback: host_is_loopback,
        literal_ips,
    })
}

struct ParsedUrl {
    raw: String,
    url: Url,
    scheme: String,
    host: String,
    ip: Option<IpAddr>,
    explicit_port: Option<u16>,
    loopback: bool,
}

fn validate_url_syntax(raw: &str) -> Result<ParsedUrl, OtelError> {
    if raw.is_empty() || raw.len() > ENDPOINT_LIMIT {
        return Err(config_error("invalid OTLP endpoint length"));
    }
    if raw
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || b == b'\\' || b == b'?' || b == b'#')
    {
        return Err(config_error("invalid characters in OTLP endpoint"));
    }
    let scheme = if raw.starts_with("https://") {
        "https"
    } else if raw.starts_with("http://") {
        "http"
    } else {
        return Err(config_error("OTLP endpoint must be absolute https or http"));
    };
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len()
                || !bytes[i + 1].is_ascii_hexdigit()
                || !bytes[i + 2].is_ascii_hexdigit()
            {
                return Err(config_error("malformed percent escape in OTLP endpoint"));
            }
            i += 3;
            continue;
        }
        i += 1;
    }
    let rest = &raw[scheme.len() + 3..];
    let auth_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    let raw_path = &rest[auth_end..];
    if authority.is_empty() {
        return Err(config_error("missing OTLP endpoint host"));
    }
    if authority.contains('@') {
        return Err(config_error("OTLP endpoint must not contain userinfo"));
    }
    if raw_path.contains("%2f")
        || raw_path.contains("%2F")
        || raw_path.contains("%5c")
        || raw_path.contains("%5C")
    {
        return Err(config_error("encoded path separator in OTLP endpoint"));
    }
    for segment in raw_path.split('/') {
        let decoded = percent_decode_component(segment)?;
        if decoded == "." || decoded == ".." {
            return Err(config_error("dot segment in OTLP endpoint path"));
        }
    }

    let (host_raw, port_raw): (&str, Option<&str>) = if authority.starts_with('[') {
        let close = authority
            .find(']')
            .ok_or_else(|| config_error("unterminated IPv6 literal"))?;
        let inside = &authority[1..close];
        if inside.contains('%') {
            return Err(config_error("IPv6 zone IDs are not allowed"));
        }
        if inside.parse::<Ipv6Addr>().is_err() {
            return Err(config_error("invalid IPv6 literal"));
        }
        let after = &authority[close + 1..];
        let port = if after.is_empty() {
            None
        } else if let Some(p) = after.strip_prefix(':') {
            Some(p)
        } else {
            return Err(config_error("invalid IPv6 authority"));
        };
        (inside, port)
    } else {
        if authority.matches(':').count() > 1 {
            return Err(config_error("invalid OTLP endpoint authority"));
        }
        match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if host_raw.is_empty() {
        return Err(config_error("missing OTLP endpoint host"));
    }
    let mut explicit_port = None;
    if let Some(p) = port_raw {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return Err(config_error("invalid OTLP endpoint port"));
        }
        if p.len() > 1 && p.starts_with('0') {
            return Err(config_error("noncanonical OTLP endpoint port"));
        }
        let parsed: u16 = p
            .parse()
            .map_err(|_| config_error("invalid OTLP endpoint port"))?;
        if parsed == 0 {
            return Err(config_error("zero OTLP endpoint port"));
        }
        explicit_port = Some(parsed);
    }

    let ip: Option<IpAddr> = if host_raw.contains('%') {
        return Err(config_error("zone IDs are not allowed"));
    } else if host_raw.parse::<Ipv6Addr>().is_ok() && raw[..].contains("://[") {
        Some(IpAddr::V6(
            host_raw
                .parse::<Ipv6Addr>()
                .map_err(|_| config_error("invalid IPv6 literal"))?,
        ))
    } else if host_raw.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        let parsed = host_raw
            .parse::<Ipv4Addr>()
            .map_err(|_| config_error("ambiguous numeric OTLP endpoint host"))?;
        if parsed.to_string() != host_raw {
            return Err(config_error("noncanonical IPv4 OTLP endpoint host"));
        }
        Some(IpAddr::V4(parsed))
    } else {
        if host_raw.ends_with('.')
            || host_raw.starts_with('.')
            || host_raw.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || !label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(config_error("noncanonical OTLP endpoint host"));
        }
        None
    };

    let url = Url::parse(raw).map_err(|_| config_error("invalid OTLP endpoint URL"))?;
    if url.scheme() != scheme
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(config_error("invalid OTLP endpoint URL components"));
    }
    let normalized_host = url
        .host_str()
        .ok_or_else(|| config_error("missing OTLP endpoint host"))?
        .to_owned();
    let host = if let Some(ip) = &ip {
        match ip {
            IpAddr::V4(v4) => {
                if url.host() != Some(url::Host::Ipv4(*v4)) {
                    return Err(config_error("noncanonical OTLP endpoint host"));
                }
                v4.to_string()
            }
            IpAddr::V6(v6) => {
                if url.host() != Some(url::Host::Ipv6(*v6)) {
                    return Err(config_error("noncanonical OTLP endpoint host"));
                }
                v6.to_string()
            }
        }
    } else {
        let lowered = host_raw.to_ascii_lowercase();
        if lowered != normalized_host.to_ascii_lowercase() {
            return Err(config_error("noncanonical OTLP endpoint host"));
        }
        lowered
    };
    let loopback = match &ip {
        Some(IpAddr::V4(v4)) => *v4 == Ipv4Addr::LOCALHOST,
        Some(IpAddr::V6(v6)) => *v6 == Ipv6Addr::LOCALHOST,
        None => host == "localhost",
    };
    Ok(ParsedUrl {
        raw: raw.to_owned(),
        url,
        scheme: scheme.to_owned(),
        host,
        ip,
        explicit_port,
        loopback,
    })
}

fn percent_decode_component(segment: &str) -> Result<String, OtelError> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(config_error("malformed percent escape in OTLP endpoint"));
            }
            let hi = (bytes[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| config_error("malformed percent escape in OTLP endpoint"))?;
            let lo = (bytes[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| config_error("malformed percent escape in OTLP endpoint"))?;
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| config_error("invalid UTF-8 in OTLP endpoint path"))
}

fn is_public_domain(host: &str) -> bool {
    !(host.is_empty()
        || host.ends_with(".local")
        || host == "local"
        || host.ends_with(".localhost")
        || host == "metadata"
        || host == "instance-data"
        || host == "metadata.google.internal"
        || host == "metadata.goog"
        || host == "metadata.azure.internal"
        || host == "metadata.aws.internal"
        || host == "instance-data.ec2.internal")
}

/// Returns `true` when `ip` is a public unicast destination permitted for
/// OTLP (stricter than fetch's default SSRF filter).
pub(crate) fn is_otlp_public_ip(ip: IpAddr) -> bool {
    if crate::fetch::security::is_disallowed_ip(ip) {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !((a == 192 && b == 0 && c == 2)
                || (a == 192 && b == 88 && c == 99)
                || (a == 198 && (b == 18 || b == 19))
                || (a == 198 && b == 51 && c == 100)
                || (a == 203 && b == 0 && c == 113))
        }
        IpAddr::V6(v6) => {
            if v6.to_ipv4_mapped().is_some() || v6.to_ipv4().is_some() {
                return false;
            }
            let segs = v6.segments();
            let in_global = (segs[0] & 0xe000) == 0x2000;
            if !in_global {
                return false;
            }
            if segs[0] == 0x2001 && (segs[1] & 0xfe00) == 0 {
                return false;
            }
            if segs[0] == 0x2001 && segs[1] == 0x0db8 {
                return false;
            }
            if segs[0] == 0x2002 {
                return false;
            }
            if segs[0] == 0x3fff && (segs[1] & 0xf000) == 0 {
                return false;
            }
            true
        }
    }
}

fn validate_headers(
    raw: Vec<(Zeroizing<String>, Zeroizing<String>)>,
) -> Result<Vec<HeaderPair>, OtelError> {
    if raw.len() > MAX_HEADERS {
        return Err(config_error("too many OTLP headers"));
    }
    let mut out = Vec::with_capacity(raw.len());
    let mut total = 0usize;
    let mut seen_lower = Vec::<String>::new();
    for (name, value) in raw {
        if name.is_empty()
            || name.len() > MAX_HEADER_NAME
            || value.len() > MAX_HEADER_VALUE
            || value.is_empty()
        {
            return Err(config_error("invalid OTLP header length"));
        }
        if !name.bytes().all(crate::fetch::security::is_http_token_char) {
            return Err(config_error("invalid OTLP header name"));
        }
        if value.bytes().any(|b| !(0x20..=0x7e).contains(&b))
            || value.starts_with(' ')
            || value.ends_with(' ')
        {
            return Err(config_error("invalid OTLP header value"));
        }
        let lower = name.to_ascii_lowercase();
        if seen_lower.contains(&lower) {
            return Err(config_error("duplicate OTLP header name"));
        }
        if is_reserved_header(&lower) {
            return Err(config_error("reserved OTLP header name"));
        }
        total = total
            .checked_add(name.len() + value.len())
            .filter(|&n| n <= MAX_HEADER_BYTES)
            .ok_or_else(|| config_error("OTLP headers exceed byte limit"))?;
        seen_lower.push(lower);
        out.push(HeaderPair { name, value });
    }
    Ok(out)
}

fn is_reserved_header(lower: &str) -> bool {
    matches!(
        lower,
        "host"
            | "connection"
            | "keep-alive"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "expect"
            | "user-agent"
            | "date"
            | "server"
            | "location"
            | "cookie"
            | "set-cookie"
            | "forwarded"
            | "traceparent"
            | "tracestate"
            | "baggage"
    ) || lower.starts_with("content-")
        || lower.starts_with("accept")
        || lower.starts_with("proxy-")
        || lower.starts_with("x-forwarded-")
}

#[allow(clippy::too_many_arguments)]
fn parse_pair_list(
    raw: &str,
    case_insensitive_keys: bool,
    reject_empty_values: bool,
    max_members: usize,
    max_total_bytes: usize,
    max_key_bytes: usize,
    max_value_bytes: usize,
) -> Result<Vec<(String, String)>, OtelError> {
    if raw.len()
        > max_total_bytes
            .saturating_mul(3)
            .saturating_add(max_members)
    {
        return Err(config_error("OTLP pair list exceeds byte limit"));
    }
    let mut out = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut members = 0usize;
    let mut total_bytes = 0usize;
    for member in raw.split(',') {
        members += 1;
        if members > max_members {
            return Err(config_error("too many OTLP pair list members"));
        }
        let member = member.trim_matches(|c: char| c.is_ascii_whitespace());
        if member.is_empty() {
            return Err(config_error("empty OTLP pair list member"));
        }
        if member.len()
            > max_key_bytes
                .saturating_mul(3)
                .saturating_add(max_value_bytes.saturating_mul(3))
                .saturating_add(1)
        {
            return Err(config_error("OTLP pair list member exceeds byte limit"));
        }
        let Some((key_raw, value_raw)) = member.split_once('=') else {
            return Err(config_error("OTLP pair list member missing '='"));
        };
        let key_raw = key_raw.trim_matches(|c: char| c.is_ascii_whitespace());
        let value_raw = value_raw.trim_matches(|c: char| c.is_ascii_whitespace());
        if key_raw.is_empty() {
            return Err(config_error("empty OTLP pair list key"));
        }
        if key_raw.len() > max_key_bytes.saturating_mul(3)
            || value_raw.len() > max_value_bytes.saturating_mul(3)
        {
            return Err(config_error("OTLP pair list field exceeds byte limit"));
        }
        let key = percent_decode_strict(key_raw)?;
        let value = percent_decode_strict(value_raw)?;
        if key.len() > max_key_bytes || value.len() > max_value_bytes {
            return Err(config_error("OTLP pair list field exceeds byte limit"));
        }
        if key.is_empty()
            || key.ends_with('.')
            || key.bytes().any(|b| b < 0x20 || b == 0x7f)
            || value.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(config_error("invalid OTLP pair list content"));
        }
        if reject_empty_values && value.is_empty() {
            return Err(config_error("empty OTLP header value"));
        }
        total_bytes = total_bytes
            .checked_add(key.len() + value.len())
            .filter(|&n| n <= max_total_bytes)
            .ok_or_else(|| config_error("OTLP pair list exceeds byte limit"))?;
        let dedup_key = if case_insensitive_keys {
            key.to_ascii_lowercase()
        } else {
            key.clone()
        };
        if seen.contains(&dedup_key) {
            return Err(config_error("duplicate OTLP pair list key"));
        }
        seen.push(dedup_key);
        out.push((key, value));
    }
    Ok(out)
}

fn percent_decode_strict(raw: &str) -> Result<String, OtelError> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(config_error("malformed percent escape in OTLP pair list"));
            }
            let hi = (bytes[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| config_error("malformed percent escape in OTLP pair list"))?;
            let lo = (bytes[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| config_error("malformed percent escape in OTLP pair list"))?;
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| config_error("invalid UTF-8 in OTLP pair list"))
}

fn resource_value_to_model(value: &ResourceValue, scrubber: &Scrubber) -> Value {
    match value {
        ResourceValue::String(s) => Value::String(scrubber.scrub(s)),
        ResourceValue::Bool(b) => Value::Bool(*b),
        ResourceValue::Int(i) => Value::Int(*i),
        ResourceValue::Double(d) => Value::Double(*d),
    }
}

fn resolve_resource<F: FnMut(&str) -> Option<String>>(
    options: &Options,
    env: &mut EnvReader<'_, F>,
    scrubber: &Scrubber,
) -> Result<Vec<KeyValue>, OtelError> {
    let mut entries: Vec<(String, Value)> = Vec::new();
    if let Some(raw) = env.get("OTEL_RESOURCE_ATTRIBUTES") {
        for (key, value) in parse_pair_list(
            &raw,
            false,
            false,
            MAX_RESOURCE_KEYS,
            MAX_RESOURCE_TOTAL,
            MAX_RESOURCE_KEY,
            MAX_RESOURCE_VALUE,
        )? {
            set_resource_entry(&mut entries, key, Value::String(scrubber.scrub(&value)))?;
        }
    }
    if let Some(service) = env.get("OTEL_SERVICE_NAME") {
        if service.len() > MAX_SERVICE_NAME || service.trim().is_empty() {
            return Err(config_error("invalid OTEL_SERVICE_NAME"));
        }
        set_resource_entry(
            &mut entries,
            "service.name".to_owned(),
            Value::String(scrubber.scrub(&service)),
        )?;
    }
    if let Some(attrs) = &options.resource_attributes {
        for (key, value) in attrs {
            let entry_value = resource_value_to_model(value, scrubber);
            if key == "service.name" {
                match &entry_value {
                    Value::String(s) if !s.trim().is_empty() && s.len() <= MAX_SERVICE_NAME => {}
                    _ => return Err(config_error("invalid reserved service.name value")),
                }
            }
            set_resource_entry(&mut entries, key.clone(), entry_value)?;
        }
    }
    if let Some(service_name) = &options.service_name {
        if service_name.len() > MAX_SERVICE_NAME || service_name.trim().is_empty() {
            return Err(config_error("serviceName must not be blank"));
        }
        set_resource_entry(
            &mut entries,
            "service.name".to_owned(),
            Value::String(scrubber.scrub(service_name)),
        )?;
    }
    if let Some((_, existing)) = entries.iter().find(|(key, _)| key == "service.name") {
        match existing {
            Value::String(text) if !text.trim().is_empty() && text.len() <= MAX_SERVICE_NAME => {}
            _ => return Err(config_error("invalid reserved service.name value")),
        }
    } else {
        set_resource_entry(
            &mut entries,
            "service.name".to_owned(),
            Value::String("unknown_service:vaeljs".to_owned()),
        )?;
    }
    let defaults = [
        ("telemetry.sdk.name", "vaeljs"),
        ("telemetry.sdk.language", "javascript"),
        ("telemetry.sdk.version", env!("CARGO_PKG_VERSION")),
    ];
    for (key, value) in defaults {
        if !entries.iter().any(|(k, _)| k == key) {
            entries.push((key.to_owned(), Value::String(value.to_owned())));
        }
    }
    if entries.len() > MAX_RESOURCE_KEYS {
        return Err(config_error("too many resource attributes"));
    }
    let mut total_bytes = 0usize;
    for (key, value) in &mut entries {
        if key.len() > MAX_RESOURCE_KEY || key.is_empty() {
            return Err(config_error("invalid resource attribute key"));
        }
        if is_sensitive_key(key) {
            *value = Value::String("[REDACTED]".to_owned());
        }
        match value {
            Value::String(s) => {
                if s.len() > MAX_RESOURCE_VALUE {
                    return Err(config_error("resource attribute value too long"));
                }
                total_bytes += key.len() + s.len();
            }
            Value::Double(v) if !v.is_finite() => {
                return Err(config_error("resource number must be finite"));
            }
            _ => {
                total_bytes += key.len() + 16;
            }
        }
    }
    if total_bytes > MAX_RESOURCE_TOTAL {
        return Err(config_error("resource attributes exceed byte limit"));
    }
    entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    Ok(entries
        .into_iter()
        .map(|(key, value)| KeyValue { key, value })
        .collect())
}

fn set_resource_entry(
    entries: &mut Vec<(String, Value)>,
    key: String,
    value: Value,
) -> Result<(), OtelError> {
    if key.is_empty() || key.len() > MAX_RESOURCE_KEY || key.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(config_error("invalid resource attribute key"));
    }
    if let Some(existing) = entries.iter_mut().find(|(k, _)| *k == key) {
        existing.1 = value;
    } else {
        entries.push((key, value));
    }
    Ok(())
}

fn parse_env_u32(raw: &str, message: &'static str) -> Result<u32, OtelError> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(config_error(message));
    }
    let parsed = raw.parse::<u64>().map_err(|_| config_error(message))?;
    u32::try_from(parsed).map_err(|_| config_error(message))
}

fn validate_range<T: Ord + Copy>(
    value: T,
    low: T,
    high: T,
    message: &'static str,
) -> Result<T, OtelError> {
    if value < low || value > high {
        return Err(config_error(message));
    }
    Ok(value)
}

fn validate_ratio(value: f64, message: &'static str) -> Result<(), OtelError> {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(config_error(message));
    }
    Ok(())
}

fn parse_env_ratio(raw: &str) -> Result<f64, OtelError> {
    let parsed = raw
        .parse::<f64>()
        .map_err(|_| config_error("invalid OTEL_TRACES_SAMPLER_ARG"))?;
    validate_ratio(parsed, "invalid OTEL_TRACES_SAMPLER_ARG")?;
    Ok(parsed)
}

fn ratio_threshold(ratio: f64) -> u64 {
    if ratio <= 0.0 {
        0
    } else if ratio >= 1.0 {
        1u64 << 63
    } else {
        let scaled = (ratio * 9_223_372_036_854_775_808.0).floor();
        if scaled <= 0.0 {
            0
        } else if scaled >= 9_223_372_036_854_775_808.0 {
            1u64 << 63
        } else {
            scaled as u64
        }
    }
}

// Keep the unused import warning-free on non-test builds.
#[allow(dead_code)]
fn _unused_scrub_text(text: &str) -> String {
    scrub_url_text(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    fn resolve_env(options: &str, env: &[(&str, &str)]) -> Result<ResolveOutcome, OtelError> {
        let options = Options::parse_json(options).unwrap();
        let map: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        resolve(options, |key| map.get(key).cloned())
    }

    fn enabled(config: ResolveOutcome) -> ResolvedConfig {
        match config {
            ResolveOutcome::Enabled(config) => *config,
            ResolveOutcome::Disabled(_) => panic!("expected enabled"),
        }
    }

    fn attr<'a>(config: &'a ResolvedConfig, key: &str) -> Option<&'a Value> {
        config
            .resource
            .iter()
            .find(|kv| kv.key == key)
            .map(|kv| &kv.value)
    }

    #[test]
    fn base_preserves_prefix_and_exact_override_wins() {
        let config = enabled(
            resolve_env(
                "{}",
                &[
                    (
                        "OTEL_EXPORTER_OTLP_ENDPOINT",
                        "https://collector.example/tenant/",
                    ),
                    (
                        "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
                        "https://collector.example/exact/traces",
                    ),
                ],
            )
            .unwrap(),
        );
        assert_eq!(
            config.signals[Signal::Traces.index()].endpoint.url.as_str(),
            "https://collector.example/exact/traces"
        );
        assert_eq!(
            config.signals[Signal::Logs.index()].endpoint.url.as_str(),
            "https://collector.example/tenant/v1/logs"
        );
        assert_eq!(
            config.signals[Signal::Metrics.index()]
                .endpoint
                .url
                .as_str(),
            "https://collector.example/tenant/v1/metrics"
        );

        // Exact signal URL with missing path becomes "/".
        let config =
            enabled(resolve_env(r#"{"endpoint":"https://collector.example"}"#, &[]).unwrap());
        assert_eq!(
            config.signals[Signal::Logs.index()].endpoint.url.as_str(),
            "https://collector.example/v1/logs"
        );
        let config = enabled(
            resolve_env(
                r#"{"endpoints":{"traces":"https://collector.example","logs":"https://collector.example/logs","metrics":"https://collector.example/metrics"}}"#,
                &[],
            )
            .unwrap(),
        );
        assert_eq!(
            config.signals[Signal::Traces.index()].endpoint.url.path(),
            "/"
        );
    }

    #[test]
    fn programmatic_endpoint_suppresses_env_headers_and_endpoint_reads() {
        let options =
            Options::parse_json(r#"{"endpoint":"https://programmatic.example/base"}"#).unwrap();
        let calls = Rc::new(RefCell::new(Vec::<String>::new()));
        let calls_ref = Rc::clone(&calls);
        let map: HashMap<String, String> = [
            (
                "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT",
                "https://env.example/traces",
            ),
            ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://env.example"),
            (
                "OTEL_EXPORTER_OTLP_HEADERS",
                "Authorization=Bearer%20CANARY",
            ),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let config = enabled(
            resolve(options, |key| {
                calls_ref.borrow_mut().push(key.to_owned());
                map.get(key).cloned()
            })
            .unwrap(),
        );
        assert_eq!(
            config.signals[Signal::Traces.index()].endpoint.url.as_str(),
            "https://programmatic.example/base/v1/traces"
        );
        assert!(config.signals[Signal::Traces.index()].headers.is_empty());
        assert!(calls.borrow().iter().all(|key| {
            key != "OTEL_EXPORTER_OTLP_HEADERS"
                && key != "OTEL_EXPORTER_OTLP_ENDPOINT"
                && key != "OTEL_EXPORTER_OTLP_TRACES_ENDPOINT"
        }));
    }

    #[test]
    fn env_headers_decode_once_preserve_equals_and_reject_duplicates() {
        let config = enabled(
            resolve_env(
                "{}",
                &[
                    ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                    (
                        "OTEL_EXPORTER_OTLP_HEADERS",
                        "Authorization=Bearer%20abc%3Ddef, X-Test = a==b ",
                    ),
                ],
            )
            .unwrap(),
        );
        let headers = &config.signals[Signal::Logs.index()].headers;
        assert_eq!(headers.len(), 2);
        let auth = headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("authorization"))
            .unwrap();
        assert_eq!(auth.value.as_str(), "Bearer abc=def");
        let test = headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("x-test"))
            .unwrap();
        assert_eq!(test.value.as_str(), "a==b");

        assert!(
            resolve_env(
                "{}",
                &[
                    ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                    ("OTEL_EXPORTER_OTLP_HEADERS", "A=1,a=2"),
                ]
            )
            .is_err()
        );
        assert!(
            resolve_env(
                "{}",
                &[
                    ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                    ("OTEL_EXPORTER_OTLP_HEADERS", "A=%ZZ"),
                ]
            )
            .is_err()
        );
        assert!(
            resolve_env(
                "{}",
                &[
                    ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                    ("OTEL_EXPORTER_OTLP_HEADERS", "A=1,"),
                ]
            )
            .is_err()
        );
    }

    #[test]
    fn resource_merge_defaults_and_scrubbing() {
        let config = enabled(
            resolve_env(
                r#"{
                    "endpoint":"https://collector.example",
                    "serviceName":"explicit-svc",
                    "resourceAttributes":{
                        "service.version":"2.0.0",
                        "host.name":"myhost",
                        "deployment.environment.name":"prod",
                        "token":"raw-secret",
                        "endpoint.url":"https://user:pass@host/path?token=query"
                    }
                }"#,
                &[
                    (
                        "OTEL_RESOURCE_ATTRIBUTES",
                        "service.name=env-svc,service.version=1.0.0,region=us%2Deast",
                    ),
                    ("OTEL_SERVICE_NAME", "env-name"),
                    ("VAEL_OTEL_LOG_LEVEL", "WaRn"),
                ],
            )
            .unwrap(),
        );
        assert_eq!(
            attr(&config, "service.name"),
            Some(&Value::String("explicit-svc".to_owned()))
        );
        assert_eq!(
            attr(&config, "service.version"),
            Some(&Value::String("2.0.0".to_owned()))
        );
        assert_eq!(
            attr(&config, "host.name"),
            Some(&Value::String("myhost".to_owned()))
        );
        assert_eq!(
            attr(&config, "deployment.environment.name"),
            Some(&Value::String("prod".to_owned()))
        );
        assert_eq!(
            attr(&config, "region"),
            Some(&Value::String("us-east".to_owned()))
        );
        assert_eq!(
            attr(&config, "telemetry.sdk.name"),
            Some(&Value::String("vaeljs".to_owned()))
        );
        assert_eq!(
            attr(&config, "telemetry.sdk.language"),
            Some(&Value::String("javascript".to_owned()))
        );
        assert_eq!(
            attr(&config, "telemetry.sdk.version"),
            Some(&Value::String(env!("CARGO_PKG_VERSION").to_owned()))
        );
        assert_eq!(
            attr(&config, "token"),
            Some(&Value::String("[REDACTED]".to_owned()))
        );
        assert_eq!(
            attr(&config, "endpoint.url"),
            Some(&Value::String(
                "https://[REDACTED]@host/path?token=[REDACTED]".to_owned()
            ))
        );
        assert_eq!(config.log_level, LogLevel::Warn);
        assert!(
            config
                .resource
                .windows(2)
                .all(|pair| pair[0].key.as_bytes() < pair[1].key.as_bytes())
        );

        let config =
            enabled(resolve_env("{\"endpoint\":\"https://collector.example\"}", &[]).unwrap());
        assert_eq!(
            attr(&config, "service.name"),
            Some(&Value::String("unknown_service:vaeljs".to_owned()))
        );
    }

    #[test]
    fn sampler_ratio_thresholds_and_precedence() {
        let config = enabled(
            resolve_env(
                r#"{"endpoint":"https://collector.example","sampler":"parentbased_traceidratio","samplerArg":0.0}"#,
                &[("OTEL_TRACES_SAMPLER_ARG", "0.9")],
            )
            .unwrap(),
        );
        assert_eq!(config.sampler, Sampler::ParentBasedTraceIdRatio);
        assert_eq!(config.sampler_threshold, Some(0));

        let config = enabled(
            resolve_env(
                "{}",
                &[
                    ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                    ("OTEL_TRACES_SAMPLER", "traceidratio"),
                    ("OTEL_TRACES_SAMPLER_ARG", "1.0"),
                ],
            )
            .unwrap(),
        );
        assert_eq!(config.sampler, Sampler::TraceIdRatio);
        assert_eq!(config.sampler_threshold, Some(1u64 << 63));

        let config = enabled(
            resolve_env(
                "{}",
                &[
                    ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                    ("OTEL_TRACES_SAMPLER", "traceidratio"),
                ],
            )
            .unwrap(),
        );
        assert_eq!(config.sampler_threshold, Some(1u64 << 63));

        // Unused env arg is ignored for non-ratio samplers.
        let config = enabled(
            resolve_env(
                "{}",
                &[
                    ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                    ("OTEL_TRACES_SAMPLER", "always_on"),
                    ("OTEL_TRACES_SAMPLER_ARG", "not-a-number"),
                ],
            )
            .unwrap(),
        );
        assert_eq!(config.sampler, Sampler::AlwaysOn);
        assert_eq!(config.sampler_threshold, None);
        // Extraneous explicit arg is rejected.
        assert!(
            resolve_env(
                r#"{"endpoint":"https://collector.example","samplerArg":0.5}"#,
                &[]
            )
            .is_err()
        );
        // Invalid ratios fail.
        assert!(
            resolve_env(
                r#"{"endpoint":"https://collector.example","sampler":"traceidratio","samplerArg":1.5}"#,
                &[]
            )
            .is_err()
        );
    }

    #[test]
    fn limits_env_bounds_and_defaults() {
        // maxBatchSize 1024 exceeds min(1024, queue=100).
        assert!(
            resolve_env(
                "{}",
                &[
                    ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                    ("OTEL_BSP_MAX_QUEUE_SIZE", "100"),
                    ("OTEL_BSP_MAX_EXPORT_BATCH_SIZE", "1024"),
                ],
            )
            .is_err()
        );

        let config = enabled(
            resolve_env(
                "{}",
                &[
                    ("OTEL_EXPORTER_OTLP_ENDPOINT", "https://collector.example"),
                    ("OTEL_BSP_MAX_QUEUE_SIZE", "100"),
                    ("OTEL_BSP_MAX_EXPORT_BATCH_SIZE", "50"),
                    ("OTEL_BSP_SCHEDULE_DELAY", "250"),
                    ("OTEL_METRIC_EXPORT_INTERVAL", "100"),
                    ("OTEL_METRIC_EXPORT_TIMEOUT", "600000"),
                    ("OTEL_EXPORTER_OTLP_TIMEOUT", "1000"),
                ],
            )
            .unwrap(),
        );
        assert_eq!(config.limits.max_queue_size, 100);
        assert_eq!(config.limits.max_batch_size, 50);
        assert_eq!(config.limits.schedule_delay_ms, 250);
        assert_eq!(config.limits.metric_interval_ms, 100);
        assert_eq!(config.limits.metric_timeout_ms, 600_000);
        assert_eq!(config.signals[0].timeout_ms, 1000);

        let config =
            enabled(resolve_env("{\"endpoint\":\"https://collector.example\"}", &[]).unwrap());
        assert_eq!(config.limits.max_queue_size, 2048);
        assert_eq!(config.limits.max_batch_size, 512);
        assert_eq!(config.limits.schedule_delay_ms, 5000);
        assert_eq!(config.limits.metric_interval_ms, 60_000);
        assert_eq!(config.limits.metric_timeout_ms, 30_000);

        let config = enabled(
            resolve_env(
                "{\"endpoint\":\"https://collector.example\",\"maxQueueSize\":10}",
                &[],
            )
            .unwrap(),
        );
        assert_eq!(config.limits.max_batch_size, 10);

        for bad in [
            "{\"endpoint\":\"https://collector.example\",\"timeoutMs\":0}",
            "{\"endpoint\":\"https://collector.example\",\"timeoutMs\":600001}",
            "{\"endpoint\":\"https://collector.example\",\"maxQueueSize\":8193}",
            "{\"endpoint\":\"https://collector.example\",\"scheduleDelayMs\":0}",
            "{\"endpoint\":\"https://collector.example\",\"metricIntervalMs\":99}",
            "{\"endpoint\":\"https://collector.example\",\"metricTimeoutMs\":0}",
        ] {
            assert!(resolve_env(bad, &[]).is_err(), "{bad}");
        }
    }

    #[test]
    fn disabled_short_circuits_env_and_explicit_false_overrides_env() {
        let calls = Rc::new(RefCell::new(Vec::<String>::new()));
        let calls_ref = Rc::clone(&calls);
        let options = Options::parse_json(r#"{"disabled":true}"#).unwrap();
        let outcome = resolve(options, |key| {
            calls_ref.borrow_mut().push(key.to_owned());
            Some("true".to_owned())
        })
        .unwrap();
        assert!(matches!(outcome, ResolveOutcome::Disabled(_)));
        assert!(calls.borrow().is_empty());

        let calls = Rc::new(RefCell::new(Vec::<String>::new()));
        let calls_ref = Rc::clone(&calls);
        let options = Options::parse_json("{}").unwrap();
        let outcome = resolve(options, |key| {
            calls_ref.borrow_mut().push(key.to_owned());
            match key {
                "OTEL_SDK_DISABLED" => Some("true".to_owned()),
                "OTEL_EXPORTER_OTLP_PROTOCOL" => Some("grpc".to_owned()),
                _ => None,
            }
        })
        .unwrap();
        assert!(matches!(outcome, ResolveOutcome::Disabled(_)));
        assert_eq!(*calls.borrow(), vec!["OTEL_SDK_DISABLED".to_owned()]);

        let options =
            Options::parse_json(r#"{"disabled":false,"endpoint":"https://collector.example"}"#)
                .unwrap();
        let config = enabled(
            resolve(options, |key| {
                if key == "OTEL_SDK_DISABLED" {
                    Some("true".to_owned())
                } else {
                    None
                }
            })
            .unwrap(),
        );
        assert_eq!(config.signals[0].timeout_ms, 10_000);
    }

    #[test]
    fn otlp_public_ip_policy_is_stricter_than_fetch() {
        for raw in [
            "10.0.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "192.0.2.1",
            "192.88.99.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "::1",
            "::ffff:1.1.1.1",
            "64:ff9b::1.1.1.1",
            "2001:db8::1",
            "2001::1",
            "2002::1",
            "3fff::1",
            "fc00::1",
        ] {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(!is_otlp_public_ip(ip), "expected {raw} blocked");
        }
        for raw in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "2606:4700:4700::1111",
        ] {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(is_otlp_public_ip(ip), "expected {raw} allowed");
        }
    }

    #[test]
    fn signed_minimum_integer_and_pair_list_bounds_do_not_panic() {
        let options = Options::parse_json(
            r#"{"endpoint":"https://collector.example","resourceAttributes":{"min":-9223372036854775808}}"#,
        )
        .unwrap();
        let outcome = resolve(options, |_| None).unwrap();
        let config = enabled(outcome);
        let min = config
            .resource
            .iter()
            .find(|kv| kv.key == "min")
            .expect("min resource attribute");
        assert!(matches!(min.value, Value::Double(v) if v.is_finite()));

        let headers = (0..33)
            .map(|i| format!("X-{i}=v"))
            .collect::<Vec<_>>()
            .join(",");
        let err = resolve(Options::parse_json("{}").unwrap(), |key| {
            if key == "OTEL_EXPORTER_OTLP_ENDPOINT" {
                Some("https://collector.example".to_owned())
            } else if key == "OTEL_EXPORTER_OTLP_HEADERS" {
                Some(headers.clone())
            } else {
                None
            }
        })
        .err()
        .expect("too many headers rejected");
        assert_eq!(err.code().as_str(), "VAEL_OTEL_CONFIG");
    }
}
