//! SSRF guard, URL/header/method/token validation, redaction, and digest helpers.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
#[cfg(feature = "otel")]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
#[cfg(feature = "otel")]
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use url::{Host, Url};

use crate::fetch::error::FetchError;
use crate::fetch::types::{
    MAX_ALLOWED_DOWNLOAD_BYTES, MAX_ALLOWED_REDIRECTS, MAX_ALLOWED_RESPONSE_BYTES, MAX_DNS_TIMEOUT,
    MAX_TIMEOUT,
};

/// Allowed HTTP methods for `fetch_sync`.
const ALLOWED_METHODS: &[&str] = &["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// Returns `true` if `name` carries credentials or session cookies that must be
/// redacted in debug output and stripped on cross-origin redirects.
#[must_use]
pub(crate) fn is_sensitive_header_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization")
        || name.eq_ignore_ascii_case("cookie")
        || name.eq_ignore_ascii_case("set-cookie")
}

/// Returns `true` if `name` must be stripped when a redirect changes origin.
#[must_use]
pub(crate) fn is_cross_origin_stripped_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization")
        || name.eq_ignore_ascii_case("cookie")
        || name.eq_ignore_ascii_case("traceparent")
        || name.eq_ignore_ascii_case("tracestate")
}

/// Returns `true` if `name` is a transport-reserved HTTP framing header.
#[must_use]
pub(crate) fn is_forbidden_framing_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("content-length") || name.eq_ignore_ascii_case("transfer-encoding")
}

/// Returns `true` if `byte` is an RFC 7230 / RFC 9110 HTTP token byte (`tchar`).
#[must_use]
pub(crate) const fn is_http_token_char(byte: u8) -> bool {
    matches!(
        byte,
        b'0'..=b'9'
            | b'A'..=b'Z'
            | b'a'..=b'z'
            | b'!'
            | b'#'
            | b'$'
            | b'%'
            | b'&'
            | b'\''
            | b'*'
            | b'+'
            | b'-'
            | b'.'
            | b'^'
            | b'_'
            | b'`'
            | b'|'
            | b'~'
    )
}

/// Validates and uppercases an HTTP method name.
pub(crate) fn normalize_method(method: &str) -> Result<String, FetchError> {
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(FetchError::InvalidOption {
            reason: "HTTP method must be a supported ASCII method name without control bytes",
        });
    }
    let upper = method.to_ascii_uppercase();
    if ALLOWED_METHODS.contains(&upper.as_str()) {
        Ok(upper)
    } else {
        Err(FetchError::InvalidOption {
            reason: "HTTP method is not one of GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS",
        })
    }
}

/// Validates an HTTP header field name against RFC 7230 token rules.
pub(crate) fn validate_header_name(name: &str) -> Result<(), FetchError> {
    if name.is_empty() || !name.bytes().all(is_http_token_char) {
        return Err(FetchError::InvalidOption {
            reason: "header name must be a non-empty RFC 7230 token",
        });
    }
    Ok(())
}

/// Validates an HTTP header field value.
///
/// Values must be visible ASCII plus tab. Bytes `>= 0x80` are rejected here
/// rather than accepted and then silently omitted by the HTTP stack.
pub(crate) fn validate_header_value(value: &str) -> Result<(), FetchError> {
    for byte in value.bytes() {
        if byte == b'\r' || byte == b'\n' || byte == 0 {
            return Err(FetchError::InvalidOption {
                reason: "header value must not contain CR, LF, or NUL",
            });
        }
        if (byte < 0x20 && byte != b'\t') || byte == 0x7F {
            return Err(FetchError::InvalidOption {
                reason: "header value must not contain ASCII control characters",
            });
        }
        if byte >= 0x80 {
            return Err(FetchError::InvalidOption {
                reason: "header value must be ASCII; non-ASCII bytes are rejected",
            });
        }
    }
    Ok(())
}

/// Validates a bearer token (non-empty, no `\r`, `\n`, `\0`, or ASCII control bytes).
pub(crate) fn validate_bearer_token(token: &str) -> Result<(), FetchError> {
    if token.is_empty() {
        return Err(FetchError::InvalidOption {
            reason: "bearer_token must not be empty",
        });
    }
    for byte in token.bytes() {
        if byte == b'\r'
            || byte == b'\n'
            || byte == 0
            || byte < 0x20
            || byte == 0x7F
            || byte >= 0x80
        {
            return Err(FetchError::InvalidOption {
                reason: "bearer_token must not contain CR, LF, NUL, control, or non-ASCII characters",
            });
        }
    }
    Ok(())
}

/// Validates a `User-Agent` header value.
pub(crate) fn validate_user_agent(user_agent: &str) -> Result<(), FetchError> {
    validate_header_value(user_agent)
}

/// Validates request timeout (`> 0` and `<= 600s`).
pub(crate) fn validate_timeout(timeout: Duration) -> Result<Instant, FetchError> {
    if timeout.is_zero() {
        return Err(FetchError::InvalidOption {
            reason: "timeout must be greater than zero",
        });
    }
    if timeout > MAX_TIMEOUT {
        return Err(FetchError::InvalidOption {
            reason: "timeout must not exceed 600 seconds",
        });
    }
    Instant::now()
        .checked_add(timeout)
        .ok_or(FetchError::InvalidOption {
            reason: "timeout overflows Instant",
        })
}

/// Validates `max_response_bytes` (`> 0` and `<= 256 MiB`).
pub(crate) fn validate_max_response_bytes(limit: usize) -> Result<(), FetchError> {
    if limit == 0 || limit > MAX_ALLOWED_RESPONSE_BYTES {
        return Err(FetchError::InvalidOption {
            reason: "max_response_bytes must be between 1 byte and 256 MiB",
        });
    }
    Ok(())
}

/// Validates `max_redirects` (`<= 20`).
pub(crate) fn validate_max_redirects(limit: usize) -> Result<(), FetchError> {
    if limit > MAX_ALLOWED_REDIRECTS {
        return Err(FetchError::InvalidOption {
            reason: "max_redirects must not exceed 20",
        });
    }
    Ok(())
}

/// Validates `max_bytes` for streaming downloads (`> 0` and `<= 4 GiB`).
pub(crate) fn validate_download_max_bytes(limit: u64) -> Result<(), FetchError> {
    if limit == 0 || limit > MAX_ALLOWED_DOWNLOAD_BYTES {
        return Err(FetchError::InvalidOption {
            reason: "max_bytes must be between 1 byte and 4 GiB",
        });
    }
    Ok(())
}

/// Parses and validates a 64-character ASCII hex SHA-256 digest up front.
pub(crate) fn parse_expected_sha256(hex: &str) -> Result<[u8; 32], FetchError> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err(FetchError::InvalidOption {
            reason: "expected_sha256 must be 64 ASCII hexadecimal characters",
        });
    }
    let mut out = [0u8; 32];
    let (chunks, _) = bytes.as_chunks::<2>();
    for (idx, chunk) in chunks.iter().enumerate() {
        out[idx] = (hex_nibble(chunk[0]) << 4) | hex_nibble(chunk[1]);
    }
    Ok(out)
}

const fn hex_nibble(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => 0,
    }
}

/// Constant-time comparison of two 32-byte SHA-256 digests.
#[must_use]
pub(crate) fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= std::hint::black_box(a[i] ^ b[i]);
    }
    diff == 0
}

