//! Guarded OTLP/HTTP transport over the shared cancellable `ureq` connector.
//!
//! One hard monotonic budget covers encoding-independent request time, DNS,
//! every resolved address, TCP/TLS, request write, response headers/body,
//! response validation and retry waits. No redirect, proxy, cookie jar, idle
//! connection pool, ambient DNS re-resolution, or error-body read is used.

use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{Connector as _, NextTimeout};

use super::config::{Compression, Protocol, SignalConfig, is_otlp_public_ip};
use super::error::{ErrorCode, OtelError};
use super::model::Signal;
use super::retry::{
    JitterSource, MAX_ATTEMPTS, is_retryable_status, parse_retry_after_values, retry_delay,
};
use super::wire::decode_success;
use crate::fetch::FetchCancelToken;
use crate::fetch::security::resolve_otlp_host;
use crate::fetch::ureq_transport::CancellableSocketConnector;

const MAX_SUCCESS_BODY: usize = 64 * 1024;
const MAX_RESPONSE_HEADERS: usize = 256;
const MAX_RESPONSE_HEADER_BYTES: usize = 64 * 1024;
const MAX_DNS_TIME: Duration = Duration::from_secs(10);
const MAX_CONNECT_TIME: Duration = Duration::from_secs(3);
const IO_SLICE: Duration = Duration::from_millis(50);

/// Shared interruptible backoff condition variable owned by the worker.
pub(crate) struct Backoff {
    generation: Mutex<u64>,
    cv: Condvar,
}

impl Backoff {
    /// Creates a backoff wait primitive.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            generation: Mutex::new(0),
            cv: Condvar::new(),
        }
    }

    pub(crate) fn notify_all(&self) {
        let mut guard = self.generation.lock().unwrap_or_else(|e| e.into_inner());
        *guard = guard.wrapping_add(1);
        self.cv.notify_all();
    }
}

impl Default for Backoff {
    fn default() -> Self {
        Self::new()
    }
}

/// Monotonic request budget with optional closing/metric deadline shortening.
#[derive(Clone)]
pub(crate) struct Budget {
    deadline: Instant,
    shorten: Option<Arc<dyn Fn() -> Option<Instant> + Send + Sync>>,
    backoff: Arc<Backoff>,
    jitter: Arc<Mutex<Box<dyn JitterSource + Send>>>,
    wall_now: Option<Arc<dyn Fn() -> SystemTime + Send + Sync>>,
}

impl Budget {
    /// Creates a budget with an absolute monotonic deadline.
    #[must_use]
    pub(crate) fn new(deadline: Instant) -> Self {
        Self {
            deadline,
            shorten: None,
            backoff: Arc::new(Backoff::new()),
            jitter: Arc::new(Mutex::new(Box::new(super::retry::HashJitter::new()))),
            wall_now: None,
        }
    }

    pub(crate) fn with_shorten(
        mut self,
        shorten: Arc<dyn Fn() -> Option<Instant> + Send + Sync>,
    ) -> Self {
        self.shorten = Some(shorten);
        self
    }

    pub(crate) fn with_backoff(mut self, backoff: Arc<Backoff>) -> Self {
        self.backoff = backoff;
        self
    }

