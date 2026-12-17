//! Public configuration, request, response, and download types for `vaeljs-std`.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::fetch::error::FetchError;
use crate::fetch::security::{is_sensitive_header_name, redact_url_str};

/// Default request and download deadline (`30s`).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum permitted request or download deadline (`600s`).
pub const MAX_TIMEOUT: Duration = Duration::from_secs(600);

/// Maximum bounded DNS resolution wait per connection (`10s`).
pub const MAX_DNS_TIMEOUT: Duration = Duration::from_secs(10);

/// Default maximum buffered response body size (`16 MiB`).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// Maximum permitted buffered response body limit (`256 MiB`).
pub const MAX_ALLOWED_RESPONSE_BYTES: usize = 256 * 1024 * 1024;

/// Default maximum number of redirect hops followed.
pub const DEFAULT_MAX_REDIRECTS: usize = 10;

/// Maximum permitted redirect limit (`20`).
pub const MAX_ALLOWED_REDIRECTS: usize = 20;

/// Default maximum streaming download size (`256 MiB`).
pub const DEFAULT_DOWNLOAD_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum permitted streaming download limit (`4 GiB`).
pub const MAX_ALLOWED_DOWNLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Chunk size used when streaming downloads to disk (`64 KiB`).
pub const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;

/// Maximum number of outbound request headers (`256`).
pub const MAX_REQUEST_HEADERS: usize = 256;

/// Maximum aggregate bytes across outbound request header names and values (`64 KiB`).
pub const MAX_REQUEST_HEADER_BYTES: usize = 64 * 1024;

/// Maximum outbound request body size (`64 MiB`).
pub const MAX_REQUEST_BODY_BYTES: usize = 64 * 1024 * 1024;

/// Maximum request URL length, measured in UTF-16 code units at the
/// JavaScript boundary and in bytes inside this crate (`64 KiB`).
///
/// Host bindings check this cap against the still-in-engine string
/// length BEFORE copying the URL into Rust (and reserve the URL's
/// transcode peak in the isolate fetch budget), so an oversized URL
/// fails closed without ever materializing a Rust copy of it.
pub const MAX_URL_BYTES: usize = 64 * 1024;

/// Maximum number of response headers accepted per HTTP response (`256`).
pub const MAX_RESPONSE_HEADERS: usize = 256;

/// Maximum response header block size accepted per HTTP response (`64 KiB`).
pub const MAX_RESPONSE_HEADER_BYTES: usize = 64 * 1024;

/// Default `User-Agent` header value sent when no override is specified.
pub const DEFAULT_USER_AGENT: &str = concat!("vaeljs/", env!("CARGO_PKG_VERSION"));