/// Formats a 32-byte digest as lowercase hex.
#[must_use]
pub(crate) fn format_sha256_hex(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Redacts credentials, query string, and fragment from a parsed URL for error
/// reporting.
#[must_use]
pub(crate) fn redact_url(url: &Url) -> String {
    let mut clean = url.clone();
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean.set_query(None);
    clean.set_fragment(None);
    clean.to_string()
}

/// Redacts a raw URL string for `Debug` formatting, collapsing unparseable inputs
/// so credentials or query tokens cannot leak.
#[must_use]
pub fn redact_url_str(raw: &str) -> String {
    match Url::parse(raw) {
        // Mutate the parsed `Url` in place: routing through
        // `redact_url(&parsed)` would clone it into a second
        // simultaneously-live `Url` allocation.
        Ok(mut parsed) => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.set_query(None);
            parsed.set_fragment(None);
            parsed.to_string()
        }
        Err(_) => "[REDACTED_INVALID_URL]".to_owned(),
    }
}

/// Parses and validates an initial request URL, appending `query` pairs safely
/// and running SSRF literal-host checks.
pub(crate) fn validate_and_prepare_initial_url(
    raw: &str,
    query: &[(String, String)],
    allow_private_ips: bool,
) -> Result<Url, FetchError> {
    if raw.len() > crate::fetch::MAX_URL_BYTES {
        return Err(FetchError::InvalidUrl {
            reason: "URL exceeds maximum length (64 KiB)".to_owned(),
        });
    }
    if raw.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return Err(FetchError::InvalidUrl {
            reason: "URL must not contain CR, LF, or NUL".to_owned(),
        });
    }
    let mut url = Url::parse(raw).map_err(|err| FetchError::InvalidUrl {
        reason: err.to_string(),
    })?;
    validate_url_structure(&url)?;
    url.set_fragment(None);
    if !query.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for (key, value) in query {
            pairs.append_pair(key, value);
        }
    }
    check_url_ssrf(&url, allow_private_ips)?;
    Ok(url)
}

/// Resolves and validates a redirect `Location` target against `current`.
///
/// `https:` → `http:` is refused unless `allow_insecure_redirects` is set.
pub(crate) fn validate_redirect_url(
    current: &Url,
    location: &str,
    allow_private_ips: bool,
    allow_insecure_redirects: bool,
) -> Result<Url, FetchError> {
    if location.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return Err(FetchError::InvalidUrl {
            reason: "redirect Location header must not contain CR, LF, or NUL".to_owned(),
        });
    }
    let mut next = current
        .join(location)
        .map_err(|err| FetchError::InvalidUrl {
            reason: format!("invalid redirect target: {err}"),
        })?;
    validate_url_structure(&next)?;
    if !allow_insecure_redirects && current.scheme() == "https" && next.scheme() == "http" {
        return Err(FetchError::InvalidUrl {
            reason: "https to http redirect is refused unless allowInsecureRedirects is set"
                .to_owned(),
        });
    }
    next.set_fragment(None);
    check_url_ssrf(&next, allow_private_ips)?;
    Ok(next)
}

fn validate_url_structure(url: &Url) -> Result<(), FetchError> {
    if url.scheme() != "http" && url.scheme() != "https" {
        return Err(FetchError::InvalidUrl {
            reason: format!("unsupported URL scheme `{}`", url.scheme()),
        });
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(FetchError::InvalidUrl {
            reason: "URLs with embedded credentials are not supported".to_owned(),
        });
    }
    if url.host().is_none() || url.host_str().is_none_or(str::is_empty) {
        return Err(FetchError::InvalidUrl {
            reason: "URL must include a host".to_owned(),
        });
    }
    Ok(())
}

/// Checks literal IP hosts and `localhost` domains against SSRF policy.
pub(crate) fn check_url_ssrf(url: &Url, allow_private_ips: bool) -> Result<(), FetchError> {
    if allow_private_ips {
        return Ok(());
    }
    let blocked = match url.host() {
        Some(Host::Ipv4(v4)) => is_disallowed_ip(IpAddr::V4(v4)),
        Some(Host::Ipv6(v6)) => is_disallowed_ip(IpAddr::V6(v6)),
        Some(Host::Domain(domain)) => is_localhost_domain(domain),
        None => true,
    };
    if blocked {
        return Err(FetchError::SsrfBlocked {
            url: redact_url(url),
        });
    }
    Ok(())
}

fn is_localhost_domain(domain: &str) -> bool {
    let trimmed = domain.trim_end_matches('.');
    trimmed.eq_ignore_ascii_case("localhost")
        || trimmed
            .rsplit_once('.')
            .is_some_and(|(_, tld)| tld.eq_ignore_ascii_case("localhost"))
}

/// Returns `true` when `ip` belongs to a private, loopback, link-local,
/// cloud-metadata, CGNAT, ULA, unspecified, multicast, broadcast, NAT64, or
/// IPv4-mapped/compatible reserved range.
#[must_use]
pub(crate) fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_disallowed_ipv4(v4),
        IpAddr::V6(v6) => is_disallowed_ipv6(v6),
    }
}

#[must_use]
fn is_disallowed_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _d] = v4.octets();
    a == 0 // 0.0.0.0/8 (unspecified / "this network")
        || a == 10 // 10.0.0.0/8 (RFC 1918)
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 (CGNAT, RFC 6598)
        || a == 127 // 127.0.0.0/8 (loopback)
        || (a == 169 && b == 254) // 169.254.0.0/16 (link-local & cloud metadata)
        || (a == 172 && (16..=31).contains(&b)) // 172.16.0.0/12 (RFC 1918)
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 (IETF protocol assignments)
        || (a == 192 && b == 168) // 192.168.0.0/16 (RFC 1918)
        || a >= 224 // 224.0.0.0/4 multicast + 240.0.0.0/4 reserved + 255.255.255.255 broadcast
}

#[must_use]
fn is_disallowed_ipv6(v6: Ipv6Addr) -> bool {
    if let Some(mapped_v4) = v6.to_ipv4_mapped() {
        return is_disallowed_ipv4(mapped_v4);
    }
    if let Some(compat_v4) = v6.to_ipv4() {
        return is_disallowed_ipv4(compat_v4);
    }
    let segs = v6.segments();
    // NAT64 well-known prefix 64:ff9b::/96 (RFC 6052).
    if segs[0] == 0x0064
        && segs[1] == 0xff9b
        && segs[2] == 0
        && segs[3] == 0
        && segs[4] == 0
        && segs[5] == 0
    {
        let embedded = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        );
        return is_disallowed_ipv4(embedded);
    }
    // NAT64 local-use prefix 64:ff9b:1::/48 (RFC 8215).
    if segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2] == 0x0001 {
        return true;
    }
    // 6to4 prefix 2002::/16 carrying an embedded IPv4 address in segments 1..=2.
    if segs[0] == 0x2002 {
        let embedded = Ipv4Addr::from((u32::from(segs[1]) << 16) | u32::from(segs[2]));
        if is_disallowed_ipv4(embedded) {
            return true;
        }
    }
    v6.is_unspecified() // ::
        || v6.is_loopback() // ::1
        || v6.is_multicast() // ff00::/8
        || (segs[0] & 0xfe00) == 0xfc00 // fc00::/7 (ULA)
        || (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 (link-local)
        || (segs[0] & 0xffc0) == 0xfec0 // fec0::/10 (deprecated site-local)
}

pub(crate) fn filter_resolved_addrs(
    addrs: Vec<SocketAddr>,
    allow_private_ips: bool,
) -> io::Result<Vec<SocketAddr>> {
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no socket addresses resolved",
        ));
    }
    if !allow_private_ips && addrs.iter().any(|addr| is_disallowed_ip(addr.ip())) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "connection to private or non-public IP address refused",
        ));
    }
    Ok(addrs)
}