    pub(crate) fn with_jitter(mut self, jitter: Arc<Mutex<Box<dyn JitterSource + Send>>>) -> Self {
        self.jitter = jitter;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_wall_now(
        mut self,
        wall_now: Arc<dyn Fn() -> SystemTime + Send + Sync>,
    ) -> Self {
        self.wall_now = Some(wall_now);
        self
    }

    pub(crate) fn effective_deadline(&self) -> Instant {
        match &self.shorten {
            Some(shorten) => shorten().map_or(self.deadline, |short| self.deadline.min(short)),
            None => self.deadline,
        }
    }

    pub(crate) fn remaining(&self) -> Option<Duration> {
        self.effective_deadline()
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
    }

    fn wall_now(&self) -> SystemTime {
        match &self.wall_now {
            Some(source) => source(),
            None => SystemTime::now(),
        }
    }

    fn wait_interruptible(&self, wait: Duration, cancel: &FetchCancelToken) -> WaitOutcome {
        let Some(target) = Instant::now().checked_add(wait) else {
            return WaitOutcome::Expired;
        };
        loop {
            if cancel.is_cancelled() {
                return WaitOutcome::Cancelled;
            }
            let now = Instant::now();
            if now >= target {
                return WaitOutcome::Done;
            }
            let effective = self.effective_deadline();
            if now >= effective {
                return WaitOutcome::Expired;
            }
            let slice = (target - now).min(effective - now).min(IO_SLICE);
            let guard = self
                .backoff
                .generation
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if cancel.is_cancelled() {
                return WaitOutcome::Cancelled;
            }
            let now2 = Instant::now();
            if now2 >= target {
                return WaitOutcome::Done;
            }
            if now2 >= self.effective_deadline() {
                return WaitOutcome::Expired;
            }
            let generation = *guard;
            let (next_guard, _) = self
                .backoff
                .cv
                .wait_timeout(guard, slice)
                .unwrap_or_else(|e| e.into_inner());
            if *next_guard != generation {
                // Worker notified close/abort; re-check predicates promptly.
                continue;
            }
        }
    }
}

enum WaitOutcome {
    Done,
    Cancelled,
    Expired,
}

/// Encoded wire body ready for one or more retries.
pub(crate) struct EncodedBody {
    pub(crate) bytes: Vec<u8>,
    pub(crate) signal: Signal,
    pub(crate) protocol: Protocol,
    pub(crate) item_count: u64,
}

/// Successful send result.
pub(crate) enum SendOutcome {
    /// Fully accepted acknowledgement.
    Accepted {
        /// `true` when a zero-count partial response carried a warning.
        warnings: bool,
    },
}

struct PinnedResolver {
    expected_netloc: String,
    addrs: Vec<SocketAddr>,
}

impl std::fmt::Debug for PinnedResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinnedResolver").finish_non_exhaustive()
    }
}

impl Resolver for PinnedResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        _timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let Some(scheme) = uri.scheme() else {
            return Err(ureq::Error::BadUri("missing scheme".to_owned()));
        };
        let Some(authority) = uri.authority() else {
            return Err(ureq::Error::BadUri("missing authority".to_owned()));
        };
        let Some(netloc) = DefaultResolver::host_and_port(scheme, authority) else {
            return Err(ureq::Error::BadUri("missing port".to_owned()));
        };
        if !netloc.eq_ignore_ascii_case(&self.expected_netloc) {
            return Err(ureq::Error::BadUri("authority mismatch".to_owned()));
        }
        let mut result = self.empty();
        for addr in config.ip_family().keep_wanted(self.addrs.iter().copied()) {
            if result.try_push(addr).is_err() {
                return Err(ureq::Error::HostNotFound);
            }
        }
        if result.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(result)
    }
}

fn signal_error(code: ErrorCode, message: &'static str, signal: Signal) -> OtelError {
    OtelError::new(code, message).with_signal(signal)
}

fn http_error(status: u16, signal: Signal) -> OtelError {
    OtelError::new(ErrorCode::Http, "collector returned an error status")
        .with_signal(signal)
        .with_status(status)
}

fn map_ureq_error(
    err: ureq::Error,
    signal: Signal,
    cancel: &FetchCancelToken,
    budget: &Budget,
) -> OtelError {
    if cancel.is_cancelled() || budget.remaining().is_none() {
        return signal_error(ErrorCode::Timeout, "exporter request timed out", signal);
    }
    match err {
        ureq::Error::Timeout(_) => {
            signal_error(ErrorCode::Timeout, "exporter request timed out", signal)
        }
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => {
            signal_error(ErrorCode::Tls, "collector TLS failure", signal)
        }
        #[cfg(feature = "fetch")]
        ureq::Error::Pem(_) => signal_error(ErrorCode::Tls, "collector TLS failure", signal),
        ureq::Error::RequireHttpsOnly(_) => {
            signal_error(ErrorCode::Policy, "TLS required by endpoint policy", signal)
        }
        ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            signal_error(ErrorCode::Policy, "destination blocked by policy", signal)
        }
        ureq::Error::Io(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::WouldBlock
                    | std::io::ErrorKind::ConnectionAborted
            ) =>
        {
            signal_error(ErrorCode::Timeout, "exporter request timed out", signal)
        }
        ureq::Error::HostNotFound => signal_error(
            ErrorCode::Network,
            "collector name resolution failed",
            signal,
        ),
        ureq::Error::Protocol(_)
        | ureq::Error::Http(_)
        | ureq::Error::BadUri(_)
        | ureq::Error::LargeResponseHeader(_, _) => {
            signal_error(ErrorCode::Response, "invalid collector response", signal)
        }
        _ => signal_error(ErrorCode::Network, "collector connection failed", signal),
    }
}

