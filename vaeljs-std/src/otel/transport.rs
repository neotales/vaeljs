//! Guarded OTLP/HTTP transport with a self-contained HTTP/1.1 wire path.
//!
//! One hard monotonic budget covers encoding-independent request time, DNS,
//! every resolved address, TCP/TLS, request write, response headers/body,
//! response validation and retry waits. No redirect, proxy, cookie jar, idle
//! connection pool, ambient DNS re-resolution, or error-body read is used.
//! The request writer serializes headers directly into a zeroizing buffer and
//! never emits dependency wire-trace records, so collector credentials cannot
//! leak through a host `log`/`tracing` subscriber.

use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use rustls_pki_types::ServerName;
use zeroize::Zeroizing;

use super::config::{Compression, Protocol, SignalConfig, is_otlp_public_ip};
use super::error::{ErrorCode, OtelError};
use super::model::Signal;
use super::retry::{
    JitterSource, MAX_ATTEMPTS, is_retryable_status, parse_retry_after_values, retry_delay,
};
use super::wire::decode_success;
use crate::fetch::FetchCancelToken;
use crate::fetch::connect_addrs_with_deadline_hook;
use crate::fetch::security::resolve_otlp_host;

const MAX_SUCCESS_BODY: usize = 64 * 1024;
const MAX_RESPONSE_HEADERS: usize = 256;
const MAX_RESPONSE_HEADER_BYTES: usize = 64 * 1024;
const MAX_DNS_TIME: Duration = Duration::from_secs(10);
const MAX_CONNECT_TIME: Duration = Duration::from_secs(3);
const IO_SLICE: Duration = Duration::from_millis(50);
const MAX_INTERIM_RESPONSES: usize = 4;
const MAX_CHUNK_LINE_BYTES: usize = 4096;
const MAX_TRAILER_BYTES: usize = 64 * 1024;
const MAX_TRAILER_LINES: usize = 256;

type HeaderList = Vec<(String, Vec<u8>)>;
type ParsedHead = (u16, HeaderList);
type ParsedHeadWithRest = (u16, HeaderList, Vec<u8>);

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

fn signal_error(code: ErrorCode, message: &'static str, signal: Signal) -> OtelError {
    OtelError::new(code, message).with_signal(signal)
}

fn http_error(status: u16, signal: Signal) -> OtelError {
    OtelError::new(ErrorCode::Http, "collector returned an error status")
        .with_signal(signal)
        .with_status(status)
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
        let deadline_hook = || budget.effective_deadline();
        resolve_otlp_host(
            &endpoint.host,
            endpoint.port,
            Some(cancel.flag()),
            dns_deadline,
            Some(&deadline_hook),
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

/// Socket wrapper that applies the live monotonic budget and cancellation at
/// every read/write in bounded slices.
struct OtlpIo {
    stream: TcpStream,
    cancel: FetchCancelToken,
    budget: Budget,
}

impl OtlpIo {
    fn new(stream: TcpStream, cancel: FetchCancelToken, budget: Budget) -> io::Result<Self> {
        let _ = stream.set_nodelay(true);
        stream.set_read_timeout(Some(IO_SLICE))?;
        stream.set_write_timeout(Some(IO_SLICE))?;
        Ok(Self {
            stream,
            cancel,
            budget,
        })
    }

    fn check(&self) -> io::Result<()> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "request cancelled",
            ));
        }
        if self.budget.remaining().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "request deadline expired",
            ));
        }
        Ok(())
    }

    fn set_timeouts(&self) -> io::Result<()> {
        let remaining = self
            .budget
            .remaining()
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "request deadline expired"))?;
        let slice = remaining.min(IO_SLICE).max(Duration::from_millis(1));
        self.stream.set_read_timeout(Some(slice))?;
        self.stream.set_write_timeout(Some(slice))?;
        Ok(())
    }
}

impl Drop for OtlpIo {
    fn drop(&mut self) {
        self.cancel.clear_stream();
    }
}

impl Read for OtlpIo {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            self.check()?;
            self.set_timeouts()?;
            match self.stream.read(buf) {
                Ok(n) => {
                    self.check()?;
                    return Ok(n);
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::Interrupted
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(err) => {
                    self.check()?;
                    return Err(err);
                }
            }
        }
    }
}