/// Shared native-memory budget enforced across concurrent Brotli response
/// decoders (such as per-runtime and worker-tree fetch memory ceilings).
///
/// # Scope and Exclusions
///
/// Currently, this trait accounts for **Brotli decoder allocator cells** only
/// (sliding window, ring buffer, and Huffman tables allocated by the streaming
/// Brotli decoder). It is **not** a whole-fetch or whole-pipeline memory ceiling:
/// HTTP socket and header buffers, pipeline staging/output buffers, decoder
/// state structs, and `gzip`/`deflate` decoder state are excluded from this
/// trait.
///
/// # Implementer Contract
///
/// * **All-or-nothing accounting:** [`Self::try_reserve`] must either charge
///   the exact `bytes` requested and return `true`, or leave the budget
///   unchanged and return `false`. Returning `false` causes decoding to fail
///   with [`FetchError::SharedDecompressionMemoryExceeded`] (classified as
///   [`crate::fetch::FetchErrorCode::BodyTooLarge`]).
/// * **Thread safety (`Send + Sync`):** When shared across concurrent readers or
///   worker threads, [`Self::try_reserve`] and [`Self::release`] can be invoked
///   concurrently from different threads and must remain atomic and
///   lock-order safe.
/// * **Release lifecycle:** Every successful [`Self::try_reserve`] is paired with
///   a matching [`Self::release`] of the exact same `bytes` amount on allocation
///   failure (rollback), early Brotli cell release (`free_cell`), or cell/reader
///   teardown (`Drop` of [`crate::fetch::FetchBodyReader`], EOF, cancellation,
///   or error). Cell storage is dropped before calling [`Self::release`].
///
/// # Example
///
/// ```no_run
/// use std::sync::Arc;
/// use std::sync::atomic::{AtomicUsize, Ordering};
/// use std::time::{Duration, Instant};
/// use vaeljs_std::fetch::{
///     FetchCancelToken, FetchMemoryBudget, FetchOptions, fetch_stream_open_with_budget,
/// };
///
/// struct SharedBrotliBudget {
///     max_bytes: usize,
///     used_bytes: AtomicUsize,
/// }
///
/// impl FetchMemoryBudget for SharedBrotliBudget {
///     fn try_reserve(&self, bytes: usize) -> bool {
///         let mut cur = self.used_bytes.load(Ordering::Acquire);
///         loop {
///             let Some(next) = cur.checked_add(bytes) else {
///                 return false;
///             };
///             if next > self.max_bytes {
///                 return false;
///             }
///             match self.used_bytes.compare_exchange_weak(
///                 cur,
///                 next,
///                 Ordering::AcqRel,
///                 Ordering::Acquire,
///             ) {
///                 Ok(_) => return true,
///                 Err(actual) => cur = actual,
///             }
///         }
///     }
///
///     fn release(&self, bytes: usize) {
///         self.used_bytes.fetch_sub(bytes, Ordering::AcqRel);
///     }
/// }
///
/// # fn main() -> Result<(), vaeljs_std::fetch::FetchError> {
/// let budget: Arc<dyn FetchMemoryBudget> = Arc::new(SharedBrotliBudget {
///     max_bytes: 8 * 1024 * 1024,
///     used_bytes: AtomicUsize::new(0),
/// });
/// let cancel = FetchCancelToken::new();
/// let opts = FetchOptions::default();
/// let deadline = Instant::now() + Duration::from_secs(30);
///
/// let resp = fetch_stream_open_with_budget(
///     "https://example.com/data",
///     &opts,
///     deadline,
///     &cancel,
///     Some(Arc::clone(&budget)),
/// )?;
/// if let Some(mut reader) = resp.body {
///     while !reader.read_chunk(64 * 1024)?.1 {}
///     // Dropping `reader` (or reaching EOF/error) returns all cell reservations.
/// }
/// # Ok(())
/// # }
/// ```
pub trait FetchMemoryBudget: Send + Sync {
    /// Atomically reserves `bytes` from the shared native-memory budget using an
    /// all-or-nothing contract.
    ///
    /// Returns `true` if `bytes` were charged in full, or `false` if charging
    /// `bytes` would exceed the budget (leaving the budget unchanged).
    fn try_reserve(&self, bytes: usize) -> bool;

    /// Releases `bytes` previously reserved via [`Self::try_reserve`].
    ///
    /// Called on allocation rollback, Brotli `free_cell`, or cell `Drop` with
    /// the exact `bytes` passed to the matching `try_reserve` call.
    fn release(&self, bytes: usize);
}

/// Default aggregate native-byte budget for one isolate's buffered `vael:fetch` work.
pub const DEFAULT_FETCH_BYTE_BUDGET: usize = 64 * 1024 * 1024;
/// Maximum buffered fetches running at once per isolate.
pub const MAX_ACTIVE_FETCHES: usize = 32;
/// Maximum buffered fetches waiting for an active slot per isolate.
pub const MAX_QUEUED_FETCHES: usize = 64;

/// Shared per-isolate byte budget for request bodies copied out of JS and for
/// buffered response bodies still owned by the fetch module.
///
/// Reservations are all-or-nothing. Dropping a [`FetchByteReservation`] releases
/// the charge. Hosts must reserve the request body **before** copying it out of
/// the JS heap.
#[derive(Debug)]
pub struct FetchByteBudget {
    max_bytes: usize,
    used_bytes: std::sync::Mutex<usize>,
}