fn resolve_attempt(
    config: &SignalConfig,
    budget: &Budget,
    cancel: &FetchCancelToken,
    signal: Signal,
) -> Result<Vec<SocketAddr>, OtelError> {
    if cancel.is_cancelled() || budget.remaining().is_none() {
        return Err(signal_error(
            ErrorCode::Timeout,
            "exporter request timed out",
            signal,
        ));
    }
    let endpoint = &config.endpoint;
    let addrs = if let Some(literals) = &endpoint.literal_ips {
        literals
            .iter()
            .map(|ip| SocketAddr::new(*ip, endpoint.port))
            .collect::<Vec<_>>()
    } else {
        let effective = budget.effective_deadline();
        let dns_deadline = Instant::now()
            .checked_add(MAX_DNS_TIME)
            .map_or(effective, |cap| cap.min(effective));
        resolve_otlp_host(
            &endpoint.host,
            endpoint.port,
            Some(cancel.flag()),
            dns_deadline,
        )
        .map_err(|err| match err.kind() {
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::ConnectionAborted => signal_error(
                ErrorCode::Timeout,
                "collector name resolution timed out",
                signal,
            ),
            _ => signal_error(
                ErrorCode::Network,
                "collector name resolution failed",
                signal,
            ),
        })?
    };
    if addrs.is_empty() {
        return Err(signal_error(
            ErrorCode::Network,
            "collector address resolution returned no addresses",
            signal,
        ));
    }
    if addrs.len() > 64 {
        return Err(signal_error(
            ErrorCode::Policy,
            "collector address resolution returned too many addresses",
            signal,
        ));
    }
    if !endpoint.loopback && addrs.iter().any(|addr| !is_otlp_public_ip(addr.ip())) {
        return Err(signal_error(
            ErrorCode::Policy,
            "collector resolved to a non-public address",
            signal,
        ));
    }
    if endpoint.loopback
        && addrs.iter().any(|addr| {
            !matches!(
                addr.ip(),
                IpAddr::V4(ip) if ip == std::net::Ipv4Addr::LOCALHOST
            ) && !matches!(
                addr.ip(),
                IpAddr::V6(ip) if ip == std::net::Ipv6Addr::LOCALHOST
            )
        })
    {
        return Err(signal_error(
            ErrorCode::Policy,
            "loopback collector resolved outside loopback",
            signal,
        ));
    }
    Ok(addrs)
}

struct ParsedResponseHeaders {
    content_length: Option<u64>,
    content_type: Option<String>,
    content_encoding: Vec<String>,
    retry_after: Vec<String>,
    transfer_encoding: bool,
}

