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
    /// Redacted in `Debug` output and zeroized on drop.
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
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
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
}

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
    /// Redacted in `Debug` output and zeroized on drop.
    pub bearer_token: Option<Zeroizing<String>>,
    /// Overall download deadline across redirects and disk streaming.
    /// Default: `30s`; must be `> 0` and `<= 600s`.
    pub timeout: Duration,
    /// Maximum number of HTTP redirects to follow. Default: `10`; max: `20`.
    pub max_redirects: usize,
    /// Allow connections to private, loopback, link-local, or metadata IPs.
    /// Default: `false` (SSRF protection active).
    pub allow_private_ips: bool,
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
            allow_private_ips: false,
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
            .field("allow_private_ips", &self.allow_private_ips)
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