impl Write for OtlpIo {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            self.check()?;
            self.set_timeouts()?;
            match self.stream.write(buf) {
                Ok(n) => {
                    self.check()?;
                    return Ok(n);
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::Interrupted
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(err) => {
                    self.check()?;
                    return Err(err);
                }
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.check()?;
        self.stream.flush()
    }
}

enum HttpStream {
    Plain(OtlpIo),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, OtlpIo>>),
}

impl Read for HttpStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(io) => io.read(buf),
            Self::Tls(tls) => tls.read(buf),
        }
    }
}

impl Write for HttpStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(io) => io.write(buf),
            Self::Tls(tls) => tls.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(io) => io.flush(),
            Self::Tls(tls) => tls.flush(),
        }
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    Arc::clone(CONFIG.get_or_init(|| {
        let root_store = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("ring provider supports the safe default protocol versions")
            .with_root_certificates(root_store)
            .with_no_client_auth();
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Arc::new(cfg)
    }))
}

fn server_name(host: &str, signal: Signal) -> Result<ServerName<'static>, OtelError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ServerName::IpAddress(ip.into()));
    }
    let trimmed = host.trim_end_matches('.');
    ServerName::try_from(trimmed.to_owned())
        .map_err(|_| signal_error(ErrorCode::Tls, "invalid collector TLS name", signal))
}

fn map_connect_fetch_error(err: crate::fetch::FetchError, signal: Signal) -> OtelError {
    match err {
        crate::fetch::FetchError::Cancelled => {
            signal_error(ErrorCode::Timeout, "exporter request cancelled", signal)
        }
        crate::fetch::FetchError::Timeout { .. } | crate::fetch::FetchError::DnsTimeout { .. } => {
            signal_error(ErrorCode::Timeout, "exporter request timed out", signal)
        }
        crate::fetch::FetchError::SsrfBlocked { .. } => {
            signal_error(ErrorCode::Policy, "destination blocked by policy", signal)
        }
        _ => signal_error(ErrorCode::Network, "collector connection failed", signal),
    }
}

fn map_io_error(
    err: &io::Error,
    cancel: &FetchCancelToken,
    budget: &Budget,
    signal: Signal,
    message: &'static str,
    tls: bool,
) -> OtelError {
    if cancel.is_cancelled() || budget.remaining().is_none() {
        return signal_error(ErrorCode::Timeout, "exporter request timed out", signal);
    }
    if matches!(
        err.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::ConnectionAborted
    ) {
        return signal_error(ErrorCode::Timeout, "exporter request timed out", signal);
    }
    if tls
        && err
            .get_ref()
            .is_some_and(|inner| inner.is::<rustls::Error>())
    {
        return signal_error(ErrorCode::Tls, "collector TLS failure", signal);
    }
    signal_error(ErrorCode::Network, message, signal)
}

fn open_stream(
    config: &SignalConfig,
    addrs: &[SocketAddr],
    budget: &Budget,
    cancel: &FetchCancelToken,
    signal: Signal,
) -> Result<HttpStream, OtelError> {
    if cancel.is_cancelled() || budget.remaining().is_none() {
        return Err(signal_error(
            ErrorCode::Timeout,
            "exporter request timed out",
            signal,
        ));
    }
    let effective = budget.effective_deadline();
    let connect_deadline = Instant::now()
        .checked_add(MAX_CONNECT_TIME)
        .map_or(effective, |cap| cap.min(effective));
    let deadline_hook = || budget.effective_deadline();
    let tcp = connect_addrs_with_deadline_hook(
        addrs,
        connect_deadline,
        cancel,
        "https://collector.invalid/",
        Some(&deadline_hook),
    )
    .map_err(|err| map_connect_fetch_error(err, signal))?;
    cancel
        .attach_stream(&tcp)
        .map_err(|_| signal_error(ErrorCode::Timeout, "exporter request cancelled", signal))?;
    let io = OtlpIo::new(tcp, cancel.clone(), budget.clone()).map_err(|err| {
        map_io_error(
            &err,
            cancel,
            budget,
            signal,
            "collector connection failed",
            false,
        )
    })?;
    if config.endpoint.scheme_http {
        return Ok(HttpStream::Plain(io));
    }
    let name = server_name(&config.endpoint.host, signal)?;
    let mut conn = rustls::ClientConnection::new(tls_config(), name)
        .map_err(|_| signal_error(ErrorCode::Tls, "collector TLS configuration failed", signal))?;
    let mut io = io;
    while conn.is_handshaking() {
        if cancel.is_cancelled() || budget.remaining().is_none() {
            return Err(signal_error(
                ErrorCode::Timeout,
                "exporter request timed out",
                signal,
            ));
        }
        if let Err(err) = conn.complete_io(&mut io) {
            return Err(map_io_error(
                &err,
                cancel,
                budget,
                signal,
                "collector TLS handshake failed",
                true,
            ));
        }
    }
    Ok(HttpStream::Tls(Box::new(rustls::StreamOwned::new(
        conn, io,
    ))))
}