impl FetchByteBudget {
    /// Creates a budget capped at `max_bytes`.
    #[must_use]
    pub fn new(max_bytes: usize) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            max_bytes,
            used_bytes: std::sync::Mutex::new(0),
        })
    }

    /// Creates the default 64 MiB isolate budget.
    #[must_use]
    pub fn with_default_limit() -> std::sync::Arc<Self> {
        Self::new(DEFAULT_FETCH_BYTE_BUDGET)
    }

    /// Reserves `bytes`, or returns [`FetchError::Limit`] without charging.
    ///
    /// # Errors
    ///
    /// Returns [`FetchError::Limit`] when `bytes` would exceed the budget.
    pub fn try_reserve(
        self: &std::sync::Arc<Self>,
        bytes: usize,
    ) -> Result<FetchByteReservation, FetchError> {
        if bytes == 0 {
            return Ok(FetchByteReservation {
                budget: std::sync::Arc::clone(self),
                bytes: 0,
            });
        }
        let mut used = self.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
        let Some(next) = used.checked_add(bytes) else {
            return Err(FetchError::Limit);
        };
        if next > self.max_bytes {
            return Err(FetchError::Limit);
        }
        *used = next;
        drop(used);
        Ok(FetchByteReservation {
            budget: std::sync::Arc::clone(self),
            bytes,
        })
    }

    /// Bytes still available under the cap.
    #[must_use]
    pub fn remaining(&self) -> usize {
        let used = self.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
        self.max_bytes.saturating_sub(*used)
    }
}

/// RAII charge against a [`FetchByteBudget`].
#[derive(Debug)]
pub struct FetchByteReservation {
    budget: std::sync::Arc<FetchByteBudget>,
    bytes: usize,
}

impl FetchByteReservation {
    /// Charged byte count.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Adds `other`'s charge into `self` when both share a budget.
    ///
    /// `other` is disarmed so dropping it does not release the merged charge.
    pub fn merge(&mut self, mut other: Self) {
        if std::sync::Arc::ptr_eq(&self.budget, &other.budget) {
            self.bytes = self.bytes.saturating_add(other.bytes);
            other.bytes = 0;
        }
    }

    /// Releases any charge above `target` bytes back to the budget.
    pub fn trim_to(&mut self, target: usize) {
        if self.bytes > target {
            let excess = self.bytes - target;
            self.bytes = target;
            let mut used = self
                .budget
                .used_bytes
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *used = used.saturating_sub(excess);
        }
    }
}

/// Single growable reservation against a [`FetchByteBudget`].
///
/// Serializers grow one hold in place (`try_grow` per emitted chunk) instead
/// of accumulating a per-write vector of reservations; dropping the hold
/// releases the total charged bytes exactly once.
#[derive(Debug)]
pub struct FetchBudgetHold {
    budget: Option<std::sync::Arc<FetchByteBudget>>,
    bytes: usize,
}

impl FetchBudgetHold {
    /// Creates an empty hold against `budget` (`None` tracks bytes without a
    /// budget charge, for wasm32 and budget-less embedders).
    #[must_use]
    pub fn new(budget: Option<std::sync::Arc<FetchByteBudget>>) -> Self {
        Self { budget, bytes: 0 }
    }

    /// The budget this hold charges, if any.
    #[must_use]
    pub fn budget(&self) -> Option<std::sync::Arc<FetchByteBudget>> {
        self.budget.clone()
    }

    /// Total bytes currently reserved by this hold.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Atomically reserves `delta` more bytes and grows this hold in place.
    ///
    /// # Errors
    ///
    /// Returns [`FetchError::Limit`] without charging when `delta` would
    /// exceed the budget.
    pub fn try_grow(&mut self, delta: usize) -> Result<(), FetchError> {
        if delta == 0 {
            return Ok(());
        }
        if let Some(budget) = &self.budget {
            let mut extra = budget.try_reserve(delta)?;
            // Fold the fresh reservation into this hold and disarm `extra`
            // so its drop does not release the merged charge.
            extra.bytes = 0;
        }
        self.bytes = self.bytes.saturating_add(delta);
        Ok(())
    }

    /// Alias for [`Self::try_grow`].
    ///
    /// # Errors
    ///
    /// Same as [`Self::try_grow`].
    pub fn reserve_more(&mut self, delta: usize) -> Result<(), FetchError> {
        self.try_grow(delta)
    }

    /// Releases any charge above `target` bytes back to the budget.
    ///
    /// Used after a worst-case reservation is trimmed down to the exact
    /// transcoded length once the temporary copy exists.
    pub fn trim_to(&mut self, target: usize) {
        if self.bytes > target {
            let excess = self.bytes - target;
            self.bytes = target;
            if let Some(budget) = &self.budget {
                let mut used = budget.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
                *used = used.saturating_sub(excess);
            }
        }
    }
}

impl Drop for FetchBudgetHold {
    fn drop(&mut self) {
        if self.bytes == 0 {
            return;
        }
        if let Some(budget) = &self.budget {
            let mut used = budget.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
            *used = used.saturating_sub(self.bytes);
        }
        self.bytes = 0;
    }
}