fn parse_response_headers(
    response: &ureq::http::Response<ureq::Body>,
    signal: Signal,
) -> Result<ParsedResponseHeaders, OtelError> {
    let mut count = 0usize;
    let mut total_bytes = 0usize;
    let mut content_length: Option<u64> = None;
    let mut content_type: Option<String> = None;
    let mut content_encoding = Vec::new();
    let mut retry_after = Vec::new();
    let mut transfer_encoding = false;
    for (name, value) in response.headers() {
        count += 1;
        if count > MAX_RESPONSE_HEADERS {
            return Err(signal_error(
                ErrorCode::Response,
                "collector response has too many headers",
                signal,
            ));
        }
        total_bytes = total_bytes
            .saturating_add(name.as_str().len())
            .saturating_add(value.as_bytes().len());
        if total_bytes > MAX_RESPONSE_HEADER_BYTES {
            return Err(signal_error(
                ErrorCode::Response,
                "collector response headers exceed limit",
                signal,
            ));
        }
        let name_lower = name.as_str().to_ascii_lowercase();
        let value_str = std::str::from_utf8(value.as_bytes()).map_err(|_| {
            signal_error(
                ErrorCode::Response,
                "collector response header is not UTF-8",
                signal,
            )
        })?;
        match name_lower.as_str() {
            "content-length" => {
                let trimmed = value_str.trim_matches(|c| c == ' ' || c == '\t');
                if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(signal_error(
                        ErrorCode::Response,
                        "invalid collector Content-Length",
                        signal,
                    ));
                }
                let parsed = trimmed.parse::<u64>().map_err(|_| {
                    signal_error(
                        ErrorCode::Response,
                        "invalid collector Content-Length",
                        signal,
                    )
                })?;
                if let Some(previous) = content_length
                    && previous != parsed
                {
                    return Err(signal_error(
                        ErrorCode::Response,
                        "conflicting collector Content-Length",
                        signal,
                    ));
                }
                content_length = Some(parsed);
            }
            "content-type" => {
                if let Some(previous) = &content_type
                    && !previous.eq_ignore_ascii_case(value_str)
                {
                    return Err(signal_error(
                        ErrorCode::Response,
                        "conflicting collector Content-Type",
                        signal,
                    ));
                }
                content_type = Some(value_str.to_owned());
            }
            "content-encoding" => content_encoding.push(value_str.to_owned()),
            "retry-after" => retry_after.push(value_str.to_owned()),
            "transfer-encoding" => transfer_encoding = true,
            _ => {}
        }
    }
    if transfer_encoding && content_length.is_some() {
        return Err(signal_error(
            ErrorCode::Response,
            "conflicting collector response framing",
            signal,
        ));
    }
    Ok(ParsedResponseHeaders {
        content_length,
        content_type,
        content_encoding,
        retry_after,
        transfer_encoding,
    })
}

fn content_type_matches(raw: &str, protocol: Protocol) -> bool {
    let mut parts = raw.split(';');
    let Some(media) = parts.next() else {
        return false;
    };
    if !media.trim().eq_ignore_ascii_case(protocol.media_type()) {
        return false;
    }
    for param in parts {
        let param = param.trim();
        if param.is_empty() {
            continue;
        }
        match protocol {
            Protocol::Protobuf => return false,
            Protocol::Json => {
                let Some((name, value)) = param.split_once('=') else {
                    return false;
                };
                if !name.trim().eq_ignore_ascii_case("charset") {
                    return false;
                }
                let val = value.trim().trim_matches('"');
                if !val.eq_ignore_ascii_case("utf-8") {
                    return false;
                }
            }
        }
    }
    true
}

fn validate_success_headers(
    headers: &ParsedResponseHeaders,
    protocol: Protocol,
    signal: Signal,
) -> Result<(), OtelError> {
    if let Some(declared) = headers.content_length
        && declared > MAX_SUCCESS_BODY as u64
    {
        return Err(signal_error(
            ErrorCode::Response,
            "collector success body exceeds limit",
            signal,
        ));
    }
    for encoding in &headers.content_encoding {
        let trimmed = encoding.trim();
        if !trimmed.eq_ignore_ascii_case("identity") {
            return Err(signal_error(
                ErrorCode::Response,
                "unexpected collector Content-Encoding",
                signal,
            ));
        }
    }
    if let Some(content_type) = &headers.content_type
        && !content_type_matches(content_type, protocol)
    {
        return Err(signal_error(
            ErrorCode::Response,
            "collector Content-Type does not match protocol",
            signal,
        ));
    }
    let _ = headers.transfer_encoding;
    Ok(())
}

fn read_success_body(
    response: ureq::http::Response<ureq::Body>,
    declared: Option<u64>,
    budget: &Budget,
    cancel: &FetchCancelToken,
    signal: Signal,
) -> Result<Vec<u8>, OtelError> {
    let mut reader = response.into_body().into_reader();
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        if cancel.is_cancelled() || budget.remaining().is_none() {
            return Err(signal_error(
                ErrorCode::Timeout,
                "exporter response read timed out",
                signal,
            ));
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if out.len().saturating_add(n) > MAX_SUCCESS_BODY {
                    return Err(signal_error(
                        ErrorCode::Response,
                        "collector success body exceeds limit",
                        signal,
                    ));
                }
                out.extend_from_slice(&buf[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if cancel.is_cancelled() || budget.remaining().is_none() {
                    return Err(signal_error(
                        ErrorCode::Timeout,
                        "exporter response read timed out",
                        signal,
                    ));
                }
                continue;
            }
            Err(err) if cancel.is_cancelled() => {
                let _ = err;
                return Err(signal_error(
                    ErrorCode::Timeout,
                    "exporter response read cancelled",
                    signal,
                ));
            }
            Err(_) => {
                if budget.remaining().is_none() {
                    return Err(signal_error(
                        ErrorCode::Timeout,
                        "exporter response read timed out",
                        signal,
                    ));
                }
                return Err(signal_error(
                    ErrorCode::Network,
                    "collector response read failed",
                    signal,
                ));
            }
        }
    }
    if let Some(declared) = declared
        && out.len() as u64 != declared
    {
        return Err(signal_error(
            ErrorCode::Response,
            "collector response body truncated",
            signal,
        ));
    }
    Ok(out)
}