fn decimal_len(mut value: usize) -> usize {
    let mut len = 1;
    while value >= 10 {
        value /= 10;
        len += 1;
    }
    len
}

fn build_request_head(
    config: &SignalConfig,
    body: &EncodedBody,
    signal: Signal,
) -> Result<Zeroizing<Vec<u8>>, OtelError> {
    let host = if config.endpoint.host.contains(':') {
        format!("[{}]", config.endpoint.host)
    } else {
        config.endpoint.host.clone()
    };
    let default_port = if config.endpoint.scheme_http { 80 } else { 443 };
    let host_header = if config.endpoint.port == default_port {
        host
    } else {
        format!("{host}:{}", config.endpoint.port)
    };
    let path = if config.endpoint.url.path().is_empty() {
        "/"
    } else {
        config.endpoint.url.path()
    };
    let media = config.protocol.media_type();
    let version = env!("CARGO_PKG_VERSION");
    for header in config.headers.iter() {
        let name = header.name.as_str();
        let value = header.value.as_str();
        if name.is_empty()
            || !name.bytes().all(crate::fetch::security::is_http_token_char)
            || value.is_empty()
            || value.bytes().any(|b| !(0x20..=0x7e).contains(&b))
        {
            return Err(signal_error(
                ErrorCode::Internal,
                "invalid internal header",
                signal,
            ));
        }
    }
    // Pre-size the head buffer exactly before any credential bytes enter it,
    // so writing headers can never reallocate and copy secrets elsewhere.
    let mut capacity = b"POST ".len()
        + path.len()
        + b" HTTP/1.1\r\n".len()
        + b"Host: ".len()
        + host_header.len()
        + b"\r\n".len()
        + b"Connection: close\r\n".len()
        + b"Content-Type: ".len()
        + media.len()
        + b"\r\n".len()
        + b"Accept: ".len()
        + media.len()
        + b"\r\n".len()
        + b"Accept-Encoding: identity\r\n".len()
        + b"User-Agent: vaeljs-otlp/".len()
        + version.len()
        + b"\r\n".len()
        + b"Content-Length: ".len()
        + decimal_len(body.bytes.len())
        + b"\r\n".len();
    if config.compression == Compression::Gzip {
        capacity += b"Content-Encoding: gzip\r\n".len();
    }
    for header in config.headers.iter() {
        capacity +=
            header.name.as_str().len() + b": ".len() + header.value.as_str().len() + b"\r\n".len();
    }
    capacity += b"\r\n".len();
    let mut head = Zeroizing::new(Vec::with_capacity(capacity));
    write!(
        head,
        "POST {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n"
    )
    .map_err(|_| signal_error(ErrorCode::Internal, "failed to build request", signal))?;
    write!(
        head,
        "Content-Type: {media}\r\nAccept: {media}\r\nAccept-Encoding: identity\r\nUser-Agent: vaeljs-otlp/{version}\r\nContent-Length: {}\r\n",
        body.bytes.len()
    )
    .map_err(|_| signal_error(ErrorCode::Internal, "failed to build request", signal))?;
    if config.compression == Compression::Gzip {
        head.extend_from_slice(b"Content-Encoding: gzip\r\n");
    }
    for header in config.headers.iter() {
        write!(
            head,
            "{}: {}\r\n",
            header.name.as_str(),
            header.value.as_str()
        )
        .map_err(|_| signal_error(ErrorCode::Internal, "failed to build request", signal))?;
    }
    head.extend_from_slice(b"\r\n");
    Ok(head)
}