impl Drop for FetchByteReservation {
    fn drop(&mut self) {
        if self.bytes == 0 {
            return;
        }
        let mut used = self
            .budget
            .used_bytes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *used = used.saturating_sub(self.bytes);
        self.bytes = 0;
    }
}

/// Per-isolate admission gate for buffered fetch and download work.
///
/// At most [`MAX_ACTIVE_FETCHES`] calls run at once. Additional calls may wait
/// in a queue of [`MAX_QUEUED_FETCHES`]. Overflow returns [`FetchError::Busy`]
/// (`VAEL_FETCH_BUSY`) without queueing.
#[derive(Debug)]
pub struct FetchAdmission {
    max_active: usize,
    max_queued: usize,
    active: std::sync::atomic::AtomicUsize,
    queued: std::sync::atomic::AtomicUsize,
}

impl FetchAdmission {
    /// Creates an admission gate with the documented default ceilings.
    #[must_use]
    pub fn with_defaults() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            max_active: MAX_ACTIVE_FETCHES,
            max_queued: MAX_QUEUED_FETCHES,
            active: std::sync::atomic::AtomicUsize::new(0),
            queued: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// Tries to take an active slot immediately.
    pub fn try_acquire_active(self: &std::sync::Arc<Self>) -> Option<FetchActivePermit> {
        let mut cur = self.active.load(std::sync::atomic::Ordering::Relaxed);
        loop {
            if cur >= self.max_active {
                return None;
            }
            match self.active.compare_exchange_weak(
                cur,
                cur + 1,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Relaxed,
            ) {
                Ok(_) => {
                    return Some(FetchActivePermit {
                        admission: std::sync::Arc::clone(self),
                    });
                }
                Err(actual) => cur = actual,
            }
        }
    }

    /// Reserves a wait-queue slot, or returns [`FetchError::Busy`].
    ///
    /// # Errors
    ///
    /// Returns [`FetchError::Busy`] when the wait queue is full.
    pub fn try_enqueue(self: &std::sync::Arc<Self>) -> Result<FetchQueuePermit, FetchError> {
        let mut cur = self.queued.load(std::sync::atomic::Ordering::Relaxed);
        loop {
            if cur >= self.max_queued {
                return Err(FetchError::Busy);
            }
            match self.queued.compare_exchange_weak(
                cur,
                cur + 1,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Relaxed,
            ) {
                Ok(_) => {
                    return Ok(FetchQueuePermit {
                        admission: std::sync::Arc::clone(self),
                    });
                }
                Err(actual) => cur = actual,
            }
        }
    }
}

/// Active-slot permit. Dropping it frees one concurrent fetch.
#[derive(Debug)]
pub struct FetchActivePermit {
    admission: std::sync::Arc<FetchAdmission>,
}

impl Drop for FetchActivePermit {
    fn drop(&mut self) {
        self.admission
            .active
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Wait-queue permit. Dropping it frees one queued fetch.
#[derive(Debug)]
pub struct FetchQueuePermit {
    admission: std::sync::Arc<FetchAdmission>,
}

impl Drop for FetchQueuePermit {
    fn drop(&mut self) {
        self.admission
            .queued
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// Policy controlling HTTP redirect handling in [`crate::fetch::fetch_sync`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RedirectPolicy {
    /// Follow HTTP redirects up to `max_redirects` hops (default).
    #[default]
    Follow,
    /// Return 3xx redirect responses directly without following.
    Manual,
    /// Reject any 3xx redirect response as an error.
    Error,
}

/// Request body payload for [`crate::fetch::fetch_sync`].
#[derive(Clone, Default, PartialEq)]
pub enum FetchBody {
    /// No request body.
    #[default]
    None,
    /// Raw binary body bytes.
    Bytes(Vec<u8>),
    /// UTF-8 text body.
    Text(String),
    /// JSON value serialized with `serde_json`; sets
    /// `Content-Type: application/json; charset=utf-8` if absent.
    Json(serde_json::Value),
    /// Pre-serialized UTF-8 JSON bytes preserved in the caller's key order;
    /// sets `Content-Type: application/json; charset=utf-8` if absent.
    JsonRaw(Vec<u8>),
}

impl fmt::Debug for FetchBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("FetchBody::None"),
            Self::Bytes(bytes) => f
                .debug_tuple("FetchBody::Bytes")
                .field(&format_args!("<{} bytes>", bytes.len()))
                .finish(),
            Self::Text(text) => f
                .debug_tuple("FetchBody::Text")
                .field(&format_args!("<{} bytes>", text.len()))
                .finish(),
            Self::Json(_) => f
                .debug_tuple("FetchBody::Json")
                .field(&"[REDACTED]")
                .finish(),
            Self::JsonRaw(bytes) => f
                .debug_tuple("FetchBody::JsonRaw")
                .field(&format_args!("<{} bytes>", bytes.len()))
                .finish(),
        }
    }
}