fn build_agent(
    config: &SignalConfig,
    budget: &Budget,
    cancel: &FetchCancelToken,
    pinned: PinnedResolver,
    remaining: Duration,
) -> ureq::Agent {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_config = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(provider)
        .root_certs(ureq::tls::RootCerts::WebPki)
        .build();
    let config_builder = ureq::config::Config::builder()
        .https_only(!config.endpoint.scheme_http)
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .max_idle_connections(0)
        .max_idle_connections_per_host(0)
        .max_response_header_size(MAX_RESPONSE_HEADER_BYTES)
        .timeout_global(Some(remaining))
        .timeout_connect(Some(remaining.min(MAX_CONNECT_TIME)))
        .tls_config(tls_config)
        .accept("")
        .accept_encoding("")
        .user_agent("")
        .build();
    let hook_budget = budget.clone();
    let hook: Arc<dyn Fn() -> Instant + Send + Sync> =
        Arc::new(move || hook_budget.effective_deadline());
    let connector = ()
        .chain(CancellableSocketConnector::otlp(
            cancel.clone(),
            budget.effective_deadline(),
            Some(hook),
        ))
        .chain(ureq::unversioned::transport::RustlsConnector::default());
    ureq::Agent::with_parts(config_builder, connector, pinned)
}

#[allow(clippy::too_many_arguments)]
fn build_request(
    config: &SignalConfig,
    body: &EncodedBody,
    url: &str,
) -> Result<ureq::http::Request<Vec<u8>>, OtelError> {
    let mut request = ureq::http::Request::builder()
        .method("POST")
        .uri(url)
        .body(body.bytes.clone())
        .map_err(|_| signal_error(ErrorCode::Internal, "failed to build request", body.signal))?;
    let set = |request: &mut ureq::http::Request<Vec<u8>>,
               name: &str,
               value: &[u8],
               sensitive: bool|
     -> Result<(), OtelError> {
        let header_name = ureq::http::HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
            signal_error(
                ErrorCode::Internal,
                "invalid internal header name",
                body.signal,
            )
        })?;
        let mut header_value = ureq::http::HeaderValue::from_bytes(value).map_err(|_| {
            signal_error(
                ErrorCode::Internal,
                "invalid internal header value",
                body.signal,
            )
        })?;
        header_value.set_sensitive(sensitive);
        request.headers_mut().insert(header_name, header_value);
        Ok(())
    };
    let media = config.protocol.media_type();
    set(&mut request, "content-type", media.as_bytes(), false)?;
    set(&mut request, "accept", media.as_bytes(), false)?;
    set(&mut request, "accept-encoding", b"identity", false)?;
    let user_agent = concat!("vaeljs-otlp/", env!("CARGO_PKG_VERSION"));
    set(&mut request, "user-agent", user_agent.as_bytes(), false)?;
    set(
        &mut request,
        "content-length",
        body.bytes.len().to_string().as_bytes(),
        false,
    )?;
    match config.compression {
        Compression::Gzip => set(&mut request, "content-encoding", b"gzip", false)?,
        Compression::None => {}
    }
    for header in config.headers.iter() {
        set(
            &mut request,
            header.name.as_str(),
            header.value.as_bytes(),
            true,
        )?;
    }
    Ok(request)
}