fn write_request(
    stream: &mut HttpStream,
    config: &SignalConfig,
    body: &EncodedBody,
    budget: &Budget,
    cancel: &FetchCancelToken,
    signal: Signal,
) -> Result<(), OtelError> {
    let head = build_request_head(config, body, signal)?;
    stream.write_all(&head).map_err(|err| {
        map_io_error(
            &err,
            cancel,
            budget,
            signal,
            "collector request write failed",
            false,
        )
    })?;
    stream.write_all(&body.bytes).map_err(|err| {
        map_io_error(
            &err,
            cancel,
            budget,
            signal,
            "collector request write failed",
            false,
        )
    })?;
    stream.flush().map_err(|err| {
        map_io_error(
            &err,
            cancel,
            budget,
            signal,
            "collector request write failed",
            false,
        )
    })?;
    Ok(())
}

struct BufferedResponse<'a> {
    stream: &'a mut HttpStream,
    buf: Vec<u8>,
    pos: usize,
    cancel: FetchCancelToken,
    budget: Budget,
    signal: Signal,
}

impl BufferedResponse<'_> {
    fn read_more(&mut self, max_buffered: usize) -> Result<usize, OtelError> {
        let mut chunk = [0u8; 8192];
        let n = self.stream.read(&mut chunk).map_err(|err| {
            map_io_error(
                &err,
                &self.cancel,
                &self.budget,
                self.signal,
                "collector response read failed",
                false,
            )
        })?;
        if n == 0 {
            if self.cancel.is_cancelled() || self.budget.remaining().is_none() {
                return Err(signal_error(
                    ErrorCode::Timeout,
                    "exporter response read timed out",
                    self.signal,
                ));
            }
            return Ok(0);
        }
        if self.buf.len().saturating_sub(self.pos).saturating_add(n) > max_buffered {
            return Err(signal_error(
                ErrorCode::Response,
                "collector response exceeds limit",
                self.signal,
            ));
        }
        if self.pos >= 4096 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(n)
    }

    fn read_line(&mut self, max_line: usize) -> Result<Vec<u8>, OtelError> {
        loop {
            if let Some(rel) = find_crlf(&self.buf[self.pos..]) {
                if rel > max_line {
                    return Err(signal_error(
                        ErrorCode::Response,
                        "collector response line exceeds limit",
                        self.signal,
                    ));
                }
                let line = self.buf[self.pos..self.pos + rel].to_vec();
                self.pos += rel + 2;
                return Ok(line);
            }
            if self.buf.len().saturating_sub(self.pos) > max_line {
                return Err(signal_error(
                    ErrorCode::Response,
                    "collector response line exceeds limit",
                    self.signal,
                ));
            }
            if self.read_more(max_line.saturating_add(16).max(8192))? == 0 {
                return Err(signal_error(
                    ErrorCode::Response,
                    "unexpected end of collector response",
                    self.signal,
                ));
            }
        }
    }

    fn take_bytes(&mut self, count: usize) -> Result<Vec<u8>, OtelError> {
        let mut out = Vec::with_capacity(count.min(8192));
        while out.len() < count {
            if self.pos < self.buf.len() {
                let take = (count - out.len()).min(self.buf.len() - self.pos);
                out.extend_from_slice(&self.buf[self.pos..self.pos + take]);
                self.pos += take;
                continue;
            }
            let n = self.read_more(1024 * 1024)?;
            if n == 0 {
                return Err(signal_error(
                    ErrorCode::Response,
                    "collector response body truncated",
                    self.signal,
                ));
            }
        }
        Ok(out)
    }
}