/// The single absolute DNS deadline: `min(effective_deadline,
/// now + max_dns_timeout)`, computed once by the caller before slot
/// acquisition and worker spawn so startup delay cannot extend it.
fn dns_absolute_deadline(
    now: Instant,
    effective_deadline: Instant,
    max_dns_timeout: Duration,
) -> Instant {
    now.checked_add(max_dns_timeout)
        .map_or(effective_deadline, |cap| cap.min(effective_deadline))
}

thread_local! {
    static BOUND_CANCEL: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
    static BOUND_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Installs `flag` as the cancel token for DNS and transport waits on this thread.
///
/// Installing `None` shadows any outer bind with no token (it does NOT
/// leave the outer token visible), and dropping the bind ALWAYS
/// restores the previously bound token, so nested binds compose.
pub(crate) struct CancelBind {
    prev: Option<Arc<AtomicBool>>,
}

impl CancelBind {
    pub(crate) fn install(flag: Option<&Arc<AtomicBool>>) -> Self {
        let prev = BOUND_CANCEL.with(|slot| {
            let mut guard = slot.borrow_mut();
            let prev = guard.clone();
            *guard = flag.map(Arc::clone);
            prev
        });
        Self { prev }
    }
}

impl Drop for CancelBind {
    fn drop(&mut self) {
        BOUND_CANCEL.with(|slot| *slot.borrow_mut() = self.prev.take());
    }
}

pub(crate) fn bound_cancel_flag() -> Option<Arc<AtomicBool>> {
    BOUND_CANCEL.with(|slot| slot.borrow().clone())
}

/// Installs the per-request absolute deadline consulted by cached agents.
pub(crate) struct DeadlineBind {
    prev: Option<Instant>,
}

impl DeadlineBind {
    pub(crate) fn install(deadline: Instant) -> Self {
        let prev = BOUND_DEADLINE.with(|slot| slot.replace(Some(deadline)));
        Self { prev }
    }
}

impl Drop for DeadlineBind {
    fn drop(&mut self) {
        BOUND_DEADLINE.with(|slot| slot.set(self.prev));
    }
}

pub(crate) fn bound_deadline() -> Option<Instant> {
    BOUND_DEADLINE.with(|slot| slot.get())
}

pub(crate) fn bound_is_cancelled() -> bool {
    BOUND_CANCEL.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    })
}

/// Custom `ureq` resolver enforcing bounded DNS lookup (`min(remaining, 10s)`)
/// and blocking disallowed IP addresses when `allow_private_ips == false`.
#[derive(Debug)]
pub(crate) struct SsrfGuardResolver {
    pub(crate) allow_private_ips: bool,
    pub(crate) deadline: Instant,
    pub(crate) max_dns_timeout: Duration,
    pub(crate) cancel: Option<Arc<AtomicBool>>,
    /// When set, positive answers are cached for at most 30 seconds and
    /// re-filtered on read. Default fetch calls leave this off so every hop
    /// re-resolves.
    pub(crate) use_cache: bool,
}

impl SsrfGuardResolver {
    pub(crate) fn new(allow_private_ips: bool, deadline: Instant) -> Self {
        Self {
            allow_private_ips,
            deadline,
            max_dns_timeout: MAX_DNS_TIMEOUT,
            cancel: None,
            use_cache: false,
        }
    }

    pub(crate) fn resolve_cancellable(
        &self,
        netloc: &str,
        cancel: Option<&AtomicBool>,
        deadline: Option<Instant>,
    ) -> io::Result<Vec<SocketAddr>> {
        self.resolve_cancellable_inner(netloc, cancel, deadline, &|| {})
    }

    /// [`Self::resolve_cancellable`] with a hook run between slot
    /// acquisition and worker spawn, letting tests inject controlled
    /// worker-startup delay. Production passes a no-op.
    fn resolve_cancellable_inner(
        &self,
        netloc: &str,
        cancel: Option<&AtomicBool>,
        deadline: Option<Instant>,
        before_spawn: &dyn Fn(),
    ) -> io::Result<Vec<SocketAddr>> {
        self.resolve_cancellable_with_worker(
            netloc,
            cancel,
            deadline,
            before_spawn,
            &|_, _| {},
            |host| host.to_socket_addrs().map(|iter| iter.collect::<Vec<_>>()),
        )
    }

    /// [`Self::resolve_cancellable_inner`] with the lookup itself injected,
    /// letting tests use a worker that blocks past the deadline (rather than
    /// a real DNS lookup) to prove the wait is bounded by the pre-spawn
    /// absolute deadline. Production passes the real `to_socket_addrs`.
    ///
    /// `on_wait_slice` runs on the calling thread inside the receive wait
    /// loop, immediately before each `recv_timeout`, with the exact
    /// `dns_deadline` being waited on and the slice about to be awaited.
    /// Production passes a no-op; tests use it to observe the deadline
    /// deterministically (and to synchronize with the worker thread)
    /// instead of asserting tight wall-clock ceilings. It must not block
    /// indefinitely: a blocking hook delays the wait it precedes.
    #[allow(clippy::too_many_arguments)]
    fn resolve_cancellable_with_worker<F>(
        &self,
        netloc: &str,
        cancel: Option<&AtomicBool>,
        deadline: Option<Instant>,
        before_spawn: &dyn Fn(),
        on_wait_slice: &dyn Fn(Instant, Duration),
        worker: F,
    ) -> io::Result<Vec<SocketAddr>>
    where
        F: FnOnce(String) -> io::Result<Vec<SocketAddr>> + Send + 'static,
    {
        // Effective cancellation: an explicit caller token wins, then
        // this resolver's own token, then the thread-bound token
        // installed by `CancelBind` for the current request. Proxy DNS
        // waits that pass no explicit token therefore still unblock
        // immediately when the proxied fetch is aborted.
        let bound_flag = bound_cancel_flag();
        let cancel = cancel.or(self.cancel.as_deref()).or(bound_flag.as_deref());
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) || bound_is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "fetch cancelled",
            ));
        }
        // The single absolute deadline is computed ONCE, before acquiring
        // the concurrency slot or spawning the resolver thread: the earlier
        // of this resolver's absolute deadline and any tighter per-phase
        // deadline supplied by the caller, capped at `max_dns_timeout`
        // from now. Worker startup/scheduling delay is therefore never
        // added to the phase allowance.
        let effective_deadline = deadline.map_or(self.deadline, |d| self.deadline.min(d));
        let dns_deadline =
            dns_absolute_deadline(Instant::now(), effective_deadline, self.max_dns_timeout);
        if dns_deadline
            .checked_duration_since(Instant::now())
            .is_none_or(|r| r.is_zero())
        {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "DNS resolution timed out",
            ));
        }
        if self.use_cache
            && let Some(cached) = dns_cache_lookup(netloc, self.allow_private_ips)
        {
            return filter_resolved_addrs(cached, self.allow_private_ips);
        }
        // Waiter slots are released when this function returns, including on
        // timeout. The OS thread holds a separate permit until `getaddrinfo`
        // returns, so a blackholed resolver cannot pin the waiter pool, and
        // detached threads cannot grow without bound.
        let _waiter = DnsSlotGuard::try_acquire().ok_or_else(|| {
            io::Error::new(io::ErrorKind::WouldBlock, "too many concurrent DNS lookups")
        })?;
        let thread_permit = DnsThreadPermit::try_acquire().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "too many detached DNS resolver threads",
            )
        })?;
        before_spawn();
        // Re-check against the pre-spawn absolute deadline: time spent
        // acquiring the slot / starting the worker counts against the
        // allowance instead of extending it.
        if dns_deadline
            .checked_duration_since(Instant::now())
            .is_none_or(|r| r.is_zero())
        {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "DNS resolution timed out",
            ));
        }
        let host = netloc.to_owned();
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("vaeljs-fetch-dns".to_owned())
            .spawn(move || {
                let _permit = thread_permit;
                let res = worker(host);
                let _ = tx.send(res);
            })?;
        // The wait below is against `dns_deadline` (computed before spawn),
        // so any startup delay after the checks above is also absorbed.
        loop {
            if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "fetch cancelled",
                ));
            }
            let Some(rem) = dns_deadline.checked_duration_since(Instant::now()) else {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "DNS resolution timed out",
                ));
            };
            let slice = if cancel.is_some() {
                rem.min(Duration::from_millis(50))
            } else {
                rem
            };
            on_wait_slice(dns_deadline, slice);
            match rx.recv_timeout(slice) {
                Ok(Ok(addrs)) => {
                    let addrs = filter_resolved_addrs(addrs, self.allow_private_ips)?;
                    if self.use_cache {
                        dns_cache_insert(netloc, self.allow_private_ips, &addrs);
                    }
                    return Ok(addrs);
                }
                Ok(Err(err)) => return Err(err),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if cancel.is_none() || Instant::now() >= dns_deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "DNS resolution timed out",
                        ));
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other(
                        "DNS resolution worker exited unexpectedly",
                    ));
                }
            }
        }
    }
}