fn attempt_once(
    config: &SignalConfig,
    body: &EncodedBody,
    budget: &Budget,
    cancel: &FetchCancelToken,
    attempt_index: u32,
) -> Result<AttemptReply, OtelError> {
    let signal = body.signal;
    if cancel.is_cancelled() || budget.remaining().is_none() {
        return Err(signal_error(
            ErrorCode::Timeout,
            "exporter request timed out",
            signal,
        ));
    }
    let addrs = resolve_attempt(config, budget, cancel, signal)?;
    if cancel.is_cancelled() || budget.remaining().is_none() {
        return Err(signal_error(
            ErrorCode::Timeout,
            "exporter request timed out",
            signal,
        ));
    }
    let netloc_host = if config.endpoint.host.contains(':') {
        format!("[{}]", config.endpoint.host)
    } else {
        config.endpoint.host.clone()
    };
    let pinned = PinnedResolver {
        expected_netloc: format!("{netloc_host}:{}", config.endpoint.port),
        addrs,
    };
    let remaining = budget
        .remaining()
        .ok_or_else(|| signal_error(ErrorCode::Timeout, "exporter request timed out", signal))?;
    let agent = build_agent(config, budget, cancel, pinned, remaining);
    let request = build_request(config, body, config.endpoint.url.as_str())?;
    let request = agent
        .configure_request(request)
        .timeout_global(Some(remaining))
        .build();
    let response = match agent.run(request) {
        Ok(response) => response,
        Err(err) => {
            let mapped = map_ureq_error(err, signal, cancel, budget);
            return Err(mapped);
        }
    };
    let status = response.status().as_u16();
    let headers = parse_response_headers(&response, signal)?;
    if status != 200 {
        let retryable = is_retryable_status(status);
        drop(response);
        if retryable {
            return Ok(AttemptReply::Retryable {
                status,
                retry_after: headers.retry_after,
                attempt_index,
            });
        }
        return Err(http_error(status, signal));
    }
    validate_success_headers(&headers, body.protocol, signal)?;
    let declared = headers.content_length;
    let response_body = read_success_body(response, declared, budget, cancel, signal)?;
    if cancel.is_cancelled() || budget.remaining().is_none() {
        return Err(signal_error(
            ErrorCode::Timeout,
            "exporter request timed out",
            signal,
        ));
    }
    if headers.content_type.is_none()
        && !(body.protocol == Protocol::Protobuf && response_body.is_empty())
    {
        return Err(signal_error(
            ErrorCode::Response,
            "collector success response missing Content-Type",
            signal,
        ));
    }
    match decode_success(signal, body.protocol, &response_body, body.item_count) {
        Ok(decoded) => Ok(AttemptReply::Success {
            warnings: decoded.warnings,
        }),
        Err(err) if err.code() == ErrorCode::Partial => Err(err),
        Err(_) => Err(signal_error(
            ErrorCode::Response,
            "invalid collector acknowledgement",
            signal,
        )),
    }
}

enum AttemptReply {
    Success {
        warnings: bool,
    },
    Retryable {
        status: u16,
        retry_after: Vec<String>,
        attempt_index: u32,
    },
}

/// Result of one bounded send, including extra POST attempt count.
pub(crate) struct SendReport {
    pub(crate) result: Result<SendOutcome, OtelError>,
    pub(crate) retries: u32,
}

/// Sends one encoded body through the bounded retry policy.
pub(crate) fn send(
    config: &SignalConfig,
    body: &EncodedBody,
    budget: &Budget,
    cancel: &FetchCancelToken,
) -> SendReport {
    let mut retries = 0u32;
    let result = send_inner(config, body, budget, cancel, &mut retries);
    SendReport { result, retries }
}