fn find_crlf(bytes: &[u8]) -> Option<usize> {
    bytes.windows(2).position(|pair| pair == b"\r\n")
}

fn parse_header_block(head_bytes: &[u8], signal: Signal) -> Result<ParsedHead, OtelError> {
    if head_bytes.iter().enumerate().any(|(i, &b)| {
        (b == b'\r' && head_bytes.get(i + 1) != Some(&b'\n'))
            || (b == b'\n' && (i == 0 || head_bytes.get(i - 1) != Some(&b'\r')))
    }) {
        return Err(signal_error(
            ErrorCode::Response,
            "invalid collector response line endings",
            signal,
        ));
    }
    let mut lines = head_bytes
        .split(|b| *b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let status_line = lines
        .next()
        .ok_or_else(|| signal_error(ErrorCode::Response, "empty collector response", signal))?;
    if !(status_line.starts_with(b"HTTP/1.1 ") || status_line.starts_with(b"HTTP/1.0 ")) {
        return Err(signal_error(
            ErrorCode::Response,
            "invalid collector status line",
            signal,
        ));
    }
    let rest = &status_line[9..];
    if rest.len() < 3 || !rest[..3].iter().all(u8::is_ascii_digit) {
        return Err(signal_error(
            ErrorCode::Response,
            "invalid collector status code",
            signal,
        ));
    }
    let status = u16::from(rest[0] - b'0') * 100
        + u16::from(rest[1] - b'0') * 10
        + u16::from(rest[2] - b'0');
    if !(100..=599).contains(&status) {
        return Err(signal_error(
            ErrorCode::Response,
            "invalid collector status code",
            signal,
        ));
    }
    let mut headers = Vec::new();
    let mut total_bytes = 0usize;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if headers.len() >= MAX_RESPONSE_HEADERS {
            return Err(signal_error(
                ErrorCode::Response,
                "collector response has too many headers",
                signal,
            ));
        }
        if line[0] == b' ' || line[0] == b'\t' {
            return Err(signal_error(
                ErrorCode::Response,
                "collector response has folded header",
                signal,
            ));
        }
        let Some(colon) = line.iter().position(|b| *b == b':') else {
            return Err(signal_error(
                ErrorCode::Response,
                "invalid collector response header",
                signal,
            ));
        };
        let name_bytes = &line[..colon];
        if name_bytes.is_empty()
            || !name_bytes
                .iter()
                .all(|b| crate::fetch::security::is_http_token_char(*b))
        {
            return Err(signal_error(
                ErrorCode::Response,
                "invalid collector response header name",
                signal,
            ));
        }
        let name = std::str::from_utf8(name_bytes).map_err(|_| {
            signal_error(
                ErrorCode::Response,
                "collector response header name is not UTF-8",
                signal,
            )
        })?;
        let mut value = &line[colon + 1..];
        while let Some(first) = value.first() {
            if *first == b' ' || *first == b'\t' {
                value = &value[1..];
            } else {
                break;
            }
        }
        while let Some(last) = value.last() {
            if *last == b' ' || *last == b'\t' {
                value = &value[..value.len() - 1];
            } else {
                break;
            }
        }
        if value.iter().any(|b| {
            *b == b'\r' || *b == b'\n' || *b == 0 || (*b < 0x20 && *b != b'\t') || *b == 0x7f
        }) {
            return Err(signal_error(
                ErrorCode::Response,
                "invalid collector response header value",
                signal,
            ));
        }
        total_bytes = total_bytes
            .saturating_add(name.len())
            .saturating_add(value.len());
        if total_bytes > MAX_RESPONSE_HEADER_BYTES {
            return Err(signal_error(
                ErrorCode::Response,
                "collector response headers exceed limit",
                signal,
            ));
        }
        headers.push((name.to_owned(), value.to_vec()));
    }
    Ok((status, headers))
}