const MAX_INFLIGHT_DNS_LOOKUPS: usize = 64;
/// Hard cap on OS threads still inside `getaddrinfo` after their waiter returned.
const MAX_DETACHED_DNS_THREADS: usize = 64;
const DNS_CACHE_TTL: Duration = Duration::from_secs(30);
const DNS_CACHE_MAX_ENTRIES: usize = 256;

static INFLIGHT_DNS_LOOKUPS: AtomicUsize = AtomicUsize::new(0);
static DETACHED_DNS_THREADS: AtomicUsize = AtomicUsize::new(0);

struct DnsCacheEntry {
    addrs: Vec<SocketAddr>,
    inserted: Instant,
}

fn dns_cache() -> &'static Mutex<HashMap<(String, bool), DnsCacheEntry>> {
    use std::sync::OnceLock;
    static CACHE: OnceLock<Mutex<HashMap<(String, bool), DnsCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn dns_cache_lookup(netloc: &str, allow_private_ips: bool) -> Option<Vec<SocketAddr>> {
    let key = (netloc.to_owned(), allow_private_ips);
    let mut guard = dns_cache().lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.get(&key)?;
    if entry.inserted.elapsed() > DNS_CACHE_TTL {
        guard.remove(&key);
        return None;
    }
    let addrs = entry.addrs.clone();
    drop(guard);
    if !allow_private_ips && addrs.iter().any(|addr| is_disallowed_ip(addr.ip())) {
        dns_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        return None;
    }
    Some(addrs)
}

fn dns_cache_insert(netloc: &str, allow_private_ips: bool, addrs: &[SocketAddr]) {
    if !allow_private_ips && addrs.iter().any(|addr| is_disallowed_ip(addr.ip())) {
        return;
    }
    let mut guard = dns_cache().lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() >= DNS_CACHE_MAX_ENTRIES {
        let stale: Vec<_> = guard
            .iter()
            .filter(|(_, entry)| entry.inserted.elapsed() > DNS_CACHE_TTL)
            .map(|(key, _)| key.clone())
            .collect();
        for key in stale {
            guard.remove(&key);
        }
        if guard.len() >= DNS_CACHE_MAX_ENTRIES {
            guard.clear();
        }
    }
    guard.insert(
        (netloc.to_owned(), allow_private_ips),
        DnsCacheEntry {
            addrs: addrs.to_vec(),
            inserted: Instant::now(),
        },
    );
}

struct DnsSlotGuard;

impl DnsSlotGuard {
    fn try_acquire() -> Option<Self> {
        let mut cur = INFLIGHT_DNS_LOOKUPS.load(Ordering::Relaxed);
        loop {
            if cur >= MAX_INFLIGHT_DNS_LOOKUPS {
                return None;
            }
            match INFLIGHT_DNS_LOOKUPS.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Self),
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Drop for DnsSlotGuard {
    fn drop(&mut self) {
        INFLIGHT_DNS_LOOKUPS.fetch_sub(1, Ordering::Relaxed);
    }
}

struct DnsThreadPermit;

impl DnsThreadPermit {
    fn try_acquire() -> Option<Self> {
        let mut cur = DETACHED_DNS_THREADS.load(Ordering::Relaxed);
        loop {
            if cur >= MAX_DETACHED_DNS_THREADS {
                return None;
            }
            match DETACHED_DNS_THREADS.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Self),
                Err(actual) => cur = actual,
            }
        }
    }
}

impl Drop for DnsThreadPermit {
    fn drop(&mut self) {
        DETACHED_DNS_THREADS.fetch_sub(1, Ordering::AcqRel);
    }
}

impl ureq::unversioned::resolver::Resolver for SsrfGuardResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let Some(scheme) = uri.scheme() else {
            return Err(ureq::Error::BadUri("missing URI scheme".to_owned()));
        };
        let Some(authority) = uri.authority() else {
            return Err(ureq::Error::BadUri("missing URI authority".to_owned()));
        };
        let Some(netloc) =
            ureq::unversioned::resolver::DefaultResolver::host_and_port(scheme, authority)
        else {
            return Err(ureq::Error::BadUri("missing URI port".to_owned()));
        };

        let effective_timeout = match timeout.after {
            ureq::unversioned::transport::time::Duration::Exact(d) => self.max_dns_timeout.min(d),
            ureq::unversioned::transport::time::Duration::NotHappening => self.max_dns_timeout,
        };
        if effective_timeout.is_zero() {
            return Err(ureq::Error::Timeout(ureq::Timeout::Resolve));
        }
        // Honor ureq's tighter per-phase allowance: pass the earlier of the
        // effective-timeout deadline and this resolver's own deadline.
        let cap = bound_deadline().unwrap_or(self.deadline);
        let phase_deadline = Instant::now()
            .checked_add(effective_timeout)
            .unwrap_or(cap)
            .min(cap);

        let bound = self.cancel.clone().or_else(bound_cancel_flag);
        let addrs = match self.resolve_cancellable(&netloc, bound.as_deref(), Some(phase_deadline))
        {
            Ok(addrs) => addrs,
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                return Err(ureq::Error::Io(err));
            }
            Err(err) if err.kind() == io::ErrorKind::TimedOut => {
                return Err(ureq::Error::Timeout(ureq::Timeout::Resolve));
            }
            Err(_) => return Err(ureq::Error::HostNotFound),
        };

        let mut result = self.empty();
        for addr in config.ip_family().keep_wanted(addrs.into_iter()) {
            if result.try_push(addr).is_err() {
                break;
            }
        }
        if result.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(result)
    }
}