/// Options controlling [`crate::fetch::fetch_sync`].
#[derive(Clone)]
pub struct FetchOptions {
    /// HTTP method (`GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE`, `OPTIONS`).
    /// Case-normalized to uppercase during validation. Default: `"GET"`.
    pub method: String,
    /// Additional HTTP request headers as `(name, value)` pairs.
    pub headers: Vec<(String, String)>,
    /// Query parameters safely encoded and appended via `url::Url::query_pairs_mut()`.
    pub query: Vec<(String, String)>,
    /// Optional bearer token sent as `Authorization: Bearer <token>` if no
    /// case-insensitive `authorization` header is already present.
    ///
    /// The token and the policy-layer `Authorization` value are held in
    /// [`Zeroizing`] buffers and wiped on drop. Copies that `ureq` and `http`
    /// place in wire buffers are best-effort only: those crates do not zeroize
    /// header storage.
    /// Redacted in `Debug` output.
    pub bearer_token: Option<Zeroizing<String>>,
    /// Request body payload. Default: [`FetchBody::None`].
    pub body: FetchBody,
    /// Overall request deadline across redirects and body read.
    /// Default: `30s`; must be `> 0` and `<= 600s`.
    pub timeout: Duration,
    /// Maximum response body size in bytes.
    /// Default: `16 MiB`; must be `> 0` and `<= 256 MiB`.
    pub max_response_bytes: usize,
    /// Maximum number of HTTP redirects to follow. Default: `10`; max: `20`.
    pub max_redirects: usize,
    /// HTTP redirect policy. Default: [`RedirectPolicy::Follow`].
    pub redirect: RedirectPolicy,
    /// Allow connections to private, loopback, link-local, or metadata IPs.
    /// Default: `false` (SSRF protection active).
    pub allow_private_ips: bool,
    /// Follow `https:` → `http:` redirects. Default: `false`.
    ///
    /// Cross-scheme downgrades are refused unless this is set. Same-scheme and
    /// `http:` → `https:` hops are unaffected.
    pub allow_insecure_redirects: bool,
    /// Reuse a bounded idle connection pool and a ≤30s positive DNS cache.
    /// Default: `false`, so every hop re-resolves and re-validates.
    ///
    /// Cached addresses are filtered by the SSRF policy both when inserted and
    /// when read. The pool is capped (8 idle connections, 2 per host).
    pub keep_alive: bool,
    /// Optional PEM file of additional trust anchors. Certificate verification
    /// stays mandatory; there is no insecure-TLS switch.
    pub tls_ca_pem_path: Option<PathBuf>,
    /// Optional PEM file containing the client certificate chain.
    pub tls_client_cert_pem_path: Option<PathBuf>,
    /// Optional PEM file containing the client private key. Required when
    /// [`Self::tls_client_cert_pem_path`] is set.
    pub tls_client_key_pem_path: Option<PathBuf>,
    /// Optional HTTP or HTTPS proxy URL (`http://host:port` or `https://host:port`).
    ///
    /// HTTPS targets use HTTP CONNECT, so the TLS session is end-to-end with the
    /// origin. The proxy host is still SSRF-checked unless
    /// [`Self::allow_private_ips`] is set. `socks` proxies are not supported.
    /// A cleartext `http://` proxy is accepted because CONNECT does not expose
    /// the HTTPS payload; set this only for a proxy you trust to see the target
    /// host. Ambient `HTTP_PROXY` / `HTTPS_PROXY` variables are never read.
    pub proxy: Option<String>,
    /// Optional `User-Agent` header. Default: `Some("vaeljs/0.0.0-alpha.7")` (via [`DEFAULT_USER_AGENT`]).
    pub user_agent: Option<String>,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            method: "GET".to_owned(),
            headers: Vec::new(),
            query: Vec::new(),
            bearer_token: None,
            body: FetchBody::None,
            timeout: DEFAULT_TIMEOUT,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            redirect: RedirectPolicy::Follow,
            allow_private_ips: false,
            allow_insecure_redirects: false,
            keep_alive: false,
            tls_ca_pem_path: None,
            tls_client_cert_pem_path: None,
            tls_client_key_pem_path: None,
            proxy: None,
            user_agent: Some(DEFAULT_USER_AGENT.to_owned()),
        }
    }
}