fn read_response_head(
    stream: &mut HttpStream,
    budget: &Budget,
    cancel: &FetchCancelToken,
    signal: Signal,
) -> Result<ParsedHeadWithRest, OtelError> {
    let mut buffered = BufferedResponse {
        stream,
        buf: Vec::with_capacity(4096),
        pos: 0,
        cancel: cancel.clone(),
        budget: budget.clone(),
        signal,
    };
    let mut interim_count = 0usize;
    loop {
        loop {
            if let Some(_rel) = find_double_crlf(&buffered.buf[buffered.pos..]) {
                break;
            }
            if buffered.buf.len().saturating_sub(buffered.pos) >= MAX_RESPONSE_HEADER_BYTES {
                return Err(signal_error(
                    ErrorCode::Response,
                    "collector response headers exceed limit",
                    signal,
                ));
            }
            if buffered.read_more(MAX_RESPONSE_HEADER_BYTES + 4)? == 0 {
                return Err(signal_error(
                    ErrorCode::Response,
                    "unexpected end of collector response headers",
                    signal,
                ));
            }
        }
        let rel = find_double_crlf(&buffered.buf[buffered.pos..]).expect("checked");
        let head_end = buffered.pos + rel;
        if head_end - buffered.pos > MAX_RESPONSE_HEADER_BYTES {
            return Err(signal_error(
                ErrorCode::Response,
                "collector response headers exceed limit",
                signal,
            ));
        }
        let head_bytes = buffered.buf[buffered.pos..head_end].to_vec();
        buffered.pos = head_end + 4;
        let (status, headers) = parse_header_block(&head_bytes, signal)?;
        let rest: Vec<u8> = buffered.buf[buffered.pos..].to_vec();
        if (100..=199).contains(&status) && status != 101 {
            interim_count += 1;
            if interim_count > MAX_INTERIM_RESPONSES {
                return Err(signal_error(
                    ErrorCode::Response,
                    "too many collector interim responses",
                    signal,
                ));
            }
            buffered.buf = rest;
            buffered.pos = 0;
            continue;
        }
        return Ok((status, headers, rest));
    }
}

fn find_double_crlf(bytes: &[u8]) -> Option<usize> {
    bytes.windows(4).position(|w| w == b"\r\n\r\n")
}

struct ParsedResponseHeaders {
    content_length: Option<u64>,
    content_type: Option<String>,
    content_encoding: Vec<String>,
    retry_after: Vec<String>,
    transfer_encoding: bool,
}