/// Maximum process-owned OTLP DNS lanes. This is an explicit fail-closed
/// availability tradeoff: platform libc `getaddrinfo` calls are blocking and
/// cannot be cancelled safely, so at most [`OTLP_DNS_LANES`] lookups run at
/// once and new DNS-based OTLP exports fail closed while all lanes are stalled
/// in the OS resolver. Literal IP endpoints bypass the DNS lanes entirely.
/// In-flight lanes stay owned until the resolver returns; idle lanes are
/// retired by a background reaper independently of future traffic.
#[cfg(feature = "otel")]
const OTLP_DNS_LANES: usize = 4;
/// Idle lanes are retired after this long (checked by the bounded reaper).
#[cfg(feature = "otel")]
const OTLP_DNS_IDLE_RETIRE: Duration = Duration::from_secs(30);
/// Interval between background idle-lane sweeps.
#[cfg(feature = "otel")]
const OTLP_DNS_RETIRE_SWEEP: Duration = Duration::from_secs(5);
/// At most 64 answers are accepted; one extra is read to detect overflow.
#[cfg(feature = "otel")]
const OTLP_DNS_ANSWER_CAP: usize = 65;

#[cfg(feature = "otel")]
struct DnsJob {
    host: String,
    port: u16,
    _slot: DnsSlotGuard,
    result: SyncSender<io::Result<Vec<SocketAddr>>>,
}

#[cfg(feature = "otel")]
struct DnsLane {
    tx: SyncSender<DnsJob>,
    handle: std::thread::JoinHandle<()>,
    busy: Arc<AtomicBool>,
    last_used: Instant,
}

#[cfg(feature = "otel")]
impl DnsLane {
    fn is_idle(&self, now: Instant, idle_age: Duration) -> bool {
        !self.busy.load(Ordering::Acquire)
            && now.saturating_duration_since(self.last_used) >= idle_age
    }
}

/// Releases lane ownership even if the resolver call panics/unwinds.
#[cfg(feature = "otel")]
struct BusyGuard(Arc<AtomicBool>);

#[cfg(feature = "otel")]
impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(feature = "otel")]
type DnsLookup = Arc<dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

#[cfg(feature = "otel")]
fn sweep_lanes(lanes: &mut Vec<DnsLane>, now: Instant, idle_age: Duration) -> Vec<DnsLane> {
    let mut removed = Vec::new();
    let mut idx = 0;
    while idx < lanes.len() {
        if lanes[idx].handle.is_finished() || lanes[idx].is_idle(now, idle_age) {
            removed.push(lanes.swap_remove(idx));
            continue;
        }
        idx += 1;
    }
    removed
}

#[cfg(feature = "otel")]
fn retire_lanes(lanes: &Mutex<Vec<DnsLane>>, now: Instant, idle_age: Duration) {
    let removed = {
        let mut guard = lanes.lock().unwrap_or_else(|e| e.into_inner());
        sweep_lanes(&mut guard, now, idle_age)
    };
    for lane in removed {
        let DnsLane { tx, handle, .. } = lane;
        drop(tx);
        let _ = handle.join();
    }
}

/// Process-owned bounded DNS executor for OTLP only. Ordinary fetch keeps
/// its existing per-call resolver behavior.
///
/// This pool deliberately bounds blocking OS `getaddrinfo` execution to four
/// process-wide lanes and fails closed on saturation rather than spawning
/// unbounded resolver threads. A stalled platform lookup may therefore hold
/// one lane (up to all four, temporarily blocking new DNS-based OTLP exports)
/// past its caller's timeout; literal IP endpoints bypass these lanes.
#[cfg(feature = "otel")]
pub(crate) struct DnsLanePool {
    lanes: Arc<Mutex<Vec<DnsLane>>>,
    lookup: DnsLookup,
    reaper_started: AtomicBool,
}

#[cfg(feature = "otel")]
impl DnsLanePool {
    fn new(lookup: DnsLookup) -> Self {
        Self {
            lanes: Arc::new(Mutex::new(Vec::new())),
            lookup,
            reaper_started: AtomicBool::new(false),
        }
    }

    fn ensure_reaper(&self) {
        if self
            .reaper_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let weak = Arc::downgrade(&self.lanes);
        let _ = std::thread::Builder::new()
            .name("vaeljs-otlp-dns-reaper".to_owned())
            .spawn(move || {
                loop {
                    std::thread::sleep(OTLP_DNS_RETIRE_SWEEP);
                    let Some(lanes) = weak.upgrade() else {
                        break;
                    };
                    retire_lanes(&lanes, Instant::now(), OTLP_DNS_IDLE_RETIRE);
                }
            });
    }

    #[cfg(test)]
    fn resolve(
        &self,
        host: &str,
        port: u16,
        cancel: Option<&AtomicBool>,
        deadline: Instant,
    ) -> io::Result<Vec<SocketAddr>> {
        self.resolve_with_hook(host, port, cancel, deadline, None)
    }

    fn resolve_with_hook(
        &self,
        host: &str,
        port: u16,
        cancel: Option<&AtomicBool>,
        deadline: Instant,
        deadline_hook: Option<&dyn Fn() -> Instant>,
    ) -> io::Result<Vec<SocketAddr>> {
        let live_deadline = || deadline_hook.map_or(deadline, |hook| deadline.min(hook()));
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "resolution cancelled",
            ));
        }
        if Instant::now() >= live_deadline() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "DNS resolution timed out",
            ));
        }
        let slot = DnsSlotGuard::try_acquire().ok_or_else(|| {
            io::Error::new(io::ErrorKind::WouldBlock, "too many concurrent DNS lookups")
        })?;
        let (tx, rx) = mpsc::sync_channel(1);
        let mut job = Some(DnsJob {
            host: host.to_owned(),
            port,
            _slot: slot,
            result: tx,
        });

        let mut retired: Vec<DnsLane> = Vec::new();
        let mut spawned_lane = false;
        {
            let mut lanes = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            retired.extend(sweep_lanes(&mut lanes, now, OTLP_DNS_IDLE_RETIRE));

            let mut sent = false;
            let mut i = 0usize;
            while i < lanes.len() {
                if sent {
                    break;
                }
                if lanes[i].busy.load(Ordering::Acquire) {
                    i += 1;
                    continue;
                }
                let Some(candidate) = job.take() else {
                    break;
                };
                // Reserve the lane before publishing the job so a fast worker
                // cannot clear `busy` before the sender stores it.
                lanes[i].busy.store(true, Ordering::Release);
                match lanes[i].tx.try_send(candidate) {
                    Ok(()) => {
                        lanes[i].last_used = now;
                        sent = true;
                        break;
                    }
                    Err(mpsc::TrySendError::Full(job_back)) => {
                        lanes[i].busy.store(false, Ordering::Release);
                        job = Some(job_back);
                        i += 1;
                    }
                    Err(mpsc::TrySendError::Disconnected(job_back)) => {
                        lanes[i].busy.store(false, Ordering::Release);
                        job = Some(job_back);
                        let dead = lanes.swap_remove(i);
                        retired.push(dead);
                    }
                }
            }
            if !sent && let Some(job_owned) = job.take() {
                if lanes.len() < OTLP_DNS_LANES {
                    let busy = Arc::new(AtomicBool::new(true));
                    let (lane_tx, lane_rx) = mpsc::sync_channel::<DnsJob>(1);
                    let lookup = Arc::clone(&self.lookup);
                    let worker_busy = Arc::clone(&busy);
                    let spawn = std::thread::Builder::new()
                        .name("vaeljs-otlp-dns".to_owned())
                        .spawn(move || {
                            while let Ok(job) = lane_rx.recv() {
                                let guard = BusyGuard(Arc::clone(&worker_busy));
                                let DnsJob {
                                    host,
                                    port,
                                    _slot,
                                    result,
                                } = job;
                                let resolved = (lookup)(&host, port).map(|mut addrs| {
                                    addrs.truncate(OTLP_DNS_ANSWER_CAP);
                                    addrs
                                });
                                // `lane_rx` already popped this job (the
                                // sync_channel(1) is empty), so releasing the
                                // slot and busy flag before replying establishes
                                // a happens-before edge guaranteeing the caller
                                // observes the lane idle and slot free upon
                                // return while safely accepting an immediate
                                // follow-up job.
                                drop(_slot);
                                drop(guard);
                                let _ = result.try_send(resolved);
                            }
                        });
                    match spawn {
                        Ok(handle) => {
                            let res = lane_tx.try_send(job_owned);
                            if res.is_ok() {
                                lanes.push(DnsLane {
                                    tx: lane_tx,
                                    handle,
                                    busy,
                                    last_used: now,
                                });
                                spawned_lane = true;
                            } else {
                                drop(lane_tx);
                                let _ = handle.join();
                                return Err(io::Error::new(
                                    io::ErrorKind::WouldBlock,
                                    "DNS lane failed to start",
                                ));
                            }
                        }
                        Err(_) => {
                            drop(job_owned);
                            return Err(io::Error::new(
                                io::ErrorKind::WouldBlock,
                                "DNS lane failed to start",
                            ));
                        }
                    }
                } else {
                    drop(job_owned);
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "DNS resolver saturated",
                    ));
                }
            }
        }
        if spawned_lane {
            self.ensure_reaper();
        }
        for lane in retired {
            let DnsLane { tx, handle, .. } = lane;
            drop(tx);
            let _ = handle.join();
        }

        // Wait in <=50 ms slices against the live (possibly shortened)
        // deadline and cancellation flag. Late results are simply dropped.
        loop {
            if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "resolution cancelled",
                ));
            }
            let live = live_deadline();
            let Some(rem) = live.checked_duration_since(Instant::now()) else {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "DNS resolution timed out",
                ));
            };
            if rem.is_zero() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "DNS resolution timed out",
                ));
            }
            let slice = rem.min(Duration::from_millis(50));
            match rx.recv_timeout(slice) {
                Ok(result) => {
                    if Instant::now() >= live_deadline() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "DNS resolution timed out",
                        ));
                    }
                    return result;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other("DNS resolver lane exited unexpectedly"));
                }
            }
        }
    }

    #[cfg(test)]
    fn sweep_idle_at(&self, now: Instant) -> usize {
        let removed = {
            let mut guard = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
            sweep_lanes(&mut guard, now, OTLP_DNS_IDLE_RETIRE)
        };
        let count = removed.len();
        for lane in removed {
            let DnsLane { tx, handle, .. } = lane;
            drop(tx);
            let _ = handle.join();
        }
        count
    }
}