impl FetchOptions {
    /// Creates a new [`FetchOptions`] with secure defaults.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl fmt::Debug for FetchOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchOptions")
            .field("method", &self.method)
            .field("headers", &RedactedHeaders(&self.headers))
            .field("query", &RedactedQuery(&self.query))
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("body", &self.body)
            .field("timeout", &self.timeout)
            .field("max_response_bytes", &self.max_response_bytes)
            .field("max_redirects", &self.max_redirects)
            .field("redirect", &self.redirect)
            .field("allow_private_ips", &self.allow_private_ips)
            .field("allow_insecure_redirects", &self.allow_insecure_redirects)
            .field("keep_alive", &self.keep_alive)
            .field(
                "tls_ca_pem_path",
                &self.tls_ca_pem_path.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "tls_client_cert_pem_path",
                &self.tls_client_cert_pem_path.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "tls_client_key_pem_path",
                &self.tls_client_key_pem_path.as_ref().map(|_| "[REDACTED]"),
            )
            .field("proxy", &self.proxy.as_ref().map(|_| "[REDACTED]"))
            .field("user_agent", &self.user_agent)
            .finish()
    }
}

/// Bundled target URL and [`FetchOptions`] for [`crate::fetch::fetch_request_sync`].
#[derive(Clone)]
pub struct FetchRequest {
    /// Target URL (`http:` or `https:` without userinfo).
    pub url: String,
    /// Request options.
    pub options: FetchOptions,
}

impl fmt::Debug for FetchRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchRequest")
            .field("url", &redact_url_str(&self.url))
            .field("options", &self.options)
            .finish()
    }
}

impl FetchRequest {
    /// Creates a new [`FetchRequest`] for `url` and `options`.
    #[must_use]
    pub fn new(url: impl Into<String>, options: FetchOptions) -> Self {
        Self {
            url: url.into(),
            options,
        }
    }
}

/// Response returned by [`crate::fetch::fetch_sync`].
#[derive(Serialize, Deserialize)]
pub struct FetchResponse {
    /// HTTP status code.
    pub status: u16,
    /// HTTP status reason phrase.
    pub status_text: String,
    /// `true` when `status` is in `200..=299`.
    pub ok: bool,
    /// Final URL after following any redirects (without fragment).
    pub url: String,
    /// `true` if at least one redirect hop was followed.
    pub redirected: bool,
    /// Response headers as `(name, value)` pairs.
    pub headers: Vec<(String, String)>,
    /// Response body bytes (bounded by `max_response_bytes`).
    pub body: Vec<u8>,
    /// Budget charge for [`Self::body`] while this response owns the bytes.
    ///
    /// Engines move this hold into the JS buffer free callback when the body
    /// is transferred. It is not part of equality or the serialized form.
    #[serde(skip)]
    pub body_hold: Option<FetchByteReservation>,
}

impl Clone for FetchResponse {
    fn clone(&self) -> Self {
        Self {
            status: self.status,
            status_text: self.status_text.clone(),
            ok: self.ok,
            url: self.url.clone(),
            redirected: self.redirected,
            headers: self.headers.clone(),
            body: self.body.clone(),
            body_hold: None,
        }
    }
}

impl PartialEq for FetchResponse {
    fn eq(&self, other: &Self) -> bool {
        self.status == other.status
            && self.status_text == other.status_text
            && self.ok == other.ok
            && self.url == other.url
            && self.redirected == other.redirected
            && self.headers == other.headers
            && self.body == other.body
    }
}

impl Eq for FetchResponse {}

impl fmt::Debug for FetchResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FetchResponse")
            .field("status", &self.status)
            .field("status_text", &self.status_text)
            .field("ok", &self.ok)
            .field("url", &redact_url_str(&self.url))
            .field("redirected", &self.redirected)
            .field("headers", &RedactedResponseHeaders(&self.headers))
            .field("body", &format_args!("<{} bytes>", self.body.len()))
            .finish()
    }
}