fn send_inner(
    config: &SignalConfig,
    body: &EncodedBody,
    budget: &Budget,
    cancel: &FetchCancelToken,
    retries: &mut u32,
) -> Result<SendOutcome, OtelError> {
    let signal = body.signal;
    let mut attempt = 0u32;
    let mut last_status = 0u16;
    let mut retry_header_values: Vec<String> = Vec::new();
    loop {
        if cancel.is_cancelled() || budget.remaining().is_none() {
            return Err(signal_error(
                ErrorCode::Timeout,
                "exporter request timed out",
                signal,
            ));
        }
        if attempt > 0 {
            *retries = retries.saturating_add(1);
            let wall_now = budget.wall_now();
            let now = Instant::now();
            let parsed = parse_retry_after_values(
                retry_header_values.iter().map(String::as_str),
                wall_now,
                now,
            );
            let delay = {
                let mut jitter = budget.jitter.lock().unwrap_or_else(|e| e.into_inner());
                retry_delay(attempt - 1, parsed, &mut **jitter)
            };
            let Some(delay) = delay else {
                return Err(http_error(last_status, signal));
            };
            let Some(target) = Instant::now().checked_add(delay) else {
                return Err(http_error(last_status, signal));
            };
            if target > budget.effective_deadline() {
                return Err(http_error(last_status, signal));
            }
            if !delay.is_zero() {
                match budget.wait_interruptible(delay, cancel) {
                    WaitOutcome::Done => {}
                    WaitOutcome::Cancelled => {
                        return Err(signal_error(
                            ErrorCode::Timeout,
                            "exporter request cancelled",
                            signal,
                        ));
                    }
                    WaitOutcome::Expired => return Err(http_error(last_status, signal)),
                }
            }
        }
        let reply = attempt_once(config, body, budget, cancel, attempt)?;
        match reply {
            AttemptReply::Success { warnings } => {
                return Ok(SendOutcome::Accepted { warnings });
            }
            AttemptReply::Retryable {
                status,
                retry_after,
                attempt_index,
            } => {
                last_status = status;
                retry_header_values = retry_after;
                let next_attempt = attempt_index + 1;
                if next_attempt >= MAX_ATTEMPTS {
                    return Err(http_error(status, signal));
                }
                attempt = next_attempt;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::otel::config::{Endpoint, HeaderPair, SignalConfig};
    use std::sync::Arc;
    use url::Url;
    use zeroize::Zeroizing;

    fn test_config(compression: Compression) -> SignalConfig {
        let url = Url::parse("https://collector.example/v1/logs").unwrap();
        SignalConfig {
            endpoint: Endpoint {
                url,
                origin: "https://collector.example:443".to_owned(),
                host: "collector.example".to_owned(),
                port: 443,
                scheme_http: false,
                loopback: false,
                literal_ips: None,
            },
            headers: Arc::new(vec![HeaderPair {
                name: Zeroizing::new("X-Trace-Token".to_owned()),
                value: Zeroizing::new("synthetic-secret-CANARY".to_owned()),
            }]),
            protocol: Protocol::Json,
            compression,
            timeout_ms: 1000,
        }
    }

    #[test]
    fn request_headers_are_exact_and_custom_values_are_sensitive() {
        let config = test_config(Compression::Gzip);
        let body = EncodedBody {
            bytes: b"payload".to_vec(),
            signal: Signal::Logs,
            protocol: Protocol::Json,
            item_count: 1,
        };
        let request = build_request(&config, &body, config.endpoint.url.as_str()).unwrap();
        assert_eq!(request.method(), "POST");
        assert_eq!(
            request.uri().to_string(),
            "https://collector.example/v1/logs"
        );
        let headers = request.headers();
        assert_eq!(headers.get("content-type").unwrap(), "application/json");
        assert_eq!(headers.get("accept").unwrap(), "application/json");
        assert_eq!(headers.get("accept-encoding").unwrap(), "identity");
        assert_eq!(headers.get("content-length").unwrap(), "7");
        assert_eq!(headers.get("content-encoding").unwrap(), "gzip");
        assert!(
            headers
                .get("user-agent")
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("vaeljs-otlp/")
        );
        let custom = headers.get("x-trace-token").unwrap();
        assert_eq!(custom.to_str().unwrap(), "synthetic-secret-CANARY");
        assert!(custom.is_sensitive());
        assert!(!format!("{request:?}").contains("synthetic-secret-CANARY"));

        let config = test_config(Compression::None);
        let request = build_request(&config, &body, config.endpoint.url.as_str()).unwrap();
        assert!(request.headers().get("content-encoding").is_none());
    }

    #[test]
    fn budget_wall_clock_seam_and_shortening_predicate() {
        let fixed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let now = Instant::now();
        let deadline = now + Duration::from_millis(50);
        let shorter = now + Duration::from_millis(10);
        let budget = Budget::new(deadline)
            .with_wall_now(Arc::new(move || fixed))
            .with_shorten(Arc::new(move || Some(shorter)));
        assert_eq!(budget.wall_now(), fixed);
        assert_eq!(budget.effective_deadline(), shorter);
        assert!(budget.remaining().is_some());
    }
}