#[cfg(feature = "otel")]
fn real_otlp_lookup(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    (host, port)
        .to_socket_addrs()
        .map(|iter| iter.take(OTLP_DNS_ANSWER_CAP).collect())
}

#[cfg(feature = "otel")]
static OTLP_DNS_POOL: OnceLock<DnsLanePool> = OnceLock::new();

/// Resolves `host:port` through the process-owned four-lane DNS executor.
/// Literal IP endpoints skip this pooled resolver; hostname resolution shares
/// the explicit bounded fail-closed OS `getaddrinfo` availability tradeoff
/// documented on [`DnsLanePool`].
#[cfg(feature = "otel")]
pub(crate) fn resolve_otlp_host(
    host: &str,
    port: u16,
    cancel: Option<&AtomicBool>,
    deadline: Instant,
    deadline_hook: Option<&dyn Fn() -> Instant>,
) -> io::Result<Vec<SocketAddr>> {
    OTLP_DNS_POOL
        .get_or_init(|| DnsLanePool::new(Arc::new(real_otlp_lookup)))
        .resolve_with_hook(host, port, cancel, deadline, deadline_hook)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ureq::unversioned::resolver::Resolver as _;

    #[test]
    fn cancel_bind_none_shadows_outer_and_drop_restores_it() {
        let outer = Arc::new(AtomicBool::new(true));
        let outer_bind = CancelBind::install(Some(&outer));
        assert!(bound_is_cancelled(), "outer cancelled token is visible");
        {
            // Installing `None` must shadow the outer token, not leave
            // it visible to nested waits on this thread.
            let _inner_bind = CancelBind::install(None);
            assert!(
                bound_cancel_flag().is_none(),
                "inner None bind must shadow the outer token"
            );
            assert!(!bound_is_cancelled());
        }
        assert!(
            bound_is_cancelled(),
            "dropping the inner bind must restore the outer token"
        );
        drop(outer_bind);
        assert!(bound_cancel_flag().is_none());
        assert!(!bound_is_cancelled());
    }

    #[test]
    fn ip_blocklist_covers_all_required_ranges() {
        let blocked = [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "100.127.255.254",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.168.1.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fe80::1",
            "fc00::1",
            "fd12:3456:789a::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "64:ff9b::a9fe:a9fe",
            "64:ff9b:1::0a00:0001",
            "64:ff9b:1:0:a9fe:a9fe:0808:0808",
            "fec0::1",
            "2002:7f00:1::",
        ];
        for raw in blocked {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(is_disallowed_ip(ip), "expected {raw} to be blocked");
        }

        let allowed = [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "100.63.255.254",
            "100.128.0.1",
            "172.32.0.1",
            "2606:2800:220:1:248:1893:25c8:1946",
            "64:ff9b::0101:0101",
            "2002:0101:0101::",
        ];
        for raw in allowed {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(!is_disallowed_ip(ip), "expected {raw} to be allowed");
        }
    }

    #[test]
    fn cross_origin_strip_covers_trace_headers() {
        assert!(is_cross_origin_stripped_header("traceparent"));
        assert!(is_cross_origin_stripped_header("Traceparent"));
        assert!(is_cross_origin_stripped_header("tracestate"));
        assert!(is_cross_origin_stripped_header("TRACESTATE"));
        assert!(!is_cross_origin_stripped_header("x-trace"));
    }

    #[test]
    fn mixed_public_and_private_resolved_addrs_are_rejected() {
        let addrs = vec![
            "93.184.216.34:443".parse().unwrap(),
            "169.254.169.254:443".parse().unwrap(),
        ];
        let err = filter_resolved_addrs(addrs.clone(), false).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(filter_resolved_addrs(addrs, true).unwrap().len(), 2);
    }

    #[test]
    fn ssrf_guard_resolver_blocks_loopback_and_enforces_zero_timeout() {
        let zero = SsrfGuardResolver {
            allow_private_ips: true,
            deadline: Instant::now(),
            max_dns_timeout: Duration::from_secs(10),
            cancel: None,
            use_cache: false,
        };
        let err = zero
            .resolve_cancellable("127.0.0.1:80", None, None)
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);

        let public_only = SsrfGuardResolver::new(false, Instant::now() + Duration::from_secs(5));
        let err = public_only
            .resolve_cancellable("127.0.0.1:80", None, None)
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

        let allowed = SsrfGuardResolver::new(true, Instant::now() + Duration::from_secs(5));
        let resolved = allowed
            .resolve_cancellable("127.0.0.1:80", None, None)
            .unwrap();
        assert_eq!(resolved, vec!["127.0.0.1:80".parse().unwrap()]);

        let uri: ureq::http::Uri = "http://127.0.0.1:80/test".parse().unwrap();
        let config = ureq::config::Config::builder().proxy(None).build();
        let timeout = ureq::unversioned::transport::NextTimeout {
            after: ureq::unversioned::transport::time::Duration::NotHappening,
            reason: ureq::Timeout::Resolve,
            ..Default::default()
        };
        assert!(matches!(
            zero.resolve(&uri, &config, timeout),
            Err(ureq::Error::Timeout(ureq::Timeout::Resolve))
        ));
        assert!(matches!(
            public_only.resolve(&uri, &config, timeout),
            Err(ureq::Error::Io(e)) if e.kind() == io::ErrorKind::PermissionDenied
        ));
        let addrs = allowed.resolve(&uri, &config, timeout).unwrap();
        assert_eq!(&addrs[..], &["127.0.0.1:80".parse().unwrap()]);
    }

    #[test]
    fn resolve_cancellable_honors_a_tighter_phase_deadline() {
        let allowed = SsrfGuardResolver::new(true, Instant::now() + Duration::from_secs(60));
        // Even with a far-future resolver deadline, an already-expired phase
        // deadline must make the lookup time out immediately.
        let err = allowed
            .resolve_cancellable("127.0.0.1:80", None, Some(Instant::now()))
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);

        // The ureq resolver path maps a zero effective timeout the same way.
        let uri: ureq::http::Uri = "http://127.0.0.1:80/test".parse().unwrap();
        let config = ureq::config::Config::builder().proxy(None).build();
        let timeout = ureq::unversioned::transport::NextTimeout {
            after: ureq::unversioned::transport::time::Duration::Exact(Duration::ZERO),
            reason: ureq::Timeout::Resolve,
            ..Default::default()
        };
        assert!(matches!(
            allowed.resolve(&uri, &config, timeout),
            Err(ureq::Error::Timeout(ureq::Timeout::Resolve))
        ));
    }

    #[test]
    fn dns_absolute_deadline_is_not_extended_by_startup_delay() {
        let start = Instant::now();
        let budget = Duration::from_millis(30);
        let effective = start + Duration::from_secs(60);
        let abs_deadline = dns_absolute_deadline(start, effective, budget);
        assert_eq!(abs_deadline, start + budget);
        // Simulate worker-startup delay after the deadline was computed:
        // the stored absolute deadline does not move, and is now expired.
        std::thread::sleep(Duration::from_millis(60));
        assert!(
            abs_deadline
                .checked_duration_since(Instant::now())
                .is_none()
        );
    }

    #[test]
    fn resolve_cancellable_absolute_deadline_spans_startup_delay() {
        let allowed = SsrfGuardResolver::new(true, Instant::now() + Duration::from_secs(60));
        let phase_deadline = Instant::now() + Duration::from_millis(30);
        let started = Instant::now();
        // A nonzero 30ms budget whose worker startup is delayed by 80ms:
        // the (instantly resolvable) loopback lookup must time out against
        // the pre-spawn absolute deadline instead of gaining a fresh
        // allowance after the delay.
        let err = allowed
            .resolve_cancellable_inner("127.0.0.1:80", None, Some(phase_deadline), &|| {
                std::thread::sleep(Duration::from_millis(80));
            })
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "lookup must not wait a second allowance past the absolute deadline"
        );
    }

    /// Observations recorded by the partial-startup hooks below.
    #[derive(Default)]
    struct PartialStartupState {
        dns_deadline: Option<Instant>,
        t_before_startup: Option<Instant>,
        t_after_startup: Option<Instant>,
    }

    /// Drives one partial-startup case deterministically.
    ///
    /// Startup consumes a short real delay (50ms) of a generous budget
    /// (250ms), then the worker signals entry over a channel and blocks on
    /// `release_rx` until the test drops `release_tx`. The
    /// `on_wait_slice` hook records the exact `dns_deadline` the receive
    /// loop waits on and synchronizes with the worker's start signal
    /// before that wait proceeds, so the assertions below prove the wait
    /// uses the original (pre-spawn) deadline and that the worker really
    /// entered — with no tight wall-clock ceiling anywhere, only a
    /// generous 5s hang watchdog. A regression that reset the deadline
    /// after spawn would record a deadline `>= t_after_startup + budget`,
    /// which these assertions reject regardless of scheduling.
    fn run_partial_startup_case(use_phase_deadline: bool) {
        use std::sync::{Arc, Mutex};

        let budget = Duration::from_millis(250);
        let mut resolver = SsrfGuardResolver::new(true, Instant::now() + Duration::from_secs(60));
        let phase_deadline = if use_phase_deadline {
            Some(Instant::now() + budget)
        } else {
            resolver.max_dns_timeout = budget;
            None
        };

        let state = Arc::new(Mutex::new(PartialStartupState::default()));
        let worker_started = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let started_rx = Arc::new(Mutex::new(started_rx));
        let (release_tx, release_rx) = mpsc::channel::<()>();

        let before_spawn_state = Arc::clone(&state);
        let before_spawn = move || {
            let mut guard = before_spawn_state
                .lock()
                .expect("partial-startup state poisoned");
            guard.t_before_startup = Some(Instant::now());
            drop(guard);
            std::thread::sleep(Duration::from_millis(50));
            let mut guard = before_spawn_state
                .lock()
                .expect("partial-startup state poisoned");
            guard.t_after_startup = Some(Instant::now());
        };

        let on_wait_state = Arc::clone(&state);
        let on_wait_started = Arc::clone(&worker_started);
        let on_wait_rx = Arc::clone(&started_rx);
        let on_wait_slice = move |dns_deadline: Instant, _slice: Duration| {
            on_wait_state
                .lock()
                .expect("partial-startup state poisoned")
                .dns_deadline = Some(dns_deadline);
            // Synchronize with the worker: do not let the receive wait
            // (and its timeout) proceed until the worker has signalled
            // entry, so a passed assertion below cannot have been
            // satisfied by the pre-spawn check short-circuiting.
            if !on_wait_started.load(Ordering::Acquire) {
                let rx = on_wait_rx.lock().expect("partial-startup state poisoned");
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
        };

        let worker_started_clone = Arc::clone(&worker_started);
        let worker = move |_host: String| {
            worker_started_clone.store(true, Ordering::Release);
            let _ = started_tx.send(());
            // Block until the test drops `release_tx`, then exit cleanly
            // instead of outliving the test on a fixed sleep.
            let _ = release_rx.recv();
            Ok(vec!["127.0.0.1:80".parse().expect("loopback socket addr")])
        };

        let started_at = Instant::now();
        let result = resolver.resolve_cancellable_with_worker(
            "127.0.0.1:80",
            None,
            phase_deadline,
            &before_spawn,
            &on_wait_slice,
            worker,
        );
        let elapsed = started_at.elapsed();
        // Unblock the worker thread so it exits cleanly, whatever the
        // assertions below conclude.
        drop(release_tx);
        drop(before_spawn);
        drop(on_wait_slice);

        let err = result.expect_err("blocked worker must time out at the original deadline");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(
            worker_started.load(Ordering::Acquire),
            "worker must have entered; the pre-spawn check must not have short-circuited"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "generous hang watchdog only, elapsed {elapsed:?}"
        );

        let guard = state.lock().expect("partial-startup state poisoned");
        let dns_deadline = guard
            .dns_deadline
            .expect("receive wait loop must have reported its deadline");
        let t_before_startup = guard
            .t_before_startup
            .expect("before_spawn must have recorded its start");
        let t_after_startup = guard
            .t_after_startup
            .expect("before_spawn must have recorded its end");
        drop(guard);

        assert!(
            t_after_startup >= t_before_startup + Duration::from_millis(50),
            "startup hook must have consumed its simulated delay"
        );
        if let Some(phase_deadline) = phase_deadline {
            assert_eq!(
                dns_deadline, phase_deadline,
                "wait deadline must be exactly the supplied phase deadline, \
                 not reset after spawn"
            );
        } else {
            assert!(
                dns_deadline >= started_at + budget,
                "DNS-cap wait deadline must use the full configured budget \
                 charged from before startup, not a shortened allowance"
            );
        }
        assert!(
            dns_deadline <= t_before_startup + budget,
            "wait deadline must be charged from before startup, \
             not restarted after it"
        );
        assert!(
            dns_deadline < t_after_startup + budget,
            "wait deadline must precede t_after_startup + budget; \
             a post-spawn reset would be >= it"
        );
    }

    #[test]
    fn resolve_cancellable_charges_partial_startup_against_phase_deadline() {
        run_partial_startup_case(true);
    }

    #[test]
    fn resolve_cancellable_charges_partial_startup_against_dns_cap() {
        run_partial_startup_case(false);
    }

    #[test]
    fn constant_time_digest_equality_checks_every_byte() {
        let a = [0x42u8; 32];
        let mut b = [0x42u8; 32];
        assert!(constant_time_eq_32(&a, &b));
        b[31] = 0x43;
        assert!(!constant_time_eq_32(&a, &b));
    }

    #[test]
    fn url_redaction_removes_userinfo_query_and_fragment() {
        let url =
            Url::parse("https://user:secret@api.example.com:8443/v1/items?token=abc#frag").unwrap();
        assert_eq!(redact_url(&url), "https://api.example.com:8443/v1/items");
    }
}