impl FetchResponse {
    /// Returns the first header value matching `name` case-insensitively.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Returns all header values matching `name` case-insensitively.
    #[must_use]
    pub fn header_values(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    /// Decodes [`Self::body`] as UTF-8 text.
    ///
    /// # Errors
    ///
    /// Returns [`FetchError::InvalidUtf8`] if the body contains invalid UTF-8.
    pub fn text(&self) -> Result<&str, FetchError> {
        std::str::from_utf8(&self.body).map_err(|_| FetchError::InvalidUtf8)
    }

    /// Parses [`Self::body`] as JSON into [`serde_json::Value`].
    ///
    /// # Errors
    ///
    /// Returns [`FetchError::InvalidJson`] if the body is not valid JSON.
    pub fn json_value(&self) -> Result<serde_json::Value, FetchError> {
        serde_json::from_slice(&self.body).map_err(|err| FetchError::InvalidJson {
            reason: err.to_string(),
        })
    }
}

/// Options controlling [`crate::fetch::download_sync`].
#[derive(Clone)]
pub struct DownloadOptions {
    /// Additional HTTP request headers as `(name, value)` pairs.
    pub headers: Vec<(String, String)>,
    /// Query parameters safely encoded and appended via `url::Url::query_pairs_mut()`.
    pub query: Vec<(String, String)>,
    /// Optional bearer token sent as `Authorization: Bearer <token>` if no
    /// case-insensitive `authorization` header is already present.
    ///
    /// Policy-layer copies are zeroized on drop. `ureq` / `http` wire buffers
    /// are best-effort and are not wiped by this crate.
    /// Redacted in `Debug` output.
    pub bearer_token: Option<Zeroizing<String>>,
    /// Overall download deadline across redirects and disk streaming.
    /// Default: `30s`; must be `> 0` and `<= 600s`.
    pub timeout: Duration,
    /// Maximum number of HTTP redirects to follow. Default: `10`; max: `20`.
    pub max_redirects: usize,
    /// HTTP redirect policy. Default: [`RedirectPolicy::Follow`].
    pub redirect: RedirectPolicy,
    /// Allow connections to private, loopback, link-local, or metadata IPs.
    /// Default: `false` (SSRF protection active).
    pub allow_private_ips: bool,
    /// Follow `https:` → `http:` redirects. Default: `false`.
    pub allow_insecure_redirects: bool,
    /// Reuse a bounded idle pool and a ≤30s SSRF-filtered DNS cache. Default: `false`.
    pub keep_alive: bool,
    /// Optional PEM file of additional trust anchors. Verification stays mandatory.
    pub tls_ca_pem_path: Option<PathBuf>,
    /// Optional PEM client certificate chain.
    pub tls_client_cert_pem_path: Option<PathBuf>,
    /// Optional PEM client private key.
    pub tls_client_key_pem_path: Option<PathBuf>,
    /// Optional HTTP(S) proxy URL. HTTPS uses CONNECT (TLS end-to-end). See
    /// [`FetchOptions::proxy`].
    pub proxy: Option<String>,
    /// Optional `User-Agent` header. Default: `Some("vaeljs/0.0.0-alpha.7")` (via [`DEFAULT_USER_AGENT`]).
    pub user_agent: Option<String>,
    /// Maximum bytes allowed to be written to disk.
    /// Default: `256 MiB`; must be `> 0` and `<= 4 GiB`.
    pub max_bytes: u64,
    /// Optional expected SHA-256 hex digest (64 ASCII hex chars, validated up front).
    pub expected_sha256: Option<String>,
    /// Whether an existing destination file may be atomically replaced.
    /// Default: `false` (fails with [`crate::fetch::FetchErrorCode::AlreadyExists`]).
    pub overwrite: bool,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            headers: Vec::new(),
            query: Vec::new(),
            bearer_token: None,
            timeout: DEFAULT_TIMEOUT,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            redirect: RedirectPolicy::Follow,
            allow_private_ips: false,
            allow_insecure_redirects: false,
            keep_alive: false,
            tls_ca_pem_path: None,
            tls_client_cert_pem_path: None,
            tls_client_key_pem_path: None,
            proxy: None,
            user_agent: Some(DEFAULT_USER_AGENT.to_owned()),
            max_bytes: DEFAULT_DOWNLOAD_MAX_BYTES,
            expected_sha256: None,
            overwrite: false,
        }
    }
}