fn parse_response_headers(
    headers: &[(String, Vec<u8>)],
    signal: Signal,
) -> Result<ParsedResponseHeaders, OtelError> {
    let mut content_length: Option<u64> = None;
    let mut content_type: Option<String> = None;
    let mut content_encoding = Vec::new();
    let mut retry_after = Vec::new();
    let mut transfer_encoding = false;
    for (name, value_bytes) in headers {
        let name_lower = name.to_ascii_lowercase();
        let value_str = std::str::from_utf8(value_bytes).map_err(|_| {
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
            "transfer-encoding" => {
                if transfer_encoding {
                    return Err(signal_error(
                        ErrorCode::Response,
                        "conflicting collector response framing",
                        signal,
                    ));
                }
                if !value_str.trim().eq_ignore_ascii_case("chunked") {
                    return Err(signal_error(
                        ErrorCode::Response,
                        "unsupported collector response framing",
                        signal,
                    ));
                }
                transfer_encoding = true;
            }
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
    Ok(())
}

fn parse_chunk_size(line: &[u8], signal: Signal) -> Result<u64, OtelError> {
    let (size_part, ext) = match line.iter().position(|b| *b == b';') {
        Some(idx) => (&line[..idx], Some(&line[idx..])),
        None => (line, None),
    };
    let mut size_part = size_part;
    while let Some(last) = size_part.last() {
        if *last == b' ' || *last == b'\t' {
            size_part = &size_part[..size_part.len() - 1];
        } else {
            break;
        }
    }
    if size_part.is_empty() || !size_part.iter().all(u8::is_ascii_hexdigit) {
        return Err(signal_error(
            ErrorCode::Response,
            "invalid collector chunk size",
            signal,
        ));
    }
    if let Some(ext) = ext
        && ext
            .iter()
            .any(|b| *b == b'\r' || *b == b'\n' || *b == 0 || *b == 0x7f)
    {
        return Err(signal_error(
            ErrorCode::Response,
            "malformed collector chunk extension",
            signal,
        ));
    }
    let text = std::str::from_utf8(size_part)
        .map_err(|_| signal_error(ErrorCode::Response, "invalid collector chunk size", signal))?;
    u64::from_str_radix(text, 16)
        .map_err(|_| signal_error(ErrorCode::Response, "collector chunk size overflow", signal))
}

fn read_success_body(
    stream: &mut HttpStream,
    rest: Vec<u8>,
    headers: &ParsedResponseHeaders,
    declared: Option<u64>,
    budget: &Budget,
    cancel: &FetchCancelToken,
    signal: Signal,
) -> Result<Vec<u8>, OtelError> {
    let mut buffered = BufferedResponse {
        stream,
        buf: rest,
        pos: 0,
        cancel: cancel.clone(),
        budget: budget.clone(),
        signal,
    };
    let out = if headers.transfer_encoding {
        let mut out = Vec::new();
        let mut trailer_bytes = 0usize;
        let mut trailer_lines = 0usize;
        loop {
            let line = buffered.read_line(MAX_CHUNK_LINE_BYTES)?;
            let size = parse_chunk_size(&line, signal)?;
            if size == 0 {
                loop {
                    let trailer = buffered.read_line(MAX_RESPONSE_HEADER_BYTES)?;
                    if trailer.is_empty() {
                        break;
                    }
                    trailer_lines += 1;
                    trailer_bytes = trailer_bytes.saturating_add(trailer.len() + 2);
                    if trailer_lines > MAX_TRAILER_LINES || trailer_bytes > MAX_TRAILER_BYTES {
                        return Err(signal_error(
                            ErrorCode::Response,
                            "collector trailers exceed limit",
                            signal,
                        ));
                    }
                }
                break;
            }
            let size = usize::try_from(size).map_err(|_| {
                signal_error(ErrorCode::Response, "collector chunk too large", signal)
            })?;
            if out.len().saturating_add(size) > MAX_SUCCESS_BODY {
                return Err(signal_error(
                    ErrorCode::Response,
                    "collector success body exceeds limit",
                    signal,
                ));
            }
            let chunk = buffered.take_bytes(size)?;
            out.extend_from_slice(&chunk);
            let term = buffered.take_bytes(2)?;
            if term != b"\r\n" {
                return Err(signal_error(
                    ErrorCode::Response,
                    "malformed collector chunk terminator",
                    signal,
                ));
            }
        }
        out
    } else if let Some(declared) = declared {
        let declared_usize = usize::try_from(declared).map_err(|_| {
            signal_error(
                ErrorCode::Response,
                "collector success body exceeds limit",
                signal,
            )
        })?;
        buffered.take_bytes(declared_usize)?
    } else {
        let mut out = Vec::new();
        while buffered.pos < buffered.buf.len() {
            let avail = buffered.buf.len() - buffered.pos;
            let take = (MAX_SUCCESS_BODY + 1 - out.len()).min(avail);
            out.extend_from_slice(&buffered.buf[buffered.pos..buffered.pos + take]);
            buffered.pos += take;
            if out.len() > MAX_SUCCESS_BODY {
                return Err(signal_error(
                    ErrorCode::Response,
                    "collector success body exceeds limit",
                    signal,
                ));
            }
        }
        loop {
            if out.len() > MAX_SUCCESS_BODY {
                return Err(signal_error(
                    ErrorCode::Response,
                    "collector success body exceeds limit",
                    signal,
                ));
            }
            let mut chunk = [0u8; 8192];
            let n = buffered.stream.read(&mut chunk).map_err(|err| {
                map_io_error(
                    &err,
                    &buffered.cancel,
                    &buffered.budget,
                    signal,
                    "collector response read failed",
                    false,
                )
            })?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..n]);
        }
        if out.len() > MAX_SUCCESS_BODY {
            return Err(signal_error(
                ErrorCode::Response,
                "collector success body exceeds limit",
                signal,
            ));
        }
        out
    };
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
    let mut stream = open_stream(config, &addrs, budget, cancel, signal)?;
    write_request(&mut stream, config, body, budget, cancel, signal)?;
    let (status, header_bytes, rest) = read_response_head(&mut stream, budget, cancel, signal)?;
    let headers = parse_response_headers(&header_bytes, signal)?;
    if status != 200 {
        let retryable = is_retryable_status(status);
        drop(stream);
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
    let response_body = read_success_body(
        &mut stream,
        rest,
        &headers,
        declared,
        budget,
        cancel,
        signal,
    )?;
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
    fn otlp_transport_uses_self_contained_wire_path_without_ureq() {
        let source = include_str!("transport.rs");
        assert!(!source.contains(concat!("u", "req::")));
        assert!(!source.contains(concat!("use u", "req")));
        assert!(!source.contains(concat!("u", "req_proto")));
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
        assert_eq!(budget.effective_deadline(), shorter);
        assert!(budget.remaining().is_some());
    }

    #[test]
    fn request_head_serializes_headers_into_zeroizing_buffer() {
        let config = test_config(Compression::Gzip);
        let body = EncodedBody {
            bytes: b"payload".to_vec(),
            signal: Signal::Logs,
            protocol: Protocol::Json,
            item_count: 1,
        };
        let head = build_request_head(&config, &body, Signal::Logs).unwrap();
        let text = std::str::from_utf8(&head).unwrap();
        assert!(text.starts_with("POST /v1/logs HTTP/1.1\r\n"));
        assert!(text.contains("Content-Type: application/json\r\n"));
        assert!(text.contains("Accept: application/json\r\n"));
        assert!(text.contains("Accept-Encoding: identity\r\n"));
        assert!(text.contains("Content-Length: 7\r\n"));
        assert!(text.contains("Content-Encoding: gzip\r\n"));
        assert!(text.contains("X-Trace-Token: synthetic-secret-CANARY\r\n"));
        assert!(text.ends_with("\r\n\r\n"));
        assert_eq!(
            head.len(),
            head.capacity(),
            "request head must not reallocate"
        );
        let config = test_config(Compression::None);
        let head = build_request_head(&config, &body, Signal::Logs).unwrap();
        assert!(
            !std::str::from_utf8(&head)
                .unwrap()
                .contains("Content-Encoding:")
        );
        assert_eq!(
            head.len(),
            head.capacity(),
            "request head must not reallocate"
        );
    }

    #[test]
    fn chunk_line_limit_rejects_oversized_crlf_line_in_single_chunk() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let (_server, _) = listener.accept().unwrap();
        let budget = Budget::new(Instant::now() + Duration::from_secs(5));
        let cancel = FetchCancelToken::new();
        let io = OtlpIo::new(client, cancel.clone(), budget.clone()).unwrap();
        let mut stream = HttpStream::Plain(io);
        let mut buf = vec![b'a'; MAX_CHUNK_LINE_BYTES + 1];
        buf.extend_from_slice(b"\r\n");
        let mut buffered = BufferedResponse {
            stream: &mut stream,
            buf,
            pos: 0,
            cancel,
            budget,
            signal: Signal::Logs,
        };
        let err = buffered.read_line(MAX_CHUNK_LINE_BYTES).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Response);
    }

    #[test]
    fn response_parser_rejects_bad_framing_and_accepts_chunked() {
        let (status, headers, rest) = read_response_head_from_bytes(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nabc",
        )
        .unwrap();
        assert_eq!(status, 200);
        assert!(headers.iter().any(|(n, _)| n == "Transfer-Encoding"));
        assert_eq!(rest, b"abc");
        assert!(
            read_response_head_from_bytes(
                b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n"
            )
            .is_err()
        );
    }

    fn read_response_head_from_bytes(bytes: &[u8]) -> Result<ParsedHeadWithRest, OtelError> {
        if let Some(rel) = find_double_crlf(bytes) {
            let (status, headers) = parse_header_block(&bytes[..rel], Signal::Logs)?;
            let parsed = parse_response_headers(&headers, Signal::Logs)?;
            let _ = parsed.retry_after;
            return Ok((status, headers, bytes[rel + 4..].to_vec()));
        }
        Err(signal_error(ErrorCode::Response, "bad", Signal::Logs))
    }
}