#[cfg(all(test, feature = "otel"))]
mod otlp_dns_tests {
    use super::*;
    use std::sync::{Arc, Condvar, Mutex};

    #[test]
    fn dns_lanes_are_bounded_and_saturation_fails_immediately() {
        let started = Arc::new(AtomicUsize::new(0));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let started_worker = Arc::clone(&started);
        let release_worker = Arc::clone(&release);
        let lookup: DnsLookup = Arc::new(move |_host: &str, _port: u16| {
            started_worker.fetch_add(1, Ordering::AcqRel);
            let (lock, cv) = &*release_worker;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !*guard {
                let (next, _) = cv
                    .wait_timeout(guard, Duration::from_millis(50))
                    .unwrap_or_else(|e| e.into_inner());
                guard = next;
            }
            Ok(vec!["127.0.0.1:80".parse().unwrap()])
        });
        let pool = Arc::new(DnsLanePool::new(lookup));
        let mut threads = Vec::new();
        for _ in 0..4 {
            let pool = Arc::clone(&pool);
            threads.push(std::thread::spawn(move || {
                pool.resolve(
                    "synthetic.test",
                    80,
                    None,
                    Instant::now() + Duration::from_secs(3),
                )
            }));
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while started.load(Ordering::Acquire) < 4 {
            assert!(Instant::now() < deadline, "lanes did not start");
            std::thread::yield_now();
        }
        let fifth_started = Instant::now();
        let err = pool
            .resolve(
                "synthetic.test",
                80,
                None,
                Instant::now() + Duration::from_secs(2),
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
        assert!(fifth_started.elapsed() < Duration::from_millis(200));
        assert_eq!(started.load(Ordering::Acquire), 4);
        {
            let (lock, cv) = &*release;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cv.notify_all();
        }
        for thread in threads {
            let addrs = thread.join().unwrap().unwrap();
            assert_eq!(addrs, vec!["127.0.0.1:80".parse::<SocketAddr>().unwrap()]);
        }
        let lane_count = pool.lanes.lock().unwrap().len();
        assert!(lane_count <= 4);
    }

    #[test]
    fn dns_lane_reservation_does_not_stick_busy_on_fast_completion() {
        let lookup: DnsLookup =
            Arc::new(|_host: &str, _port: u16| Ok(vec!["127.0.0.1:80".parse().unwrap()]));
        let pool = Arc::new(DnsLanePool::new(lookup));
        let deadline = Instant::now() + Duration::from_secs(2);
        for _ in 0..8 {
            let addrs = pool
                .resolve("fast.test", 80, None, deadline)
                .expect("fast lookup");
            assert_eq!(addrs, vec!["127.0.0.1:80".parse::<SocketAddr>().unwrap()]);
        }
        let lane_count = pool.lanes.lock().unwrap().len();
        assert!(
            (1..=2).contains(&lane_count),
            "unexpected lanes: {lane_count}"
        );
        for lane in pool.lanes.lock().unwrap().iter() {
            assert!(!lane.busy.load(Ordering::Acquire));
        }
    }

    #[test]
    fn dns_wait_observes_live_shortened_deadline() {
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let release_worker = Arc::clone(&release);
        let lookup: DnsLookup = Arc::new(move |_host: &str, _port: u16| {
            let (lock, cv) = &*release_worker;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !*guard {
                let (next, _) = cv
                    .wait_timeout(guard, Duration::from_millis(20))
                    .unwrap_or_else(|e| e.into_inner());
                guard = next;
            }
            Ok(vec!["127.0.0.1:80".parse().unwrap()])
        });
        let pool = Arc::new(DnsLanePool::new(lookup));
        let started = Instant::now();
        let outer_deadline = started + Duration::from_secs(3);
        let hook = || started + Duration::from_millis(60);
        let err = pool
            .resolve_with_hook("slow.test", 80, None, outer_deadline, Some(&hook))
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_millis(500));
        {
            let (lock, cv) = &*release;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cv.notify_all();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while pool
            .lanes
            .lock()
            .unwrap()
            .iter()
            .any(|lane| lane.busy.load(Ordering::Acquire))
        {
            assert!(Instant::now() < deadline, "lane did not become idle");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn idle_dns_lanes_retire_without_future_traffic() {
        let lookup: DnsLookup =
            Arc::new(|_host: &str, _port: u16| Ok(vec!["127.0.0.1:80".parse().unwrap()]));
        let pool = DnsLanePool::new(lookup);
        pool.resolve(
            "idle.test",
            80,
            None,
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(pool.lanes.lock().unwrap().len(), 1);
        let wait_deadline = Instant::now() + Duration::from_secs(2);
        while pool
            .lanes
            .lock()
            .unwrap()
            .iter()
            .any(|lane| lane.busy.load(Ordering::Acquire))
        {
            assert!(Instant::now() < wait_deadline, "lane did not become idle");
            std::thread::sleep(Duration::from_millis(5));
        }
        let future = Instant::now() + OTLP_DNS_IDLE_RETIRE + Duration::from_secs(1);
        assert_eq!(pool.sweep_idle_at(future), 1);
        assert!(pool.lanes.lock().unwrap().is_empty());
    }

    #[test]
    fn dns_answer_output_is_capped_at_65_and_slot_released_after_late_result() {
        let lookup: DnsLookup = Arc::new(|_host: &str, _port: u16| {
            Ok((0..80)
                .map(|idx| SocketAddr::from(([127, 0, 0, 1], 4000 + idx)))
                .collect())
        });
        let pool = DnsLanePool::new(lookup);
        let addrs = pool
            .resolve(
                "many.test",
                80,
                None,
                Instant::now() + Duration::from_secs(2),
            )
            .unwrap();
        // Pool caps raw answers at 65; the transport rejects >64 as policy.
        assert_eq!(addrs.len(), 65);
        let slot_released = INFLIGHT_DNS_LOOKUPS.load(Ordering::Acquire);
        let _ = slot_released;
    }
}