impl DownloadOptions {
    /// Creates a new [`DownloadOptions`] with secure defaults.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl fmt::Debug for DownloadOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DownloadOptions")
            .field("headers", &RedactedHeaders(&self.headers))
            .field("query", &RedactedQuery(&self.query))
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("timeout", &self.timeout)
            .field("max_redirects", &self.max_redirects)
            .field("redirect", &self.redirect)
            .field("allow_private_ips", &self.allow_private_ips)
            .field("allow_insecure_redirects", &self.allow_insecure_redirects)
            .field("keep_alive", &self.keep_alive)
            .field(
                "tls_ca_pem_path",
                &self.tls_ca_pem_path.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "tls_client_cert_pem_path",
                &self.tls_client_cert_pem_path.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "tls_client_key_pem_path",
                &self.tls_client_key_pem_path.as_ref().map(|_| "[REDACTED]"),
            )
            .field("proxy", &self.proxy.as_ref().map(|_| "[REDACTED]"))
            .field("user_agent", &self.user_agent)
            .field("max_bytes", &self.max_bytes)
            .field("expected_sha256", &self.expected_sha256)
            .field("overwrite", &self.overwrite)
            .finish()
    }
}

/// Incremental progress snapshot passed to the [`crate::fetch::download_sync`] callback.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DownloadProgress {
    /// Total bytes written to the temporary file so far.
    pub bytes_written: u64,
    /// Declared `Content-Length` from the server, if present and valid.
    pub total_bytes: Option<u64>,
}

/// Metadata returned upon completion of [`crate::fetch::download_sync`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DownloadResult {
    /// Destination path written atomically.
    pub path: PathBuf,
    /// HTTP status code (`200..=299`).
    pub status: u16,
    /// Final URL after following any redirects (without fragment).
    pub url: String,
    /// Total bytes written to `path`.
    pub bytes_written: u64,
    /// Lowercase hexadecimal SHA-256 digest of the downloaded bytes.
    pub sha256: String,
    /// Response `Content-Type` header, if present.
    pub content_type: Option<String>,
    /// Response `ETag` header, if present.
    pub etag: Option<String>,
}

pub(crate) struct RedactedHeaders<'a>(pub(crate) &'a [(String, String)]);

impl fmt::Debug for RedactedHeaders<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut list = f.debug_list();
        for (name, value) in self.0 {
            if is_sensitive_header_name(name) {
                list.entry(&(name.as_str(), "[REDACTED]"));
            } else {
                list.entry(&(name.as_str(), value.as_str()));
            }
        }
        list.finish()
    }
}

pub(crate) struct RedactedResponseHeaders<'a>(pub(crate) &'a [(String, String)]);

impl fmt::Debug for RedactedResponseHeaders<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct HeaderNames<'a>(&'a [(String, String)]);
        impl fmt::Debug for HeaderNames<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let mut list = f.debug_list();
                for (name, _) in self.0 {
                    list.entry(&name.as_str());
                }
                list.finish()
            }
        }

        f.debug_struct("Headers")
            .field("count", &self.0.len())
            .field("names", &HeaderNames(self.0))
            .finish()
    }
}

struct RedactedQuery<'a>(&'a [(String, String)]);

impl fmt::Debug for RedactedQuery<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut list = f.debug_list();
        for (key, _) in self.0 {
            list.entry(&(key.as_str(), "[REDACTED]"));
        }
        list.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_hold_coalesces_growth_and_releases_total_once() {
        // Justification (unit test): per-write serializer charges are
        // coalesced into one hold; many small grows must retain exactly
        // the summed bytes and release everything on drop.
        let budget = FetchByteBudget::new(1024);
        let mut hold = FetchBudgetHold::new(Some(std::sync::Arc::clone(&budget)));
        for _ in 0..100 {
            hold.try_grow(3).unwrap();
        }
        assert_eq!(hold.bytes(), 300);
        assert_eq!(budget.remaining(), 724);
        assert!(hold.try_grow(725).is_err());
        assert_eq!(hold.bytes(), 300);
        hold.reserve_more(24).unwrap();
        assert_eq!(budget.remaining(), 700);
        drop(hold);
        assert_eq!(budget.remaining(), 1024);
    }
}
